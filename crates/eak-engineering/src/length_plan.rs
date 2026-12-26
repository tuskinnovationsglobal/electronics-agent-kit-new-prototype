//! What placement decides about pairs and length groups, before a track is laid (ADR-0126): which
//! declared pairs arrive with their members swapped, and whether the nets of a length group can be
//! made equally long in the room there is. Estimates from pin positions, never a check of the board.

use crate::copper::{self, core_center, distance, CopperItem, Core, ItemKind, Shape};
use crate::netlen;
use crate::routing_intel::net_spec;
use eak_core::geom::point_in_polygon;
use eak_core::pcb_objects::RegionObject;
use eak_core::{LayerKind, LengthGroupRule, Nm, Point, Project, Rect};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// Room beside the pins of a group that its bumps may use.
const AROUND: Nm = 3_000_000;
/// Most cells the room is counted with, per layer.
const CELLS: f64 = 40_000.0;
/// Shares of the free room the group may need: up to the first it is likely to fit, up to the
/// second it is tight. EAK defaults.
const SHARES: (f64, f64) = (0.35, 0.7);
/// Bumps make a straight track at most about this many times longer.
const STRETCH: f64 = 6.0;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PairEnds {
    pub positive: String,
    pub negative: String,
    /// Designators of the two parts.
    pub from: String,
    pub to: String,
    /// The members would have to cross on the way. `None`: the pads lie one behind the other at an
    /// end, so the way out decides.
    pub swapped: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Feasibility {
    Likely,
    Tight,
    Unlikely,
    /// Something it depends on is not declared or not placed.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct NetEstimate {
    pub net: String,
    /// Along its tracks when it is routed, else in a straight or 45-degree way between its pins.
    pub length_mm: f64,
    pub routed: bool,
    /// Length it has to gain to come within the tolerance.
    pub to_add_mm: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GroupEstimate {
    pub name: String,
    pub feasibility: Feasibility,
    pub why: String,
    pub tolerance_mm: Option<f64>,
    /// Length of the longest net, which the others have to reach.
    pub target_mm: f64,
    pub nets: Vec<NetEstimate>,
    /// Copper area the tracks and their bumps take, and the free one round the pins, all signal
    /// layers together.
    pub needs_mm2: f64,
    pub free_mm2: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LengthPlan {
    pub pairs: Vec<PairEnds>,
    pub groups: Vec<GroupEstimate>,
    pub limitations: Vec<&'static str>,
}

/// Pads of one net: part and centre.
type Pads<'a> = Vec<(&'a str, Point)>;

/// The declared pairs that have both members on two placed parts, and how they arrive.
pub fn pairs(p: &Project) -> Vec<PairEnds> {
    pair_ends(p, &copper::items(p))
}

pub fn analyze(p: &Project) -> LengthPlan {
    eak_core::budget::checkpoint();
    let copper = copper::items(p);
    let groups = &p.constraints.length_groups;
    LengthPlan {
        pairs: pair_ends(p, &copper),
        groups: groups.iter().map(|g| group(p, &copper, g)).collect(),
        limitations: vec![
            "a pair counts as swapped when its members sit on opposite sides of the straight line between its two parts; a way round a part can still swap or untangle it",
            "lengths of unrouted nets are the shortest 45-degree way between the pins, without vias and detours",
            "the room is shared with every other net that has to pass: likely is no promise, only AutoRoute or TuneLength proves it",
        ],
    }
}

fn pads_of<'a>(copper: &'a [CopperItem], net: &str) -> Pads<'a> {
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    let pads = copper.iter().filter(|it| it.kind == ItemKind::Pad);
    pads.filter(|it| it.net == net)
        .filter(|it| seen.insert((it.object_id.as_str(), it.sub.as_str())))
        .map(|it| (it.object_id.as_str(), core_center(&it.shape.core)))
        .collect()
}

/// The two parts all of `nets` go to that lie farthest apart.
fn far_ends<'a>(nets: &[Pads<'a>]) -> Option<(&'a str, &'a str)> {
    let parts = |n: &Pads<'a>| -> BTreeSet<&'a str> { n.iter().map(|x| x.0).collect() };
    let mut shared = parts(nets.first()?);
    for n in nets {
        let own = parts(n);
        shared.retain(|x| own.contains(x));
    }
    let apart = |a: &str, b: &str| -> f64 { nets.iter().filter_map(|n| gap(n, a, b)).sum() };
    let shared: Vec<&str> = shared.into_iter().collect();
    let mut best: Option<(f64, &str, &str)> = None;
    for (i, a) in shared.iter().enumerate() {
        for b in &shared[i + 1..] {
            let d = apart(a, b);
            if best.is_none_or(|x| d > x.0) {
                best = Some((d, *a, *b));
            }
        }
    }
    best.map(|x| (x.1, x.2))
}

/// Shortest 45-degree way from a pad on `a` to one on `b`.
fn gap(pads: &Pads, a: &str, b: &str) -> Option<f64> {
    let on = |part: &str| -> Vec<Point> {
        let own = pads.iter().filter(|x| x.0 == part);
        own.map(|x| x.1).collect()
    };
    let to = on(b);
    let all = on(a);
    let all = all.iter().flat_map(|x| to.iter().map(|y| way(*x, *y)));
    all.min_by(f64::total_cmp)
}

fn way(a: Point, b: Point) -> f64 {
    let (dx, dy) = ((a.x - b.x).abs() as f64, (a.y - b.y).abs() as f64);
    dx.max(dy) + (std::f64::consts::SQRT_2 - 1.0) * dx.min(dy)
}

fn pair_ends(p: &Project, copper: &[CopperItem]) -> Vec<PairEnds> {
    let refdes = |id: &str| {
        let fp = p.pcb.footprints.get(id);
        fp.map_or(id.to_string(), |f| f.refdes.clone())
    };
    let mut out = vec![];
    for d in &p.constraints.diff_pairs {
        eak_core::budget::checkpoint();
        let nets = [pads_of(copper, &d.positive), pads_of(copper, &d.negative)];
        let Some((a, b)) = far_ends(&nets) else {
            continue;
        };
        let (from, to) = (mates(&nets, a), mates(&nets, b));
        out.push(PairEnds {
            positive: d.positive.clone(),
            negative: d.negative.clone(),
            from: refdes(a),
            to: refdes(b),
            swapped: swapped(&from, &to),
        });
    }
    out
}

/// Pads of the two members on `part` that lie next to each other (a USB-C receptacle has several).
fn mates(nets: &[Pads; 2], part: &str) -> Vec<(Point, Point)> {
    let on = |k: usize| nets[k].iter().filter(|x| x.0 == part).map(|x| x.1);
    let mut all: Vec<(Point, Point)> = vec![];
    for a in on(0) {
        all.extend(on(1).map(|b| (a, b)));
    }
    let far = |x: &(Point, Point)| x.0.dist(x.1);
    let least = all.iter().map(far).fold(f64::INFINITY, f64::min);
    all.retain(|x| far(x) <= least * 1.5);
    all
}

/// Whether the members sit on different sides of the way at the two ends, whichever pads are used.
fn swapped(from: &[(Point, Point)], to: &[(Point, Point)]) -> Option<bool> {
    let mid = |x: &(Point, Point)| Point::new((x.0.x + x.1.x) / 2, (x.0.y + x.1.y) / 2);
    let mut unsure = false;
    for x in from {
        for y in to {
            let way = mid(y).minus(mid(x));
            // Side of the positive member, as the sine of its angle to the way.
            let side = |(p, n): &(Point, Point)| {
                let across = p.minus(*n);
                let cross = way.x as f64 * across.y as f64 - way.y as f64 * across.x as f64;
                cross / (mid(x).dist(mid(y)) * p.dist(*n)).max(1.0)
            };
            let (a, b) = (side(x), side(y));
            if a.abs() < 0.2 || b.abs() < 0.2 {
                unsure = true;
            } else if a.signum() == b.signum() {
                return Some(false);
            }
        }
    }
    (!unsure).then_some(true)
}

fn group(p: &Project, copper: &[CopperItem], g: &LengthGroupRule) -> GroupEstimate {
    eak_core::budget::checkpoint();
    let names = g.members();
    let pads: Vec<Pads> = names.iter().map(|n| pads_of(copper, n)).collect();
    let tolerance = netlen::group_tolerance(p, g);
    let paths: Vec<_> = names
        .iter()
        .map(|n| netlen::NetPaths::of(p, copper, n))
        .collect();
    let open: BTreeSet<String> = copper::analyse(p)
        .ratsnest
        .into_iter()
        .map(|x| x.0)
        .collect();
    let laid = netlen::lengths(&paths);
    let ends = far_ends(&pads);
    let mut lengths: Vec<(f64, bool)> = vec![];
    let mut missing: Vec<&str> = vec![];
    for ((name, own), laid) in names.iter().zip(&pads).zip(laid) {
        let routed = laid.filter(|_| !open.contains(*name) && own.len() > 1);
        let direct = match ends {
            Some((a, b)) => gap(own, a, b),
            None => {
                let all = own.iter().flat_map(|x| own.iter().map(|y| way(x.1, y.1)));
                all.max_by(f64::total_cmp).filter(|d| *d > 0.0)
            }
        };
        if direct.is_none() {
            missing.push(name);
        }
        lengths.push(match routed {
            Some(l) => (l.nm, true),
            None => (direct.unwrap_or(0.0), false),
        });
    }
    let target = lengths.iter().map(|x| x.0).fold(0.0, f64::max);
    let slack = tolerance.unwrap_or(0) as f64;
    let mm = |nm: f64| (nm / 1e3).round() / 1e3;
    let mut needs = 0.0;
    let mut cramped: Option<&str> = None;
    let mut nets = vec![];
    for (name, &(length, routed)) in names.iter().zip(&lengths) {
        let add = (target - slack - length).max(0.0);
        let spec = net_spec(p, name);
        let width = spec.track_width as f64;
        // A bump of height h adds 2h and takes a strip of six widths.
        needs += length * (width + spec.clearance as f64) + add * 3.0 * width;
        if add > STRETCH * length {
            cramped.get_or_insert(name);
        }
        nets.push(NetEstimate {
            net: name.to_string(),
            length_mm: mm(length),
            routed,
            to_add_mm: mm(add),
        });
    }
    let free = room(p, copper, &names, &pads);
    let share = match free > 0.0 {
        true => needs / free,
        false => f64::INFINITY,
    };
    let to_add: f64 = nets.iter().map(|n| n.to_add_mm).sum();
    let (feasibility, why) = if !missing.is_empty() {
        let why = format!("{} has no two pins on the board yet", missing.join(", "));
        (Feasibility::Unknown, why)
    } else if tolerance.is_none() {
        let why = "no tolerance or max_skew_ps is declared (SetLengthGroup)";
        (Feasibility::Unknown, why.to_string())
    } else if to_add == 0.0 {
        let why = "every net is within the tolerance without bumps";
        (Feasibility::Likely, why.to_string())
    } else if let Some(net) = cramped {
        let why = format!("{net} is so short that bumps cannot make up the difference: move its parts apart, or the parts of the longest net together");
        (Feasibility::Unlikely, why)
    } else {
        let (kind, what) = match share {
            s if s <= SHARES.0 => (Feasibility::Likely, ""),
            s if s <= SHARES.1 => (
                Feasibility::Tight,
                ": route this group before other nets, or make room round it",
            ),
            _ => (
                Feasibility::Unlikely,
                ": move the parts apart, add a signal layer, or shorten the longest net",
            ),
        };
        let why = format!(
            "tracks and {to_add:.1} mm of added length take about {:.0} % of the free room round the pins{what}",
            (share * 100.0).min(999.0)
        );
        (kind, why)
    };
    GroupEstimate {
        name: g.name.clone(),
        feasibility,
        why,
        tolerance_mm: tolerance.map(|t| t as f64 / 1e6),
        target_mm: mm(target),
        nets,
        needs_mm2: (needs / 1e10).round() / 100.0,
        free_mm2: (free / 1e10).round() / 100.0,
    }
}

/// Free area in nm² round the pins of a group on all signal layers: inside the board, and off the
/// copper of other nets and the areas tracks keep out of. Pours give way and do not count.
fn room(p: &Project, copper: &[CopperItem], names: &[&String], pads: &[Pads]) -> f64 {
    let at: Vec<Point> = pads.iter().flatten().map(|x| x.1).collect();
    let outline = &p.pcb.board.outline;
    let (Some(bb), Some(board)) = (Rect::from_points(&at), Rect::from_points(outline)) else {
        return 0.0;
    };
    let bb = bb.inflate(AROUND);
    let (x0, y0) = (bb.min.x.max(board.min.x), bb.min.y.max(board.min.y));
    let (x1, y1) = (bb.max.x.min(board.max.x), bb.max.y.min(board.max.y));
    if x1 <= x0 || y1 <= y0 {
        return 0.0;
    }
    let area = (x1 - x0) as f64 * (y1 - y0) as f64;
    let step = (area / CELLS).sqrt().max(100_000.0) as Nm;
    let (cols, rows) = ((x1 - x0) / step + 1, (y1 - y0) / step + 1);
    let center = |c: Nm, r: Nm| Point::new(x0 + c * step, y0 + r * step);
    let keep = p.constraints.min_clearance;
    let stack = &p.pcb.board.stackup;
    let mut inside: BTreeMap<(Nm, Nm), Point> = BTreeMap::new();
    for r in 0..rows {
        for c in 0..cols {
            let at = center(c, r);
            if point_in_polygon(at, outline) {
                inside.insert((c, r), at);
            }
        }
    }
    let mut cells = 0;
    for layer in stack.layer_ids() {
        if stack.kind_of(layer) == Some(LayerKind::Plane) {
            continue;
        }
        let mut free = inside.clone();
        let other = |it: &&CopperItem| {
            it.layer == layer && it.kind != ItemKind::Zone && !names.contains(&&it.net)
        };
        for it in copper.iter().filter(other) {
            let b = it.shape.bbox().inflate(keep);
            let c = (b.min.x - x0).div_euclid(step).max(0)..=(b.max.x - x0).div_euclid(step);
            for c in c {
                let r = (b.min.y - y0).div_euclid(step).max(0)..=(b.max.y - y0).div_euclid(step);
                for r in r {
                    let dot = Shape {
                        core: Core::Segment(center(c, r), center(c, r)),
                        radius: 0.0,
                    };
                    if distance(&dot, &it.shape) < keep as f64 {
                        free.remove(&(c, r));
                    }
                }
            }
        }
        for reg in p.pcb.regions.values() {
            if reg.forbids(RegionObject::Tracks) && reg.applies_to(layer) {
                free.retain(|_, at| !point_in_polygon(*at, &reg.outline));
            }
        }
        cells += free.len();
    }
    cells as f64 * (step as f64).powi(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ends(p: (f64, f64), n: (f64, f64)) -> Vec<(Point, Point)> {
        vec![(Point::mm(p.0, p.1), Point::mm(n.0, n.1))]
    }

    #[test]
    fn members_on_opposite_sides_of_the_way_are_swapped() {
        let left = ends((0.0, 0.5), (0.0, -0.5));
        let same = ends((20.0, 0.5), (20.0, -0.5));
        let other = ends((20.0, -0.5), (20.0, 0.5));
        let behind = ends((20.0, 0.0), (21.0, 0.0));
        assert_eq!(swapped(&left, &same), Some(false));
        assert_eq!(swapped(&left, &other), Some(true));
        assert_eq!(swapped(&left, &behind), None);
        // A receptacle that offers both orders needs no crossing.
        let both = [same, other].concat();
        assert_eq!(swapped(&left, &both), Some(false));
    }
}
