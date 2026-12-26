//! Copper pours for the nets that carry the load. A net that needs a track wider than
//! [`POUR_FROM_MM`] gets an area instead: a corridor joining the pads its current runs through and
//! the capacitors beside them, grown into the free board around it. The result is a proposal; the
//! zone fill keeps clearances, and DRC-008 judges the copper that is left.

use crate::copper::{distance, items, CopperItem, Core, ItemKind, Shape};
use crate::current::{net_currents, NetCurrent};
use crate::ipc;
use crate::placement_intel::is_ground;
use crate::power_path::{self, PowerPath};
use eak_core::geom::{mm, point_in_polygon, polygon_self_intersects};
use eak_core::{CopperLayer, Nm, Point, Project, Rect, RegionObject};
use std::collections::{BTreeMap, BinaryHeap, VecDeque};

/// Nets that need a wider outer track than this are poured.
pub const POUR_FROM_MM: f64 = 1.0;
/// Growth of a pour around its corridor, and of a switching node, which radiates and stays small.
const GROW_MM: f64 = 6.0;
const GROW_SWITCH_MM: f64 = 1.5;
/// Half the width of a corridor, where there is room.
const CORRIDOR_MM: f64 = 2.5;
/// Longest way to a capacitor that joins the pour.
const CAPACITOR_MM: f64 = 15.0;

#[derive(Debug, Clone, PartialEq)]
pub struct Pour {
    pub net: String,
    pub layer: CopperLayer,
    pub outline: Vec<Point>,
    pub clearance: Nm,
    /// Track width the current would need (mm), and the current with its source, for messages.
    pub needs_mm: f64,
    pub current: NetCurrent,
}

const FREE: u16 = 0;
const SHUT: u16 = u16::MAX;

struct Raster {
    origin: Point,
    pitch: Nm,
    cols: usize,
    rows: usize,
}

impl Raster {
    fn centre(&self, i: usize) -> Point {
        let (c, r) = ((i % self.cols) as Nm, (i / self.cols) as Nm);
        let half = self.pitch / 2;
        Point::new(
            self.origin.x + c * self.pitch + half,
            self.origin.y + r * self.pitch + half,
        )
    }

    fn cell(&self, p: Point) -> Option<usize> {
        let (x, y) = (p.x - self.origin.x, p.y - self.origin.y);
        if x < 0 || y < 0 {
            return None;
        }
        let (c, r) = ((x / self.pitch) as usize, (y / self.pitch) as usize);
        (c < self.cols && r < self.rows).then_some(r * self.cols + c)
    }

    fn next(&self, i: usize) -> impl Iterator<Item = usize> {
        let (c, r) = (i % self.cols, i / self.cols);
        let left = (c > 0).then(|| i - 1);
        let right = (c + 1 < self.cols).then_some(i + 1);
        let down = (r > 0).then(|| i - self.cols);
        let up = (r + 1 < self.rows).then_some(i + self.cols);
        [left, right, down, up].into_iter().flatten()
    }

    /// Cells whose centre is within `reach` of `shape`.
    fn near(&self, shape: &Shape, reach: f64) -> Vec<usize> {
        let b = shape.bbox().inflate(reach.ceil() as Nm);
        let col = |x: Nm| ((x - self.origin.x) / self.pitch).clamp(0, self.cols as Nm - 1) as usize;
        let row = |y: Nm| ((y - self.origin.y) / self.pitch).clamp(0, self.rows as Nm - 1) as usize;
        let mut out = vec![];
        for r in row(b.min.y)..=row(b.max.y) {
            for c in col(b.min.x)..=col(b.max.x) {
                let i = r * self.cols + c;
                let at = self.centre(i);
                let dot = Shape {
                    core: Core::Segment(at, at),
                    radius: 0.0,
                };
                if distance(&dot, shape) <= reach {
                    out.push(i);
                }
            }
        }
        out
    }
}

struct Job {
    net: String,
    current: NetCurrent,
    needs_mm: f64,
    /// Cells of each part's pads: the parts the current runs through, then the capacitors.
    trunk: Vec<Vec<usize>>,
    caps: Vec<Vec<usize>>,
    grow: usize,
}

/// The pours the power nets of `p` still need on its two outer layers. Nets that have a zone, and
/// reference nets, are left alone.
pub fn plan(p: &Project) -> Vec<Pour> {
    let path = power_path::of_board(p);
    let currents = net_currents(p, &path);
    if currents.is_empty() || p.pcb.board.outline.len() < 3 {
        return vec![];
    }
    let copper = items(p);
    // The layer most power pads are on; a through-hole pad is on both.
    let layer = [CopperLayer::Top, CopperLayer::Bottom]
        .into_iter()
        .max_by_key(|l| {
            let on = |i: &&CopperItem| {
                i.kind == ItemKind::Pad && i.layer == *l && currents.contains_key(&i.net)
            };
            (copper.iter().filter(on).count(), *l == CopperLayer::Top)
        });
    let Some(layer) = layer else { return vec![] };
    on_layer(p, &path, &currents, &copper, layer)
}

fn on_layer(
    p: &Project,
    path: &PowerPath,
    currents: &BTreeMap<String, NetCurrent>,
    copper: &[CopperItem],
    layer: CopperLayer,
) -> Vec<Pour> {
    let c = &p.constraints;
    let outline = p.pcb.board.outline_path();
    let Some(bb) = Rect::from_points(&outline) else {
        return vec![];
    };
    let pitch = (bb.width().max(bb.height()) / 400).max(mm(0.2));
    let grid = Raster {
        origin: bb.min,
        pitch,
        cols: (bb.width() / pitch) as usize + 1,
        rows: (bb.height() / pitch) as usize + 1,
    };
    let oz = p.pcb.board.stackup.copper_oz(layer).unwrap_or(0.0);
    let on_layer: Vec<&CopperItem> = copper.iter().filter(|i| i.layer == layer).collect();
    let cells_of = |part: &str, pads: &[String]| -> Vec<usize> {
        let mine = on_layer
            .iter()
            .filter(|i| i.kind == ItemKind::Pad && i.object_id == part && pads.contains(&i.sub));
        mine.filter_map(|i| grid.cell(i.shape.bbox().center()))
            .collect()
    };
    let mut jobs: Vec<Job> = vec![];
    for (net, current) in currents {
        let has_zone = p.pcb.zones.values().any(|z| z.net == *net);
        let Ok(needs_mm) = ipc::trace_width_mm(current.amps, false, oz, c.temp_rise_c) else {
            continue;
        };
        if has_zone || is_ground(net) || needs_mm <= POUR_FROM_MM {
            continue;
        }
        let ends = path.trunk_terminals(net);
        let mut trunk: Vec<Vec<usize>> = ends.iter().map(|t| cells_of(&t.part, &t.pads)).collect();
        trunk.retain(|t| !t.is_empty());
        if trunk.len() < 2 {
            continue;
        }
        let caps = path.caps.iter().filter(|x| x.net == *net);
        let mut caps: Vec<Vec<usize>> = caps
            .map(|x| cells_of(&x.part, std::slice::from_ref(&x.pad)))
            .collect();
        caps.retain(|t| !t.is_empty());
        let grow = match path.switch_nodes.contains(net) {
            true => GROW_SWITCH_MM,
            false => GROW_MM.min(needs_mm),
        };
        jobs.push(Job {
            net: net.clone(),
            current: current.clone(),
            needs_mm,
            trunk,
            caps,
            grow: (mm(grow) / pitch).max(1) as usize,
        });
    }
    if jobs.is_empty() {
        return vec![];
    }
    // Largest current first: it gets the straight way.
    jobs.sort_by(|a, b| {
        let by_amps = b.current.amps.total_cmp(&a.current.amps);
        by_amps.then_with(|| a.net.cmp(&b.net))
    });
    let clearance = |net: &str| c.class_for(net).clearance.max(c.min_clearance);

    // Whose copper may stand in a cell: anybody's, one net's (index + 1), nobody's.
    // Screw heads shut out other nets only: they are entered with the pads below.
    let regions = crate::placement_intel::area_keepouts(p);
    let mut room = vec![FREE; grid.cols * grid.rows];
    let edge = c.board_edge_clearance as f64;
    for (i, cell) in room.iter_mut().enumerate() {
        let at = grid.centre(i);
        let shut = !point_in_polygon(at, &outline)
            || p.pcb
                .cutouts
                .values()
                .any(|h| point_in_polygon(at, &h.outline))
            || regions.iter().any(|r| {
                r.forbids(RegionObject::Zones)
                    && r.applies_to(layer)
                    && point_in_polygon(at, &r.outline)
            });
        if shut {
            *cell = SHUT;
        }
    }
    let rings = std::iter::once(&outline).chain(p.pcb.cutouts.values().map(|h| &h.outline));
    for ring in rings {
        for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
            let side = Shape {
                core: Core::Segment(*a, *b),
                radius: 0.0,
            };
            for i in grid.near(&side, edge) {
                room[i] = SHUT;
            }
        }
    }
    let index = |net: &str| jobs.iter().position(|j| j.net == net).map(|k| k as u16 + 1);
    let widest = jobs.iter().map(|j| clearance(&j.net)).max().unwrap_or(0);
    for it in &on_layer {
        let owner = index(&it.net);
        // Ground pads keep some room, so that the ground pour still reaches them.
        let reach = match is_ground(&it.net) && it.kind == ItemKind::Pad {
            true => widest.max(mm(0.5)),
            false => widest,
        };
        for i in grid.near(&it.shape, reach as f64 + pitch as f64 * 0.71) {
            room[i] = match (room[i], owner) {
                (FREE, Some(k)) => k,
                (k, Some(o)) if k == o => k,
                _ => SHUT,
            };
        }
    }
    for h in crate::hardware::on_board(p) {
        let Some(d) = h.keepout else { continue };
        let head = Shape {
            core: Core::Segment(h.center, h.center),
            radius: d as f64 / 2.0,
        };
        let owner = index(&h.net);
        for i in grid.near(&head, pitch as f64 * 0.71) {
            room[i] = match (room[i], owner) {
                (FREE, Some(k)) => k,
                (k, Some(o)) if k == o => k,
                _ => SHUT,
            };
        }
    }
    for h in crate::board::holes(p).iter().filter(|h| !h.plated) {
        for i in grid.near(&h.shape(), widest as f64) {
            room[i] = SHUT;
        }
    }

    // Corridors: join the parts of each net along the widest short way.
    let mut owner = vec![0u16; room.len()];
    for (k, job) in jobs.iter().enumerate() {
        let me = k as u16 + 1;
        let open = |i: usize, owner: &[u16]| {
            (room[i] == FREE || room[i] == me) && (owner[i] == 0 || owner[i] == me)
        };
        let depth = depths(&grid, |i| open(i, &owner));
        let mut joined: Vec<usize> = job.trunk[0].clone();
        let mut waiting: Vec<(&Vec<usize>, bool)> =
            job.trunk[1..].iter().map(|t| (t, true)).collect();
        waiting.extend(job.caps.iter().map(|t| (t, false)));
        let mut way: Vec<usize> = vec![];
        for trunk in [true, false] {
            loop {
                let goals: Vec<&(&Vec<usize>, bool)> =
                    waiting.iter().filter(|w| w.1 == trunk).collect();
                let reach = match trunk {
                    true => f64::INFINITY,
                    false => mm(CAPACITOR_MM) as f64 / pitch as f64,
                };
                let is_goal = |i: usize| goals.iter().any(|w| w.0.contains(&i));
                let found = walk(&grid, &joined, |i| open(i, &owner), &depth, is_goal, reach);
                let Some(found) = found else { break };
                let Some(&end) = found.last() else { break };
                waiting.retain(|w| !w.0.contains(&end));
                // The other pads of the part just reached join on their own.
                joined.extend(&found);
                way.extend(found);
                if waiting.iter().all(|w| w.1 != trunk) {
                    break;
                }
            }
        }
        // Every pad of a part shares its current.
        way.extend(job.trunk.iter().flatten().chain(job.caps.iter().flatten()));
        let half = mm(CORRIDOR_MM.min(job.needs_mm / 2.0)) as f64;
        for i in way {
            if !open(i, &owner) {
                continue;
            }
            let at = grid.centre(i);
            let dot = Shape {
                core: Core::Segment(at, at),
                radius: 0.0,
            };
            // Only as wide as the room at this place, so that the corridor never leaves it.
            let wide = half.min(f64::from(depth[i]) * pitch as f64);
            for j in grid.near(&dot, wide.max(pitch as f64)) {
                if open(j, &owner) {
                    owner[j] = me;
                }
            }
        }
    }

    // Growth: all nets one cell at a time, so that neighbours share the room between them.
    let core = owner.clone();
    let mut fronts: Vec<Vec<usize>> = vec![vec![]; jobs.len()];
    for (i, o) in owner.iter().enumerate().filter(|(_, o)| **o != 0) {
        fronts[*o as usize - 1].push(i);
    }
    let rounds = jobs.iter().map(|j| j.grow).max().unwrap_or(0);
    for round in 0..rounds {
        for k in (0..jobs.len()).filter(|k| round < jobs[*k].grow) {
            let me = k as u16 + 1;
            let mut fresh = vec![];
            for i in std::mem::take(&mut fronts[k]) {
                for j in grid.next(i) {
                    if owner[j] == 0 && (room[j] == FREE || room[j] == me) {
                        owner[j] = me;
                        fresh.push(j);
                    }
                }
            }
            fronts[k] = fresh;
        }
    }
    // A gap between two pours, taken from what was grown and not from the corridors.
    let grown = owner.clone();
    for (i, o) in owner.iter_mut().enumerate().filter(|(i, _)| core[*i] == 0) {
        let me = *o;
        if me != 0 && grid.next(i).any(|j| grown[j] != 0 && grown[j] != me) {
            *o = 0;
        }
    }

    let mut out = vec![];
    for (k, job) in jobs.into_iter().enumerate() {
        let me = k as u16 + 1;
        let mut mine: Vec<bool> = owner.iter().map(|o| *o == me).collect();
        keep_largest(&grid, &mut mine);
        square_off(&grid, &mut mine);
        let outline = trace(&grid, &mine);
        if outline.len() < 3 {
            continue;
        }
        out.push(Pour {
            clearance: clearance(&job.net),
            net: job.net,
            layer,
            outline,
            needs_mm: job.needs_mm,
            current: job.current,
        });
    }
    out
}

/// Cells from each open cell to the nearest closed one.
fn depths(grid: &Raster, open: impl Fn(usize) -> bool) -> Vec<u32> {
    let n = grid.cols * grid.rows;
    let mut depth = vec![u32::MAX; n];
    let mut queue = VecDeque::new();
    for (i, d) in depth.iter_mut().enumerate() {
        if !open(i) {
            *d = 0;
            queue.push_back(i);
        }
    }
    while let Some(i) = queue.pop_front() {
        for j in grid.next(i) {
            if depth[j] == u32::MAX {
                depth[j] = depth[i] + 1;
                queue.push_back(j);
            }
        }
    }
    depth
}

/// The cheapest way from `from` to a goal cell, at most `reach` cells long. Narrow places cost
/// more, so the way prefers room.
fn walk(
    grid: &Raster,
    from: &[usize],
    open: impl Fn(usize) -> bool,
    depth: &[u32],
    goal: impl Fn(usize) -> bool,
    reach: f64,
) -> Option<Vec<usize>> {
    let n = grid.cols * grid.rows;
    let mut best = vec![u64::MAX; n];
    let mut length = vec![0u32; n];
    let mut back = vec![usize::MAX; n];
    let mut heap = BinaryHeap::new();
    for &i in from {
        best[i] = 0;
        heap.push((std::cmp::Reverse(0u64), std::cmp::Reverse(i)));
    }
    while let Some((std::cmp::Reverse(cost), std::cmp::Reverse(i))) = heap.pop() {
        if cost > best[i] {
            continue;
        }
        if goal(i) {
            let mut way = vec![i];
            let mut at = i;
            while back[at] != usize::MAX {
                at = back[at];
                way.push(at);
            }
            way.reverse();
            return Some(way);
        }
        if f64::from(length[i]) >= reach {
            continue;
        }
        for j in grid.next(i) {
            if !open(j) {
                continue;
            }
            let next = cost + 10 + 60 / u64::from(depth[j].clamp(1, 60));
            if next < best[j] {
                best[j] = next;
                back[j] = i;
                length[j] = length[i] + 1;
                heap.push((std::cmp::Reverse(next), std::cmp::Reverse(j)));
            }
        }
    }
    None
}

/// Drop all but the largest connected piece.
fn keep_largest(grid: &Raster, mine: &mut [bool]) {
    let mut seen = vec![false; mine.len()];
    let mut best: Vec<usize> = vec![];
    for start in 0..mine.len() {
        if !mine[start] || seen[start] {
            continue;
        }
        let mut piece = vec![start];
        seen[start] = true;
        let mut k = 0;
        while k < piece.len() {
            for j in grid.next(piece[k]) {
                if mine[j] && !seen[j] {
                    seen[j] = true;
                    piece.push(j);
                }
            }
            k += 1;
        }
        if piece.len() > best.len() {
            best = piece;
        }
    }
    mine.fill(false);
    for i in best {
        mine[i] = true;
    }
}

/// Fill one cell wherever two cells meet only at a corner, so that the outline never touches
/// itself.
fn square_off(grid: &Raster, mine: &mut [bool]) {
    loop {
        let mut changed = false;
        for r in 0..grid.rows - 1 {
            for c in 0..grid.cols - 1 {
                let i = r * grid.cols + c;
                let (a, b, x, y) = (i, i + 1, i + grid.cols, i + grid.cols + 1);
                let falling = mine[a] && mine[y] && !mine[b] && !mine[x];
                let rising = mine[b] && mine[x] && !mine[a] && !mine[y];
                if falling || rising {
                    mine[if falling { b } else { a }] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
}

/// The outer boundary of the marked cells (one connected piece), counter-clockwise, with steps of
/// one cell drawn as straight lines where that does not make the outline cross itself.
fn trace(grid: &Raster, mine: &[bool]) -> Vec<Point> {
    let is = |c: i64, r: i64| {
        let inside = c >= 0 && r >= 0 && c < grid.cols as i64 && r < grid.rows as i64;
        inside && mine[r as usize * grid.cols + c as usize]
    };
    let Some(first) = mine.iter().position(|m| *m) else {
        return vec![];
    };
    // The first marked cell has nothing below it: start along its lower edge. Corner (c, r) is the
    // lower left corner of cell (c, r); the piece stays on the left.
    let start = ((first % grid.cols) as i64, (first / grid.cols) as i64);
    let (mut at, mut dir) = (start, (1i64, 0i64));
    let mut corners = vec![];
    loop {
        at = (at.0 + dir.0, at.1 + dir.1);
        // The cells ahead, to the left and right of the way.
        let (left, right) = match dir {
            (1, 0) => ((at.0, at.1), (at.0, at.1 - 1)),
            (0, 1) => ((at.0 - 1, at.1), (at.0, at.1)),
            (-1, 0) => ((at.0 - 1, at.1 - 1), (at.0 - 1, at.1)),
            _ => ((at.0, at.1 - 1), (at.0 - 1, at.1 - 1)),
        };
        let turned = if is(right.0, right.1) {
            (dir.1, -dir.0)
        } else if is(left.0, left.1) {
            dir
        } else {
            (-dir.1, dir.0)
        };
        if turned != dir {
            corners.push(at);
        }
        dir = turned;
        if at == start && dir == (1, 0) {
            break;
        }
        if corners.len() > 4 * mine.len() {
            return vec![];
        }
    }
    let point = |(c, r): (i64, i64)| {
        Point::new(
            grid.origin.x + c * grid.pitch,
            grid.origin.y + r * grid.pitch,
        )
    };
    let raw: Vec<Point> = corners.into_iter().map(point).collect();
    let smooth = simplify(&raw, grid.pitch as f64 * 0.8);
    if smooth.len() >= 3 && !polygon_self_intersects(&smooth) {
        smooth
    } else {
        raw
    }
}

/// Douglas-Peucker on a closed outline, split at its two most distant corners from the first.
fn simplify(ring: &[Point], tolerance: f64) -> Vec<Point> {
    if ring.len() < 8 {
        return ring.to_vec();
    }
    let far = (0..ring.len())
        .max_by(|a, b| ring[0].dist(ring[*a]).total_cmp(&ring[0].dist(ring[*b])))
        .unwrap_or(0);
    let mut closed = ring.to_vec();
    closed.push(ring[0]);
    let mut keep = vec![false; closed.len()];
    keep[0] = true;
    keep[far] = true;
    let mut work = vec![(0, far), (far, closed.len() - 1)];
    while let Some((a, b)) = work.pop() {
        let line = Shape {
            core: Core::Segment(closed[a], closed[b]),
            radius: 0.0,
        };
        let off = |i: usize| {
            let dot = Shape {
                core: Core::Segment(closed[i], closed[i]),
                radius: 0.0,
            };
            distance(&dot, &line)
        };
        let worst = (a + 1..b).max_by(|i, j| off(*i).total_cmp(&off(*j)));
        if let Some(i) = worst.filter(|i| off(*i) > tolerance) {
            keep[i] = true;
            work.push((a, i));
            work.push((i, b));
        }
    }
    let ends = closed.len() - 1;
    (0..ends).filter(|i| keep[*i]).map(|i| closed[i]).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn grid(cols: usize, rows: usize) -> Raster {
        Raster {
            origin: Point::new(0, 0),
            pitch: 10,
            cols,
            rows,
        }
    }

    #[test]
    fn a_block_of_cells_is_traced_round_its_edge() {
        let g = grid(5, 5);
        let mut mine = vec![false; 25];
        for i in [6, 7, 8, 11, 12, 13] {
            mine[i] = true;
        }
        let mut ring = trace(&g, &mine);
        ring.sort();
        let at = |x, y| Point::new(x, y);
        assert_eq!(ring, [at(10, 10), at(10, 30), at(40, 10), at(40, 30)]);
        assert!(trace(&g, &[false; 25]).is_empty());
    }

    #[test]
    fn cells_that_meet_at_a_corner_are_joined() {
        let g = grid(3, 3);
        let mut mine = vec![false; 9];
        mine[0] = true;
        mine[4] = true;
        square_off(&g, &mut mine);
        assert!(mine[1]);
        let ring = trace(&g, &mine);
        assert!(
            ring.len() >= 6 && !polygon_self_intersects(&ring),
            "{ring:?}"
        );
    }

    #[test]
    fn a_board_without_a_known_current_gets_no_pour() {
        assert!(plan(&Project::new("empty")).is_empty());
    }
}
