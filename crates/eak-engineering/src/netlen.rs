//! Track length from pad to pad (ADR-0089). Skew is a matter of arrival times, so it counts the way
//! from the driver to the receiver and not a branch beside it, such as the one to an ESD part or a
//! test point. A layer change adds the depth between the two layers; planes add no length.

use crate::copper::{distance, CopperItem, Core, ItemKind, Shape};
use eak_core::{LengthGroupRule, Nm, Point, Project, Stackup, Via};
use std::collections::BTreeSet;

/// Copper that meets within this is joined.
const TOUCH_NM: f64 = 1_000.0;

/// A straight track: stack-up layer, ends, width.
pub type Piece = (usize, Point, Point, Nm);

/// A via: centre, diameter, first and last stack-up layer.
pub type Barrel = (Point, Nm, usize, usize);

/// The ways between the pads of one net along its tracks.
pub struct NetPaths<'a> {
    /// Part of each pad.
    parts: Vec<&'a str>,
    /// From each pad: distance to every node and the edge it is reached by.
    trees: Vec<Tree>,
    /// Layer of each piece.
    layers: Vec<usize>,
    /// Centre of each via; their nodes follow those of the pads.
    vias: Vec<Point>,
    /// All tracks together, and their delay.
    total: (f64, f64),
    speed: Speed,
}

/// Depth and delay of the layers of a stack-up.
struct Speed {
    /// From the top of the board to each layer (nm).
    depth: Vec<f64>,
    /// Of a track on each layer (ps/mm).
    track: Vec<f64>,
    /// Along a via (ps/mm).
    via: f64,
}

/// Delay of a wave in a dielectric of 1 (ps/mm).
const VACUUM_PS_PER_MM: f64 = 3.335_64;
/// Thickness of one ounce of copper.
const OUNCE_NM: f64 = 35_000.0;

/// Delay of a track on each copper layer in ps/mm: on an outer layer with the effective permittivity
/// 0.475 er + 0.67 (IPC-2141A), inside with the mean of the dielectrics on both sides.
pub fn track_delays(stack: &Stackup) -> Vec<f64> {
    let last = stack.layers.len().saturating_sub(1);
    let er = |i: usize| stack.layers[i].er.max(1.0);
    let of = |i: usize| match i {
        _ if last == 0 => er(0),
        0 => 0.475 * er(0) + 0.67,
        i if i == last => 0.475 * er(i - 1) + 0.67,
        i => (er(i - 1) + er(i)) / 2.0,
    };
    (0..=last)
        .map(|i| of(i).sqrt() * VACUUM_PS_PER_MM)
        .collect()
}

impl Speed {
    fn of(stack: &Stackup) -> Speed {
        let mut at = 0.0;
        let mut depth = vec![];
        for l in &stack.layers {
            depth.push(at);
            at += l.copper_oz * OUNCE_NM + f64::from(l.dielectric_after_um) * 1e3;
        }
        let ers = stack.layers.iter().map(|l| l.er).filter(|er| *er >= 1.0);
        Speed {
            depth,
            track: track_delays(stack),
            via: ers.fold(1.0, f64::max).sqrt() * VACUUM_PS_PER_MM,
        }
    }
}

/// The node at the other end, the piece in between (`usize::MAX` for a joint) and the length.
type Edge = (usize, usize, f64);

fn join(edges: &mut [Vec<Edge>], a: usize, b: usize, piece: usize, length: f64) {
    edges[a].push((b, piece, length));
    edges[b].push((a, piece, length));
}

/// Part and number of a pad, and its shape on each layer.
type Pad<'a> = ((&'a str, &'a str), Vec<(usize, &'a Shape)>);

struct Tree {
    dist: Vec<f64>,
    /// Previous node, and the piece in between (`usize::MAX` for a joint).
    prev: Vec<Option<(usize, usize)>>,
}

fn dot(at: Point) -> Shape {
    Shape {
        core: Core::Segment(at, at),
        radius: 0.0,
    }
}

/// The point of `a`-`b` nearest to `p`.
fn foot(p: Point, a: Point, b: Point) -> Point {
    let (dx, dy) = ((b.x - a.x) as f64, (b.y - a.y) as f64);
    let len2 = dx * dx + dy * dy;
    if len2 == 0.0 {
        return a;
    }
    let t = ((p.x - a.x) as f64 * dx + (p.y - a.y) as f64 * dy) / len2;
    let t = t.clamp(0.0, 1.0);
    Point::new(a.x + (dx * t).round() as Nm, a.y + (dy * t).round() as Nm)
}

impl<'a> NetPaths<'a> {
    pub fn new(
        stack: &Stackup,
        net: &str,
        copper: &'a [CopperItem],
        pieces: &[Piece],
        vias: &[Barrel],
    ) -> NetPaths<'a> {
        let speed = Speed::of(stack);
        let mut pads: Vec<Pad> = vec![];
        let own = copper.iter().filter(|it| it.net == net);
        for it in own.filter(|it| it.kind == ItemKind::Pad) {
            let Some(l) = stack.index_of(it.layer) else {
                continue;
            };
            let key = (it.object_id.as_str(), it.sub.as_str());
            match pads.iter_mut().find(|(k, _)| *k == key) {
                Some((_, on)) => on.push((l, &it.shape)),
                None => pads.push((key, vec![(l, &it.shape)])),
            }
        }
        // Nodes: the pads, the vias, then points on pieces.
        let first = pads.len() + vias.len();
        let mut edges: Vec<Vec<Edge>> = vec![vec![]; first];
        // Where each piece is met, by node.
        let mut on: Vec<Vec<(usize, Point)>> = vec![vec![]; pieces.len()];
        let mut ends = vec![];
        for (k, &(_, a, b, _)) in pieces.iter().enumerate() {
            for at in [a, b] {
                let node = edges.len();
                edges.push(vec![]);
                on[k].push((node, at));
                ends.push((k, node, at));
            }
        }
        // Pads and vias: at the end of a track in them, else where one crosses them.
        let mut held: BTreeSet<usize> = BTreeSet::new();
        for (k, &(l, a, b, _)) in pieces.iter().enumerate() {
            let hubs = pads.iter().enumerate().map(|(i, (_, on))| {
                let shape = on.iter().find(|x| x.0 == l).map(|x| x.1);
                (i, shape.map(|s| (s.bbox().center(), s.clone())))
            });
            let barrels = vias.iter().enumerate().map(|(i, &(at, d, from, to))| {
                let round = Shape {
                    core: Core::Segment(at, at),
                    radius: d as f64 / 2.0,
                };
                let there = (from..=to).contains(&l);
                (pads.len() + i, there.then_some((at, round)))
            });
            for (hub, shape) in hubs.chain(barrels) {
                let Some((center, shape)) = shape else {
                    continue;
                };
                let inside: Vec<(usize, Point)> = on[k][..2]
                    .iter()
                    .copied()
                    .filter(|x| distance(&dot(x.1), &shape) <= 0.0)
                    .collect();
                for &(node, at) in &inside {
                    held.insert(node);
                    join(&mut edges, hub, node, usize::MAX, at.dist(center));
                }
                let cross = foot(center, a, b);
                if inside.is_empty() && distance(&dot(cross), &shape) <= 0.0 {
                    let node = edges.len();
                    edges.push(vec![]);
                    on[k].push((node, cross));
                    join(&mut edges, hub, node, usize::MAX, cross.dist(center));
                }
            }
        }
        // Tracks that meet: end to end, or an end on the side of another track.
        for &(k, node, at) in &ends {
            let l = pieces[k].0;
            let others = |j: &usize| *j != k && pieces[*j].0 == l;
            let mut met = held.contains(&node);
            for j in (0..pieces.len()).filter(others) {
                for (other, p) in on[j][..2].iter().copied() {
                    if p.dist(at) <= TOUCH_NM {
                        met = true;
                        if node < other {
                            join(&mut edges, node, other, usize::MAX, p.dist(at));
                        }
                    }
                }
            }
            for j in (0..pieces.len()).filter(others) {
                let (_, a, b, w) = pieces[j];
                let cross = foot(at, a, b);
                let reach = if met { TOUCH_NM } else { w as f64 / 2.0 };
                let at_end = cross.dist(a) <= TOUCH_NM || cross.dist(b) <= TOUCH_NM;
                if cross.dist(at) > reach || (met && at_end) {
                    continue;
                }
                let new = edges.len();
                edges.push(vec![]);
                on[j].push((new, cross));
                join(&mut edges, node, new, usize::MAX, cross.dist(at));
            }
        }
        for (k, met) in on.iter_mut().enumerate() {
            let a = pieces[k].1;
            met.sort_by(|x, y| x.1.dist(a).total_cmp(&y.1.dist(a)));
            for w in met.windows(2) {
                join(&mut edges, w[0].0, w[1].0, k, w[0].1.dist(w[1].1));
            }
        }
        NetPaths {
            trees: (0..pads.len()).map(|i| tree(&edges, i)).collect(),
            parts: pads.iter().map(|x| x.0 .0).collect(),
            layers: pieces.iter().map(|x| x.0).collect(),
            vias: vias.iter().map(|x| x.0).collect(),
            total: pieces.iter().fold((0.0, 0.0), |(nm, ps), x| {
                let d = x.1.dist(x.2);
                (nm + d, ps + d / 1e6 * speed.track[x.0])
            }),
            speed,
        }
    }

    /// The paths of `net` on the board as it is.
    pub fn of(p: &Project, copper: &'a [CopperItem], net: &str) -> NetPaths<'a> {
        let stack = &p.pcb.board.stackup;
        let (pieces, vias) = laid(p, net, |_| false);
        NetPaths::new(stack, net, copper, &pieces, &vias)
    }

    /// Shortest way between a pad of each part.
    fn between(&self, a: &str, b: &str) -> Option<(f64, usize, usize)> {
        let of = |part: &str| -> Vec<usize> {
            let all = 0..self.parts.len();
            all.filter(|&i| self.parts[i] == part).collect()
        };
        let mut best: Option<(f64, usize, usize)> = None;
        for i in of(a) {
            for j in of(b) {
                let d = self.trees[i].dist[j];
                if d.is_finite() && best.is_none_or(|x| d < x.0) {
                    best = Some((d, i, j));
                }
            }
        }
        best
    }

    fn part_names(&self) -> BTreeSet<&'a str> {
        self.parts.iter().copied().collect()
    }

    /// The way from pad `i` to pad `j`.
    fn way(&self, i: usize, j: usize) -> Length {
        let tree = &self.trees[i];
        let mut out = Length::default();
        let mut at = j;
        let (mut layer, mut via): (Option<usize>, Option<Point>) = (None, None);
        while let Some((before, piece)) = tree.prev[at] {
            let step = tree.dist[at] - tree.dist[before];
            if piece != usize::MAX {
                out.pieces.insert(piece);
                let on = self.layers[piece];
                if let Some(l) = layer.filter(|&l| l != on) {
                    let deep = (self.speed.depth[on] - self.speed.depth[l]).abs();
                    out.nm += deep;
                    out.ps += deep / 1e6 * self.speed.via;
                    out.changes.extend(via.take());
                }
                (layer, via) = (Some(on), None);
            }
            let on = layer.unwrap_or(0);
            out.nm += step;
            out.ps += step / 1e6 * self.speed.track[on];
            at = before;
            via = at
                .checked_sub(self.parts.len())
                .and_then(|k| self.vias.get(k).copied())
                .or(via);
        }
        out
    }
}

/// Shortest ways from pad `from` (Dijkstra).
fn tree(edges: &[Vec<Edge>], from: usize) -> Tree {
    let n = edges.len();
    let mut t = Tree {
        dist: vec![f64::INFINITY; n],
        prev: vec![None; n],
    };
    let mut done = vec![false; n];
    t.dist[from] = 0.0;
    loop {
        let open = (0..n).filter(|&i| !done[i] && t.dist[i].is_finite());
        let Some(i) = open.min_by(|&a, &b| t.dist[a].total_cmp(&t.dist[b])) else {
            return t;
        };
        done[i] = true;
        for &(j, piece, d) in &edges[i] {
            if t.dist[i] + d < t.dist[j] {
                t.dist[j] = t.dist[i] + d;
                t.prev[j] = Some((i, piece));
            }
        }
    }
}

/// Tracks and vias of `net` on the board, without the tracks `skip` names.
pub fn laid(p: &Project, net: &str, skip: impl Fn(&str) -> bool) -> (Vec<Piece>, Vec<Barrel>) {
    let stack = &p.pcb.board.stackup;
    let mut pieces = vec![];
    for t in p
        .pcb
        .tracks
        .values()
        .filter(|t| t.net == net && !skip(&t.id))
    {
        if let Some(l) = stack.index_of(t.layer) {
            let path = t.path();
            pieces.extend(path.windows(2).map(|w| (l, w[0], w[1], t.width)));
        }
    }
    let barrel = |v: &Via| {
        let (a, b) = (stack.index_of(v.from)?, stack.index_of(v.to)?);
        Some((v.position, v.diameter, a.min(b), a.max(b)))
    };
    let vias = p.pcb.vias.values().filter(|v| v.net == net);
    (pieces, vias.filter_map(barrel).collect())
}

/// Length of one net of a group, and the pieces it is made of (indices into its pieces).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Length {
    pub nm: f64,
    /// Estimated delay in picoseconds ([`track_delays`]).
    pub ps: f64,
    pub pieces: BTreeSet<usize>,
    /// The vias in which the way changes layer.
    pub changes: Vec<Point>,
}

/// Lengths of nets that have to match, on the same way for all of them: between the two parts they
/// share that are farthest apart along the tracks, or the longest way between two pads of each net
/// where they do not share two parts (a resistor in each line). A net with fewer than two pads on
/// the board counts with all its tracks. `None` for a net whose way is not complete.
pub fn lengths(nets: &[NetPaths]) -> Vec<Option<Length>> {
    let mut shared: Option<BTreeSet<&str>> = None;
    for net in nets.iter().filter(|n| n.parts.len() >= 2) {
        let own = net.part_names();
        shared = Some(match shared {
            Some(s) => s.intersection(&own).copied().collect(),
            None => own,
        });
    }
    let shared: Vec<&str> = shared.unwrap_or_default().into_iter().collect();
    let mut ends: Option<(f64, &str, &str)> = None;
    for (i, a) in shared.iter().enumerate() {
        for b in &shared[i + 1..] {
            let ways = nets.iter().filter_map(|n| n.between(a, b));
            let sum: f64 = ways.map(|x| x.0).sum();
            if ends.is_none_or(|e| sum > e.0) {
                ends = Some((sum, *a, *b));
            }
        }
    }
    let measure = |n: &NetPaths| -> Option<Length> {
        if n.parts.len() < 2 {
            return Some(Length {
                nm: n.total.0,
                ps: n.total.1,
                ..Default::default()
            });
        }
        let way = match ends {
            Some((_, a, b)) => n.between(a, b),
            None => {
                let pads = 0..n.parts.len();
                let all = pads
                    .clone()
                    .flat_map(|i| pads.clone().map(move |j| (n.trees[i].dist[j], i, j)));
                all.filter(|x| x.1 < x.2 && x.0.is_finite())
                    .max_by(|x, y| x.0.total_cmp(&y.0))
            }
        };
        let (_, i, j) = way?;
        Some(n.way(i, j))
    };
    nets.iter().map(measure).collect()
}

/// How far apart in length the nets of `g` may be, from its tolerance and its timing budget; `None`
/// when it declares neither.
pub fn group_tolerance(p: &Project, g: &LengthGroupRule) -> Option<Nm> {
    // The slowest layer turns the least length into the allowed delay.
    let slow = track_delays(&p.pcb.board.stackup);
    let slow = slow.into_iter().fold(1.0, f64::max);
    let timed = g.max_skew_ps.map(|ps| (ps / slow * 1e6) as Nm);
    g.tolerance.into_iter().chain(timed).min()
}

/// Lengths of the members of a pair on the board, or `None` while one is not complete.
pub fn pair_lengths(p: &Project, copper: &[CopperItem], a: &str, b: &str) -> Option<[Length; 2]> {
    let both = [NetPaths::of(p, copper, a), NetPaths::of(p, copper, b)];
    let mut found = lengths(&both).into_iter();
    Some([found.next()??, found.next()??])
}

/// Difference in length of the members of a pair on the board.
pub fn pair_skew(p: &Project, copper: &[CopperItem], a: &str, b: &str) -> Option<f64> {
    pair_lengths(p, copper, a, b).map(|[a, b]| (a.nm - b.nm).abs())
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::CopperLayer;

    fn pad(part: &str, x: f64, y: f64) -> CopperItem {
        CopperItem {
            kind: ItemKind::Pad,
            object_id: part.into(),
            sub: "1".into(),
            layer: CopperLayer::Top,
            net: "N".into(),
            shape: Shape {
                core: Core::Segment(Point::mm(x, y), Point::mm(x, y)),
                radius: 300_000.0,
            },
        }
    }

    fn piece(a: (f64, f64), b: (f64, f64)) -> Piece {
        (0, Point::mm(a.0, a.1), Point::mm(b.0, b.1), 150_000)
    }

    #[test]
    fn a_branch_beside_the_way_does_not_count() {
        let stack = Stackup::default();
        let copper = [
            pad("U1", 0.0, 0.0),
            pad("D1", 5.0, 3.0),
            pad("J1", 10.0, 0.0),
        ];
        // The branch leaves the middle of the first track; the second starts off the first's end.
        let pieces = [
            piece((0.0, 0.0), (8.0, 0.0)),
            piece((8.0, 0.0), (10.0, 0.0)),
            piece((5.0, 0.0), (5.0, 3.0)),
        ];
        let n = NetPaths::new(&stack, "N", &copper, &pieces, &[]);
        let got = lengths(std::slice::from_ref(&n))[0].clone().unwrap();
        assert!((got.nm - 10e6).abs() < 1.0, "{got:?}");
        assert_eq!(got.pieces, BTreeSet::from([0, 1]));
        let (d, _, _) = n.between("U1", "D1").unwrap();
        assert!((d - 8e6).abs() < 1.0, "{d}");
        // A gap: no way, no length.
        let n = NetPaths::new(&stack, "N", &copper, &pieces[..1], &[]);
        assert_eq!(n.between("U1", "J1"), None);
    }

    #[test]
    fn layers_join_only_at_vias() {
        let stack = Stackup::default();
        let copper = [pad("U1", 0.0, 0.0), pad("J1", 10.0, 0.0)];
        let last = stack.layer_ids().len() - 1;
        let (a, b) = (Point::mm(3.0, 0.0), Point::mm(7.0, 0.0));
        let pieces = [
            piece((0.0, 0.0), (3.0, 0.0)),
            (last, a, b, 150_000),
            piece((7.0, 0.0), (10.0, 0.0)),
        ];
        let vias = [(a, 600_000, 0, last), (b, 600_000, 0, last)];
        let n = NetPaths::new(&stack, "N", &copper, &pieces, &vias);
        assert!((n.between("U1", "J1").unwrap().0 - 10e6).abs() < 1.0);
        let got = lengths(std::slice::from_ref(&n))[0].clone().unwrap();
        assert_eq!(got.changes.len(), 2);
        // Down and up again: 10 mm of track and twice the depth of the board.
        let deep = (got.nm - 10e6) / 2.0;
        assert!((1.4e6..1.7e6).contains(&deep), "{got:?}");
        // 6 mm outside and 4 mm outside again at about 5.5 ps/mm, 3 mm of via at 6.9.
        assert!((70.0..82.0).contains(&got.ps), "{got:?}");
        let n = NetPaths::new(&stack, "N", &copper, &pieces, &vias[..1]);
        assert_eq!(n.between("U1", "J1"), None);
    }
}
