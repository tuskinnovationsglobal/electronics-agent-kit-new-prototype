//! The raster of a zone fill, and a memory of fills already worked out (ADR-0123).
//!
//! [`Filler`] reads the project once and gathers for each zone everything its fill depends on
//! ([`FillInputs`]): outline, board edge, keep-outs, the copper and holes near it grown by the
//! clearance they ask for, and the copper of its own net. [`raster`] turns those inputs into cells
//! and reads nothing else. So two zones with equal inputs have equal fills, and a fill is reused
//! exactly while nothing near the zone changed, whatever else did.
//!
//! [`pour`] turns the same inputs into polygons with holes (ADR-0136).

use crate::clearance;
use crate::copper::{
    adaptive_fill_pitch, core_center, drop_slivers, item_clearance, object_class,
    poly_boundary_dist, relief_rule, remove_dead_islands, zone_clearance, zone_outranks,
    CopperItem, Core, ItemKind, ReliefMode, ReliefRule, Shape, Spoke, ThermalRelief, ZoneFill,
    DIAG_SPOKE_DIRS, SPOKE_DIRS,
};
use crate::spatial::CopperIndex;
use eak_core::geom::point_in_polygon;
use eak_core::{Constraints, CopperLayer, Id, Nm, ObjectClass, Point, Project, Rect, Region, Zone};
use std::borrow::Cow;
use std::collections::BTreeMap;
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

/// Something the copper of the zone stays out of.
#[derive(Debug, Clone, PartialEq)]
struct Blocked {
    /// The object grown by the clearance it asks for.
    shape: Shape,
    /// What the raster keeps on top of it, because copper reaches past the centre of a cell.
    halo: f64,
}

impl Blocked {
    fn on_raster(&self) -> Shape {
        Shape {
            core: self.shape.core.clone(),
            radius: self.shape.radius + self.halo,
        }
    }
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
    blocked: Vec<Blocked>,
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

/// How far a filled cell's copper reaches from its centre: keep-outs are grown by it, to keep the
/// true clearance on the raster.
fn halo(pitch: Nm) -> f64 {
    pitch as f64 * 0.71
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
        let pitch = adaptive_fill_pitch(&bb);
        let halo = halo(pitch);
        // The raster ends up to one cell past the outline. What does not reach it changes nothing.
        let raster = bb.inflate(2 * pitch);
        let meets = |b: &Blocked| b.on_raster().bbox().touches(&raster);
        let reach = self.reach.max(z.clearance).max(rule.gap) + halo.ceil() as Nm + 1;
        let near = self.index.near(z.layer, &raster.inflate(reach));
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
            blocked.push(Blocked {
                shape: Shape {
                    core: it.shape.core.clone(),
                    radius: it.shape.radius + gap,
                },
                halo,
            });
        }
        // Bare holes carry no copper to keep away from, but the pour must not reach their edge.
        let hole_gap = z.clearance.max(p.constraints.min_clearance).max(0) as f64;
        blocked.extend(self.bare_holes.iter().cloned().map(|mut shape| {
            shape.radius += hole_gap;
            Blocked { shape, halo }
        }));
        // Zones of other nets that outrank this one (ADR-0070): cut back from their whole outline,
        // not their fill, so the result does not depend on fill order. Their copper reaches up to
        // their own halo past the outline.
        let outranking = |o: &&Zone| {
            o.layer == z.layer && o.net != z.net && o.outline.len() >= 3 && zone_outranks(o, z)
        };
        for o in p.pcb.zones.values().filter(outranking) {
            let Some(ob) = Rect::from_points(&o.outline) else {
                continue;
            };
            blocked.push(Blocked {
                shape: Shape {
                    core: Core::Polygon(o.outline.clone()),
                    radius: zone_clearance(&self.rules, o, z),
                },
                halo: halo + self::halo(adaptive_fill_pitch(&ob)),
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
/// Cells kept in all, 4 bytes each.
const MAX_CELLS: usize = 12_000_000;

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
                .map(|k| k.fill.cells.len())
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
        self.cells += fill.cells.len();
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
    let mut fill = raster(&inputs, BLOCK);
    fill.pieces = pour::solve(&inputs).pieces;
    if inputs.finished {
        remove_dead_islands(&mut fill, inputs.own.iter().map(|o| &o.shape));
    }
    let fill = Arc::new(fill);
    if let Ok(mut m) = MEMORY.lock() {
        m.put(Arc::new(inputs), fill.clone());
    }
    fill
}

/// Cells of a block that is decided as a whole where no edge comes near it.
const BLOCK: usize = 8;
/// Rounding slack (nm) of that decision.
const SLACK: f64 = 4.0;

/// Raster addressing shared by the fill passes.
struct Grid {
    origin: Point,
    pitch: Nm,
    cols: usize,
    rows: usize,
    /// Cells of a block along one side.
    block: usize,
}

/// Whether every point within `reach` of `at` lies in `s`, or none does; `None` when it depends.
fn decided(s: &Shape, at: Point, reach: f64) -> Option<bool> {
    let m = reach + SLACK;
    let d = match &s.core {
        Core::Segment(a, b) => eak_core::geom::point_segment_distance(at, *a, *b),
        Core::Polygon(poly) => {
            let d = poly_boundary_dist(at, poly);
            if point_in_polygon(at, poly) {
                return (d > m).then_some(true);
            }
            d
        }
    };
    if d + m <= s.radius {
        Some(true)
    } else if d - m > s.radius {
        Some(false)
    } else {
        None
    }
}

impl Grid {
    fn center(&self, c: usize, r: usize) -> Point {
        Point::new(
            self.origin.x + c as Nm * self.pitch + self.pitch / 2,
            self.origin.y + r as Nm * self.pitch + self.pitch / 2,
        )
    }

    /// Calls `f` for each block of cells in the columns and rows given, with a point and the
    /// distance from it to the farthest cell centre of the block.
    fn blocks(
        &self,
        (c0, c1): (usize, usize),
        (r0, r1): (usize, usize),
        mut f: impl FnMut(Point, f64, std::ops::Range<usize>, std::ops::Range<usize>),
    ) {
        for r in (r0..r1).step_by(self.block) {
            for c in (c0..c1).step_by(self.block) {
                let (ce, re) = ((c + self.block).min(c1), (r + self.block).min(r1));
                let (a, b) = (self.center(c, r), self.center(ce - 1, re - 1));
                let middle = Point::new((a.x + b.x) / 2, (a.y + b.y) / 2);
                let reach = middle.dist(a).max(middle.dist(b));
                f(middle, reach, c..ce, r..re);
            }
        }
    }

    /// Call `f` with the index of every cell whose centre lies inside `s`.
    fn mark(&self, s: &Shape, mut f: impl FnMut(usize)) {
        let ib = s.bbox();
        let p = self.pitch;
        let c0 = ((ib.min.x - self.origin.x) / p).max(0) as usize;
        let r0 = ((ib.min.y - self.origin.y) / p).max(0) as usize;
        let c1 = ((((ib.max.x - self.origin.x) / p).max(-1) + 1) as usize).min(self.cols);
        let r1 = ((((ib.max.y - self.origin.y) / p).max(-1) + 1) as usize).min(self.rows);
        if c0 >= c1 || r0 >= r1 {
            return;
        }
        self.blocks((c0, c1), (r0, r1), |middle, reach, cols, rows| {
            let whole = decided(s, middle, reach);
            if whole == Some(false) {
                return;
            }
            for r in rows {
                for c in cols.clone() {
                    if whole == Some(true) || s.contains(self.center(c, r)) {
                        f(r * self.cols + c);
                    }
                }
            }
        });
    }
    fn cell_of(&self, pt: Point) -> Option<(i64, i64)> {
        let c = (pt.x - self.origin.x).div_euclid(self.pitch);
        let r = (pt.y - self.origin.y).div_euclid(self.pitch);
        self.inside(c, r).then_some((c, r))
    }
    fn inside(&self, c: i64, r: i64) -> bool {
        c >= 0 && r >= 0 && (c as usize) < self.cols && (r as usize) < self.rows
    }
    /// Walk a spoke's centre line from the pad centre outward. The spoke is connected when
    /// every cell inside the relief void is filled and the first cell past the void is
    /// filled zone copper. Returns (connected, narrowest raster width across the gap).
    fn trace_spoke(
        &self,
        center: Point,
        dir: (i64, i64),
        pad: &Shape,
        void: &Shape,
        filled: &dyn Fn(usize) -> bool,
    ) -> (bool, Option<Nm>) {
        let Some((mut c, mut r)) = self.cell_of(center) else {
            return (false, None);
        };
        let mut narrowest: Option<Nm> = None;
        while self.inside(c, r) {
            let i = r as usize * self.cols + c as usize;
            let pt = self.center(c as usize, r as usize);
            if !void.contains(pt) {
                return (filled(i), narrowest);
            }
            if !filled(i) {
                return (false, None);
            }
            if !pad.contains(pt) {
                // In the gap: count filled void cells across the spoke.
                let mut n = 1;
                for side in [1, -1] {
                    let (mut cc, mut rr) = (c - side * dir.1, r + side * dir.0);
                    while self.inside(cc, rr) {
                        let j = rr as usize * self.cols + cc as usize;
                        if !filled(j) || !void.contains(self.center(cc as usize, rr as usize)) {
                            break;
                        }
                        n += 1;
                        cc -= side * dir.1;
                        rr += side * dir.0;
                    }
                }
                let w = n * self.pitch;
                narrowest = Some(narrowest.map_or(w, |m| m.min(w)));
            }
            c += dir.0;
            r += dir.1;
        }
        (false, None)
    }
}

/// The raster of `x` before dead islands are removed (`removed_islands` is 0).
fn raster(x: &FillInputs, block: usize) -> ZoneFill {
    let bb = Rect::from_points(&x.outline).unwrap_or(Rect {
        min: Point::default(),
        max: Point::default(),
    });
    let rule = x.rule;
    let pitch = adaptive_fill_pitch(&bb);
    let grid = Grid {
        origin: bb.min,
        pitch,
        cols: (bb.width() / pitch) as usize + 1,
        rows: (bb.height() / pitch) as usize + 1,
        block,
    };
    let n = grid.cols * grid.rows;
    let halo = halo(pitch);
    // `allowed`: inside the zone and board-edge rule, clear of other-net copper.
    let has_board = x.board.len() >= 3;
    let open = |pt: Point| {
        let off = |ring: &Vec<Point>| poly_boundary_dist(pt, ring) < x.edge;
        point_in_polygon(pt, &x.outline)
            && !(has_board && (!point_in_polygon(pt, &x.board) || off(&x.board)))
            && !x.cutouts.iter().any(|h| point_in_polygon(pt, h) || off(h))
            && !x.keepouts.iter().any(|k| point_in_polygon(pt, k))
    };
    // Away from every edge that `open` looks at, one cell speaks for its whole block.
    let uniform = |at: Point, reach: f64| {
        let far = |ring: &Vec<Point>, edge: f64| {
            let d = poly_boundary_dist(at, ring);
            d > reach + SLACK && (d - edge).abs() > reach + SLACK
        };
        far(&x.outline, 0.0)
            && (!has_board || far(&x.board, x.edge))
            && x.cutouts.iter().all(|h| far(h, x.edge))
            && x.keepouts.iter().all(|k| far(k, 0.0))
    };
    let mut allowed = vec![false; n];
    grid.blocks(
        (0, grid.cols),
        (0, grid.rows),
        |middle, reach, cols, rows| {
            let whole = uniform(middle, reach).then(|| open(middle));
            for r in rows {
                for c in cols.clone() {
                    allowed[r * grid.cols + c] = whole.unwrap_or_else(|| open(grid.center(c, r)));
                }
            }
        },
    );
    for b in &x.blocked {
        grid.mark(&b.on_raster(), |i| allowed[i] = false);
    }
    // Thermal reliefs: a void of `gap` around every same-net pad, bridged by spokes.
    // Solid-connect skips the void completely so the pad connects directly to the pour.
    let pads: Vec<(&Own, Point, Shape)> = if rule.mode == ReliefMode::Solid || x.net.is_empty() {
        vec![]
    } else {
        x.own
            .iter()
            .filter(|i| i.kind == ItemKind::Pad && !i.solid)
            .map(|pad| {
                let void = Shape {
                    core: pad.shape.core.clone(),
                    radius: pad.shape.radius + rule.gap as f64 + halo,
                };
                (pad, core_center(&pad.shape.core), void)
            })
            .collect()
    };
    let mut in_void = vec![false; n];
    for (_, _, void) in &pads {
        grid.mark(void, |i| in_void[i] = true);
    }
    let spoke_shape = |center: Point, void: &Shape, dir: (i64, i64)| {
        let vb = void.bbox();
        let rx = match dir.0 {
            1 => vb.max.x - center.x,
            -1 => center.x - vb.min.x,
            _ => 0,
        };
        let ry = match dir.1 {
            1 => vb.max.y - center.y,
            -1 => center.y - vb.min.y,
            _ => 0,
        };
        let reach = rx.max(ry);
        Shape {
            core: Core::Segment(
                center,
                Point::new(center.x + dir.0 * reach, center.y + dir.1 * reach),
            ),
            // Paint every cell the nominal spoke overlaps, so the raster (fabricated) spoke
            // is never narrower than nominal (and less than two pitches wider).
            radius: (rule.spoke_width + pitch) as f64 / 2.0 - 1.0,
        }
    };
    // A spoke squeezed below the minimum track width (fine-pitch neighbours) is dropped, never
    // drawn: the pad keeps its other spokes, or is left for a track or an escape via.
    let min_spoke = x.min_track_width;
    // Try cardinal spokes first; if all 4 cardinal spokes fail for a pad, fall back to
    // 45-degree diagonal spokes (`DIAG_SPOKE_DIRS`).
    let mut use_diag = vec![false; pads.len()];
    let mut active: Vec<Vec<bool>> = vec![vec![true; SPOKE_DIRS.len()]; pads.len()];
    let (filled, reliefs) = loop {
        let mut spoke_mask = vec![false; n];
        for ((_, center, void), (on, &diag)) in pads.iter().zip(active.iter().zip(&use_diag)) {
            let dirs = if diag { &DIAG_SPOKE_DIRS } else { &SPOKE_DIRS };
            for (dir, _) in dirs.iter().zip(on).filter(|(_, on)| **on) {
                grid.mark(&spoke_shape(*center, void, *dir), |i| spoke_mask[i] = true);
            }
        }
        let filled: Vec<bool> = (0..n)
            .map(|i| allowed[i] && (!in_void[i] || spoke_mask[i]))
            .collect();
        let is_filled = |i: usize| filled[i];
        let mut next = active.clone();
        let mut next_diag = use_diag.clone();
        let mut reliefs = Vec::new();
        for (k, (pad, center, void)) in pads.iter().enumerate() {
            let dirs = if use_diag[k] {
                &DIAG_SPOKE_DIRS
            } else {
                &SPOKE_DIRS
            };
            let mut spokes = Vec::new();
            for (d, dir) in dirs.iter().enumerate() {
                let (connected, narrowest) = if active[k][d] {
                    grid.trace_spoke(*center, *dir, &pad.shape, void, &is_filled)
                } else {
                    (false, None)
                };
                let connected = connected && narrowest.is_none_or(|w| w >= min_spoke);
                next[k][d] = connected;
                spokes.push(Spoke {
                    dir: *dir,
                    connected,
                    // No raster cell inside the gap: the junction is as wide as the spoke.
                    width: if connected {
                        narrowest.unwrap_or(rule.spoke_width)
                    } else {
                        0
                    },
                });
            }
            if !use_diag[k]
                && spokes.iter().all(|s| !s.connected)
                && point_in_polygon(*center, &x.outline)
            {
                next_diag[k] = true;
                next[k] = vec![true; DIAG_SPOKE_DIRS.len()];
            }
            if spokes.iter().any(|s| s.connected) || point_in_polygon(*center, &x.outline) {
                reliefs.push(ThermalRelief {
                    footprint_id: pad.object_id.clone(),
                    pad: pad.sub.clone(),
                    center: *center,
                    spokes,
                });
            }
        }
        if next == active && next_diag == use_diag {
            break (filled, reliefs);
        }
        active = next;
        use_diag = next_diag;
    };
    let mut cells: Vec<u32> = filled
        .iter()
        .map(|&f| if f { u32::MAX } else { 0 })
        .collect();
    let cols = grid.cols;
    let rows = grid.rows;
    drop_slivers(&mut cells, cols, rows, x.min_track_width, pitch);
    // Label islands (4-connectivity flood fill).
    let mut islands = 0u32;
    let mut stack = Vec::new();
    for start in 0..cells.len() {
        if cells[start] != u32::MAX {
            continue;
        }
        islands += 1;
        cells[start] = islands;
        stack.push(start);
        while let Some(i) = stack.pop() {
            let (r, c) = (i / cols, i % cols);
            let mut push = |j: usize| {
                if cells[j] == u32::MAX {
                    cells[j] = islands;
                    stack.push(j);
                }
            };
            if c > 0 {
                push(i - 1);
            }
            if c + 1 < cols {
                push(i + 1);
            }
            if r > 0 {
                push(i - cols);
            }
            if r + 1 < rows {
                push(i + cols);
            }
        }
    }
    ZoneFill {
        zone_id: x.zone_id.clone(),
        layer: x.layer,
        net: x.net.clone(),
        origin: bb.min,
        pitch,
        cols,
        rows,
        cells,
        islands,
        removed_islands: 0,
        reliefs,
        pieces: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Deciding blocks of cells at once gives the raster that deciding each cell gives.
    #[test]
    fn a_fill_in_blocks_is_the_fill_cell_by_cell() {
        let ring = |c: &[(f64, f64)]| c.iter().map(|&(x, y)| Point::mm(x, y)).collect::<Vec<_>>();
        let mut seed = 7u64;
        let mut next = |limit: f64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005) ^ 0x5bd1_e995;
            (seed >> 40) as f64 / (1u64 << 24) as f64 * limit
        };
        for round in 0..6 {
            let mut shape = |round: usize| {
                let a = Point::mm(next(30.0) - 2.0, next(24.0) - 2.0);
                let b = Point::new(a.x + next(6e6) as Nm, a.y + next(6e6) as Nm);
                let core = match round % 2 {
                    0 => Core::Segment(a, b),
                    _ => Core::Polygon(vec![a, Point::new(b.x, a.y), b, Point::new(a.x, b.y)]),
                };
                let radius = next(900_000.0);
                Shape { core, radius }
            };
            let blocked = (0..25).map(|k| Blocked {
                shape: shape(k),
                halo: 71_000.0,
            });
            let blocked: Vec<Blocked> = blocked.collect();
            let own = (0..8).map(|k| Own {
                kind: ItemKind::Pad,
                solid: k == 0,
                object_id: format!("fp_{k}"),
                sub: "1".into(),
                shape: shape(k),
            });
            let x = FillInputs {
                zone_id: "z".into(),
                finished: false,
                layer: CopperLayer::Top,
                net: "GND".into(),
                outline: ring(&[(0.0, 0.0), (27.0, 1.0), (24.0, 19.0), (9.0, 12.0)]),
                rule: ReliefRule {
                    gap: 250_000,
                    spoke_width: 300_000,
                    mode: [ReliefMode::Thermal, ReliefMode::Solid][round / 5],
                },
                min_track_width: 150_000,
                board: ring(&[(0.5, 0.5), (25.0, 0.5), (25.0, 20.0), (0.5, 20.0)]),
                edge: 300_000.0,
                cutouts: vec![ring(&[(15.0, 5.0), (18.0, 5.0), (16.0, 9.0)])],
                keepouts: vec![ring(&[(3.0, 3.0), (7.0, 3.5), (6.0, 6.0)])],
                own: own.collect(),
                blocked,
            };
            let quick = raster(&x, BLOCK);
            assert!(quick.cells.iter().any(|&c| c > 0));
            assert!(quick == raster(&x, 1), "round {round}");
        }
    }
}
