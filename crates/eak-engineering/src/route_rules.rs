//! What one new piece of copper must stay clear of: the obstacle and rule query of the route tool
//! (`interactive`) and zone stitching (`stitch`), which place copper piece by piece, and of the
//! warnings `AddTrack` and `AddVia` return ([`placement_warnings`]).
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
use crate::fill::Filler;
use crate::interactive::{ClearanceFeedback, RouteSegment};
use crate::router::coupled_along;
use eak_core::geom::{point_in_polygon, segment_segment_distance};
use eak_core::{Constraints, CopperLayer, Id, Nm, ObjectClass, Point, Project, Rect};
use eak_core::{Region, RegionObject, Track};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// How far from a pad of its net a track still counts as the pad's fan-out: there it may be narrower
/// than its class, and neither pair nor track impedance is judged (EAK default).
pub const FAN_OUT_NM: f64 = 1_800_000.0;

/// Pieces a track is cut into to tell its fan-out from the rest.
const CUT_NM: f64 = 200_000.0;
/// A pair with less than this beyond the fan-out, both members together, has no coupled run to judge.
const SHORT_NM: f64 = 2_000_000.0;

/// The pads of a board by net, to tell which tracks are fan-out.
pub struct FanOut<'a> {
    pads: BTreeMap<&'a str, Vec<&'a CopperItem>>,
}

impl<'a> FanOut<'a> {
    pub fn new(copper: &'a [CopperItem]) -> FanOut<'a> {
        let mut pads: BTreeMap<&str, Vec<&CopperItem>> = BTreeMap::new();
        for it in copper.iter().filter(|it| it.kind == ItemKind::Pad) {
            pads.entry(it.net.as_str()).or_default().push(it);
        }
        FanOut { pads }
    }

    /// Whether the whole track lies within [`FAN_OUT_NM`] of one pad of its net on its layer.
    pub fn holds(&self, t: &Track) -> bool {
        self.near(&t.net, t.layer, (t.a, t.b))
    }

    fn near(&self, net: &str, layer: CopperLayer, (a, b): (Point, Point)) -> bool {
        let mut pads = self.pads.get(net).into_iter().flatten();
        pads.any(|pad| {
            pad.layer == layer
                && [a, b]
                    .iter()
                    .all(|p| distance(&round(*p, 0), &pad.shape) <= FAN_OUT_NM)
        })
    }

    /// Share of the length of the members' tracks beyond the fan-out that has the other member
    /// beside it (`router::coupled_share`), and the longest stretch of a member that does not; 1 and
    /// 0 when hardly anything lies beyond it. The router's report and DRC-037 both use it.
    pub fn coupled_beyond(&self, pos: &[&Track], neg: &[&Track], gap: Nm) -> (f64, f64) {
        let cut = |ts: &[&Track], all: bool| -> Vec<(CopperLayer, Point, Point, Nm)> {
            let mut out = vec![];
            for t in ts {
                for w in t.path().windows(2) {
                    let n = (w[0].dist(w[1]) / CUT_NM).ceil().max(1.0) as Nm;
                    let at = |k: Nm| {
                        let (dx, dy) = (w[1].x - w[0].x, w[1].y - w[0].y);
                        Point::new(w[0].x + dx * k / n, w[0].y + dy * k / n)
                    };
                    let bits = (0..n).map(|k| (at(k), at(k + 1)));
                    let kept = bits.filter(|&ends| all || !self.near(&t.net, t.layer, ends));
                    out.extend(kept.map(|(a, b)| (t.layer, a, b, t.width)));
                }
            }
            out
        };
        let (far_p, far_n) = (cut(pos, false), cut(neg, false));
        let length: f64 = far_p.iter().chain(&far_n).map(|x| x.1.dist(x.2)).sum();
        if length < SHORT_NM {
            return (1.0, 0.0);
        }
        let beside = [(&far_p, cut(neg, true)), (&far_n, cut(pos, true))];
        let near = beside.iter().map(|(own, other)| {
            let sum: f64 = own.iter().map(|x| x.1.dist(x.2)).sum();
            sum * coupled_along(own, other, gap).0
        });
        let share = near.sum::<f64>() / length;
        let alone = beside.iter().map(|(own, other)| {
            let lone =
                |x: &&(CopperLayer, Point, Point, Nm)| coupled_along(&[**x], other, gap).0 < 0.5;
            longest_chain(own.iter().filter(lone).map(|x| (x.0, x.1, x.2)).collect())
        });
        (share, alone.fold(0.0, f64::max))
    }
}

impl FanOut<'_> {
    /// Length (nm) of `own` beyond the fan-out at its pads that has a track of `others` on its layer
    /// nearer than `apart`, edge to edge.
    pub fn beside(&self, own: &[&Track], others: &[&Track], apart: Nm) -> f64 {
        let other: Vec<(CopperLayer, Point, Point, Nm)> = others
            .iter()
            .flat_map(|t| {
                let path = t.path();
                let legs: Vec<(Point, Point)> = path.windows(2).map(|w| (w[0], w[1])).collect();
                legs.into_iter().map(|(a, b)| (t.layer, a, b, t.width))
            })
            .collect();
        let mut sum = 0.0;
        for t in own {
            for w in t.path().windows(2) {
                let n = (w[0].dist(w[1]) / CUT_NM).ceil().max(1.0) as Nm;
                let at = |k: Nm| {
                    let (dx, dy) = (w[1].x - w[0].x, w[1].y - w[0].y);
                    Point::new(w[0].x + dx * k / n, w[0].y + dy * k / n)
                };
                for k in 0..n {
                    let (a, b) = (at(k), at(k + 1));
                    if self.near(&t.net, t.layer, (a, b)) {
                        continue;
                    }
                    // The coupling test reaches one and a half times its gap.
                    let piece = [(t.layer, a, b, t.width)];
                    sum += a.dist(b) * coupled_along(&piece, &other, apart * 2 / 3).0;
                }
            }
        }
        sum
    }
}

/// Length of the longest run of pieces that meet end to end.
fn longest_chain(mut left: Vec<(CopperLayer, Point, Point)>) -> f64 {
    let mut most: f64 = 0.0;
    while let Some(first) = left.pop() {
        let mut chain = vec![first];
        let mut k = 0;
        while k < chain.len() {
            let (l, a, b) = chain[k];
            let meets = |x: &(CopperLayer, Point, Point)| {
                let ends = [(a, x.1), (a, x.2), (b, x.1), (b, x.2)];
                x.0 == l && ends.iter().any(|(p, q)| p.dist(*q) <= 1_000.0)
            };
            let (more, rest) = left.into_iter().partition(meets);
            chain.extend::<Vec<_>>(more);
            left = rest;
            k += 1;
        }
        most = most.max(chain.iter().map(|x| x.1.dist(x.2)).sum());
    }
    most
}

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

impl RouteRule {
    /// The DRC rules that check the same thing.
    pub fn drc_rule(self) -> &'static str {
        match self {
            RouteRule::Clearance => "DRC-002",
            RouteRule::BoardEdge | RouteRule::Cutout => "DRC-005",
            RouteRule::Hole => "DRC-018/DRC-034",
            RouteRule::HoleSpacing => "DRC-019",
            RouteRule::KeepOut => "DRC-021",
            RouteRule::TrackWidth => "DRC-022",
        }
    }
}

/// Most problems [`placement_warnings`] spells out.
const MAX_WARNINGS: usize = 20;

/// The routing rules the tracks and vias `ids` of `p` break, one line per object in the way, each
/// starting with the DRC rule that will report it. Other ids are ignored.
pub fn placement_warnings(p: &Project, ids: &[Id]) -> Vec<String> {
    let rules = crate::isolation::effective_project(p);
    let p = rules.as_ref();
    let board = BoardRules::new(p);
    let mut out = Vec::new();
    // Pieces of one path or one row of vias come together and have the same things in the way.
    let mut lane: Option<((&str, CopperLayer, Nm), Obstacles)> = None;
    type Drilled<'a> = (&'a str, CopperLayer, CopperLayer, Nm, Nm);
    let mut drill: Option<(Drilled, Obstacles)> = None;
    for id in ids {
        let (label, found) = if let Some(t) = p.pcb.tracks.get(id) {
            let mut found: Vec<ClearanceFeedback> = Vec::new();
            let key = (t.net.as_str(), t.layer, t.width);
            if lane.as_ref().is_none_or(|(k, _)| *k != key) {
                lane = Some((key, board.track(&t.net, t.layer, t.width)));
            }
            let Some((_, around)) = &lane else { continue };
            for w in t.path().windows(2) {
                for f in around.violations_of(w[0], w[1], id) {
                    if !found.iter().any(|x| x.object == f.object) {
                        found.push(f);
                    }
                }
            }
            (format!("track {id}"), found)
        } else if let Some(v) = p.pcb.vias.get(id) {
            let key = (v.net.as_str(), v.from, v.to, v.diameter, v.drill);
            if drill.as_ref().is_none_or(|(k, _)| *k != key) {
                let layers = v.layers(&p.pcb.board.stackup);
                let class = ObjectClass::Via;
                let around = board.around(&v.net, class, &layers, v.diameter, Some(v.drill));
                drill = Some((key, around));
            }
            let Some((_, around)) = &drill else { continue };
            let found = around.violations_of(v.position, v.position, id);
            (format!("via {id}"), found)
        } else {
            continue;
        };
        out.extend(found.iter().map(|f| warning(&label, f)));
    }
    out.extend(cut_pours(p, ids));
    let more = out.len().saturating_sub(MAX_WARNINGS);
    if more > 0 {
        out.truncate(MAX_WARNINGS);
        out.push(format!("{more} more routing rule problem(s); run DRC"));
    }
    out
}

/// Pours of other nets the tracks and vias `ids` cut into more pieces than they had.
fn cut_pours(p: &Project, ids: &[Id]) -> Vec<String> {
    let ids: BTreeSet<&Id> = ids.iter().collect();
    let new = |id: &Id| ids.contains(id);
    let tracks = p.pcb.tracks.values().filter(|t| new(&t.id));
    let vias = p.pcb.vias.values().filter(|v| new(&v.id));
    let nets: BTreeSet<&str> = tracks
        .map(|t| t.net.as_str())
        .chain(vias.map(|v| v.net.as_str()))
        .collect();
    if nets.is_empty() || p.pcb.zones.is_empty() {
        return vec![];
    }
    let after = copper::items(p);
    let old = |it: &&CopperItem| !new(&it.object_id);
    let before: Vec<CopperItem> = after.iter().filter(old).cloned().collect();
    let (before, after) = (Filler::new(p, &before), Filler::new(p, &after));
    let mut out = vec![];
    for (id, z) in &p.pcb.zones {
        if nets.iter().all(|n| *n == z.net) {
            continue;
        }
        let pieces = |of: &Filler| of.fill(id).map_or(0, |f| f.islands + f.removed_islands);
        let (was, is) = (pieces(&before), pieces(&after));
        if is > was {
            out.push(format!(
                "the {} pour {id} on {} is cut into {is} pieces, {was} before",
                z.net,
                z.layer.name()
            ));
        }
    }
    out
}

fn warning(label: &str, f: &ClearanceFeedback) -> String {
    let mm = |v: f64| v / 1e6;
    let rule = f.rule.drc_rule();
    let object = &f.object;
    match f.rule {
        RouteRule::KeepOut => format!("{rule}: {label} enters keep-out {object}"),
        RouteRule::TrackWidth => format!("{rule}: {label} has a width {object} does not allow"),
        _ if f.measured <= 0.0 => format!("{rule}: {label} touches or crosses {object}"),
        _ => format!(
            "{rule}: {label} is {:.3} mm from {object}; the routing rules ask for {:.3} mm",
            mm(f.measured),
            mm(f.required as f64)
        ),
    }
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

    /// Forget copper and holes that lie wholly outside `area`.
    pub(crate) fn keep_near(&mut self, area: &Rect) {
        let classes = std::mem::take(&mut self.classes);
        let copper = std::mem::take(&mut self.copper);
        let both = copper.into_iter().zip(classes);
        (self.copper, self.classes) = both
            .filter(|(it, _)| it.shape.bbox().intersects(area))
            .unzip();
        self.holes.retain(|h| h.shape.bbox().intersects(area));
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

    /// Least distance new copper keeps to it.
    pub(crate) fn required(&self) -> f64 {
        self.need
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
    /// Only what matters to pieces inside `area`.
    pub(crate) fn near(mut self, area: &Rect) -> Obstacles<'b> {
        self.list.retain(|o| o.reach.intersects(area));
        self
    }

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
        self.violations_of(a, b, "")
    }

    /// [`Self::violations`] of a piece that is already on the board as object `id`.
    fn violations_of(&self, a: Point, b: Point, id: &str) -> Vec<ClearanceFeedback> {
        let mut hits = self.hits(a, b, 0.0);
        hits.retain(|(o, _)| match o.thing {
            Thing::Copper(it) => it.object_id != id,
            Thing::Hole(h) => h.object_id != id,
            _ => true,
        });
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
