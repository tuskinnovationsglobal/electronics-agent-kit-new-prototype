//! What one new piece of copper must stay clear of: the obstacle and rule query of the route tool
//! (`interactive`) and zone stitching (`stitch`), which place copper piece by piece.
//!
//! It uses the board DRC checks (outline with its arcs flattened, cut-outs, `copper::items`,
//! `board::holes`, regions) and the rules of the autorouter's exact re-check: copper clearance
//! with voltages, net pairs and the clearance matrix (DRC-002, `clearance::between`), board edge
//! and cut-outs (DRC-005), copper to holes (DRC-018, DRC-034), hole spacing of a new via
//! (DRC-019), keep-outs (DRC-021) and region track widths (DRC-022). Zones are not obstacles:
//! their fill is derived and retreats from new copper.

use crate::board::{self, Hole};
use crate::clearance;
use crate::copper::{self, distance, CopperItem, Core, ItemKind, Shape};
use crate::interactive::{ClearanceFeedback, RouteSegment};
use eak_core::geom::{point_in_polygon, segment_segment_distance};
use eak_core::{Constraints, CopperLayer, Nm, ObjectClass, Point, Project, Rect};
use eak_core::{Region, RegionObject};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// The rule that refuses a piece of copper.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteRule {
    /// Copper of another net (DRC-002).
    #[default]
    Clearance,
    /// The board outline (DRC-005).
    BoardEdge,
    /// A board cut-out (DRC-005).
    Cutout,
    /// The edge of a hole or slot (DRC-018, DRC-034).
    Hole,
    /// The drill of a new via beside another hole (DRC-019).
    HoleSpacing,
    /// A region that forbids tracks or vias (DRC-021).
    KeepOut,
    /// A region the track is too narrow or too wide for (DRC-022).
    TrackWidth,
}

/// A hole with its shape and the layers on which copper must stay clear of it: those of its own
/// copper, or every layer for a bare hole.
struct Drilled {
    hole: Hole,
    shape: Shape,
    layers: Vec<CopperLayer>,
}

/// The board as new copper sees it, derived once and asked for each piece.
pub(crate) struct BoardRules<'a> {
    c: &'a Constraints,
    layers: Vec<CopperLayer>,
    /// Board outline with arc edges flattened.
    pub(crate) outline: Vec<Point>,
    cutouts: Vec<(&'a str, Shape)>,
    regions: Vec<(&'a Region, Shape)>,
    /// Every copper item except zones (`copper::items`).
    pub(crate) copper: Vec<CopperItem>,
    /// Clearance-matrix class of each `copper` item.
    classes: Vec<ObjectClass>,
    holes: Vec<Drilled>,
}

fn polygon(outline: &[Point]) -> Shape {
    Shape {
        core: Core::Polygon(outline.to_vec()),
        radius: 0.0,
    }
}

fn round(at: Point, diameter: Nm) -> Shape {
    Shape {
        core: Core::Segment(at, at),
        radius: diameter as f64 / 2.0,
    }
}

impl<'a> BoardRules<'a> {
    pub(crate) fn new(p: &'a Project) -> BoardRules<'a> {
        let layers = p.pcb.board.stackup.layer_ids();
        let copper = copper::items(p);
        let mut spans: BTreeMap<(&str, &str), Vec<CopperLayer>> = BTreeMap::new();
        for it in &copper {
            if matches!(it.kind, ItemKind::Pad | ItemKind::Via) {
                let key = (it.object_id.as_str(), it.sub.as_str());
                spans.entry(key).or_default().push(it.layer);
            }
        }
        let mut holes = Vec::new();
        for hole in board::holes(p) {
            let own = spans.get(&(hole.object_id.as_str(), hole.pad.as_str()));
            let layers = match own {
                Some(own) if hole.plated => own.clone(),
                None if hole.plated => vec![],
                _ => layers.clone(),
            };
            holes.push(Drilled {
                shape: hole.shape(),
                hole,
                layers,
            });
        }
        let drilled: BTreeSet<(&str, &str)> = holes
            .iter()
            .map(|d| (d.hole.object_id.as_str(), d.hole.pad.as_str()))
            .collect();
        let classes: Vec<ObjectClass> = copper
            .iter()
            .map(|it| match it.kind {
                ItemKind::Track => ObjectClass::Track,
                ItemKind::Via => ObjectClass::Via,
                ItemKind::Zone => ObjectClass::Zone,
                ItemKind::Pad if drilled.contains(&(it.object_id.as_str(), it.sub.as_str())) => {
                    ObjectClass::ThPad
                }
                ItemKind::Pad => ObjectClass::SmdPad,
            })
            .collect();
        let cutouts = p.pcb.cutouts.values();
        let regions = p.pcb.regions.values().filter(|r| r.outline.len() >= 3);
        BoardRules {
            c: &p.constraints,
            layers,
            outline: p.pcb.board.outline_path(),
            cutouts: cutouts
                .filter(|c| c.outline.len() >= 3)
                .map(|c| (c.id.as_str(), polygon(&c.outline)))
                .collect(),
            regions: regions.map(|r| (r, polygon(&r.outline))).collect(),
            copper,
            classes,
            holes,
        }
    }

    /// What a track of `net`, `width` wide on `layer`, must stay clear of.
    pub(crate) fn track(&self, net: &str, layer: CopperLayer, width: Nm) -> Obstacles<'_> {
        self.around(net, ObjectClass::Track, &[layer], width, None)
    }

    /// What a through via of `net` must stay clear of, on every layer.
    pub(crate) fn via(&self, net: &str, drill: Nm, diameter: Nm) -> Obstacles<'_> {
        self.around(net, ObjectClass::Via, &self.layers, diameter, Some(drill))
    }

    fn around(
        &self,
        net: &str,
        class: ObjectClass,
        layers: &[CopperLayer],
        width: Nm,
        drill: Option<Nm>,
    ) -> Obstacles<'_> {
        let c = self.c;
        let own = |other: &str| other == net && !net.is_empty();
        let mut list: Vec<Obstacle> = Vec::new();
        for (it, other) in self.copper.iter().zip(&self.classes) {
            if !layers.contains(&it.layer) || own(&it.net) {
                continue;
            }
            let need = clearance::between(c, (net, class), (it.net.as_str(), *other), it.layer);
            let thing = Thing::Copper(it);
            list.push(Obstacle::new(thing, RouteRule::Clearance, &it.shape, need));
        }
        let hole_need = clearance::copper_to_hole(c, class);
        for d in &self.holes {
            let thing = Thing::Hole(&d.hole);
            if !own(&d.hole.net) && d.layers.iter().any(|l| layers.contains(l)) {
                // A bare hole also counts as a netless pad, as for the autorouter (ADR-0079).
                let need = if d.hole.plated {
                    hole_need
                } else {
                    layers
                        .iter()
                        .map(|&l| clearance::between(c, (net, class), ("", ObjectClass::ThPad), l))
                        .fold(hole_need, f64::max)
                };
                list.push(Obstacle::new(thing, RouteRule::Hole, &d.shape, need));
            }
            if drill.is_some() {
                let need = clearance::hole_to_hole(c);
                let mut o = Obstacle::new(thing, RouteRule::HoleSpacing, &d.shape, need);
                o.stacks = own(&d.hole.net) && d.hole.plated;
                list.push(o);
            }
        }
        let edge = c
            .board_edge_clearance
            .max(c.matrix_cell(class, ObjectClass::Outline).unwrap_or(0)) as f64;
        for (id, shape) in &self.cutouts {
            let thing = Thing::Cutout(id);
            list.push(Obstacle::new(thing, RouteRule::Cutout, shape, edge));
        }
        let what = match class {
            ObjectClass::Via => RegionObject::Vias,
            _ => RegionObject::Tracks,
        };
        for (r, shape) in &self.regions {
            if !layers.iter().any(|&l| r.applies_to(l)) {
                continue;
            }
            let narrow = r.min_track_width.is_some_and(|m| width < m);
            let wide = r.max_track_width.is_some_and(|m| width > m);
            let rule = if r.forbids(what) {
                RouteRule::KeepOut
            } else if class == ObjectClass::Track && (narrow || wide) {
                RouteRule::TrackWidth
            } else {
                continue;
            };
            list.push(Obstacle::new(Thing::Region(r), rule, shape, 0.0));
        }
        Obstacles {
            outline: &self.outline,
            edge,
            radius: width as f64 / 2.0,
            drill_radius: drill.unwrap_or(0) as f64 / 2.0,
            list,
        }
    }

    /// Add a new track, so that later pieces stay clear of it.
    pub(crate) fn add_track(
        &mut self,
        net: &str,
        layer: CopperLayer,
        (a, b): (Point, Point),
        width: Nm,
    ) {
        self.copper.push(CopperItem {
            kind: ItemKind::Track,
            object_id: "~new".into(),
            sub: String::new(),
            layer,
            net: net.into(),
            shape: Shape {
                core: Core::Segment(a, b),
                radius: width as f64 / 2.0,
            },
        });
        self.classes.push(ObjectClass::Track);
    }

    /// Add a new through via, so that later pieces stay clear of it.
    pub(crate) fn add_via(&mut self, net: &str, at: Point, drill: Nm, diameter: Nm) {
        let id = format!("~new{}", self.holes.len());
        for &layer in &self.layers {
            self.copper.push(CopperItem {
                kind: ItemKind::Via,
                object_id: id.clone(),
                sub: String::new(),
                layer,
                net: net.into(),
                shape: round(at, diameter),
            });
            self.classes.push(ObjectClass::Via);
        }
        let label = format!("via {id}");
        self.holes.push(Drilled {
            hole: Hole {
                object_id: id,
                pad: String::new(),
                label,
                center: at,
                drill,
                net: net.into(),
                ends: (at, at),
                plated: true,
            },
            shape: round(at, drill),
            layers: self.layers.clone(),
        });
    }
}

#[derive(Clone, Copy)]
enum Thing<'b> {
    Copper(&'b CopperItem),
    Hole(&'b Hole),
    Cutout(&'b str),
    Region(&'b Region),
}

/// One thing new copper must keep `need` away from (may not touch, for a region).
pub(crate) struct Obstacle<'b> {
    thing: Thing<'b>,
    pub(crate) rule: RouteRule,
    shape: &'b Shape,
    /// `shape` grown by `need`: copper outside this box keeps the rule.
    reach: Rect,
    need: f64,
    /// A plated hole of the via's own net. A via drilled exactly there is the same hole (DRC-019
    /// calls it a duplicate drill, not a spacing error), so a route can switch layers at its pad.
    stacks: bool,
}

impl<'b> Obstacle<'b> {
    fn new(thing: Thing<'b>, rule: RouteRule, shape: &'b Shape, need: f64) -> Obstacle<'b> {
        Obstacle {
            thing,
            rule,
            shape,
            reach: shape.bbox().inflate(need.ceil() as Nm + 1),
            need,
            stacks: false,
        }
    }

    /// The copper item this is, if it is one.
    pub(crate) fn copper(&self) -> Option<&'b CopperItem> {
        match self.thing {
            Thing::Copper(it) => Some(it),
            _ => None,
        }
    }

    fn label(&self) -> String {
        match self.thing {
            Thing::Copper(it) => it.label(),
            Thing::Hole(h) => {
                let kind = if h.is_slot() { "slot" } else { "hole" };
                let bare = if h.plated { "" } else { "non-plated " };
                format!("{bare}{kind} {}", h.label)
            }
            Thing::Cutout(id) => format!("cut-out {id}"),
            Thing::Region(r) => r.label(),
        }
    }

    fn feedback(&self, measured: f64) -> ClearanceFeedback {
        ClearanceFeedback {
            object: self.label(),
            measured,
            required: self.need.ceil() as Nm,
            rule: self.rule,
        }
    }
}

/// Everything one kind of new copper (net, layer, size) must stay clear of. A piece runs from
/// `a` to `b`; a via has both at its centre.
pub(crate) struct Obstacles<'b> {
    outline: &'b [Point],
    edge: f64,
    radius: f64,
    drill_radius: f64,
    list: Vec<Obstacle<'b>>,
}

impl<'b> Obstacles<'b> {
    /// The obstacles (all but the board outline) the piece `a`-`b`, `grow` wider on every side,
    /// is too close to, with the distances.
    pub(crate) fn hits(&self, a: Point, b: Point, grow: f64) -> Vec<(&Obstacle<'b>, f64)> {
        let piece = |radius: f64| Shape {
            core: Core::Segment(a, b),
            radius: radius + grow,
        };
        let (copper, drill) = (piece(self.radius), piece(self.drill_radius));
        let near = copper.bbox();
        let mut out = Vec::new();
        for o in self.list.iter().filter(|o| near.intersects(&o.reach)) {
            let d = match o.rule {
                RouteRule::HoleSpacing => distance(&drill, o.shape),
                _ => distance(&copper, o.shape),
            };
            let broken = match (o.rule, o.thing) {
                (RouteRule::KeepOut | RouteRule::TrackWidth, _) => d <= 0.0,
                (RouteRule::HoleSpacing, Thing::Hole(h)) if o.stacks && h.center == a => false,
                _ => d < o.need - 1.0,
            };
            if broken {
                out.push((o, d));
            }
        }
        out
    }

    /// The board-edge violation of the piece, if any. A board without an outline has no edge.
    pub(crate) fn edge_violation(
        &self,
        a: Point,
        b: Point,
        grow: f64,
    ) -> Option<ClearanceFeedback> {
        let o = self.outline;
        if o.len() < 3 {
            return None;
        }
        let d = (0..o.len())
            .map(|i| segment_segment_distance(a, b, o[i], o[(i + 1) % o.len()]))
            .fold(f64::INFINITY, f64::min);
        let gap = d - self.radius - grow;
        let inside = point_in_polygon(a, o) && point_in_polygon(b, o);
        if inside && gap >= self.edge - 1.0 {
            return None;
        }
        Some(ClearanceFeedback {
            object: "board edge".into(),
            measured: if inside { gap } else { -gap.abs() },
            required: self.edge.ceil() as Nm,
            rule: RouteRule::BoardEdge,
        })
    }

    /// Whether the piece keeps every rule.
    pub(crate) fn clear(&self, a: Point, b: Point, grow: f64) -> bool {
        self.edge_violation(a, b, grow).is_none() && self.hits(a, b, grow).is_empty()
    }

    /// Every rule the piece breaks, one entry per object.
    pub(crate) fn violations(&self, a: Point, b: Point) -> Vec<ClearanceFeedback> {
        let hits = self.hits(a, b, 0.0);
        let mut out: Vec<ClearanceFeedback> = Vec::new();
        for (o, d) in &hits {
            // A pad or via in the way stands for its own hole too.
            let listed = match o.thing {
                Thing::Hole(h) => hits
                    .iter()
                    .any(|(x, _)| x.copper().is_some_and(|it| h.is_owner(it))),
                _ => false,
            };
            if listed {
                continue;
            }
            let f = o.feedback(*d);
            match out.iter_mut().find(|x| x.object == f.object) {
                Some(x) if x.rule == f.rule && f.measured < x.measured => *x = f,
                Some(_) => {}
                None => out.push(f),
            }
        }
        out.extend(self.edge_violation(a, b, 0.0));
        out
    }

    /// The copper or hole nearest to `segs`, leaving out the copper `skip` names.
    pub(crate) fn nearest(
        &self,
        segs: &[RouteSegment],
        skip: impl Fn(&CopperItem) -> bool,
    ) -> Option<ClearanceFeedback> {
        let mut best: Option<(f64, &Obstacle)> = None;
        for o in &self.list {
            let spaced = matches!(o.rule, RouteRule::Clearance | RouteRule::Hole);
            if !spaced || o.copper().is_some_and(&skip) {
                continue;
            }
            for s in segs {
                let piece = Shape {
                    core: Core::Segment(s.a, s.b),
                    radius: self.radius,
                };
                let d = distance(&piece, o.shape);
                if best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, o));
                }
            }
        }
        best.map(|(d, o)| o.feedback(d))
    }
}
