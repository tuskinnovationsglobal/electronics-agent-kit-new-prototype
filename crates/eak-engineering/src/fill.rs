//! The copper of a zone, and a memory of fills already worked out (ADR-0123).
//!
//! [`Filler`] reads the project once and gathers for each zone everything its fill depends on
//! ([`FillInputs`]): outline, board edge, keep-outs, the copper and holes near it grown by the
//! clearance they ask for, and the copper of its own net. [`pour::solve`] turns those inputs into
//! polygons with holes and reads nothing else (ADR-0136). So two zones with equal inputs have equal
//! fills, and a fill is reused exactly while nothing near the zone changed, whatever else did.
//!
//! The cells of a [`ZoneFill`] are the polygons sampled on a grid ([`sample`]). They are there for
//! the solvers that need a mesh (current, resistance) and never decide about a clearance, a
//! connection or what is drawn and made.

use crate::clearance;
use crate::copper::{
    adaptive_fill_pitch, item_clearance, object_class, relief_rule, zone_clearance, zone_outranks,
    CopperItem, Core, ItemKind, ReliefRule, Shape, ZoneFill,
};
use crate::spatial::CopperIndex;
use eak_core::{Constraints, CopperLayer, Id, Nm, ObjectClass, Point, Project, Rect, Region, Zone};
use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

mod pour;
pub use pour::{Edges, Piece, Pour, TOLERANCE};

/// Copper of the zone's own net on its layer.
#[derive(Debug, Clone, PartialEq)]
struct Own {
    kind: ItemKind,
    object_id: Id,
    sub: String,
    shape: Shape,
    /// A pad that joins the pour without thermal relief.
    solid: bool,
}

/// Everything the fill of one zone depends on.
#[derive(Debug, Clone, PartialEq)]
pub struct FillInputs {
    zone_id: Id,
    /// Whether islands without copper of the net are dropped.
    finished: bool,
    layer: CopperLayer,
    net: String,
    outline: Vec<Point>,
    rule: ReliefRule,
    min_track_width: Nm,
    board: Vec<Point>,
    edge: f64,
    cutouts: Vec<Vec<Point>>,
    keepouts: Vec<Vec<Point>>,
    /// Copper of other nets, bare holes and zones that come first, each grown by what the fill
    /// keeps from it.
    blocked: Vec<Shape>,
    own: Vec<Own>,
}

/// What the fills of one project share, read once.
pub struct Filler<'a> {
    p: &'a Project,
    copper: &'a [CopperItem],
    index: CopperIndex,
    rules: Cow<'a, Constraints>,
    /// Upper bound of what any copper asks of any zone.
    reach: Nm,
    solid: BTreeMap<(Id, String), f64>,
    bare_holes: Vec<Shape>,
    board: Vec<Point>,
    regions: Vec<Region>,
}

impl<'a> Filler<'a> {
    pub fn new(p: &'a Project, copper: &'a [CopperItem]) -> Filler<'a> {
        let rules = crate::isolation::effective(p);
        let holes = crate::board::holes(p);
        let bare = holes.iter().filter(|h| !h.plated);
        Filler {
            p,
            copper,
            index: CopperIndex::new(copper),
            reach: clearance::largest(&rules),
            rules,
            solid: crate::current::solid_pads(p),
            bare_holes: bare.map(|h| h.shape()).collect(),
            board: p.pcb.board.outline_path(),
            regions: crate::placement_intel::regions(p),
        }
    }

    pub fn inputs(&self, z: &Zone, rule: ReliefRule) -> Option<FillInputs> {
        let p = self.p;
        let bb = Rect::from_points(&z.outline)?;
        // What does not reach the zone changes nothing.
        let meets = |s: &Shape| s.bbox().touches(&bb);
        let reach = self.reach.max(z.clearance).max(rule.gap) + 1;
        let near = self.index.near(z.layer, &bb.inflate(reach));
        let (mut blocked, mut own) = (vec![], vec![]);
        // Everything DRC-002 asks for between the nets counts, not only the zone's own clearance.
        let mut gaps: BTreeMap<(&str, ObjectClass), f64> = BTreeMap::new();
        for it in near.into_iter().map(|i| &self.copper[i]) {
            if it.net == z.net {
                let key = (it.object_id.clone(), it.sub.clone());
                own.push(Own {
                    kind: it.kind,
                    solid: it.kind == ItemKind::Pad && self.solid.contains_key(&key),
                    object_id: key.0,
                    sub: key.1,
                    shape: it.shape.clone(),
                });
                continue;
            }
            let class = object_class(p, it);
            let gap = *gaps
                .entry((it.net.as_str(), class))
                .or_insert_with(|| item_clearance(&self.rules, z, &it.net, class));
            blocked.push(Shape {
                core: it.shape.core.clone(),
                radius: it.shape.radius + gap,
            });
        }
        // Bare holes carry no copper to keep away from, but the pour must not reach their edge.
        let hole_gap = z.clearance.max(p.constraints.min_clearance).max(0) as f64;
        blocked.extend(self.bare_holes.iter().cloned().map(|mut h| {
            h.radius += hole_gap;
            h
        }));
        // Zones of other nets that outrank this one (ADR-0070): cut back from their whole outline,
        // not their fill, so the result does not depend on fill order.
        let outranking = |o: &&Zone| {
            o.layer == z.layer && o.net != z.net && o.outline.len() >= 3 && zone_outranks(o, z)
        };
        for o in p.pcb.zones.values().filter(outranking) {
            blocked.push(Shape {
                core: Core::Polygon(o.outline.clone()),
                radius: zone_clearance(&self.rules, o, z),
            });
        }
        blocked.retain(meets);
        // Cut-outs are board edge too; keep-outs that forbid zones on this layer stay empty
        // (schema v4, ADR-0042).
        let keepouts = crate::placement_intel::pour_keepouts_of(p, &self.regions, &z.net, z.layer);
        Some(FillInputs {
            zone_id: z.id.clone(),
            finished: true,
            layer: z.layer,
            net: z.net.clone(),
            outline: z.outline.clone(),
            rule,
            min_track_width: p.constraints.min_track_width,
            board: self.board.clone(),
            edge: p.constraints.board_edge_clearance as f64,
            cutouts: p.pcb.cutouts.values().map(|c| c.outline.clone()).collect(),
            keepouts: keepouts.into_iter().map(|r| r.outline).collect(),
            blocked,
            own,
        })
    }

    /// The finished fill of one zone, remembered or worked out.
    pub fn fill(&self, zone_id: &str) -> Option<ZoneFill> {
        let z = self.p.pcb.zones.get(zone_id)?;
        let inputs = self.inputs(z, relief_rule(self.p, z))?;
        Some(ZoneFill::clone(&remembered(inputs)))
    }

    /// The fill of one zone with its dead islands, which a via could still anchor.
    pub fn raw(&self, zone_id: &str) -> Option<ZoneFill> {
        let z = self.p.pcb.zones.get(zone_id)?;
        self.raw_with(z, relief_rule(self.p, z))
    }

    /// [`Filler::raw`] with another relief rule.
    pub fn raw_with(&self, z: &Zone, rule: ReliefRule) -> Option<ZoneFill> {
        let mut inputs = self.inputs(z, rule)?;
        inputs.finished = false;
        Some(ZoneFill::clone(&remembered(inputs)))
    }

    /// The finished fills of every zone with a usable outline, in zone-id order.
    pub fn fills(&self) -> Vec<ZoneFill> {
        let zones: Vec<&Zone> = self.p.pcb.zones.values().collect();
        let next = AtomicUsize::new(0);
        let done: Mutex<Vec<(usize, Arc<ZoneFill>)>> = Mutex::new(vec![]);
        let work = || loop {
            // Out of time (ADR-0124): the threads take no further zone.
            if eak_core::budget::stopping().is_some() {
                next.store(zones.len(), Ordering::Relaxed);
            }
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(z) = zones.get(i) else { break };
            let Some(inputs) = self.inputs(z, relief_rule(self.p, z)) else {
                continue;
            };
            let fill = remembered(inputs);
            if let Ok(mut d) = done.lock() {
                d.push((i, fill));
            }
        };
        let threads = std::thread::available_parallelism().map_or(1, usize::from);
        std::thread::scope(|s| {
            for _ in 1..threads.min(4).min(zones.len()) {
                s.spawn(work);
            }
            work();
        });
        // Leaves here when the time ran out, so a part of the fills is never taken for all.
        eak_core::budget::checkpoint();
        let mut done = done.into_inner().unwrap_or_default();
        done.sort_by_key(|(i, _)| *i);
        done.into_iter().map(|(_, f)| ZoneFill::clone(&f)).collect()
    }
}

/// Fills kept for each zone: the board before an edit, after it, and a variant.
const PER_ZONE: usize = 4;
/// Size kept in all, in cells of 4 bytes.
const MAX_CELLS: usize = 16_000_000;

/// The size of a fill in cells: an edge and its corners take about as much as twenty.
fn size(fill: &ZoneFill) -> usize {
    fill.cells.len() + 20 * fill.edges.len()
}

struct Kept {
    inputs: Arc<FillInputs>,
    fill: Arc<ZoneFill>,
    used: u64,
}

struct Memory {
    clock: u64,
    cells: usize,
    zones: BTreeMap<Id, Vec<Kept>>,
}

impl Memory {
    fn get(&mut self, inputs: &FillInputs) -> Option<Arc<ZoneFill>> {
        self.clock += 1;
        let kept = self.zones.get_mut(&inputs.zone_id)?;
        let k = kept.iter_mut().find(|k| *k.inputs == *inputs)?;
        k.used = self.clock;
        Some(k.fill.clone())
    }

    /// Drops the fill that was not asked for the longest, of one zone or of all.
    fn drop_oldest(&mut self, zone: Option<&Id>) -> bool {
        let of = self
            .zones
            .iter()
            .filter(|(id, _)| zone.is_none_or(|z| z == *id));
        let all = of.flat_map(|(id, v)| v.iter().map(move |k| (k.used, id)));
        let Some((used, id)) = all.min().map(|(u, id)| (u, id.clone())) else {
            return false;
        };
        if let Some(v) = self.zones.get_mut(&id) {
            self.cells -= v
                .iter()
                .filter(|k| k.used == used)
                .map(|k| size(&k.fill))
                .sum::<usize>();
            v.retain(|k| k.used != used);
            if v.is_empty() {
                self.zones.remove(&id);
            }
        }
        true
    }

    fn put(&mut self, inputs: Arc<FillInputs>, fill: Arc<ZoneFill>) {
        self.clock += 1;
        let id = inputs.zone_id.clone();
        self.cells += size(&fill);
        let kept = self.zones.entry(id.clone()).or_default();
        kept.push(Kept {
            inputs,
            fill,
            used: self.clock,
        });
        if kept.len() > PER_ZONE {
            self.drop_oldest(Some(&id));
        }
        while self.cells > MAX_CELLS && self.drop_oldest(None) {}
    }
}

static MEMORY: Mutex<Memory> = Mutex::new(Memory {
    clock: 0,
    cells: 0,
    zones: BTreeMap::new(),
});

/// The fill of `inputs`, from memory or worked out now.
fn remembered(inputs: FillInputs) -> Arc<ZoneFill> {
    let known = MEMORY.lock().ok().and_then(|mut m| m.get(&inputs));
    if let Some(fill) = known {
        return fill;
    }
    let fill = Arc::new(sample(&inputs, pour::solve(&inputs)));
    if let Ok(mut m) = MEMORY.lock() {
        m.put(Arc::new(inputs), fill.clone());
    }
    fill
}

/// The fill of `x` from its polygons, with the cells whose middle is copper. A cell carries the
/// number of its piece, from 1.
fn sample(x: &FillInputs, pour: Pour) -> ZoneFill {
    let bb = Rect::from_points(&x.outline).unwrap_or(Rect {
        min: Point::default(),
        max: Point::default(),
    });
    let pitch = adaptive_fill_pitch(&bb);
    let mut fill = ZoneFill {
        zone_id: x.zone_id.clone(),
        layer: x.layer,
        net: x.net.clone(),
        origin: bb.min,
        pitch,
        cols: (bb.width() / pitch) as usize + 1,
        rows: (bb.height() / pitch) as usize + 1,
        cells: vec![],
        islands: pour.pieces.len() as u32,
        removed_islands: pour.removed,
        reliefs: pour.reliefs,
        pieces: Arc::new(pour.pieces),
        edges: Arc::new(pour.edges),
        bridges: BTreeMap::new(),
    };
    let (cols, rows) = (fill.cols, fill.rows);
    let mut cells = vec![0u32; cols * rows];
    for r in 0..rows {
        let y = fill.cell_center(0, r).y;
        for (piece, from, to) in fill.edges.row(y) {
            let first = |x: f64| {
                let c = (x - bb.min.x as f64) / pitch as f64 - 0.5;
                c.ceil().clamp(0.0, cols as f64) as usize
            };
            cells[r * cols + first(from)..r * cols + first(to).max(first(from))].fill(piece + 1);
        }
    }
    // A spoke can be narrower than a cell and lie between two rows. It carries the current of its
    // pad, so every cell it overlaps counts.
    for (a, b, width) in pour.spokes {
        // The end `a` lies on the edge of a pour that has no opposite spoke.
        let middle = Point::new((a.x + b.x) / 2, (a.y + b.y) / 2);
        let Some(piece) = fill.edges.piece_at(middle) else {
            continue;
        };
        let line = Shape {
            core: Core::Segment(a, b),
            radius: (width + pitch) as f64 / 2.0 - 1.0,
        };
        for i in fill.grid_under(&line) {
            if cells[i] == 0 {
                cells[i] = piece as u32 + 1;
            }
        }
    }
    fill.bridges = bridges(&cells, cols, rows);
    fill.cells = cells;
    fill
}

/// Pairs of cells, both ways, that join the parts of a piece which the grid shows apart because
/// the copper between them is narrower than a cell. Each part is joined where another is nearest.
fn bridges(cells: &[u32], cols: usize, rows: usize) -> BTreeMap<usize, Vec<usize>> {
    let beside = |i: usize| {
        let (c, r) = (i % cols, i / cols);
        let all = [
            (c > 0).then(|| i - 1),
            (c + 1 < cols).then_some(i + 1),
            (r > 0).then(|| i - cols),
            (r + 1 < rows).then_some(i + cols),
        ];
        all.into_iter().flatten()
    };
    // The part of every cell, and the first cell of every part.
    let mut part = vec![usize::MAX; cells.len()];
    let mut first: Vec<usize> = vec![];
    for start in 0..cells.len() {
        if cells[start] == 0 || part[start] != usize::MAX {
            continue;
        }
        part[start] = first.len();
        let mut stack = vec![start];
        while let Some(i) = stack.pop() {
            for j in beside(i) {
                if cells[j] == cells[i] && part[j] == usize::MAX {
                    part[j] = first.len();
                    stack.push(j);
                }
            }
        }
        first.push(start);
    }
    let mut of: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (k, i) in first.iter().enumerate() {
        of.entry(cells[*i]).or_default().push(k);
    }
    of.retain(|_, parts| parts.len() > 1);
    let mut out: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    if of.is_empty() {
        return out;
    }
    // From every cell the nearest cell of a piece that is apart, and how far it is.
    let mut from = vec![usize::MAX; cells.len()];
    let mut far = vec![0u32; cells.len()];
    let mut queue: VecDeque<usize> = VecDeque::new();
    for i in (0..cells.len()).filter(|i| of.contains_key(&cells[*i])) {
        from[i] = i;
        queue.push_back(i);
    }
    while let Some(i) = queue.pop_front() {
        for j in beside(i) {
            if from[j] == usize::MAX {
                (from[j], far[j]) = (from[i], far[i] + 1);
                queue.push_back(j);
            }
        }
    }
    let mut ways: Vec<(u32, usize, usize)> = vec![];
    for i in (0..cells.len()).filter(|i| from[*i] != usize::MAX) {
        for j in beside(i).filter(|j| *j > i && from[*j] != usize::MAX) {
            let (a, b) = (from[i], from[j]);
            if cells[a] == cells[b] && part[a] != part[b] {
                ways.push((far[i] + far[j], a.min(b), a.max(b)));
            }
        }
    }
    ways.sort_unstable();
    // Parts with a piece of other copper between them have no such pair.
    for parts in of.values() {
        ways.extend(
            parts[1..]
                .iter()
                .map(|k| (u32::MAX, first[parts[0]], first[*k])),
        );
    }
    let mut group: Vec<usize> = (0..first.len()).collect();
    fn root(group: &[usize], mut k: usize) -> usize {
        while group[k] != k {
            k = group[k];
        }
        k
    }
    for (_, a, b) in ways {
        let (x, y) = (root(&group, part[a]), root(&group, part[b]));
        if x != y {
            group[x.max(y)] = x.min(y);
            out.entry(a).or_default().push(b);
            out.entry(b).or_default().push(a);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two halves of one piece, joined by copper too narrow for the grid, stay one mesh.
    #[test]
    fn parts_of_a_piece_are_joined_where_they_are_nearest() {
        let cells = [
            1, 1, 0, 0, 2, //
            1, 1, 0, 1, 0, //
            0, 0, 0, 1, 0, //
        ];
        let found = bridges(&cells, 5, 3);
        let pairs: Vec<(usize, Vec<usize>)> = found.into_iter().collect();
        assert_eq!(pairs, [(6, vec![8]), (8, vec![6])]);
        assert!(bridges(&[1, 1, 0, 2], 4, 1).is_empty());
    }
}
