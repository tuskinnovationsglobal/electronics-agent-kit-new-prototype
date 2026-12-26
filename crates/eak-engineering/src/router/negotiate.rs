//! Negotiated-congestion routing of every net that is not a coupled pair (ADR-0080).
//!
//! PathFinder style: in the first passes nets may cross each other at a low price. After each
//! pass the nets that still conflict are ripped up and routed again, the price of sharing copper
//! rises and the places that were fought over keep a history cost, until nothing conflicts. What
//! still conflicts at the end is routed once more with other routes as hard obstacles, so the
//! result never contains a conflict; a connection that then finds no path stays open, with the
//! reason.
//!
//! The grid is exact, not inflated by a safety margin. Nets with the same width, via and spacing
//! rules share a [`Profile`]; for each profile a cell is closed when a track (or via) centred on
//! it breaks a rule. A point at distance `sqrt(r^2 + (pitch/2)^2)` from an obstacle at both ends
//! of a grid step keeps the step itself at least `r` away, and a diagonal step needs both corner
//! cells free, so a path over open cells keeps every spacing rule. Pads whose centre is off the
//! grid are left through short straight stubs checked with exact geometry ([`Port`]).
//!
//! Every net grows as a tree: a connection may start or end anywhere on copper of the net that
//! is already joined. A net with a pour (usually a plane) joins its pads to it with a via.
//! Everything is ordered by geometry and net name, never by object id, and the work limit counts
//! grid steps, not seconds, so the same board always gives the same copper.

use super::*;
use crate::copper::{core_center, ZoneFill};

mod pair;
pub(super) use pair::couple;

const CLOSED: u16 = u16::MAX;
const NONE: u32 = u32::MAX;
/// A straight grid step costs 10, a diagonal one 14.
const STEP: u32 = 10;
const DIAGONAL: u32 = 14;
/// Grid directions, counter-clockwise, so the turn between two is their index difference.
const DIRS: [(i64, i64); 8] = [
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
    (0, -1),
    (1, -1),
];
const DIR_NONE: u8 = 8;
const DIR_VIA: u8 = 9;
/// Side of a history tile. History on single cells would only push a route one cell aside.
const TILE_NM: Nm = 400_000;
/// Price of crossing another route, per 0.1 mm of its width, in the first pass, and its growth.
const PRESSURE_START: f64 = 4.0;
const PRESSURE_GROWTH: f64 = 1.7;
const PRESSURE_MAX: f64 = 1_500.0;
const HISTORY_STEP: u16 = 5;
const HISTORY_MAX: u16 = 400;
/// Extra price of a via inside an SMD pad of its own net, as track length.
const VIA_IN_PAD_NM: f64 = 3_000_000.0;
/// A pad stub that crosses another route is priced like this many cells of it.
const STUB_CELLS: u32 = 8;
/// Conflicting routes one recovery step may rip up.
const MAX_VICTIMS: usize = 10;
/// A pad whose open surroundings are smaller than a square of this side counts as closed in.
const POCKET_NM: Nm = 2_000_000;
const RECOVERY_ROUNDS: usize = 12;
const CLEANUP_ROUNDS: usize = 2;

/// Spacing between nets, by group of nets with the same rules (class, voltage, domain, pair rules).
/// Group 0 is copper without a net.
pub(super) struct Rules {
    group: BTreeMap<String, usize>,
    groups: usize,
    /// `[outer, inner][a * groups + b]`, DRC-002 without the clearance matrix.
    need: [Vec<f64>; 2],
}

impl Rules {
    pub(super) fn new<'n>(p: &Project, nets: impl Iterator<Item = &'n String>) -> Rules {
        let c = &p.constraints;
        type Key = (String, Nm, Option<u64>, Option<String>, String);
        let key = |net: &str| -> Key {
            let class = c.class_for(net);
            let in_pair_rule = c
                .net_pair_rules
                .iter()
                .any(|r| r.net_a == net || r.net_b == net);
            // So does a pair gap below the class clearance.
            let mut pairs = c.diff_pairs.iter().filter(|d| d.has(net));
            let close_pair = pairs.any(|d| d.gap.is_some_and(|g| g < class.clearance));
            (
                class.name.clone(),
                class.clearance,
                crate::power::net_voltage(c, net).map(|v| v.to_bits()),
                c.isolation_domain(net).map(|d| d.name.clone()),
                if in_pair_rule || close_pair {
                    net.to_string()
                } else {
                    String::new()
                },
            )
        };
        let mut reps: Vec<String> = vec![String::new()];
        let mut index: BTreeMap<Key, usize> = BTreeMap::new();
        let mut group: BTreeMap<String, usize> = BTreeMap::new();
        group.insert(String::new(), 0);
        for net in nets.filter(|n| !n.is_empty()) {
            let g = *index.entry(key(net)).or_insert_with(|| {
                reps.push(net.clone());
                reps.len() - 1
            });
            group.insert(net.clone(), g);
        }
        let table = |layer: CopperLayer| -> Vec<f64> {
            reps.iter()
                .flat_map(|a| reps.iter().map(move |b| (a, b)))
                .map(|(a, b)| clearance::required(c, a, b, layer))
                .collect()
        };
        Rules {
            groups: reps.len(),
            need: [table(CopperLayer::Top), table(CopperLayer::Inner(1))],
            group,
        }
    }

    /// The largest spacing any two nets need.
    pub(super) fn largest(&self) -> f64 {
        self.need.iter().flatten().copied().fold(0.0, f64::max)
    }

    fn of(&self, net: &str) -> usize {
        self.group.get(net).copied().unwrap_or(0)
    }

    fn gap(
        &self,
        c: &Constraints,
        inner: bool,
        (a, ca): (usize, ObjectClass),
        (b, cb): (usize, ObjectClass),
    ) -> f64 {
        let need = self.need[usize::from(inner)][a * self.groups + b];
        if c.clearance_matrix.is_empty() {
            return need;
        }
        c.matrix_cell(ca, cb).map_or(need, |m| need.max(m as f64))
    }
}

/// Nets that take the same space: same widths, vias and spacing group.
#[derive(Debug, Clone, PartialEq)]
struct Profile {
    group: usize,
    /// Track width per stack-up plane.
    widths: Vec<Nm>,
    /// Narrower track that may leave an outer pad the full width does not fit out of (0: none).
    neck: Nm,
    /// Vias this profile may use: the through via first, then the allowed spans.
    spans: Vec<SpanRule>,
}

/// The search grid.
#[derive(Debug, Clone, Copy)]
struct Field {
    origin: Point,
    pitch: Nm,
    cols: usize,
    rows: usize,
}

impl Field {
    /// The grid with a point at `origin` (inside `bb`, near its lower corner) that covers `bb`.
    fn covering(bb: &Rect, origin: Point, pitch: Nm) -> Field {
        Field {
            origin,
            pitch,
            cols: ((bb.max.x - origin.x).max(0) / pitch) as usize + 1,
            rows: ((bb.max.y - origin.y).max(0) / pitch) as usize + 1,
        }
    }

    fn center(&self, i: usize) -> Point {
        Point::new(
            self.origin.x + (i % self.cols) as Nm * self.pitch,
            self.origin.y + (i / self.cols) as Nm * self.pitch,
        )
    }

    fn nearest(&self, p: Point) -> Option<usize> {
        let half = self.pitch / 2;
        let c = (p.x - self.origin.x + half).div_euclid(self.pitch);
        let r = (p.y - self.origin.y + half).div_euclid(self.pitch);
        let inside = c >= 0 && r >= 0 && c < self.cols as Nm && r < self.rows as Nm;
        inside.then(|| r as usize * self.cols + c as usize)
    }

    /// Every cell whose centre is within `radius` of `core` (inside it, for a polygon).
    fn cells(&self, core: &Core, radius: f64, mut f: impl FnMut(usize)) {
        let shape = Shape {
            core: core.clone(),
            radius: radius.max(0.0),
        };
        let bb = shape.bbox();
        let lo = |v: Nm, o: Nm| (v - o).div_euclid(self.pitch).max(0) as usize;
        let hi = |v: Nm, o: Nm, n: usize| {
            (v - o)
                .div_euclid(self.pitch)
                .saturating_add(2)
                .clamp(0, n as Nm) as usize
        };
        let (c0, c1) = (
            lo(bb.min.x, self.origin.x),
            hi(bb.max.x, self.origin.x, self.cols),
        );
        let (r0, r1) = (
            lo(bb.min.y, self.origin.y),
            hi(bb.max.y, self.origin.y, self.rows),
        );
        for r in r0..r1 {
            let y = self.origin.y + r as Nm * self.pitch;
            let (mut a, mut b) = (c0, c1);
            if let Core::Segment(p, q) = core {
                let Some((x0, x1)) = reach_in_row(*p, *q, y as f64, shape.radius) else {
                    continue;
                };
                a = a.max(lo(x0, self.origin.x));
                b = b.min(hi(x1, self.origin.x, self.cols));
            }
            for c in a..b {
                let i = r * self.cols + c;
                if shape.contains(self.center(i)) {
                    f(i);
                }
            }
        }
    }
}

/// Bounds in x of the points within `radius` of segment `p`-`q` at height `y`: outside them
/// nothing of the grown segment can lie.
fn reach_in_row(p: Point, q: Point, y: f64, radius: f64) -> Option<(Nm, Nm)> {
    let (px, py, qx, qy) = (p.x as f64, p.y as f64, q.x as f64, q.y as f64);
    let (t0, t1) = if p.y == q.y {
        if (py - y).abs() > radius {
            return None;
        }
        (0.0, 1.0)
    } else {
        let a = (y - radius - py) / (qy - py);
        let b = (y + radius - py) / (qy - py);
        (a.min(b).max(0.0), a.max(b).min(1.0))
    };
    if t0 > t1 {
        return None;
    }
    let (x0, x1) = (px + t0 * (qx - px), px + t1 * (qx - px));
    Some((
        (x0.min(x1) - radius).floor() as Nm,
        (x0.max(x1) + radius).ceil() as Nm,
    ))
}

fn claim(cell: &mut u16, id: u16) {
    *cell = if *cell == 0 || *cell == id {
        id
    } else {
        CLOSED
    };
}

fn open_for(cell: u16, id: u16) -> bool {
    cell == 0 || cell == id
}

/// Obstacles as one profile sees them.
#[derive(Default)]
struct Maps {
    /// Per routing slot: 0 = open, a net id = open for that net only, `CLOSED`.
    track: Vec<Vec<u16>>,
    /// The same for a via, per via span of the profile.
    via: Vec<Vec<u16>>,
    /// How much copper of the routes of this run closes the cell for a track / a via.
    routes: Vec<Vec<u16>>,
    routes_via: Vec<Vec<u16>>,
}

/// Which fixed obstacles go into a map (some are left out to explain a failure).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Parts {
    copper: bool,
    keepouts: bool,
    /// Tracks and vias, also those placed earlier in this run; only with `copper`.
    tracks: bool,
}

const ALL_PARTS: Parts = Parts {
    copper: true,
    keepouts: true,
    tracks: true,
};
const NO_TRACKS: Parts = Parts {
    copper: true,
    keepouts: true,
    tracks: false,
};

/// Maps with some obstacles left out, by profile.
type OtherMaps = BTreeMap<(usize, Parts), Maps>;

/// Copper of a net that was there before this run (or that the pair router placed).
struct Piece {
    plane: usize,
    shape: Shape,
    pad: bool,
}

/// Pieces and pour islands of one net that are already joined.
struct Group {
    pieces: Vec<usize>,
    pads: Vec<Point>,
    /// (index into `Router::fills`, island).
    islands: Vec<(usize, u32)>,
}

/// A grid state where a route may meet a piece of copper, and how it gets there.
#[derive(Clone)]
struct Port {
    state: u32,
    cost: u32,
    /// Off-grid stub: from the pad centre to (not including) the grid point.
    stub: Vec<Point>,
    /// The stub is as narrow as `Profile::neck`.
    neck: bool,
}

/// A port of a cluster: piece and index of its port, or `NONE` for a point of an earlier leg.
#[derive(Clone, Copy)]
struct PortRef {
    state: u32,
    cost: u32,
    piece: u32,
    index: u32,
}

/// One routed connection of a net.
#[derive(Clone, Default)]
struct Leg {
    /// Group the leg started from.
    group: usize,
    segs: Vec<(usize, Point, Point)>,
    /// Tracks as narrow as `Profile::neck`.
    necks: Vec<(usize, Point, Point)>,
    /// Via point and index into the profile's spans.
    vias: Vec<(Point, usize)>,
    /// Grid states later connections of the net may start from or end at.
    states: Vec<u32>,
}

impl Leg {
    fn necks_as(&self, width: Nm) -> Vec<(usize, Point, Point, Nm)> {
        let necks = self.necks.iter();
        necks.map(|&(l, a, b)| (l, a, b, width)).collect()
    }
}

/// The off-grid points of a port, and whether the way over them is a neck.
type Stub = (Vec<Point>, bool);

/// One track or via, for exact conflict checks and for the maps.
#[derive(Clone)]
struct Prim {
    via: bool,
    lo: usize,
    hi: usize,
    a: Point,
    b: Point,
    half: f64,
    /// Drill radius (vias).
    drill: f64,
    bb: Rect,
}

/// The routes of one net.
#[derive(Clone, Default)]
struct Route {
    legs: Vec<Leg>,
    prims: Vec<Prim>,
    bb: Option<Rect>,
    /// Edges (`Job::edges`) that found no path.
    open: Vec<usize>,
    /// Track length plus vias, in step cost.
    cost: f64,
}

struct Job {
    net: String,
    id: u16,
    profile: usize,
    groups: Vec<Group>,
    /// Connections to make: a spanning tree over the groups with pads, shortest first.
    edges: Vec<(usize, usize, Point, Point)>,
    /// Edges fixed copper alone closes: never tried again.
    dead: Vec<bool>,
    /// Edges whose last search ran out of budget.
    starved: Vec<bool>,
    priority: u32,
    length: f64,
    route: Route,
}

#[derive(Clone, Copy)]
struct Mode {
    /// Price of another route's copper, per cell.
    pressure: u32,
    /// Other routes are obstacles, not a price.
    hard: bool,
    history: bool,
}

const HARD: Mode = Mode {
    pressure: 0,
    hard: true,
    history: false,
};

struct Scratch {
    g: Vec<u32>,
    parent: Vec<u32>,
    /// Cell of the last via on the way to the state.
    last_via: Vec<u32>,
    dir: Vec<u8>,
    seen: Vec<u32>,
    done: Vec<u32>,
    goal: Vec<u32>,
    goal_cost: Vec<u32>,
    epoch: u32,
    /// The last search left out a via because of another via of its net.
    own_hole: bool,
}

impl Scratch {
    fn new(n: usize) -> Scratch {
        Scratch {
            g: vec![0; n],
            parent: vec![0; n],
            last_via: vec![0; n],
            dir: vec![0; n],
            seen: vec![0; n],
            done: vec![0; n],
            goal: vec![0; n],
            goal_cost: vec![0; n],
            epoch: 0,
            own_hole: false,
        }
    }
}

/// What the search reads besides the maps.
struct World {
    field: Field,
    /// Cells per plane.
    n: usize,
    /// Stack-up plane of each routing slot.
    slots: Vec<usize>,
    /// Extra cost of a horizontal / vertical step per slot (preferred directions).
    lean: Vec<(u32, u32)>,
    /// Index of the first history tile of each grid row; a column adds `tile_col`.
    tile_row: Vec<u32>,
    tile_col: Vec<u32>,
    /// Most boxes the distance estimate puts around the goals of a search.
    boxes: usize,
    history: Vec<Vec<u16>>,
    /// Cells too near a via of the net being routed for another drill (`== serial`).
    own_drill: Vec<u32>,
    serial: u32,
    in_smd_pad: Vec<bool>,
    via_cost: u32,
    via_in_pad: u32,
    turn: [u32; 5],
    /// Squared least distance in cells between two vias of one route.
    via_apart: f64,
    clock: Clock,
}

impl World {
    fn new(env: &Env, field: Field, slots: Vec<usize>, drill: f64) -> World {
        let pitch = field.pitch;
        let n = field.cols * field.rows;
        let units = |nm: f64| (nm * f64::from(STEP) / pitch as f64).round() as u32;
        let mut in_smd_pad = vec![false; n];
        let smd = env.geo.copper.iter().zip(env.classes);
        for (it, _) in smd.filter(|(_, k)| **k == ObjectClass::SmdPad) {
            field.cells(&it.shape.core, it.shape.radius, |i| in_smd_pad[i] = true);
        }
        let tile = (TILE_NM / pitch).max(1) as usize;
        let tile_cols = field.cols.div_ceil(tile);
        let tiles = tile_cols * field.rows.div_ceil(tile);
        let lean = slots
            .iter()
            .enumerate()
            .map(|(k, &l)| {
                // The cost of leaving the preferred direction: small on two layers, where every
                // layer has to carry both, larger where there are layers to choose from.
                let price = if slots.len() > 2 { STEP * 3 / 10 } else { 1 };
                let asked = env.opts.directions.iter();
                let asked = asked.rev().find(|d| d.layer == env.layers[l]);
                match asked
                    .map(|d| d.direction)
                    .unwrap_or(match (slots.len(), k % 2) {
                        (1, _) => Direction::Any,
                        (_, 0) => Direction::Horizontal,
                        _ => Direction::Vertical,
                    }) {
                    Direction::Any => (0, 0),
                    Direction::Horizontal => (0, price),
                    Direction::Vertical => (price, 0),
                }
            })
            .collect();
        World {
            field,
            n,
            lean,
            tile_row: (0..field.rows)
                .map(|r| (r / tile * tile_cols) as u32)
                .collect(),
            tile_col: (0..field.cols).map(|c| (c / tile) as u32).collect(),
            boxes: MAX_BOXES,
            history: vec![vec![0; tiles]; slots.len()],
            own_drill: vec![0; n],
            serial: 0,
            in_smd_pad,
            // `via_cost` is given in tenths of a 0.25 mm step.
            via_cost: units(env.opts.via_cost as f64 * 25_000.0),
            via_in_pad: units(VIA_IN_PAD_NM),
            turn: [0, units(60_000.0), units(150_000.0), units(600_000.0), 0],
            via_apart: ((env.hole_min + drill) / pitch as f64).powi(2),
            clock: env.opts.clock.clone(),
            slots,
        }
    }

    fn tile_of(&self, c: usize, r: usize) -> usize {
        (self.tile_row[r] + self.tile_col[c]) as usize
    }
}

struct PourGoal<'f> {
    plane: usize,
    fill: &'f ZoneFill,
    /// By island number: a route may land there.
    wanted: Vec<bool>,
}

impl PourGoal<'_> {
    fn island_at(&self, p: Point) -> Option<u32> {
        let f = self.fill;
        let c = (p.x - f.origin.x).div_euclid(f.pitch);
        let r = (p.y - f.origin.y).div_euclid(f.pitch);
        if c < 0 || r < 0 || c >= f.cols as Nm || r >= f.rows as Nm {
            return None;
        }
        let k = f.cells[r as usize * f.cols + c as usize];
        self.wanted.get(k as usize).is_some_and(|w| *w).then_some(k)
    }
}

struct Query<'q> {
    id: u16,
    maps: &'q Maps,
    spans: &'q [SpanRule],
    from: &'q [PortRef],
    to: &'q [PortRef],
    pours: &'q [PourGoal<'q>],
    mode: Mode,
    limit: u64,
}

struct Found {
    states: Vec<u32>,
    /// Span of each layer change along `states`.
    vias: Vec<usize>,
    /// The route ends with this via on a pour.
    landing: Option<Landing>,
}

enum End {
    Found(Found),
    NoPath,
    Budget,
}

/// The cheapest via of the net at cell `i` that joins planes `a` and `b`: (span, cost).
fn via_at(w: &World, q: &Query, i: usize, a: usize, b: usize) -> Option<(usize, u32)> {
    let (lo, hi) = (a.min(b), a.max(b));
    let mut best: Option<(usize, u32)> = None;
    for (k, s) in q.spans.iter().enumerate() {
        if s.lo > lo || s.hi < hi || !open_for(q.maps.via[k][i], q.id) {
            continue;
        }
        let others = u32::from(q.maps.routes_via[k][i]);
        if others > 0 && q.mode.hard {
            continue;
        }
        // A blind or buried via is an extra drill step in fabrication: a little dearer.
        let mut cost = w.via_cost + if k > 0 { w.via_cost / 4 } else { 0 };
        cost = cost.saturating_add(others.saturating_mul(q.mode.pressure).saturating_mul(6));
        if w.in_smd_pad[i] {
            cost = cost.saturating_add(w.via_in_pad);
        }
        if best.is_none_or(|(_, c)| cost < c) {
            best = Some((k, cost));
        }
    }
    best
}

/// Where a route lands on a pour: (span, index into `Query::pours`, island).
type Landing = (usize, usize, u32);

/// Columns and rows some goals of a search lie in.
struct GoalBox {
    c0: usize,
    c1: usize,
    r0: usize,
    r1: usize,
}

const MAX_BOXES: usize = 8;

/// Farthest a pad's own via to the plane may be before a track to the next pad is as good.
const OWN_VIA_NM: Nm = 1_500_000;

/// A few boxes around the goal cells. One box around a net's scattered pads would say nothing
/// about the distance left inside it, and the search would flood the whole box.
fn goal_boxes(
    cells: impl Iterator<Item = usize> + Clone,
    cols: usize,
    most: usize,
) -> Vec<GoalBox> {
    let mut size = 32;
    loop {
        let mut boxes: BTreeMap<(usize, usize), GoalBox> = BTreeMap::new();
        for i in cells.clone() {
            let (c, r) = (i % cols, i / cols);
            let b = boxes.entry((c / size, r / size)).or_insert(GoalBox {
                c0: c,
                c1: c,
                r0: r,
                r1: r,
            });
            b.c0 = b.c0.min(c);
            b.c1 = b.c1.max(c);
            b.r0 = b.r0.min(r);
            b.r1 = b.r1.max(r);
        }
        if boxes.len() <= most {
            return boxes.into_values().collect();
        }
        size *= 2;
    }
}

/// Steps of a search between two looks at the clock.
const CLOCK_STEPS: u64 = 1_024;

/// A* from any of `from` to any of `to` or onto a pour. Returns the end and the steps taken.
fn search(w: &World, q: &Query, s: &mut Scratch) -> (End, u64) {
    let n = w.n;
    let (cols, rows) = (w.field.cols, w.field.rows);
    let mut heap: BinaryHeap<Reverse<(u32, u32, u32)>> = BinaryHeap::new();
    s.epoch += 1;
    s.own_hole = false;
    let epoch = s.epoch;
    for p in q.to {
        let st = p.state as usize;
        if s.goal[st] != epoch || p.cost < s.goal_cost[st] {
            s.goal[st] = epoch;
            s.goal_cost[st] = p.cost;
        }
    }
    let guided = q.pours.is_empty() && !q.to.is_empty();
    let boxes = if guided {
        goal_boxes(q.to.iter().map(|p| p.state as usize % n), cols, w.boxes)
    } else {
        vec![]
    };
    let h = |c: usize, r: usize| -> u32 {
        if !guided {
            return 0;
        }
        let to_box = |b: &GoalBox| {
            let dx = b.c0.saturating_sub(c).max(c.saturating_sub(b.c1)) as u32;
            let dy = b.r0.saturating_sub(r).max(r.saturating_sub(b.r1)) as u32;
            let (mn, mx) = (dx.min(dy), dx.max(dy));
            mn * DIAGONAL + (mx - mn) * STEP
        };
        boxes.iter().map(to_box).min().unwrap_or(0)
    };
    for p in q.from {
        let st = p.state as usize;
        if s.seen[st] != epoch || p.cost < s.g[st] {
            s.seen[st] = epoch;
            s.g[st] = p.cost;
            s.parent[st] = NONE;
            s.last_via[st] = NONE;
            s.dir[st] = DIR_NONE;
            let f = p.cost.saturating_add(h(st % n % cols, st % n / cols));
            heap.push(Reverse((f, NONE - p.cost, p.state)));
        }
    }
    // Best end so far: total cost, state, landing.
    let mut best: Option<(u32, u32, Option<Landing>)> = None;
    let mut steps = 0u64;
    let has_vias = !q.spans.is_empty() && (w.slots.len() > 1 || !q.pours.is_empty());
    while let Some(Reverse((f, _, state))) = heap.pop() {
        if best.is_some_and(|b| b.0 <= f) {
            break;
        }
        let st = state as usize;
        if s.done[st] == epoch {
            continue;
        }
        s.done[st] = epoch;
        steps += 1;
        if steps > q.limit || (steps.is_multiple_of(CLOCK_STEPS) && w.clock.over()) {
            return (End::Budget, steps);
        }
        let (slot, i) = (st / n, st % n);
        let (c, r) = (i % cols, i / cols);
        let g = s.g[st];
        if s.goal[st] == epoch {
            let total = g.saturating_add(s.goal_cost[st]);
            if best.is_none_or(|b| total < b.0) {
                best = Some((total, state, None));
            }
        }
        let came = s.dir[st];
        let (fixed, routes) = (&q.maps.track[slot], &q.maps.routes[slot]);
        let history = &w.history[slot];
        for (d, (dc, dr)) in DIRS.iter().enumerate() {
            let turn = if came < 8 {
                let k = (d as i32 - i32::from(came)).unsigned_abs() as usize;
                k.min(8 - k)
            } else {
                0
            };
            if turn == 4 {
                continue;
            }
            let (nc, nr) = (c as i64 + dc, r as i64 + dr);
            if nc < 0 || nr < 0 || nc >= cols as i64 || nr >= rows as i64 {
                continue;
            }
            let (nc, nr) = (nc as usize, nr as usize);
            let ni = nr * cols + nc;
            if !open_for(fixed[ni], q.id) {
                continue;
            }
            let ns = slot * n + ni;
            if s.done[ns] == epoch {
                continue;
            }
            let mut others = routes[ni];
            let lean = w.lean[slot];
            let mut cost = if d % 2 == 1 {
                let (x, y) = (r * cols + nc, nr * cols + c);
                if !open_for(fixed[x], q.id) || !open_for(fixed[y], q.id) {
                    continue;
                }
                others = others.max(routes[x]).max(routes[y]);
                DIAGONAL + (lean.0 + lean.1) / 2
            } else if d % 4 == 0 {
                STEP + lean.0
            } else {
                STEP + lean.1
            };
            if others > 0 {
                if q.mode.hard {
                    continue;
                }
                cost = cost.saturating_add(u32::from(others).saturating_mul(q.mode.pressure));
            }
            if q.mode.history {
                cost += u32::from(history[w.tile_of(nc, nr)]);
            }
            let ng = g.saturating_add(cost + w.turn[turn]);
            if s.seen[ns] != epoch || ng < s.g[ns] {
                s.seen[ns] = epoch;
                s.g[ns] = ng;
                s.parent[ns] = state;
                s.last_via[ns] = s.last_via[st];
                s.dir[ns] = d as u8;
                heap.push(Reverse((
                    ng.saturating_add(h(nc, nr)),
                    NONE - ng,
                    ns as u32,
                )));
            }
        }
        // Layer change, or a via onto a pour.
        s.own_hole |= has_vias && w.own_drill[i] == w.serial;
        if !has_vias || came == DIR_VIA || w.own_drill[i] == w.serial {
            continue;
        }
        let lv = s.last_via[st];
        if lv != NONE {
            let (vc, vr) = (lv as usize % cols, lv as usize / cols);
            let (dx, dy) = (vc as f64 - c as f64, vr as f64 - r as f64);
            if dx * dx + dy * dy < w.via_apart {
                continue;
            }
        }
        let plane = w.slots[slot];
        for (other, &to) in w.slots.iter().enumerate() {
            let ns = other * n + i;
            // The track goes on from here on the other layer, so the point must be open there too.
            let shut = !open_for(q.maps.track[other][i], q.id)
                || (q.mode.hard && q.maps.routes[other][i] > 0);
            if other == slot || s.done[ns] == epoch || shut {
                continue;
            }
            let Some((_, cost)) = via_at(w, q, i, plane, to) else {
                continue;
            };
            let ng = g.saturating_add(cost);
            if s.seen[ns] != epoch || ng < s.g[ns] {
                s.seen[ns] = epoch;
                s.g[ns] = ng;
                s.parent[ns] = state;
                s.last_via[ns] = i as u32;
                s.dir[ns] = DIR_VIA;
                heap.push(Reverse((ng.saturating_add(h(c, r)), NONE - ng, ns as u32)));
            }
        }
        for (k, pour) in q.pours.iter().enumerate() {
            let Some(island) = pour.island_at(w.field.center(i)) else {
                continue;
            };
            if let Some((span, cost)) = via_at(w, q, i, plane, pour.plane) {
                let total = g.saturating_add(cost);
                if best.is_none_or(|b| total < b.0) {
                    best = Some((total, state, Some((span, k, island))));
                }
            }
        }
    }
    let Some((_, end, landing)) = best else {
        return (End::NoPath, steps);
    };
    let mut states = vec![end];
    let mut cur = end;
    while s.parent[cur as usize] != NONE {
        cur = s.parent[cur as usize];
        states.push(cur);
    }
    states.reverse();
    let vias = states
        .windows(2)
        .filter(|p| p[0] as usize / n != p[1] as usize / n)
        .filter_map(|p| {
            let (a, b) = (p[0] as usize, p[1] as usize);
            via_at(w, q, a % n, w.slots[a / n], w.slots[b / n]).map(|v| v.0)
        })
        .collect();
    let found = Found {
        states,
        vias,
        landing,
    };
    (End::Found(found), steps)
}

/// A connection the run left open.
pub(super) struct Open {
    pub net: String,
    pub failure: RouteFailure,
}

pub(super) struct Outcome {
    pub placed: Vec<Placed>,
    pub open: Vec<Open>,
    pub passes: Vec<PassSummary>,
    pub ripups: usize,
    pub stagnated: bool,
    pub pitch: Nm,
    /// The work limit ended the negotiation early.
    pub exhausted: bool,
}

struct Router<'a> {
    env: &'a Env<'a>,
    fixed: &'a [Placed],
    world: World,
    slot_of: Vec<Option<usize>>,
    profiles: Vec<Profile>,
    maps: Vec<Maps>,
    fills: Vec<(usize, ZoneFill)>,
    pieces: Vec<Piece>,
    ports: Vec<Option<Vec<Port>>>,
    jobs: Vec<Job>,
    scratch: Scratch,
    work: u64,
    budget: u64,
    ripups: usize,
}

/// The finest pitch whose grid stays searchable: 0.05 mm on small boards, 0.1 mm on most.
fn auto_pitch(bb: &Rect, slots: usize) -> Nm {
    let states = |p: Nm| (bb.width() / p + 1) * (bb.height() / p + 1) * slots.max(1) as Nm;
    if states(50_000) <= FINE_STATES {
        50_000
    } else if states(100_000) <= COARSE_STATES {
        100_000
    } else if states(200_000) <= COARSE_STATES {
        200_000
    } else {
        250_000
    }
}
const FINE_STATES: Nm = 1_500_000;
/// Pitch tried first where `auto_pitch` picks a finer one.
const QUICK_PITCH: Nm = 100_000;
const COARSE_STATES: Nm = 16_000_000;

/// Grid offset (0..pitch) that puts the most pad centres on grid lines of one axis.
fn best_phase(coords: impl Iterator<Item = Nm>, start: Nm, pitch: Nm) -> Nm {
    let mut count: BTreeMap<Nm, usize> = BTreeMap::new();
    for x in coords {
        *count.entry((x - start).rem_euclid(pitch)).or_insert(0) += 1;
    }
    count
        .into_iter()
        .max_by_key(|&(phase, k)| (k, Reverse(phase)))
        .map_or(0, |x| x.0)
}

/// A finished negotiation whose routes are not cleaned up yet.
pub(super) struct Pending<'a> {
    router: Router<'a>,
    passes: Vec<PassSummary>,
    stagnated: bool,
}

/// Route `nets` (each with at least one open connection) around the fixed copper and `fixed`.
pub(super) fn start<'a>(env: &'a Env<'a>, nets: &[String], fixed: &'a [Placed]) -> Pending<'a> {
    let board = Rect::from_points(&env.geo.outline).unwrap_or(Rect {
        min: Point::default(),
        max: Point::default(),
    });
    let board = scope::field_box(board, env.region);
    if let Some(pitch) = env.opts.grid {
        return start_at(env, nets, fixed, pitch, MAX_BOXES);
    }
    let pitch = auto_pitch(&board, env.routable.len());
    if pitch < QUICK_PITCH {
        // Most small boards do not need the finest grid, which has four times the points.
        let quick = start_at(env, nets, fixed, QUICK_PITCH, MAX_BOXES);
        if quick.open() == 0 || env.opts.late() {
            return quick;
        }
        // A second opinion: one box is slower, but takes other routes among equally long ones.
        let fine = start_at(env, nets, fixed, pitch, 1);
        return if quick.open() < fine.open() {
            quick
        } else {
            fine
        };
    }
    start_at(env, nets, fixed, pitch, MAX_BOXES)
}

fn start_at<'a>(
    env: &'a Env<'a>,
    nets: &[String],
    fixed: &'a [Placed],
    pitch: Nm,
    boxes: usize,
) -> Pending<'a> {
    let mut router = Router::new(env, nets, fixed, pitch);
    router.world.boxes = boxes;
    let (passes, stagnated) = router.negotiate();
    router.settle();
    router.recover();
    Pending {
        router,
        passes,
        stagnated,
    }
}

impl Pending<'_> {
    /// Connections still open.
    pub(super) fn open(&self) -> usize {
        let jobs = self.router.jobs.iter();
        jobs.map(|j| j.route.open.len()).sum()
    }

    pub(super) fn finish(mut self) -> Outcome {
        self.router.clean_up();
        self.router.finish(self.passes, self.stagnated)
    }
}

pub(super) struct Diagnosed {
    pub outcomes: Vec<NetOutcome>,
    /// Nets there was no time for.
    pub not_evaluated: Vec<String>,
    pub pitch: Nm,
}

/// Each of `nets` tried alone against the copper on the board: nothing is placed.
pub(super) fn diagnose(env: &Env, nets: &[String]) -> Diagnosed {
    let board = Rect::from_points(&env.geo.outline).unwrap_or(Rect {
        min: Point::default(),
        max: Point::default(),
    });
    let board = scope::field_box(board, env.region);
    let pitch = auto_pitch(&board, env.routable.len());
    let pitch = env.opts.grid.unwrap_or(pitch.max(QUICK_PITCH));
    let mut router = Router::new(env, nets, &[], pitch);
    let mut out = Diagnosed {
        outcomes: vec![],
        not_evaluated: vec![],
        pitch,
    };
    let mut other_maps = BTreeMap::new();
    for j in 0..router.jobs.len() {
        let net = router.jobs[j].net.clone();
        if env.opts.late() {
            out.not_evaluated.push(net);
            continue;
        }
        let route = router.build(j, HARD);
        // Nothing else was placed, so what is open now is closed by what is on the board.
        for &e in &route.open {
            router.jobs[j].dead[e] = !router.jobs[j].starved[e];
        }
        router.world.serial += 1;
        let mut scratch = std::mem::replace(&mut router.scratch, Scratch::new(0));
        let failures: Vec<RouteFailure> = route
            .open
            .iter()
            .map(|&e| {
                let f = router.explain(j, e, &[], &mut other_maps, &mut scratch);
                router.or_pour(j, e, f)
            })
            .collect();
        router.scratch = scratch;
        let length: f64 = route.prims.iter().map(|p| p.a.dist(p.b)).sum();
        out.outcomes.push(NetOutcome {
            net,
            routed: failures.is_empty(),
            connections: router.jobs[j].edges.len(),
            length_mm: (length / 1e3).round() / 1e3,
            vias: route.prims.iter().filter(|p| p.via).count(),
            failures,
        });
    }
    out.outcomes.sort_by(|a, b| a.net.cmp(&b.net));
    out.not_evaluated.sort();
    out
}

fn find(uf: &mut [usize], mut x: usize) -> usize {
    while uf[x] != x {
        uf[x] = uf[uf[x]];
        x = uf[x];
    }
    x
}

fn octile(a: Point, b: Point) -> f64 {
    let (dx, dy) = ((a.x - b.x).abs() as f64, (a.y - b.y).abs() as f64);
    dx.max(dy) + 0.4 * dx.min(dy)
}

impl<'a> Router<'a> {
    fn new(env: &'a Env<'a>, nets: &[String], fixed: &'a [Placed], pitch: Nm) -> Router<'a> {
        let nl = env.layers.len();
        let slots: Vec<usize> = env.routable.to_vec();
        let mut slot_of = vec![None; nl];
        for (k, &l) in slots.iter().enumerate() {
            slot_of[l] = Some(k);
        }
        let bb = Rect::from_points(&env.geo.outline).unwrap_or(Rect {
            min: Point::default(),
            max: Point::default(),
        });
        let bb = scope::field_box(bb, env.region);
        let pads = || {
            env.geo
                .copper
                .iter()
                .filter(|i| i.kind == ItemKind::Pad)
                .map(|i| core_center(&i.shape.core))
                .filter(|p| env.opts.inside(*p))
        };
        let origin = Point::new(
            bb.min.x + best_phase(pads().map(|p| p.x), bb.min.x, pitch),
            bb.min.y + best_phase(pads().map(|p| p.y), bb.min.y, pitch),
        );
        let field = Field::covering(&bb, origin, pitch);
        let n = field.cols * field.rows;

        // Nets with the same needs share a profile.
        let mut profiles: Vec<Profile> = vec![];
        let mut profile_of: Vec<usize> = vec![];
        for net in nets {
            let s = &env.specs[net];
            let p = Profile {
                group: env.rules.of(net),
                widths: env.widths(net),
                neck: s.neck_or_none(),
                spans: spans_of(env, s),
            };
            let k = profiles.iter().position(|q| *q == p).unwrap_or_else(|| {
                profiles.push(p);
                profiles.len() - 1
            });
            profile_of.push(k);
        }
        let maps: Vec<Maps> = profiles
            .iter()
            .map(|p| {
                let (track, via) = fixed_maps(env, &field, &slots, p, fixed, ALL_PARTS);
                Maps {
                    routes: vec![vec![0; n]; track.len()],
                    routes_via: vec![vec![0; n]; via.len()],
                    track,
                    via,
                }
            })
            .collect();

        // Pours of the nets, in geometric order.
        let mut fills: Vec<(usize, ZoneFill)> = env
            .p
            .pcb
            .zones
            .iter()
            .filter(|(_, z)| nets.contains(&z.net))
            .filter_map(|(id, z)| {
                let plane = env.layers.iter().position(|l| *l == z.layer)?;
                let fill = crate::copper::fill_zone_raw(env.p, id, &env.geo.copper)?;
                Some((plane, fill))
            })
            .collect();
        fills.sort_by_key(|(plane, f)| (*plane, f.origin, f.cols, f.rows));

        let drill = profiles
            .iter()
            .flat_map(|p| p.spans.iter().map(|s| s.drill))
            .max()
            .unwrap_or(0) as f64;
        let world = World::new(env, field, slots, drill);
        let mut r = Router {
            env,
            fixed,
            scratch: Scratch::new(world.slots.len() * n),
            world,
            slot_of,
            profiles,
            maps,
            fills,
            pieces: vec![],
            ports: vec![],
            jobs: vec![],
            work: 0,
            budget: env.opts.effort.saturating_mul(1_000_000),
            ripups: 0,
        };
        for (net, profile) in nets.iter().zip(profile_of) {
            r.add_job(net, profile);
        }
        r.jobs.sort_by(|a, b| {
            let short = a.length.total_cmp(&b.length);
            short.then_with(|| a.net.cmp(&b.net))
        });
        r
    }

    fn add_job(&mut self, net: &str, profile: usize) {
        let env = self.env;
        let Some(&id) = env.net_ids.get(net) else {
            return;
        };
        // Pieces with the conductor each belongs to (a through pad is one on every layer).
        let mut found: Vec<(usize, Shape, bool, String)> = vec![];
        for it in env.geo.copper.iter().filter(|i| i.net == net) {
            if let Some(l) = env.p.pcb.board.stackup.index_of(it.layer) {
                let key = format!("{:?}/{}/{}", it.kind, it.object_id, it.sub);
                found.push((l, it.shape.clone(), it.kind == ItemKind::Pad, key));
            }
        }
        for (k, pl) in self.fixed.iter().enumerate().filter(|(_, p)| p.net == net) {
            for (l, s) in &pl.shapes {
                found.push((*l, s.clone(), false, format!("route/{k}")));
            }
        }
        let extent = |s: &Shape| {
            let b = s.bbox();
            (b.min, b.max)
        };
        found.sort_by_key(|(l, s, pad, _)| (*l, extent(s), *pad));
        let first = self.pieces.len();
        let m = found.len();
        // Joined pieces and islands.
        let mut islands: Vec<(usize, u32)> = vec![];
        for (fi, (_, f)) in self.fills.iter().enumerate() {
            if f.net == net {
                islands.extend((1..=f.islands).map(|k| (fi, k)));
            }
        }
        let mut uf: Vec<usize> = (0..m + islands.len()).collect();
        let mut conductor: BTreeMap<&str, usize> = BTreeMap::new();
        for (i, f) in found.iter().enumerate() {
            let j = *conductor.entry(f.3.as_str()).or_insert(i);
            let (a, b) = (find(&mut uf, i), find(&mut uf, j));
            uf[a] = b;
        }
        let boxes: Vec<Rect> = found.iter().map(|f| f.1.bbox().inflate(1)).collect();
        for i in 0..m {
            for j in i + 1..m {
                let near = found[i].0 == found[j].0 && boxes[i].intersects(&boxes[j]);
                if near && distance(&found[i].1, &found[j].1) <= 0.0 {
                    let (a, b) = (find(&mut uf, i), find(&mut uf, j));
                    uf[a] = b;
                }
            }
        }
        for (fi, (plane, f)) in self.fills.iter().enumerate() {
            if f.net != net {
                continue;
            }
            for (i, piece) in found.iter().enumerate().filter(|(_, x)| x.0 == *plane) {
                for k in f.islands_touching(&piece.1) {
                    if let Some(j) = islands.iter().position(|x| *x == (fi, k)) {
                        let (a, b) = (find(&mut uf, i), find(&mut uf, m + j));
                        uf[a] = b;
                    }
                }
            }
        }
        let mut by_root: BTreeMap<usize, Group> = BTreeMap::new();
        for i in 0..m + islands.len() {
            let root = find(&mut uf, i);
            let g = by_root.entry(root).or_insert_with(|| Group {
                pieces: vec![],
                pads: vec![],
                islands: vec![],
            });
            if i < m {
                g.pieces.push(first + i);
                let center = core_center(&found[i].1.core);
                if found[i].2 && env.opts.inside(center) {
                    g.pads.push(center);
                }
            } else {
                g.islands.push(islands[i - m]);
            }
        }
        let mut groups: Vec<Group> = by_root.into_values().collect();
        groups.iter_mut().for_each(|g| g.pads.sort());
        groups.sort_by(|a, b| {
            let first = |g: &Group| g.pieces.first().copied();
            (&a.pads, first(a), &a.islands).cmp(&(&b.pads, first(b), &b.islands))
        });
        drop(conductor);
        for (plane, shape, pad, _) in found {
            self.pieces.push(Piece { plane, shape, pad });
            self.ports.push(None);
        }

        // Spanning tree over the groups with pads (Prim), shortest edges first.
        let nodes: Vec<usize> = (0..groups.len())
            .filter(|&g| !groups[g].pads.is_empty())
            .collect();
        let mut edges: Vec<(usize, usize, Point, Point)> = vec![];
        let closest = |a: usize, b: usize| -> (f64, Point, Point) {
            let mut best = (f64::INFINITY, Point::default(), Point::default());
            for pa in &groups[a].pads {
                for pb in &groups[b].pads {
                    let d = pa.dist(*pb);
                    if d < best.0 {
                        best = (d, *pa, *pb);
                    }
                }
            }
            best
        };
        if let Some((&root, rest)) = nodes.split_first() {
            let mut near: Vec<(usize, usize, (f64, Point, Point))> =
                rest.iter().map(|&g| (g, root, closest(root, g))).collect();
            while !near.is_empty() {
                let k = (0..near.len())
                    .min_by(|&x, &y| near[x].2 .0.total_cmp(&near[y].2 .0))
                    .unwrap_or(0);
                let (g, from, (_, a, b)) = near.remove(k);
                edges.push((from, g, a, b));
                for x in near.iter_mut() {
                    let d = closest(g, x.0);
                    if d.0 < x.2 .0 {
                        *x = (x.0, g, d);
                    }
                }
            }
        }
        if edges.is_empty() {
            return;
        }
        edges.sort_by(|x, y| x.2.dist(x.3).total_cmp(&y.2.dist(y.3)));
        self.jobs.push(Job {
            net: net.to_string(),
            id: u16::try_from(id).unwrap_or(CLOSED - 1),
            profile,
            groups,
            length: edges.iter().map(|e| e.2.dist(e.3)).sum(),
            dead: vec![false; edges.len()],
            starved: vec![false; edges.len()],
            edges,
            priority: env.priority.get(net).copied().unwrap_or(0),
            route: Route::default(),
        });
    }

    /// Where a route of job `j` may meet piece `piece`.
    fn find_ports(&self, j: usize, piece: usize, track: &[Vec<u16>]) -> Vec<Port> {
        let job = &self.jobs[j];
        let q = &self.pieces[piece];
        let Some(slot) = self.slot_of[q.plane] else {
            return vec![];
        };
        let profile = &self.profiles[job.profile];
        let widths = (profile.widths[q.plane], profile.neck);
        ports_of(
            (self.env, self.fixed, &self.world),
            (slot, q),
            (job.id, &job.net, widths),
            &track[slot],
        )
    }

    /// Whether a stub of job `j` on plane `l` (from a pad to grid point `end`) is too close to a
    /// route of this run. The maps only answer that for grid points.
    fn stub_clash(&self, j: usize, l: usize, port: &Port, end: Point) -> bool {
        let job = &self.jobs[j];
        let profile = &self.profiles[job.profile];
        let width = if port.neck {
            profile.neck
        } else {
            profile.widths[l]
        };
        let half = width as f64 / 2.0;
        let reach = self.env.max_clear.ceil() as Nm + 1;
        let stub = &port.stub;
        stub.iter().enumerate().any(|(k, &a)| {
            let b = stub.get(k + 1).copied().unwrap_or(end);
            let p = Prim {
                via: false,
                lo: l,
                hi: l,
                a,
                b,
                half,
                drill: 0.0,
                bb: boxed(a, b, half),
            };
            let near = p.bb.inflate(reach);
            self.jobs.iter().enumerate().any(|(o, other)| {
                let group = self.profiles[other.profile].group;
                o != j
                    && other.route.bb.is_some_and(|b| b.intersects(&near))
                    && other.route.prims.iter().any(|q| {
                        near.intersects(&q.bb)
                            && too_close(self.env, (profile.group, &p), (group, q))
                    })
            })
        })
    }

    /// The ports of every group joined with `root`, and the points of the legs among them.
    fn cluster(
        &mut self,
        j: usize,
        uf: &mut [usize],
        root: usize,
        legs: &[Leg],
        mode: Mode,
    ) -> Vec<PortRef> {
        let mut out = vec![];
        let members: Vec<usize> = (0..uf.len()).filter(|&g| find(uf, g) == root).collect();
        for g in members {
            for k in 0..self.jobs[j].groups[g].pieces.len() {
                let piece = self.jobs[j].groups[g].pieces[k];
                if self.ports[piece].is_none() {
                    let map = &self.maps[self.jobs[j].profile].track;
                    let found = self.find_ports(j, piece, map);
                    self.ports[piece] = Some(found);
                }
                for (index, p) in self.ports[piece].iter().flatten().enumerate() {
                    let end = self.world.field.center(p.state as usize % self.world.n);
                    let mut cost = p.cost;
                    if self.stub_clash(j, self.pieces[piece].plane, p, end) {
                        if mode.hard {
                            continue;
                        }
                        cost = cost.saturating_add(mode.pressure.saturating_mul(STUB_CELLS));
                    }
                    out.push(PortRef {
                        state: p.state,
                        cost,
                        piece: piece as u32,
                        index: index as u32,
                    });
                }
            }
        }
        for leg in legs {
            if find(uf, leg.group) == root {
                out.extend(leg.states.iter().map(|&state| PortRef {
                    state,
                    cost: 0,
                    piece: NONE,
                    index: 0,
                }));
            }
        }
        out
    }

    /// Route every open connection of job `j` (whose copper is not in the maps).
    fn build(&mut self, j: usize, mode: Mode) -> Route {
        if self.world.clock.over() {
            self.jobs[j].starved.fill(true);
            return self.route_of(j, vec![], (0..self.jobs[j].edges.len()).collect());
        }
        self.world.serial += 1;
        let groups = self.jobs[j].groups.len();
        let mut uf: Vec<usize> = (0..groups).collect();
        let mut legs: Vec<Leg> = vec![];
        let mut open = vec![];
        let island_group: BTreeMap<(usize, u32), usize> = self.jobs[j]
            .groups
            .iter()
            .enumerate()
            .flat_map(|(g, x)| x.islands.iter().map(move |i| (*i, g)))
            .collect();
        for e in 0..self.jobs[j].edges.len() {
            let (a, b, _, _) = self.jobs[j].edges[e];
            let mut joined = find(&mut uf, a) == find(&mut uf, b);
            if self.jobs[j].dead[e] && !joined {
                open.push(e);
                continue;
            }
            self.jobs[j].starved[e] = false;
            // To the other pad group, or in two steps through a pour both can reach.
            for _ in 0..3 {
                if joined {
                    break;
                }
                let (ra, rb) = (find(&mut uf, a), find(&mut uf, b));
                let on_pour: BTreeSet<usize> =
                    island_group.values().map(|&g| find(&mut uf, g)).collect();
                let (from, to, pour) = if on_pour.is_empty() {
                    (ra, rb, false)
                } else if !on_pour.contains(&ra) {
                    (ra, rb, true)
                } else if !on_pour.contains(&rb) {
                    (rb, ra, true)
                } else {
                    (ra, rb, false)
                };
                match self.connect(j, &mut uf, (from, to, pour), &legs, &island_group, mode) {
                    Ok((leg, reached)) => {
                        let (x, y) = (find(&mut uf, from), find(&mut uf, reached));
                        uf[x] = y;
                        legs.push(leg);
                    }
                    Err(End::Budget) => {
                        self.jobs[j].starved[e] = true;
                        break;
                    }
                    Err(_) => {
                        // Vias of this net can also be what is in the way (hole spacing).
                        if !mode.hard && !self.scratch.own_hole {
                            self.jobs[j].dead[e] = true;
                        }
                        break;
                    }
                }
                joined = find(&mut uf, a) == find(&mut uf, b);
            }
            if !joined {
                open.push(e);
            }
        }
        self.route_of(j, legs, open)
    }

    /// One leg from cluster `from` to cluster `to` (or onto a pour). Returns the group reached.
    fn connect(
        &mut self,
        j: usize,
        uf: &mut [usize],
        (from, to, pour): (usize, usize, bool),
        legs: &[Leg],
        island_group: &BTreeMap<(usize, u32), usize>,
        mode: Mode,
    ) -> Result<(Leg, usize), End> {
        let mut src = self.cluster(j, uf, from, legs, mode);
        let mut dst = self.cluster(j, uf, to, legs, mode);
        // Start from the smaller side: a pad that is closed in is found out after a few steps.
        let swapped = !pour && src.len() > dst.len();
        if swapped {
            std::mem::swap(&mut src, &mut dst);
        }
        let mut goals: Vec<(usize, PourGoal)> = vec![];
        if pour {
            for (fi, (plane, fill)) in self.fills.iter().enumerate() {
                let mut wanted = vec![false; fill.islands as usize + 1];
                for (&(_, k), &g) in island_group.iter().filter(|(x, _)| x.0 == fi) {
                    wanted[k as usize] = find(uf, g) != from;
                }
                if wanted.contains(&true) {
                    let goal = PourGoal {
                        plane: *plane,
                        fill,
                        wanted,
                    };
                    goals.push((fi, goal));
                }
            }
        }
        let (of_fill, pours): (Vec<usize>, Vec<PourGoal>) = goals.into_iter().unzip();
        let job = &self.jobs[j];
        let profile = &self.profiles[job.profile];
        let query = Query {
            id: job.id,
            maps: &self.maps[job.profile],
            spans: &profile.spans,
            from: &src,
            to: &dst,
            pours: &pours,
            mode,
            limit: self.reach(),
        };
        // A pad of a net with a plane gets a via of its own, not a track to the next pad's, unless
        // the nearest place for one is far. The balls of a grid share vias, which leaves room for
        // the tracks out of it.
        let mut groups = job.groups.iter().enumerate();
        let ball = groups.any(|(g, x)| {
            let on = |a: &Point| self.env.balls.iter().any(|b| a.dist(*b) < 1_000.0);
            find(uf, g) == from && x.pads.iter().any(on)
        });
        let stack = &self.env.p.pcb.board.stackup;
        let layer = |g: &PourGoal| stack.kind_of(self.env.layers[g.plane]);
        let own = if !ball && pours.iter().any(|g| layer(g) == Some(LayerKind::Plane)) {
            let direct = Query { to: &[], ..query };
            let (end, steps) = search(&self.world, &direct, &mut self.scratch);
            self.work += steps;
            let far = (OWN_VIA_NM / self.world.field.pitch) as usize;
            Some(end).filter(|end| matches!(end, End::Found(f) if f.states.len() <= far))
        } else {
            None
        };
        let end = match own {
            Some(end) => end,
            None => {
                let (end, steps) = search(&self.world, &query, &mut self.scratch);
                self.work += steps;
                end
            }
        };
        let found = match end {
            End::Found(f) => f,
            other => return Err(other),
        };
        let leg = self.leg(j, from, &found, &src, &dst);
        for (at, k) in &leg.vias {
            let radius = self.env.hole_min - 1.0
                + (profile.spans[*k].drill as f64
                    + profile.spans.iter().map(|s| s.drill).max().unwrap_or(0) as f64)
                    / 2.0;
            let (serial, own) = (self.world.serial, &mut self.world.own_drill);
            let field = self.world.field;
            field.cells(&Core::Segment(*at, *at), radius, |i| own[i] = serial);
        }
        let reached = match found.landing {
            Some((_, k, island)) => island_group[&(of_fill[k], island)],
            None => to,
        };
        Ok((leg, reached))
    }

    /// Geometry of a found path, with the stubs at its ends.
    fn leg(&self, j: usize, group: usize, f: &Found, src: &[PortRef], dst: &[PortRef]) -> Leg {
        let profile = &self.profiles[self.jobs[j].profile];
        let stub = |ports: &[PortRef], state: u32| -> Stub {
            ports
                .iter()
                .filter(|p| p.state == state)
                .min_by_key(|p| p.cost)
                .filter(|p| p.piece != NONE)
                .and_then(|p| self.ports[p.piece as usize].as_ref()?.get(p.index as usize))
                .map_or_else(Stub::default, |p| (p.stub.clone(), p.neck))
        };
        let (head, tail) = (
            stub(src, f.states[0]),
            stub(dst, f.states[f.states.len() - 1]),
        );
        Leg {
            group,
            ..trace(&self.world, profile, f, head, tail)
        }
    }

    fn route_of(&self, j: usize, legs: Vec<Leg>, open: Vec<usize>) -> Route {
        let profile = &self.profiles[self.jobs[j].profile];
        let mut prims = vec![];
        let mut cost = 0.0;
        for leg in &legs {
            let full = leg.segs.iter().map(|&s| (s, profile.widths[s.0]));
            let necks = leg.necks.iter().map(|&s| (s, profile.neck));
            for ((l, a, b), width) in full.chain(necks) {
                let half = width as f64 / 2.0;
                cost += a.dist(b) * f64::from(STEP) / self.world.field.pitch as f64;
                prims.push(Prim {
                    via: false,
                    lo: l,
                    hi: l,
                    a,
                    b,
                    half,
                    drill: 0.0,
                    bb: boxed(a, b, half),
                });
            }
            for &(at, k) in &leg.vias {
                let s = profile.spans[k];
                let half = s.diameter as f64 / 2.0;
                cost += f64::from(self.world.via_cost);
                prims.push(Prim {
                    via: true,
                    lo: s.lo,
                    hi: s.hi,
                    a: at,
                    b: at,
                    half,
                    drill: s.drill as f64 / 2.0,
                    bb: boxed(at, at, half),
                });
            }
        }
        Route {
            bb: prims.iter().map(|p| p.bb).reduce(|a, b| a.union(&b)),
            legs,
            prims,
            open,
            cost,
        }
    }

    /// Add (or take away) the space job `j`'s copper closes, in the maps of every profile.
    fn stamp(&mut self, j: usize, add: bool) {
        let c = &self.env.p.constraints;
        let nl = self.env.layers.len();
        let field = self.world.field;
        let group = self.profiles[self.jobs[j].profile].group;
        let change = |cell: &mut u16| {
            *cell = if add {
                cell.saturating_add(1)
            } else {
                cell.saturating_sub(1)
            }
        };
        for (profile, maps) in self.profiles.iter().zip(self.maps.iter_mut()) {
            for p in &self.jobs[j].route.prims {
                let core = Core::Segment(p.a, p.b);
                let class = if p.via {
                    ObjectClass::Via
                } else {
                    ObjectClass::Track
                };
                for (k, &l) in self.world.slots.iter().enumerate() {
                    if !(p.lo..=p.hi).contains(&l) {
                        continue;
                    }
                    let inner = l != 0 && l + 1 != nl;
                    let mine = (profile.group, ObjectClass::Track);
                    let gap = self.env.rules.gap(c, inner, mine, (group, class));
                    let r = on_grid(gap + profile.widths[l] as f64 / 2.0, field.pitch);
                    let cells = &mut maps.routes[k];
                    field.cells(&core, p.half + r - 1.0, |i| change(&mut cells[i]));
                }
                for (k, s) in profile.spans.iter().enumerate() {
                    let (lo, hi) = (s.lo.max(p.lo), s.hi.min(p.hi));
                    let mut r: f64 = 0.0;
                    if lo <= hi {
                        let mine = (profile.group, ObjectClass::Via);
                        let gap = range_gap(self.env, (lo, hi), mine, (group, class));
                        r = p.half + gap + s.diameter as f64 / 2.0;
                    }
                    if p.via {
                        r = r.max(self.env.hole_min + p.drill + s.drill as f64 / 2.0);
                    }
                    if r > 0.0 {
                        let cells = &mut maps.routes_via[k];
                        field.cells(&core, r - 1.0, |i| change(&mut cells[i]));
                    }
                }
            }
        }
    }

    fn put(&mut self, j: usize, route: Route) {
        self.jobs[j].route = route;
        self.stamp(j, true);
    }

    fn take(&mut self, j: usize) -> Route {
        self.stamp(j, false);
        std::mem::take(&mut self.jobs[j].route)
    }

    /// The other jobs whose routes are too close to job `j`'s, by exact geometry.
    fn clashes(&self, j: usize) -> Vec<usize> {
        let mine = &self.jobs[j];
        let Some(bb) = mine.route.bb else {
            return vec![];
        };
        let reach = self.env.max_clear.max(self.env.hole_min).ceil() as Nm + 1;
        let bb = bb.inflate(reach);
        let ga = self.profiles[mine.profile].group;
        let mut out = vec![];
        for (k, other) in self.jobs.iter().enumerate() {
            let near = other.route.bb.is_some_and(|b| b.intersects(&bb));
            if k == j || !near {
                continue;
            }
            let gb = self.profiles[other.profile].group;
            let hit = mine.route.prims.iter().any(|p| {
                let pb = p.bb.inflate(reach);
                other
                    .route
                    .prims
                    .iter()
                    .any(|q| pb.intersects(&q.bb) && too_close(self.env, (ga, p), (gb, q)))
            });
            if hit {
                out.push(k);
            }
        }
        out
    }

    fn open_edges(&self) -> usize {
        self.jobs.iter().map(|j| j.route.open.len()).sum()
    }

    fn summary(&self, pass: usize, ripups: usize, conflicts: usize) -> PassSummary {
        let edges: usize = self.jobs.iter().map(|j| j.edges.len()).sum();
        let open = self.open_edges();
        let prims = || self.jobs.iter().flat_map(|j| j.route.prims.iter());
        let wire: f64 = prims().map(|p| p.a.dist(p.b)).sum();
        PassSummary {
            pass,
            routed: edges - open,
            unrouted: open,
            ripups,
            vias: prims().filter(|p| p.via).count(),
            wire_length_mm: (wire / 1e3).round() / 1e3,
            conflicts,
        }
    }

    /// Passes until no two routes conflict, or the pass or work limit. Returns the passes and
    /// whether they stopped because nothing changed any more.
    fn negotiate(&mut self) -> (Vec<PassSummary>, bool) {
        let mut passes = vec![];
        let mut stagnation = Stagnation::new(self.env.opts.patience);
        let mut pressure = PRESSURE_START;
        for pass in 1..=self.env.opts.max_passes.max(1) {
            let scaled = pressure * self.world.field.pitch as f64 / 100_000.0;
            let mode = Mode {
                pressure: scaled.round().max(1.0) as u32,
                hard: false,
                history: true,
            };
            let mut rerouted = 0;
            for j in 0..self.jobs.len() {
                if pass > 1 {
                    if self.clashes(j).is_empty() {
                        continue;
                    }
                    let old = self.take(j);
                    self.remember(j, &old);
                    rerouted += 1;
                }
                let route = self.build(j, mode);
                self.put(j, route);
                if self.spent(self.budget) {
                    break;
                }
            }
            self.ripups += rerouted;
            let conflicts = (0..self.jobs.len())
                .filter(|&j| !self.clashes(j).is_empty())
                .count();
            let s = self.summary(pass, rerouted, conflicts);
            let record = PassRecord {
                unrouted: conflicts,
                wire_length_nm: (s.wire_length_mm * 1e6) as i64,
                vias: s.vias,
            };
            if let Some(tell) = super::PROGRESS.get() {
                tell(&format!(
                    "AutoRoute: {} nets on a {:.3} mm grid, pass {pass}: {conflicts} in conflict",
                    self.jobs.len(),
                    self.world.field.pitch as f64 / 1e6
                ));
            }
            passes.push(s);
            if self.env.opts.hooks.due() {
                self.save(|r, j| r.clashes(j).is_empty());
            }
            if conflicts == 0 || self.spent(self.budget) {
                break;
            }
            if !stagnation.record(record) {
                return (passes, true);
            }
            pressure = (pressure * PRESSURE_GROWTH).min(PRESSURE_MAX);
        }
        (passes, false)
    }

    /// Hand the nets that are complete and pass `good` to `Hooks::save`, with the routes placed
    /// before this negotiation.
    fn save(&self, good: impl Fn(&Self, usize) -> bool) {
        let mut placed: Vec<Placed> = self.fixed.to_vec();
        for j in 0..self.jobs.len() {
            let route = &self.jobs[j].route;
            if route.open.is_empty() && !route.legs.is_empty() && good(self, j) {
                placed.extend(route.legs.iter().map(|leg| self.placed_leg(j, leg)));
            }
        }
        let unfinished = |net: &str| {
            let mut jobs = self.jobs.iter().filter(|j| j.net == net);
            jobs.any(|j| !j.route.open.is_empty() || j.route.legs.is_empty())
        };
        placed.retain(|pl| !unfinished(&pl.net));
        let nets: BTreeSet<&String> = placed.iter().map(|pl| &pl.net).collect();
        let nets = nets.into_iter().cloned().collect();
        let (tracks, vias) = super::copper_of(placed.iter(), self.env.layers);
        self.env
            .opts
            .hooks
            .save(&Checkpoint { nets, tracks, vias });
    }

    /// One leg of job `j` as copper.
    fn placed_leg(&self, j: usize, leg: &Leg) -> Placed {
        let (env, job) = (self.env, &self.jobs[j]);
        let profile = &self.profiles[job.profile];
        let spec = &env.specs[&job.net];
        let through = leg.vias.iter().filter(|v| v.1 == 0);
        let blind = leg.vias.iter().filter(|v| v.1 > 0);
        let mut pl = Placed {
            conn: usize::MAX,
            net: job.net.clone(),
            id: env.net_ids[&job.net],
            widths: profile.widths.clone(),
            via_drill: spec.via_drill,
            via_diameter: spec.via_diameter,
            segs: leg.segs.clone(),
            necks: leg.necks_as(profile.neck),
            vias: through.map(|v| v.0).collect(),
            blind: blind.map(|v| (v.0, profile.spans[v.1])).collect(),
            shapes: vec![],
            pair: false,
            moved: None,
        };
        pl.shapes = placed_shapes(&pl, env.layers.len());
        pl
    }

    /// Most steps of one search: the whole grid, or a short way once the run has spent twice its
    /// effort or its time. A net can have dozens of connections that each flood the board.
    fn reach(&self) -> u64 {
        const LAST_TRY: u64 = 200_000;
        let all = (self.world.slots.len() * self.world.n) as u64;
        match self.spent(self.budget.saturating_mul(2)) {
            true => all.min(LAST_TRY),
            false => all,
        }
    }

    /// Whether `limit` grid steps or the time of the run are used up.
    fn spent(&self, limit: u64) -> bool {
        self.work > limit || self.env.opts.late()
    }

    /// Raise the history cost of the places where `old`, a route of job `j` that is no longer in
    /// the maps, ran into other routes.
    fn remember(&mut self, j: usize, old: &Route) {
        let maps = &self.maps[self.jobs[j].profile];
        let (n, cols) = (self.world.n, self.world.field.cols);
        let mut tiles: BTreeSet<(usize, usize)> = BTreeSet::new();
        for &st in old.legs.iter().flat_map(|l| &l.states) {
            let (k, i) = (st as usize / n, st as usize % n);
            if maps.routes[k][i] > 0 {
                tiles.insert((k, self.world.tile_of(i % cols, i / cols)));
            }
        }
        for (k, t) in tiles {
            let h = &mut self.world.history[k][t];
            *h = (*h + HISTORY_STEP).min(HISTORY_MAX);
        }
    }

    /// Remove conflicts for good: take out the worst offenders until none is left, then route
    /// them again with all other routes as obstacles. Also routes nets the work limit skipped.
    fn settle(&mut self) {
        let mut again: Vec<usize> = (0..self.jobs.len())
            .filter(|&j| self.jobs[j].route.prims.is_empty())
            .collect();
        let mut against: Vec<Vec<usize>> = (0..self.jobs.len()).map(|j| self.clashes(j)).collect();
        loop {
            // Most conflicts first; then the less important, then the longer net.
            let worst = (0..self.jobs.len())
                .filter(|&j| !against[j].is_empty())
                .max_by(|&a, &b| {
                    let key = |j: usize| (against[j].len(), Reverse(self.jobs[j].priority), j);
                    key(a).cmp(&key(b))
                });
            let Some(j) = worst else {
                break;
            };
            self.take(j);
            for k in std::mem::take(&mut against[j]) {
                against[k].retain(|x| *x != j);
            }
            again.push(j);
        }
        again.sort_unstable();
        again.dedup();
        for j in again {
            // Whatever is left of an unrouted job's empty route is not in the maps.
            let route = self.build(j, HARD);
            self.put(j, route);
            if self.env.opts.hooks.due() {
                // Nothing conflicts any more.
                self.save(|_, _| true);
            }
        }
    }

    /// Give open connections room: route the net through its neighbours, then route those again
    /// around it. Keep the change unless more connections are open: with as many, another net is
    /// now the open one, which leads out of dead ends, and the history cost of the place keeps the
    /// search from going in circles.
    fn recover(&mut self) {
        let limit = self.budget.saturating_add(self.budget / 2);
        for _ in 0..RECOVERY_ROUNDS {
            let mut changed = false;
            for j in 0..self.jobs.len() {
                let job = &self.jobs[j];
                if job.route.open.iter().all(|&e| job.dead[e]) {
                    continue;
                }
                if self.spent(limit) {
                    return;
                }
                if self.env.opts.hooks.due() {
                    self.save(|_, _| true);
                }
                let old = self.take(j);
                let mut before = old.open.len();
                let push = Mode {
                    pressure: (60 * self.world.field.pitch / 100_000).max(1) as u32,
                    hard: false,
                    history: true,
                };
                let route = self.build(j, push);
                self.remember(j, &route);
                self.put(j, route);
                let victims = self.clashes(j);
                let mut saved: Vec<(usize, Route)> = vec![];
                let mut after = self.jobs[j].route.open.len();
                let affordable = victims.len() <= MAX_VICTIMS;
                if affordable {
                    for &v in &victims {
                        let r = self.take(v);
                        before += r.open.len();
                        saved.push((v, r));
                    }
                    for &v in &victims {
                        let r = self.build(v, HARD);
                        after += r.open.len();
                        self.put(v, r);
                    }
                }
                if affordable && (after < before || (after == before && !victims.is_empty())) {
                    self.ripups += victims.len();
                    changed = true;
                } else {
                    for (v, r) in saved {
                        self.take(v);
                        self.put(v, r);
                    }
                    self.take(j);
                    self.put(j, old);
                }
            }
            if !changed {
                break;
            }
        }
    }

    /// Route each net again alone, with all others fixed, to take out detours that the
    /// negotiation made around routes that have since moved.
    fn clean_up(&mut self) {
        let limit = self.budget.saturating_mul(2);
        // Where routes were taken out in the round before: only nets there can gain again.
        let mut freed: Option<Vec<Rect>> = None;
        for _ in 0..CLEANUP_ROUNDS {
            let mut gone: Vec<Rect> = vec![];
            for j in 0..self.jobs.len() {
                if self.spent(limit) {
                    return;
                }
                let route = &self.jobs[j].route;
                let near = |bb: &Rect| {
                    let hits = |f: &Rect| f.intersects(bb);
                    freed.as_ref().is_none_or(|f| f.iter().any(hits))
                };
                if route.open.is_empty() && !route.bb.as_ref().is_some_and(near) {
                    continue;
                }
                let old = self.take(j);
                let new = self.build(j, HARD);
                let key = |r: &Route| (r.open.len(), r.cost.round() as i64);
                let better = key(&new) < key(&old);
                if better {
                    gone.extend(old.bb);
                }
                self.put(j, if better { new } else { old });
            }
            if gone.is_empty() {
                break;
            }
            freed = Some(gone);
        }
    }

    fn finish(mut self, passes: Vec<PassSummary>, stagnated: bool) -> Outcome {
        let env = self.env;
        self.world.serial += 1;
        let mut placed: Vec<Placed> = self.fixed.to_vec();
        let mut open: Vec<Open> = vec![];
        for j in 0..self.jobs.len() {
            let job = &self.jobs[j];
            for leg in &job.route.legs {
                let pl = self.placed_leg(j, leg);
                // The exact check: nothing that fails it is returned.
                if let Some(why) = conflict(env, &pl, &placed) {
                    let (a, b) = leg.segs.first().map_or_else(
                        || {
                            (
                                pl.vias.first().copied().unwrap_or_default(),
                                Point::default(),
                            )
                        },
                        |s| (s.1, s.2),
                    );
                    open.push(Open {
                        net: job.net.clone(),
                        failure: RouteFailure {
                            from: a,
                            to: b,
                            reason: FailReason::NoPath,
                            blocked_by: vec![],
                            at: Some(a),
                            layer: leg.segs.first().map(|s| env.layers[s.0]),
                            pour: None,
                            detail: format!("CLEARANCE_CONFLICT: {why}"),
                        },
                    });
                    continue;
                }
                placed.push(pl);
            }
        }
        let mut other_maps: OtherMaps = BTreeMap::new();
        let mut scratch = std::mem::replace(&mut self.scratch, Scratch::new(0));
        for j in 0..self.jobs.len() {
            for e in self.jobs[j].route.open.clone() {
                let failure = self.explain(j, e, &placed, &mut other_maps, &mut scratch);
                let failure = self.or_pour(j, e, failure);
                open.push(Open {
                    net: self.jobs[j].net.clone(),
                    failure,
                });
            }
        }
        placed.drain(..self.fixed.len());
        Outcome {
            placed,
            open,
            passes,
            ripups: self.ripups,
            stagnated,
            pitch: self.world.field.pitch,
            exhausted: self.spent(self.budget),
        }
    }

    /// Why edge `e` of job `j` is open: which class of obstacle closes it, and where.
    fn explain(
        &mut self,
        j: usize,
        e: usize,
        placed: &[Placed],
        other_maps: &mut OtherMaps,
        scratch: &mut Scratch,
    ) -> RouteFailure {
        let env = self.env;
        let (a, b, from, to) = self.jobs[j].edges[e];
        let net = self.jobs[j].net.clone();
        let fail = |reason, detail: String| RouteFailure {
            from,
            to,
            reason,
            blocked_by: vec![],
            at: None,
            layer: None,
            pour: None,
            detail,
        };
        let soft = Mode {
            pressure: 1,
            hard: false,
            history: false,
        };
        // An end that no route can leave.
        let mut ends: Vec<Vec<PortRef>> = vec![];
        for (g, at) in [(a, from), (b, to)] {
            let mut alone: Vec<usize> = (0..self.jobs[j].groups.len()).collect();
            let ports = self.cluster(j, &mut alone, g, &[], soft);
            if ports.is_empty() {
                let pieces = &self.jobs[j].groups[g].pieces;
                let l = pieces.first().map_or(0, |&p| self.pieces[p].plane);
                let routable = pieces
                    .iter()
                    .any(|&p| self.slot_of[self.pieces[p].plane].is_some());
                if !routable {
                    let mut f = fail(
                        FailReason::LayerNotAllowed,
                        format!(
                            "LAYER_NOT_ALLOWED: the pad {} is on no layer this run may route on",
                            super::at(env, l, at)
                        ),
                    );
                    f.at = Some(at);
                    f.layer = Some(env.layers[l]);
                    return f;
                }
                let mut f = fail(
                    FailReason::PadNotEscapable,
                    format!(
                        "PAD_NOT_ESCAPABLE: no {} track can leave the pad {}: {}{}",
                        mm(env.widths(&net)[l] as f64),
                        super::at(env, l, at),
                        blocker(env, l, at, &net, placed),
                        self.class_that_fits(j, g)
                    ),
                );
                f.at = Some(at);
                f.layer = Some(env.layers[l]);
                return f;
            }
            ends.push(ports);
        }
        if self.jobs[j].starved[e] {
            return fail(
                FailReason::BudgetExhausted,
                "BUDGET_EXHAUSTED: the search limit was reached before a path was found".into(),
            );
        }
        if self.env.opts.late() {
            return fail(
                FailReason::BudgetExhausted,
                "BUDGET_EXHAUSTED: no path was found, and the time limit left none to find out why"
                    .into(),
            );
        }
        let k = self.jobs[j].profile;
        if !self.jobs[j].dead[e] {
            // Only routes of this run are in the way: which, and where first?
            if let Some(f) = self.probe(j, &ends, &self.maps[k], soft, scratch) {
                let route = self.route_of(j, vec![self.leg(j, a, &f, &ends[0], &ends[1])], vec![]);
                let ga = self.profiles[k].group;
                let mut names: Vec<String> = vec![];
                let mut first: Option<(usize, Point)> = None;
                for p in &route.prims {
                    for other in self.jobs.iter().filter(|o| o.net != net) {
                        let gb = self.profiles[other.profile].group;
                        let hit = other
                            .route
                            .prims
                            .iter()
                            .find(|q| too_close(env, (ga, p), (gb, q)));
                        if let Some(q) = hit {
                            first.get_or_insert((p.lo.max(q.lo), nearest_on(p, q)));
                            if !names.contains(&other.net) {
                                names.push(other.net.clone());
                            }
                        }
                    }
                }
                let place = first.map_or_else(String::new, |(l, p)| {
                    format!(", first at {}", super::at(env, l, p))
                });
                let mut f = fail(
                    FailReason::BlockedByRoutes,
                    format!(
                        "BLOCKED: routes of {} close the path{place}; neither could be moved without opening another connection",
                        names.join(", ")
                    ),
                );
                f.blocked_by = names;
                f.at = first.map(|x| x.1);
                f.layer = first.map(|x| env.layers[x.0]);
                return f;
            }
        }
        // Would there be a way without the tracks and vias that were there before?
        let laid = |it: &CopperItem| matches!(it.kind, ItemKind::Track | ItemKind::Via);
        if env.geo.copper.iter().any(|it| laid(it) && it.net != net) || !self.fixed.is_empty() {
            let maps = self.maps_without(k, NO_TRACKS, other_maps);
            if let Some(f) = self.probe(j, &ends, maps, soft, scratch) {
                let route = self.route_of(j, vec![self.leg(j, a, &f, &ends[0], &ends[1])], vec![]);
                let (names, first) = self.laid_in_the_way(k, &net, &route);
                if !names.is_empty() {
                    let place = first.map_or_else(String::new, |(l, p)| {
                        format!(", first at {}", super::at(env, l, p))
                    });
                    let mut f = fail(
                        FailReason::BlockedByRoutes,
                        format!(
                            "BLOCKED: tracks or vias already there, of {}, close the path{place}; without them there is one. Take them out (DeleteTrack, DeleteVia, or ClearRouting with the net) and route them again after this net",
                            names.join(", ")
                        ),
                    );
                    f.blocked_by = names;
                    f.at = first.map(|x| x.1);
                    f.layer = first.map(|x| env.layers[x.0]);
                    return f;
                }
            }
        }
        // Fixed obstacles close it. Without the keep-outs, is there a way?
        for copper in [true, false] {
            let parts = Parts {
                copper,
                keepouts: false,
                tracks: copper,
            };
            let maps = self.maps_without(k, parts, other_maps);
            let Some(f) = self.probe(j, &ends, maps, soft, scratch) else {
                continue;
            };
            let limit = if copper { 3 } else { 1 };
            // The places on that way that are really closed.
            let real = &self.maps[k];
            let mut why: Vec<String> = vec![];
            let mut first = None;
            let mut spans = f.vias.iter();
            let mut last_slot = f.states[0] as usize / self.world.n;
            for &st in &f.states {
                let (slot, i) = (st as usize / self.world.n, st as usize % self.world.n);
                let pt = self.world.field.center(i);
                let l = self.world.slots[slot];
                let mut via_closed = false;
                if slot != last_slot {
                    last_slot = slot;
                    via_closed = spans
                        .next()
                        .is_some_and(|&s| !open_for(real.via[s][i], self.jobs[j].id));
                }
                let closed = !open_for(real.track[slot][i], self.jobs[j].id);
                if !closed && !via_closed {
                    continue;
                }
                let reach = env.inflate[l] + self.world.field.pitch as f64;
                let list = if via_closed && !closed {
                    env.via_keepouts
                } else {
                    env.track_keepouts
                };
                let dot = Shape {
                    core: Core::Segment(pt, pt),
                    radius: 0.0,
                };
                let regions: Vec<&str> = list
                    .iter()
                    .filter(|r| copper && r.layers[l] && distance(&dot, &r.shape) <= reach)
                    .map(|r| r.label.as_str())
                    .collect();
                let only_via = via_closed && !closed;
                let object = if !regions.is_empty() {
                    format!(
                        "{}, which keep(s) {} out of {} [DRC-021]",
                        regions.join(" and "),
                        if only_via { "vias" } else { "tracks" },
                        env.layers[l].name()
                    )
                } else if only_via {
                    "no via fits there".to_string()
                } else {
                    blocker(env, l, pt, &net, placed)
                };
                first.get_or_insert((l, pt));
                if !why.iter().any(|w| w.ends_with(&object)) {
                    why.push(format!("at {}: {object}", super::at(env, l, pt)));
                }
                if why.len() >= limit {
                    break;
                }
            }
            let detail = if copper {
                format!(
                    "NO_LEGAL_PATH: only keep-out regions close the path; {}",
                    why.join("; ")
                )
            } else {
                format!(
                    "NO_LEGAL_PATH: fixed copper and drills close every path; first obstacle on the shortest path {}",
                    why.join("; ")
                )
            };
            // Copper around the end itself, or somewhere on the way?
            let shut_in = !copper && ends.iter().any(|e| self.shut_in(j, e, scratch));
            let reason = if shut_in {
                FailReason::PadNotEscapable
            } else {
                FailReason::NoPath
            };
            let mut out = fail(reason, detail);
            out.at = first.map(|x: (usize, Point)| x.1);
            out.layer = first.map(|x| env.layers[x.0]);
            return out;
        }
        let detail = match env.region {
            Some(_) => "NO_LEGAL_PATH: no path inside the region even without anything in the way: an end lies too close to the region's boundary or the board edge, or the region is cut in two; make the region larger",
            None => "NO_LEGAL_PATH: no path even on an empty board: an end lies outside the board or within the edge / cut-out clearance [DRC-005]",
        };
        fail(FailReason::NoPath, detail.into())
    }

    /// The maps of profile `k` with only the obstacles in `parts`.
    fn maps_without<'m>(
        &self,
        k: usize,
        parts: Parts,
        other_maps: &'m mut OtherMaps,
    ) -> &'m Maps {
        other_maps.entry((k, parts)).or_insert_with(|| {
            let (field, slots) = (&self.world.field, &self.world.slots);
            let (track, via) =
                fixed_maps(self.env, field, slots, &self.profiles[k], self.fixed, parts);
            Maps {
                routes: vec![vec![0; self.world.n]; track.len()],
                routes_via: vec![vec![0; self.world.n]; via.len()],
                track,
                via,
            }
        })
    }

    /// Nets of the tracks and vias that were there before (or that the pair router placed) which
    /// `route` of a net of profile `k` runs into, and the first place.
    fn laid_in_the_way(
        &self,
        k: usize,
        net: &str,
        route: &Route,
    ) -> (Vec<String>, Option<(usize, Point)>) {
        let env = self.env;
        let group = self.profiles[k].group;
        let stack = &env.p.pcb.board.stackup;
        let laid = env.geo.copper.iter().filter_map(|it| {
            let class = match it.kind {
                ItemKind::Track => ObjectClass::Track,
                ItemKind::Via => ObjectClass::Via,
                _ => return None,
            };
            Some((stack.index_of(it.layer)?, &it.shape, it.net.as_str(), class))
        });
        let pairs = self.fixed.iter().flat_map(|pl| {
            let class = |s: &Shape| match s.core {
                Core::Segment(a, b) if a == b => ObjectClass::Via,
                _ => ObjectClass::Track,
            };
            let shapes = pl.shapes.iter();
            shapes.map(move |(l, s)| (*l, s, pl.net.as_str(), class(s)))
        });
        let all: Vec<(usize, &Shape, &str, ObjectClass)> =
            laid.chain(pairs).filter(|x| x.2 != net).collect();
        let (mut names, mut first): (Vec<String>, Option<(usize, Point)>) = (vec![], None);
        for p in &route.prims {
            let class = if p.via {
                ObjectClass::Via
            } else {
                ObjectClass::Track
            };
            let me = Shape {
                core: Core::Segment(p.a, p.b),
                radius: p.half,
            };
            for &(l, shape, other, what) in &all {
                if !(p.lo..=p.hi).contains(&l) {
                    continue;
                }
                let gap = range_gap(env, (l, l), (group, class), (env.rules.of(other), what));
                // As far as the grid keeps away.
                let need = on_grid(gap + p.half, self.world.field.pitch) - p.half;
                let near = p.bb.inflate(need.ceil() as Nm + 1);
                if near.intersects(&shape.bbox()) && distance(&me, shape) < need {
                    first.get_or_insert((l, core_center(&shape.core)));
                    if !names.iter().any(|n| n == other) {
                        names.push(other.to_string());
                    }
                }
            }
        }
        (names, first)
    }

    /// `f`, or the copper area to add where the declared current of job `j` is too much for a track.
    fn or_pour(&self, j: usize, e: usize, mut f: RouteFailure) -> RouteFailure {
        /// Tracks wider than this are laid as areas.
        const WIDEST_TRACK: Nm = 1_000_000;
        let (env, job) = (self.env, &self.jobs[j]);
        let pieces = &job.groups[job.edges[e].0].pieces;
        let l = pieces.first().map_or(0, |&p| self.pieces[p].plane);
        let pour = pour_request(env, &job.net, l).filter(|x| x.width >= WIDEST_TRACK);
        let track = matches!(
            f.reason,
            FailReason::PadNotEscapable | FailReason::NoPath | FailReason::BlockedByRoutes
        );
        let Some(pour) = pour.filter(|_| track) else {
            return f;
        };
        f.reason = FailReason::PourNeeded;
        f.detail = format!(
            "POUR_NEEDED: {:.1} A needs {} of copper, and no track that wide joins the pads. Use a copper area: AddZone on {} with the outline in `pour`, shaped around other nets, on more layers if it is too narrow, with at least {} via(s) wherever the current changes layer ({})",
            pour.amps,
            mm(pour.width as f64),
            pour.layer.name(),
            pour.vias,
            f.detail
        );
        f.pour = Some(pour);
        f
    }

    /// For a pad closer to its neighbours than the clearance: the net class it needs.
    fn class_that_fits(&self, j: usize, group: usize) -> String {
        let (env, job) = (self.env, &self.jobs[j]);
        let pads = job.groups[group].pieces.iter().map(|&p| &self.pieces[p]);
        let Some(q) = pads.clone().find(|q| q.pad) else {
            return String::new();
        };
        let layer = env.layers[q.plane];
        let other =
            |it: &&CopperItem| it.kind == ItemKind::Pad && it.layer == layer && it.net != job.net;
        let copper = env.geo.copper.iter().filter(other);
        let gap = copper
            .map(|it| distance(&it.shape, &q.shape))
            .fold(f64::INFINITY, f64::min);
        let class = env.p.constraints.class_for(&job.net);
        let bb = q.shape.bbox();
        let least = env.p.constraints.min_clearance as f64;
        if gap >= class.clearance as f64 || gap < least {
            return String::new();
        }
        format!(
            "; the next pad is {} away: a net class for these nets with a clearance of at most that and tracks of at most {} fits (UpsertNetClass)",
            mm(gap),
            mm(bb.width().min(bb.height()).min(class.track_width) as f64)
        )
    }

    /// Whether fixed obstacles leave a route only a pocket around the end `ports`.
    fn shut_in(&self, j: usize, ports: &[PortRef], scratch: &mut Scratch) -> bool {
        let job = &self.jobs[j];
        let side = (POCKET_NM / self.world.field.pitch) as u64;
        let query = Query {
            id: job.id,
            maps: &self.maps[job.profile],
            spans: &self.profiles[job.profile].spans,
            from: ports,
            to: &[],
            pours: &[],
            mode: Mode {
                pressure: 0,
                hard: false,
                history: false,
            },
            limit: side * side,
        };
        matches!(search(&self.world, &query, scratch).0, End::NoPath)
    }

    /// A path between two ends on `maps`, for an explanation.
    fn probe(
        &self,
        j: usize,
        ends: &[Vec<PortRef>],
        maps: &Maps,
        mode: Mode,
        scratch: &mut Scratch,
    ) -> Option<Found> {
        let job = &self.jobs[j];
        let query = Query {
            id: job.id,
            maps,
            spans: &self.profiles[job.profile].spans,
            from: &ends[0],
            to: &ends[1],
            pours: &[],
            mode,
            limit: (self.world.slots.len() * self.world.n) as u64,
        };
        match search(&self.world, &query, scratch).0 {
            End::Found(f) => Some(f),
            _ => None,
        }
    }
}

/// The vias a net may use: its through via, then the allowed blind and buried spans.
fn spans_of(env: &Env, spec: &NetSpec) -> Vec<SpanRule> {
    let nl = env.layers.len();
    let mut spans = vec![];
    if nl > 1 {
        spans.push(SpanRule {
            lo: 0,
            hi: nl - 1,
            drill: spec.via_drill,
            diameter: spec.via_diameter,
        });
        spans.extend(env.base.spans.iter().copied());
    }
    spans
}

/// Whether a track of `net` along `a`-`b` keeps every rule against the fixed copper and `placed`.
fn clear(
    env: &Env,
    placed: &[Placed],
    plane: usize,
    (a, b): (Point, Point),
    width: Nm,
    net: &str,
) -> bool {
    if a == b {
        return true;
    }
    let shape = Shape {
        core: Core::Segment(a, b),
        radius: width as f64 / 2.0,
    };
    violation(env, &[(plane, shape)], &[], 0, net, placed).is_none()
}

/// Where a track of net `id` may meet piece `q` on routing slot `slot` (`map`: the closed cells
/// there): the open grid points on it and, for a pad with hardly any, stubs that leave its
/// centre straight along an axis. If a track of full width has no way out of an outer pad, the stubs
/// are as narrow as `neck` until the full width fits.
fn ports_of(
    (env, fixed, w): (&Env, &[Placed], &World),
    (slot, q): (usize, &Piece),
    (id, net, (width, neck)): (u16, &str, (Nm, Nm)),
    map: &[u16],
) -> Vec<Port> {
    let field = &w.field;
    let base = slot * w.n;
    let center = core_center(&q.shape.core);
    let units = f64::from(STEP) / field.pitch as f64;
    let mut out = vec![];
    field.cells(&q.shape.core, q.shape.radius, |i| {
        if open_for(map[i], id) {
            // A little dearer than walking on, so tracks end at the middle of the pad.
            let cost = if q.pad {
                (octile(center, field.center(i)) * units * 1.2) as u32
            } else {
                0
            };
            out.push(Port {
                state: (base + i) as u32,
                cost,
                stub: vec![],
                neck: false,
            });
        }
    });
    if !q.pad || out.len() >= 3 {
        return out;
    }
    leave_straight(
        (env, fixed, w),
        (slot, q),
        (id, net, width),
        (map, &[0], 2),
        &mut out,
    );
    let outer = q.plane == 0 || q.plane + 1 == env.layers.len();
    if out.is_empty() && outer && neck > 0 && neck < width {
        // Neighbours at fine pitch have to spread before they widen: offer every length, and
        // ends to either side.
        const ASIDE: [Nm; 7] = [0, 200_000, -200_000, 400_000, -400_000, 600_000, -600_000];
        leave_straight(
            (env, fixed, w),
            (slot, q),
            (id, net, neck),
            (map, &ASIDE, usize::MAX),
            &mut out,
        );
        out.iter_mut().for_each(|p| p.neck = true);
    }
    out
}

/// Stubs of `width` from the centre of pad `q` straight along an axis, with a 45-degree end where
/// the grid point lies beside it: each way to the nearest `most` open grid points, once for every
/// distance to the side in `asides`.
fn leave_straight(
    (env, fixed, w): (&Env, &[Placed], &World),
    (slot, q): (usize, &Piece),
    (id, net, width): (u16, &str, Nm),
    (map, asides, most): (&[u16], &[Nm], usize),
    out: &mut Vec<Port>,
) {
    let field = &w.field;
    let base = slot * w.n;
    let center = core_center(&q.shape.core);
    let units = f64::from(STEP) / field.pitch as f64;
    let bb = q.shape.bbox();
    let ways = [(1, 0), (-1, 0), (0, 1), (0, -1)];
    let ways = ways
        .into_iter()
        .flat_map(|u| asides.iter().map(move |s| (u, *s)));
    for ((ux, uy), s) in ways {
        let size = if ux != 0 { bb.width() } else { bb.height() };
        let (mut t, mut found, mut last) = (0, 0, None);
        while t <= size / 2 + 1_500_000 && found < most {
            let at = field.nearest(Point::new(
                center.x + ux * t + uy * s,
                center.y + uy * t + ux * s,
            ));
            t += field.pitch;
            let Some(i) = at.filter(|i| Some(*i) != last && open_for(map[*i], id)) else {
                continue;
            };
            last = Some(i);
            let g = field.center(i);
            let d = g.minus(center);
            let along = d.x * ux + d.y * uy;
            let aside = if ux != 0 { d.y.abs() } else { d.x.abs() };
            if along <= aside {
                continue;
            }
            let bend = Point::new(
                center.x + ux * (along - aside),
                center.y + uy * (along - aside),
            );
            if !clear(env, fixed, q.plane, (center, bend), width, net) {
                break;
            }
            if clear(env, fixed, q.plane, (bend, g), width, net) {
                out.push(Port {
                    state: (base + i) as u32,
                    cost: ((along as f64 + 0.4 * aside as f64) * units) as u32,
                    stub: vec![center, bend],
                    neck: false,
                });
                found += 1;
            }
        }
    }
}

/// Geometry of a found path between a stub at each end: `head` from the start pad to the first
/// grid point, `tail` from the last one, both given outwards from their pad.
fn trace(w: &World, profile: &Profile, f: &Found, head: Stub, tail: Stub) -> Leg {
    let n = w.n;
    let mut leg = Leg::default();
    let first = f.states[0];
    let last = f.states[f.states.len() - 1];
    let mut slot = first as usize / n;
    // A neck is a track of its own up to the grid point.
    let neck = |leg: &mut Leg, (mut way, narrow): Stub, state: u32| -> Vec<Point> {
        if !narrow {
            return way;
        }
        let (k, i) = (state as usize / n, state as usize % n);
        way.push(w.field.center(i));
        push_run(&mut leg.necks, w.slots[k], &way);
        vec![]
    };
    let mut run: Vec<Point> = neck(&mut leg, head, first);
    let mut spans = f.vias.iter();
    let reuse = |leg: &mut Leg, i: usize, span: usize| {
        let s = profile.spans[span];
        for (k, &plane) in w.slots.iter().enumerate() {
            if (s.lo..=s.hi).contains(&plane) {
                leg.states.push((k * n + i) as u32);
            }
        }
    };
    for &st in &f.states {
        let (k, i) = (st as usize / n, st as usize % n);
        let at = w.field.center(i);
        if k != slot {
            push_run(&mut leg.segs, w.slots[slot], &run);
            run.clear();
            slot = k;
            if let Some(&span) = spans.next() {
                leg.vias.push((at, span));
                reuse(&mut leg, i, span);
            }
        }
        run.push(at);
        leg.states.push(st);
    }
    match f.landing {
        Some((span, _, _)) => {
            let i = last as usize % n;
            leg.vias.push((w.field.center(i), span));
            reuse(&mut leg, i, span);
        }
        None => run.extend(neck(&mut leg, tail, last).into_iter().rev()),
    }
    push_run(&mut leg.segs, w.slots[slot], &run);
    leg.states.sort_unstable();
    leg.states.dedup();
    leg
}

/// Bounding box of a track along `a`-`b`.
fn boxed(a: Point, b: Point, half: f64) -> Rect {
    Rect {
        min: Point::new(a.x.min(b.x), a.y.min(b.y)),
        max: Point::new(a.x.max(b.x), a.y.max(b.y)),
    }
    .inflate(half.ceil() as Nm)
}

/// A point of track or via `p` near `q`.
fn nearest_on(p: &Prim, q: &Prim) -> Point {
    let mid = Point::new((q.a.x + q.b.x) / 2, (q.a.y + q.b.y) / 2);
    let points = [
        p.a,
        p.b,
        Point::new((p.a.x + p.b.x) / 2, (p.a.y + p.b.y) / 2),
    ];
    let mut best = p.a;
    for x in points {
        if x.dist(mid) < best.dist(mid) {
            best = x;
        }
    }
    best
}

/// The distance (from an obstacle's copper) grid points need so that a step between two of them
/// keeps `r` nanometres.
fn on_grid(r: f64, pitch: Nm) -> f64 {
    let p = pitch as f64;
    (r * r + p * p / 4.0)
        .sqrt()
        .max(p * std::f64::consts::FRAC_1_SQRT_2)
}

/// The spacing between two objects that share planes `lo..=hi`.
fn range_gap(
    env: &Env,
    (lo, hi): (usize, usize),
    a: (usize, ObjectClass),
    b: (usize, ObjectClass),
) -> f64 {
    let c = &env.p.constraints;
    let nl = env.layers.len();
    let outer = lo == 0 || hi + 1 == nl;
    let inner = (lo..=hi).any(|l| l != 0 && l + 1 != nl);
    let mut need: f64 = 0.0;
    if outer {
        need = need.max(env.rules.gap(c, false, a, b));
    }
    if inner {
        need = need.max(env.rules.gap(c, true, a, b));
    }
    need
}

/// Whether two tracks or vias of different nets break a spacing rule.
fn too_close(env: &Env, (ga, p): (usize, &Prim), (gb, q): (usize, &Prim)) -> bool {
    let d = segment_segment_distance(p.a, p.b, q.a, q.b);
    if p.via && q.via && d - p.drill - q.drill < env.hole_min - 1.0 {
        return true;
    }
    let (lo, hi) = (p.lo.max(q.lo), p.hi.min(q.hi));
    if lo > hi {
        return false;
    }
    let class = |x: &Prim| {
        if x.via {
            ObjectClass::Via
        } else {
            ObjectClass::Track
        }
    };
    let need = range_gap(env, (lo, hi), (ga, class(p)), (gb, class(q)));
    d - p.half - q.half < need - 1.0
}

/// Append the polyline `pts` on plane `l` as segments, straight runs merged.
fn push_run(segs: &mut Vec<(usize, Point, Point)>, l: usize, pts: &[Point]) {
    let mut out: Vec<Point> = vec![];
    for &p in pts {
        if out.last() == Some(&p) {
            continue;
        }
        if let [.., a, b] = out[..] {
            let (u, v) = (b.minus(a), p.minus(b));
            let cross = i128::from(u.x) * i128::from(v.y) - i128::from(u.y) * i128::from(v.x);
            let dot = i128::from(u.x) * i128::from(v.x) + i128::from(u.y) * i128::from(v.y);
            if cross == 0 && dot > 0 {
                out.pop();
            }
        }
        out.push(p);
    }
    segs.extend(out.windows(2).map(|w| (l, w[0], w[1])));
}

type Planes = Vec<Vec<u16>>;

/// The cells fixed obstacles close for tracks (per routing slot) and vias (per span) of
/// `profile`: board edge, cut-outs, copper, holes, keep-outs and track width regions, with the
/// rules `violation` checks.
fn fixed_maps(
    env: &Env,
    field: &Field,
    slots: &[usize],
    profile: &Profile,
    fixed: &[Placed],
    parts: Parts,
) -> (Planes, Planes) {
    let c = &env.p.constraints;
    let n = field.cols * field.rows;
    let inside = inside_board(env, field);
    let blank: Vec<u16> = inside.iter().map(|&i| if i { 0 } else { CLOSED }).collect();
    let mut track: Planes = vec![blank.clone(); slots.len()];
    let mut via: Planes = vec![blank; profile.spans.len()];
    debug_assert_eq!(inside.len(), n);
    let half = |l: usize| profile.widths[l] as f64 / 2.0;
    let close = |map: &mut Vec<u16>, core: &Core, radius: f64, id: u16| {
        field.cells(core, radius - 1.0, |i| claim(&mut map[i], id));
    };

    // Board edge and cut-outs (DRC-005).
    let edge = |k: ObjectClass| {
        c.board_edge_clearance
            .max(c.matrix_cell(k, ObjectClass::Outline).unwrap_or(0)) as f64
    };
    for &(a, b) in env.edges {
        let core = Core::Segment(a, b);
        for (map, &l) in track.iter_mut().zip(slots) {
            let r = on_grid(edge(ObjectClass::Track) + half(l), field.pitch);
            close(map, &core, r, CLOSED);
        }
        for (map, s) in via.iter_mut().zip(&profile.spans) {
            let r = edge(ObjectClass::Via) + s.diameter as f64 / 2.0;
            close(map, &core, r, CLOSED);
        }
    }
    // The region of the run.
    for (a, b) in env.region.into_iter().flat_map(ring_segments) {
        let core = Core::Segment(a, b);
        for (map, &l) in track.iter_mut().zip(slots) {
            close(map, &core, on_grid(half(l), field.pitch), CLOSED);
        }
        for (map, s) in via.iter_mut().zip(&profile.spans) {
            close(map, &core, s.diameter as f64 / 2.0, CLOSED);
        }
    }
    if parts.keepouts {
        // Keep-outs (DRC-021) and regions whose width limits the track breaks (DRC-022).
        for k in env.track_keepouts {
            for (map, &l) in track.iter_mut().zip(slots).filter(|(_, l)| k.layers[**l]) {
                let r = on_grid(half(l), field.pitch) + 2.0;
                close(map, &k.shape.core, r, CLOSED);
            }
        }
        for k in env.via_keepouts {
            for (map, s) in via.iter_mut().zip(&profile.spans) {
                if (s.lo..=s.hi).any(|l| k.layers[l]) {
                    let r = s.diameter as f64 / 2.0 + 2.0;
                    close(map, &k.shape.core, r, CLOSED);
                }
            }
        }
        for reg in env.p.pcb.regions.values().filter(|r| r.outline.len() >= 3) {
            let core = Core::Polygon(reg.outline.clone());
            for (map, &l) in track.iter_mut().zip(slots) {
                let w = profile.widths[l];
                let bad = reg.min_track_width.is_some_and(|m| w < m)
                    || reg.max_track_width.is_some_and(|m| w > m);
                if bad && reg.applies_to(env.layers[l]) {
                    close(map, &core, on_grid(half(l), field.pitch) + 2.0, CLOSED);
                }
            }
        }
    }
    if !parts.copper {
        return (track, via);
    }

    // Copper (DRC-002).
    let laid = |it: &CopperItem| matches!(it.kind, ItemKind::Track | ItemKind::Via);
    let copper = env.geo.copper.iter().zip(env.classes);
    for (it, class) in copper.filter(|(it, _)| parts.tracks || !laid(it)) {
        if let Some(l) = env.p.pcb.board.stackup.index_of(it.layer) {
            let to = (&mut track, &mut via);
            close_copper(
                (env, field, slots, profile),
                (l, &it.shape, &it.net, *class),
                to,
            );
        }
    }
    if parts.tracks {
        close_placed(env, field, slots, profile, fixed, &mut track, &mut via);
    }
    // Areas tracks of other nets keep out of (DRC-041), but for the surroundings of pads.
    for g in env.guards {
        let Some(k) = slots.iter().position(|&s| env.layers[s] == g.layer) else {
            continue;
        };
        let id = match &g.nets[..] {
            [net] => map_id(env, net),
            _ => CLOSED,
        };
        let half = half(slots[k]);
        let grow = if g.pour { 0.0 } else { half };
        let map = &mut track[k];
        field.cells(&g.shape.core, g.shape.radius + grow, |i| {
            if map[i] == 0 && g.holds(field.center(i), half) {
                map[i] = id;
            }
        });
    }
    // No via on an SMD pad, also not on one of its own net (DRC-036).
    for (l, s) in env.no_via_pads {
        for (map, sp) in via.iter_mut().zip(&profile.spans) {
            if (sp.lo..=sp.hi).contains(l) {
                close(map, &s.core, s.radius + sp.diameter as f64 / 2.0, CLOSED);
            }
        }
    }

    // Holes: copper to hole (DRC-018) and hole to hole (DRC-019, also within a net).
    let hole_gap = |k: ObjectClass| {
        c.matrix_cell(ObjectClass::Hole, k)
            .map_or(c.min_clearance, |m| m.max(c.min_clearance)) as f64
    };
    // Via drills go with their vias.
    let holes = env.geo.holes.iter();
    for h in holes.filter(|h| parts.tracks || !env.p.pcb.vias.contains_key(&h.object_id)) {
        // A slot blocks its whole length.
        let Shape { core, radius: r } = h.shape();
        let id = map_id(env, &h.net);
        for (map, &l) in track.iter_mut().zip(slots) {
            let need = on_grid(hole_gap(ObjectClass::Track) + half(l), field.pitch);
            close(map, &core, r + need, id);
        }
        for (map, s) in via.iter_mut().zip(&profile.spans) {
            let need = hole_gap(ObjectClass::Via) + s.diameter as f64 / 2.0;
            close(map, &core, r + need, id);
            let need = env.hole_min + s.drill as f64 / 2.0;
            close(map, &core, r + need, CLOSED);
        }
    }
    (track, via)
}

/// A net's id in the maps; `CLOSED` for copper without a net.
fn map_id(env: &Env, net: &str) -> u16 {
    env.net_ids
        .get(net)
        .and_then(|&i| u16::try_from(i).ok())
        .unwrap_or(CLOSED)
}

/// Close the cells copper of `net` on plane `l` keeps tracks and vias of `profile` out of.
fn close_copper(
    (env, field, slots, profile): (&Env, &Field, &[usize], &Profile),
    (l, shape, net, class): (usize, &Shape, &str, ObjectClass),
    (track, via): (&mut Planes, &mut Planes),
) {
    let c = &env.p.constraints;
    let (id, group) = (map_id(env, net), env.rules.of(net));
    let inner = l != 0 && l + 1 != env.layers.len();
    if let Some(k) = slots.iter().position(|&s| s == l) {
        let mine = (profile.group, ObjectClass::Track);
        let gap = env.rules.gap(c, inner, mine, (group, class));
        let r = on_grid(gap + profile.widths[l] as f64 / 2.0, field.pitch);
        let map = &mut track[k];
        field.cells(&shape.core, shape.radius + r - 1.0, |i| {
            claim(&mut map[i], id)
        });
    }
    for (map, s) in via.iter_mut().zip(&profile.spans) {
        if (s.lo..=s.hi).contains(&l) {
            let mine = (profile.group, ObjectClass::Via);
            let gap = env.rules.gap(c, inner, mine, (group, class));
            let r = gap + s.diameter as f64 / 2.0;
            field.cells(&shape.core, shape.radius + r - 1.0, |i| {
                claim(&mut map[i], id)
            });
        }
    }
}

/// Close the cells the copper and the drills of `placed` keep `profile` out of.
fn close_placed(
    env: &Env,
    field: &Field,
    slots: &[usize],
    profile: &Profile,
    placed: &[Placed],
    track: &mut Planes,
    via: &mut Planes,
) {
    for pl in placed {
        for (l, s) in &pl.shapes {
            let class = match s.core {
                Core::Segment(a, b) if a == b => ObjectClass::Via,
                _ => ObjectClass::Track,
            };
            let what = (*l, s, pl.net.as_str(), class);
            close_copper((env, field, slots, profile), what, (&mut *track, &mut *via));
        }
        let blind = pl.blind.iter().map(|(v, s)| (*v, s.drill));
        for (v, d) in pl.vias.iter().map(|v| (*v, pl.via_drill)).chain(blind) {
            for (map, s) in via.iter_mut().zip(&profile.spans) {
                let need = env.hole_min + (s.drill + d) as f64 / 2.0 - 1.0;
                field.cells(&Core::Segment(v, v), need, |i| map[i] = CLOSED);
            }
        }
    }
}

/// Cells on the board: inside the outline and outside every cut-out.
fn inside_board(env: &Env, field: &Field) -> Vec<bool> {
    let mut out = vec![false; field.cols * field.rows];
    let mut fill = |ring: &[Point], value: bool| {
        for r in 0..field.rows {
            let y = field.origin.y + r as Nm * field.pitch;
            let mut xs: Vec<f64> = ring_segments(ring)
                .filter(|(a, b)| (a.y > y) != (b.y > y))
                .map(|(a, b)| {
                    a.x as f64 + (y - a.y) as f64 * (b.x - a.x) as f64 / (b.y - a.y) as f64
                })
                .collect();
            xs.sort_by(f64::total_cmp);
            for w in xs.as_chunks::<2>().0 {
                let cell = |x: f64| (x - field.origin.x as f64) / field.pitch as f64;
                let c0 = cell(w[0]).ceil().max(0.0) as usize;
                let c1 = (cell(w[1]).floor() + 1.0).max(0.0) as usize;
                for c in c0..c1.min(field.cols) {
                    out[r * field.cols + c] = value;
                }
            }
        }
    };
    fill(&env.geo.outline, true);
    for cut in &env.geo.cutouts {
        fill(cut, false);
    }
    if let Some(ring) = env.region {
        for (i, on) in out.iter_mut().enumerate() {
            *on = *on && point_in_polygon(field.center(i), ring);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field() -> Field {
        Field {
            origin: Point::new(0, 0),
            pitch: 100_000,
            cols: 40,
            rows: 40,
        }
    }

    #[test]
    fn a_step_between_open_points_keeps_the_distance() {
        // Both ends of a 0.1 mm step at `on_grid(r)` from a point: the step stays r away.
        let r = 325_000.0;
        let d = on_grid(r, 100_000);
        let h = (d * d - 50_000.0 * 50_000.0_f64).sqrt();
        assert!((h - r).abs() < 1.0, "{h}");
        assert!(
            d - r < 5_000.0,
            "the margin is micrometres, not half a cell"
        );
    }

    #[test]
    fn cells_of_a_diagonal_track_match_the_exact_distance() {
        let f = field();
        let core = Core::Segment(
            Point::new(500_000, 600_000),
            Point::new(3_100_000, 2_900_000),
        );
        let mut got = BTreeSet::new();
        f.cells(&core, 340_000.0, |i| {
            got.insert(i);
        });
        let s = Shape {
            core,
            radius: 340_000.0,
        };
        let want: BTreeSet<usize> = (0..f.cols * f.rows)
            .filter(|&i| s.contains(f.center(i)))
            .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn straight_runs_are_merged_and_repeated_points_dropped() {
        let p = |x: Nm, y: Nm| Point::new(x, y);
        let mut segs = vec![];
        push_run(
            &mut segs,
            1,
            &[p(0, 0), p(0, 0), p(10, 0), p(20, 0), p(30, 10), p(40, 20)],
        );
        assert_eq!(segs, vec![(1, p(0, 0), p(20, 0)), (1, p(20, 0), p(40, 20))]);
    }

    #[test]
    fn the_grid_is_shifted_onto_the_most_pads() {
        let xs = [1_030_000, 1_530_000, 2_030_000, 2_110_000];
        assert_eq!(best_phase(xs.into_iter(), 0, 100_000), 30_000);
        assert_eq!(best_phase(std::iter::empty(), 0, 100_000), 0);
    }
}
