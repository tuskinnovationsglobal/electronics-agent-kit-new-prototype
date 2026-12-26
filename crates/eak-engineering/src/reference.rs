//! Reference planes and return paths of controlled nets (ADR-0088, DRC-039).
//!
//! The return current of a fast signal flows in the copper next to its track. Where that copper has
//! a gap, or changes to another net, the current has to go round: impedance, crosstalk and radiated
//! noise all suffer. The same happens at a layer change whose two sides refer to different planes
//! that nothing joins nearby.
//!
//! *Controlled* nets are the members of declared pairs and the nets of classes with a target
//! impedance. Their tracks are sampled against the filled copper of the layers directly above and
//! below; one unbroken neighbour of one net is enough. The antipads of vias and pads are no gap up
//! to [`ANTIPAD_RUN_NM`] in a row, and the fan-out at the net's own pads is not judged.

use crate::board::BoardGeometry;
use crate::copper::{distance, CopperItem, Core, ItemKind, Shape, ZoneFill};
use crate::route_rules::{BoardRules, FAN_OUT_NM};
use crate::router::RoutedVia;
use crate::routing_intel::net_spec;
use crate::via_in_pad::smd_pads;
use eak_core::{CopperLayer, Id, Nm, Point, Project, Track};
use std::collections::{BTreeMap, BTreeSet};

/// Largest distance from a signal via to the via that carries its return current, unless
/// `Constraints::return_via_max_distance` says otherwise (EAK default, engineering judgement).
pub const RETURN_VIA_NM: Nm = 2_000_000;
/// Longest stretch over the antipads of other holes that still counts as unbroken (EAK default).
pub const ANTIPAD_RUN_NM: f64 = 2_000_000.0;
/// Distance between two samples along a track.
const STEP_NM: f64 = 200_000.0;
/// Raster of the fills and rounding, on top of a hole's clearance.
const ANTIPAD_SLACK_NM: f64 = 200_000.0;

/// How a controlled net is declared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Duty {
    /// Member of a declared differential pair.
    pub pair: bool,
    /// It has a target impedance.
    pub target: bool,
}

/// The nets whose return path is judged.
pub fn controlled_nets(p: &Project) -> BTreeMap<String, Duty> {
    let c = &p.constraints;
    let mut out = BTreeMap::new();
    for class in c.net_classes.iter().filter(|k| k.target_z0_ohm.is_some()) {
        for net in &class.nets {
            let duty = Duty {
                pair: false,
                target: true,
            };
            out.insert(net.clone(), duty);
        }
    }
    for d in &c.diff_pairs {
        for net in [&d.positive, &d.negative] {
            let duty = Duty {
                pair: true,
                target: d.target_zdiff_ohm.is_some(),
            };
            out.insert(net.clone(), duty);
        }
    }
    out
}

/// A place where a controlled net loses its reference plane.
#[derive(Debug, Clone, PartialEq)]
pub struct PlaneBreak {
    pub net: String,
    pub duty: Duty,
    pub track: Id,
    pub layer: CopperLayer,
    pub at: Point,
    pub what: String,
}

/// A layer change whose return current finds no way across nearby.
#[derive(Debug, Clone, PartialEq)]
pub struct ReturnGap {
    pub net: String,
    pub duty: Duty,
    pub via: Id,
    pub at: Point,
    /// Plane and its net under the tracks on either side of the via.
    pub planes: [(CopperLayer, String); 2],
}

impl ReturnGap {
    /// The net a via near the signal via would have, when both planes carry the same one.
    pub fn join(&self) -> Option<&str> {
        let [(_, a), (_, b)] = &self.planes;
        (a == b).then_some(a.as_str())
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ReferenceReport {
    pub breaks: Vec<PlaneBreak>,
    pub gaps: Vec<ReturnGap>,
}

/// The largest distance to a return via the project allows.
pub fn return_distance(p: &Project) -> Nm {
    p.constraints
        .return_via_max_distance
        .unwrap_or(RETURN_VIA_NM)
}

/// Joined tracks of one net on one layer.
struct Run<'a> {
    duty: Duty,
    layer: CopperLayer,
    tracks: Vec<&'a Track>,
    /// Neighbouring planes (layer, net) that are unbroken under all of it, else the best one.
    refs: Vec<(CopperLayer, String)>,
}

fn dot(at: Point) -> Shape {
    Shape {
        core: Core::Segment(at, at),
        radius: 0.0,
    }
}

/// The filled copper's net at `at`, among `fills` of one layer.
fn under<'f>(fills: &[&'f ZoneFill], at: Point) -> Option<&'f str> {
    let filled = |f: &&&ZoneFill| {
        let c = (at.x - f.origin.x).div_euclid(f.pitch);
        let r = (at.y - f.origin.y).div_euclid(f.pitch);
        let inside = c >= 0 && r >= 0 && c < f.cols as Nm && r < f.rows as Nm;
        inside && f.cells[r as usize * f.cols + c as usize] != 0
    };
    fills.iter().find(filled).map(|f| f.net.as_str())
}

/// What one neighbouring layer offers a run: its main net, and the length without it with the
/// first place where that is so.
struct Offer {
    net: String,
    missing: f64,
    first: Option<(Id, Point, String)>,
}

/// Everything about one plane layer the sampling asks for.
struct Plane<'a> {
    layer: CopperLayer,
    fills: Vec<&'a ZoneFill>,
    /// Pads and vias on the layer.
    holes: Vec<&'a CopperItem>,
    /// Distance from a hole's copper that its antipad may reach.
    reach: f64,
}

impl Plane<'_> {
    fn antipad(&self, at: Point) -> bool {
        let at = dot(at);
        let mut holes = self.holes.iter();
        holes.any(|h| distance(&at, &h.shape) <= self.reach)
    }

    /// Sample the tracks of a run. `None` when all of it is fan-out.
    fn offer(&self, tracks: &[&Track], pads: &[&CopperItem]) -> Option<Offer> {
        let mut length: BTreeMap<&str, f64> = BTreeMap::new();
        // Samples without copper that no antipad explains, and over which net the others are.
        let mut seen: Vec<(&Track, Point, Option<&str>)> = vec![];
        let mut judged = 0usize;
        for t in tracks {
            // The stretch over antipads so far.
            let mut open = 0.0;
            for w in t.path().windows(2) {
                let n = (w[0].dist(w[1]) / STEP_NM).ceil().max(1.0) as i64;
                let step = w[0].dist(w[1]) / n as f64;
                for k in 0..=n {
                    let at = Point::new(
                        w[0].x + (w[1].x - w[0].x) * k / n,
                        w[0].y + (w[1].y - w[0].y) * k / n,
                    );
                    let own = dot(at);
                    if pads.iter().any(|x| distance(&own, &x.shape) <= FAN_OUT_NM) {
                        continue;
                    }
                    judged += 1;
                    match under(&self.fills, at) {
                        Some(net) => {
                            open = 0.0;
                            *length.entry(net).or_default() += step;
                            seen.push((t, at, Some(net)));
                        }
                        None => {
                            open += step;
                            if open > ANTIPAD_RUN_NM || !self.antipad(at) {
                                seen.push((t, at, None));
                            }
                        }
                    }
                }
            }
        }
        if judged == 0 {
            return None;
        }
        let main = length
            .iter()
            .max_by(|a, b| a.1.total_cmp(b.1))
            .map_or("", |x| *x.0);
        let bad = |s: &&(&Track, Point, Option<&str>)| s.2 != Some(main);
        let first = seen.iter().find(bad).map(|(t, at, net)| {
            let name = self.layer.name();
            let what = match net {
                None if main.is_empty() => format!("{name} has no copper there"),
                None => format!("the {main} plane on {name} has a gap there"),
                Some(other) => {
                    format!("the plane on {name} changes from {main} to {other} there")
                }
            };
            (t.id.clone(), *at, what)
        });
        Some(Offer {
            net: main.to_string(),
            missing: seen.iter().filter(bad).count() as f64 * STEP_NM,
            first,
        })
    }
}

/// Tracks of `net` by layer, joined where their ends meet.
fn runs<'a>(p: &'a Project, net: &'a str, duty: Duty) -> Vec<Run<'a>> {
    let mut left: Vec<&Track> = p.pcb.tracks.values().filter(|t| t.net == net).collect();
    let mut out = vec![];
    while let Some(first) = left.pop() {
        let mut tracks = vec![first];
        let mut k = 0;
        while k < tracks.len() {
            let t = tracks[k];
            let meets = |o: &&Track| {
                let ends = [(t.a, o.a), (t.a, o.b), (t.b, o.a), (t.b, o.b)];
                o.layer == t.layer && ends.iter().any(|(x, y)| x.dist(*y) <= t.width as f64 / 2.0)
            };
            let (joined, rest): (Vec<&Track>, Vec<&Track>) = left.into_iter().partition(meets);
            tracks.extend(joined);
            left = rest;
            k += 1;
        }
        tracks.sort_by(|a, b| a.id.cmp(&b.id));
        out.push(Run {
            duty,
            layer: first.layer,
            tracks,
            refs: vec![],
        });
    }
    out.sort_by(|a, b| (a.layer, &a.tracks[0].id).cmp(&(b.layer, &b.tracks[0].id)));
    out
}

/// Judge the reference planes of every controlled net on the copper and fills of `geo`.
pub fn analyse(p: &Project, geo: &BoardGeometry) -> ReferenceReport {
    let mut out = ReferenceReport::default();
    let nets = controlled_nets(p);
    if nets.is_empty() {
        return out;
    }
    let stack = &p.pcb.board.stackup;
    let layers = stack.layer_ids();
    let widest = p.pcb.zones.values().map(|z| z.clearance);
    let classes = p.constraints.net_classes.iter().map(|k| k.clearance);
    let gap = widest
        .chain(classes)
        .chain([p.constraints.default_class.clearance])
        .max()
        .unwrap_or(0);
    let planes: Vec<Plane> = layers
        .iter()
        .map(|&layer| Plane {
            layer,
            fills: geo.fills.iter().filter(|f| f.layer == layer).collect(),
            holes: geo
                .copper
                .iter()
                .filter(|it| it.layer == layer)
                .filter(|it| matches!(it.kind, ItemKind::Pad | ItemKind::Via))
                .collect(),
            reach: gap as f64 + ANTIPAD_SLACK_NM,
        })
        .collect();
    for (net, &duty) in &nets {
        let mut runs = runs(p, net, duty);
        let copper = geo.copper.iter();
        let pads: Vec<&CopperItem> = copper
            .filter(|it| it.kind == ItemKind::Pad && &it.net == net)
            .collect();
        for run in &mut runs {
            let own: Vec<&CopperItem> = pads
                .iter()
                .copied()
                .filter(|it| it.layer == run.layer)
                .collect();
            let Some(i) = stack.index_of(run.layer) else {
                continue;
            };
            let beside = [i.checked_sub(1), Some(i + 1)];
            let beside = beside.into_iter().flatten().filter_map(|k| planes.get(k));
            let poured: Vec<&Plane> = beside.filter(|x| !x.fills.is_empty()).collect();
            let mut offers: Vec<(CopperLayer, Offer)> = poured
                .iter()
                .filter_map(|x| Some((x.layer, x.offer(&run.tracks, &own)?)))
                .collect();
            let mut push = |track: &Id, at: Point, what: String| {
                out.breaks.push(PlaneBreak {
                    net: net.clone(),
                    duty,
                    track: track.clone(),
                    layer: run.layer,
                    at,
                    what,
                });
            };
            if poured.is_empty() {
                let bare = |t: &&&Track| {
                    let far = |x: &&CopperItem| distance(&dot(t.b), &x.shape) > FAN_OUT_NM;
                    own.iter().all(|x| far(x))
                };
                if let Some(t) = run.tracks.iter().find(bare) {
                    let what = "no layer next to it carries a plane or a pour".to_string();
                    push(&t.id, t.b, what);
                }
                continue;
            }
            offers.sort_by(|a, b| a.1.missing.total_cmp(&b.1.missing));
            let Some((_, best)) = offers.first() else {
                continue;
            };
            if let Some((track, at, what)) = &best.first {
                push(track, *at, what.clone());
            }
            let least = best.missing;
            let good = offers.into_iter().filter(|(_, x)| x.missing <= least);
            run.refs = good
                .filter(|(_, x)| !x.net.is_empty())
                .map(|(layer, x)| (layer, x.net))
                .collect();
        }
        for via in p.pcb.vias.values().filter(|v| &v.net == net) {
            let reach = via.diameter as f64 / 2.0;
            let at = via.position;
            let ends = |t: &&Track| t.a.dist(at) <= reach || t.b.dist(at) <= reach;
            let mut met = runs.iter().filter(|r| r.tracks.iter().any(ends));
            // The runs are in layer order: judge each change to the next layer with a track.
            let Some(mut from) = met.next() else {
                continue;
            };
            for to in met {
                let change = (from, to);
                from = to;
                if let Some(planes) = unjoined(p, geo, at, change) {
                    out.gaps.push(ReturnGap {
                        net: net.clone(),
                        duty: to.duty,
                        via: via.id.clone(),
                        at,
                        planes,
                    });
                }
            }
        }
    }
    out
}

/// The two planes the return current has to change between at `at`, if nothing joins them nearby.
fn unjoined(
    p: &Project,
    geo: &BoardGeometry,
    at: Point,
    (from, to): (&Run, &Run),
) -> Option<[(CopperLayer, String); 2]> {
    if from.layer == to.layer || from.refs.iter().any(|r| to.refs.contains(r)) {
        return None;
    }
    let reach = return_distance(p) as f64;
    let mut open = None;
    for a in &from.refs {
        for b in &to.refs {
            let joined = if a.1 == b.1 {
                barrel_near(geo, &a.1, [a.0, b.0], at, reach)
            } else {
                capacitor_near(p, geo, [&a.1, &b.1], at, 2.0 * reach)
            };
            if joined {
                return None;
            }
            // Planes of one net are the ones a via can join.
            let same = a.1 == b.1;
            if open.is_none() || same {
                open = Some([a.clone(), b.clone()]);
            }
        }
    }
    open
}

/// Whether a via or through pad of `net` joins both layers within `reach` of `at`.
fn barrel_near(
    geo: &BoardGeometry,
    net: &str,
    [a, b]: [CopperLayer; 2],
    at: Point,
    reach: f64,
) -> bool {
    let near = |layer: CopperLayer| -> BTreeSet<(&str, &str)> {
        let own = geo.copper.iter().filter(|it| it.net == net);
        own.filter(|it| it.layer == layer && matches!(it.kind, ItemKind::Pad | ItemKind::Via))
            .filter(|it| it.shape.bbox().center().dist(at) <= reach)
            .map(|it| (it.object_id.as_str(), it.sub.as_str()))
            .collect()
    };
    !near(a).is_disjoint(&near(b))
}

/// Whether a capacitor between nets `nets` has a pad within `reach` of `at`.
fn capacitor_near(
    p: &Project,
    geo: &BoardGeometry,
    nets: [&str; 2],
    at: Point,
    reach: f64,
) -> bool {
    let parts = p.pcb.footprints.values();
    let mut caps = parts.filter(|fp| {
        let has = |net: &str| fp.pad_nets.values().any(|n| n == net);
        let number = fp.refdes.strip_prefix('C').unwrap_or("");
        let capacitor = number.starts_with(|c: char| c.is_ascii_digit());
        capacitor && fp.pad_nets.len() == 2 && nets.iter().all(|n| has(n))
    });
    caps.any(|fp| {
        let mut pads = geo.copper.iter();
        pads.any(|it| it.object_id == fp.id && distance(&dot(at), &it.shape) <= reach)
    })
}

/// Vias that close the return gaps a via can close, each checked against every routing rule and
/// kept off SMD pads, and what stays open.
pub fn return_vias(p: &Project) -> (Vec<RoutedVia>, Vec<String>) {
    let geo = BoardGeometry::build(p);
    let gaps = analyse(p, &geo).gaps;
    let (mut vias, mut notes): (Vec<RoutedVia>, Vec<String>) = (vec![], vec![]);
    if gaps.is_empty() {
        return (vias, notes);
    }
    let layers = p.pcb.board.stackup.layer_ids();
    let (top, bottom) = (layers[0], layers[layers.len() - 1]);
    let pads = smd_pads(p, &geo.copper);
    let mut rules = BoardRules::new(p);
    let reach = return_distance(p);
    for g in &gaps {
        let Some(net) = g.join() else {
            let [(_, a), (_, b)] = &g.planes;
            notes.push(format!(
                "{}: via {} takes the signal from the {a} plane to the {b} plane; no via can join them [DRC-039]",
                g.net, g.via
            ));
            continue;
        };
        let near = |v: &RoutedVia| v.net == net && v.position.dist(g.at) <= reach as f64;
        if vias.iter().any(near) {
            continue;
        }
        let spec = net_spec(p, net);
        let fills = |layer: CopperLayer| -> Vec<&ZoneFill> {
            let own = geo.fills.iter().filter(|f| f.layer == layer);
            own.filter(|f| f.net == net).collect()
        };
        let planes = [fills(g.planes[0].0), fills(g.planes[1].0)];
        let found = {
            let obstacles = rules.via(net, spec.via_drill, spec.via_diameter);
            spots(g.at, reach).find(|&at| {
                planes.iter().all(|f| under(f, at).is_some())
                    && obstacles.clear(at, at, 0.0)
                    && !pads.iter().any(|x| {
                        let stack = &p.pcb.board.stackup;
                        x.under(stack, (at, spec.via_diameter), (top, bottom))
                    })
            })
        };
        let Some(at) = found else {
            notes.push(format!(
                "{}: no room for a {net} return via within {:.1} mm of via {} [DRC-039]",
                g.net,
                reach as f64 / 1e6,
                g.via
            ));
            continue;
        };
        rules.add_via(net, at, spec.via_drill, spec.via_diameter);
        vias.push(RoutedVia {
            position: at,
            drill: spec.via_drill,
            diameter: spec.via_diameter,
            net: net.to_string(),
            from: top,
            to: bottom,
        });
    }
    (vias, notes)
}

/// Points around `at`, nearest first, up to `reach` away.
fn spots(at: Point, reach: Nm) -> impl Iterator<Item = Point> {
    const RING: Nm = 100_000;
    const AROUND: u32 = 24;
    (3..=reach / RING).flat_map(move |k| {
        (0..AROUND).map(move |a| {
            let angle = f64::from(a) * std::f64::consts::TAU / f64::from(AROUND);
            let r = (k * RING) as f64 - 1.0;
            Point::new(
                at.x + (r * angle.cos()) as Nm,
                at.y + (r * angle.sin()) as Nm,
            )
        })
    })
}
