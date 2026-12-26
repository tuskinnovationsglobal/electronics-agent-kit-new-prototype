//! Wires for single edits: an orthogonal route between two points of a sheet (`ConnectPins`), and
//! wires that follow the symbols they are attached to (`MoveSymbol`, `RotateSymbol`,
//! `FlipSymbol`).
//!
//! A route never touches a pin, label, wire end or bus entry of another net, crosses other wires
//! only at right angles, and goes around symbols. `follow` keeps every pin and label on the net it
//! was on, or refuses.

use crate::command::CommandError;
use eak_core::geom::{point_segment_distance, segments_intersect};
use eak_core::*;
use eak_engineering::netlist::{self, Netlist};
use eak_engineering::schematic_draw::{self as draw, Bounds, Shape};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

/// Routing grid, nm.
const G: Nm = 1_270_000;
/// Room between a route and what it must not touch, nm; and the least that is not a contact.
const ROOM: Nm = 300_000;
const TOUCH: Nm = 2_000;
/// Grid steps around the two ends that a route may use: at first, and when that is not enough.
const MARGINS: [Nm; 2] = [12, 48];
/// Largest number of grid lines each way; a larger area gets a coarser grid.
const LINES: Nm = 500;
/// Costs, in twentieths of a grid step: a corner, a crossing (counted on both sides of the wire),
/// and per step through a text, beside a body and off the page.
const BEND: u32 = 60;
const CROSS: u32 = 60;
const OVER_TEXT: u32 = 40;
const BESIDE: u32 = 10;
const OFF_PAGE: u32 = 200;
const BLOCKED: u32 = u32::MAX;

type Leg = (Point, Point);

/// The net of each pin, wire and label.
pub(crate) struct Nets {
    pin: BTreeMap<(Id, String), String>,
    wire: BTreeMap<Id, String>,
    label: BTreeMap<Id, String>,
}

impl Nets {
    pub(crate) fn of(nl: &Netlist) -> Nets {
        let ids = |f: fn(&netlist::Net) -> &Vec<Id>| {
            let nets = nl.nets.values();
            nets.flat_map(move |n| f(n).iter().map(move |id| (id.clone(), n.name.clone())))
                .collect()
        };
        Nets {
            pin: nl.pin_net.clone(),
            wire: ids(|n| &n.wire_ids),
            label: ids(|n| &n.label_ids),
        }
    }
}

/// A route that was found, and the symbol it had to run over, if any.
pub(crate) struct Route {
    pub legs: Vec<Leg>,
    pub over: Option<String>,
}

fn on(p: Point, (a, b): Leg) -> bool {
    point_segment_distance(p, a, b) <= ON_SEGMENT_TOL_NM
}

/// A box in nm.
#[derive(Clone, Copy)]
struct Area {
    x0: Nm,
    y0: Nm,
    x1: Nm,
    y1: Nm,
}

impl Area {
    fn of(a: Point, b: Point, room: Nm) -> Area {
        Area {
            x0: a.x.min(b.x) - room,
            y0: a.y.min(b.y) - room,
            x1: a.x.max(b.x) + room,
            y1: a.y.max(b.y) + room,
        }
    }

    fn from(b: Bounds, room: Nm) -> Area {
        Area::of(Point::mm(b.x0, b.y0), Point::mm(b.x1, b.y1), room)
    }
}

/// What a route on one sheet has to respect.
struct Scene {
    /// Points of other nets.
    stops: Vec<Point>,
    /// Wires of other nets, and buses.
    lines: Vec<Leg>,
    /// Wires of the nets that are joined.
    own: Vec<Leg>,
    bodies: Vec<(String, Bounds)>,
    leads: Vec<Bounds>,
    texts: Vec<Bounds>,
    page: Option<Area>,
}

impl Scene {
    fn new(p: &Project, sheet: &str, nets: &Nets, own: &BTreeSet<String>) -> Scene {
        let sch = &p.schematic;
        let here = |id: &Id| id == sheet;
        let mine = |net: Option<&String>| net.is_some_and(|n| own.contains(n));
        let mut s = Scene {
            stops: vec![],
            lines: vec![],
            own: vec![],
            bodies: vec![],
            leads: vec![],
            texts: vec![],
            page: sch
                .sheets
                .get(sheet)
                .map(|s| Area::of(Point::new(0, 0), Point::new(s.width, s.height), 0)),
        };
        for x in sch.symbols.values().filter(|x| here(&x.sheet_id)) {
            let Some(def) = p.library.get(&x.component_id) else {
                continue;
            };
            let body = draw::symbol_body(&def.symbol, x);
            s.bodies.push((x.refdes.clone(), body));
            for q in draw::placed_pins(&def.symbol, x) {
                if !mine(nets.pin.get(&(x.id.clone(), q.number.clone()))) {
                    s.stops.push(q.at);
                }
                // The pin line without its tip.
                let (dx, dy) = q.direction();
                let (ax, ay) = draw::pos(q.at);
                let from = (ax + 0.3 * dx, ay + 0.3 * dy);
                if (q.inner.0 - from.0) * dx + (q.inner.1 - from.1) * dy > 0.0 {
                    s.leads.push(Bounds::of(&[from, q.inner]).inflate(0.15));
                }
            }
            for d in draw::draw_symbol(p, x) {
                if matches!(d.shape, Shape::Text { .. }) {
                    s.texts.push(d.shape.bounds());
                }
            }
        }
        for l in sch.labels.values().filter(|l| here(&l.sheet_id)) {
            if !mine(nets.label.get(&l.id)) {
                s.stops.push(l.position);
            }
            let ink = draw::draw_label(l);
            s.texts.extend(ink.iter().map(|d| d.shape.bounds()));
        }
        let entries = sch.bus_entries.values().filter(|e| here(&e.sheet_id));
        s.stops.extend(entries.map(|e| e.wire_point));
        for w in sch.wires.values().filter(|w| here(&w.sheet_id)) {
            if mine(nets.wire.get(&w.id)) {
                s.own.push((w.a, w.b));
            } else {
                s.lines.push((w.a, w.b));
                s.stops.extend([w.a, w.b]);
            }
        }
        for b in sch.buses.values().filter(|b| here(&b.sheet_id)) {
            s.lines.extend(b.points.windows(2).map(|q| (q[0], q[1])));
        }
        s
    }

    fn is_free(&self, q: Point) -> bool {
        !self.stops.contains(&q) && !self.lines.iter().any(|l| on(q, *l))
    }

    /// The first symbol a wire runs over.
    fn over(&self, legs: &[Leg]) -> Option<String> {
        let runs = |b: &Bounds| {
            let b = b.inflate(-0.05);
            let mut inside = legs
                .iter()
                .map(|(p, q)| b.length_inside(draw::pos(*p), draw::pos(*q)));
            inside.any(|l| l > 0.1)
        };
        let hit = self.bodies.iter().find(|(_, b)| runs(b));
        hit.map(|(refdes, _)| refdes.clone())
    }

    /// Whether wires and labels stand where they join nothing of another net and cross no body.
    fn takes(&self, legs: &[Leg], points: &[Point]) -> bool {
        let clear = |l: &Leg| !self.stops.iter().any(|q| on(*q, *l));
        let ends = legs.iter().flat_map(|l| [l.0, l.1]);
        legs.iter().all(clear)
            && ends.chain(points.iter().copied()).all(|q| self.is_free(q))
            && self.over(legs).is_none()
    }

    /// The cheapest orthogonal path from one of `from` to one of `to`. When not `strict` it may
    /// run over symbols and close to other nets, but still touches none of them.
    fn path(&self, from: &[Point], to: &[Point], margin: Nm, strict: bool) -> Option<Vec<Point>> {
        let all = || from.iter().chain(to);
        let span = Rect::from_points(&all().copied().collect::<Vec<_>>())?.inflate(margin * G);
        let xs = axis(span.min.x, span.max.x, all().map(|q| q.x));
        let ys = axis(span.min.y, span.max.y, all().map(|q| q.y));
        let w = xs.len();
        let mut f = Field::new(xs, ys);
        let room = if strict { ROOM } else { TOUCH };
        for q in &self.stops {
            f.charge(&Area::of(*q, *q, room), BLOCKED, BLOCKED);
        }
        for l in &self.lines {
            f.pass(*l, room);
        }
        if strict {
            for (a, b) in &self.own {
                let area = Area::of(*a, *b, TOUCH);
                f.charge(
                    &area,
                    if a.y == b.y { BLOCKED } else { 0 },
                    if a.x == b.x { BLOCKED } else { 0 },
                );
            }
            for (_, b) in &self.bodies {
                f.charge(&Area::from(*b, -50_000), BLOCKED, BLOCKED);
                f.charge(&Area::from(*b, 900_000), BESIDE, BESIDE);
            }
            for b in &self.leads {
                f.charge(&Area::from(*b, 0), BLOCKED, BLOCKED);
            }
        } else {
            for (_, b) in &self.bodies {
                f.charge(&Area::from(*b, -50_000), OFF_PAGE, OFF_PAGE);
            }
        }
        for b in &self.texts {
            f.charge(&Area::from(*b, 0), OVER_TEXT, OVER_TEXT);
        }
        if let Some(page) = &self.page {
            f.outside(page);
        }
        let nodes = |v: &[Point]| -> Vec<usize> {
            v.iter()
                .filter_map(|q| {
                    let x = f.xs.binary_search(&q.x).ok()?;
                    let y = f.ys.binary_search(&q.y).ok()?;
                    Some(y * w + x)
                })
                .collect()
        };
        f.search(&nodes(from), &nodes(to))
    }

    fn route(&self, from: &[Point], to: &[Point]) -> Option<Route> {
        if from.iter().any(|q| to.contains(q)) {
            return Some(Route {
                legs: vec![],
                over: None,
            });
        }
        let tries = [(MARGINS[0], true), (MARGINS[1], true), (MARGINS[1], false)];
        let path = tries
            .into_iter()
            .find_map(|(margin, strict)| self.path(from, to, margin, strict))?;
        let legs: Vec<Leg> = path.windows(2).map(|q| (q[0], q[1])).collect();
        Some(Route {
            over: self.over(&legs),
            legs,
        })
    }
}

/// Grid lines from `lo` to `hi`, and the lines of the ends, which may be off the grid.
fn axis(lo: Nm, hi: Nm, ends: impl Iterator<Item = Nm>) -> Vec<Nm> {
    let step = G * ((hi - lo) / (LINES * G) + 1);
    let mut v: Vec<Nm> = (lo.div_euclid(step)..=hi.div_euclid(step) + 1)
        .map(|k| k * step)
        .chain(ends)
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The cost of each step on the grid lines `xs` and `ys`.
struct Field {
    xs: Vec<Nm>,
    ys: Vec<Nm>,
    /// To the right of, and up from, each node.
    right: Vec<u32>,
    up: Vec<u32>,
    /// A corner here would lie on a wire of another net.
    straight: Vec<bool>,
}

impl Field {
    fn new(xs: Vec<Nm>, ys: Vec<Nm>) -> Field {
        let (w, h) = (xs.len(), ys.len());
        let cost = |v: &[Nm], i: usize| {
            let long = v.get(i + 1).map(|b| ((b - v[i]) / (G / 20)).max(1));
            long.map_or(BLOCKED, |l| l as u32)
        };
        let nodes = move || (0..h).flat_map(move |y| (0..w).map(move |x| (x, y)));
        Field {
            right: nodes().map(|(x, _)| cost(&xs, x)).collect(),
            up: nodes().map(|(_, y)| cost(&ys, y)).collect(),
            straight: vec![false; w * h],
            xs,
            ys,
        }
    }

    /// Lines strictly inside, and steps that overlap, the range from `lo` to `hi`.
    fn span(v: &[Nm], lo: Nm, hi: Nm) -> (std::ops::Range<usize>, std::ops::Range<usize>) {
        let first = v.partition_point(|q| *q <= lo);
        let end = v.partition_point(|q| *q < hi).max(first);
        (first..end, first.saturating_sub(1)..end)
    }

    /// Add to the cost, per grid step, of the horizontal and vertical steps that meet an area.
    fn charge(&mut self, a: &Area, across: u32, upright: u32) {
        let w = self.xs.len();
        let (columns, steps_x) = Field::span(&self.xs, a.x0, a.x1);
        let (rows, steps_y) = Field::span(&self.ys, a.y0, a.y1);
        for y in rows {
            for x in steps_x.clone() {
                add(&mut self.right[y * w + x], across);
            }
        }
        for y in steps_y {
            for x in columns.clone() {
                add(&mut self.up[y * w + x], upright);
            }
        }
    }

    /// A wire of another net: cross it at a right angle, without a corner on it.
    fn pass(&mut self, (a, b): Leg, room: Nm) {
        let area = Area::of(a, b, room);
        if a.y == b.y {
            self.charge(&area, BLOCKED, CROSS);
        } else if a.x == b.x {
            self.charge(&area, CROSS, BLOCKED);
        }
        let w = self.xs.len();
        let (columns, steps_x) = Field::span(&self.xs, area.x0, area.x1);
        let (rows, steps_y) = Field::span(&self.ys, area.y0, area.y1);
        for y in rows {
            for x in columns.clone() {
                let q = Point::new(self.xs[x], self.ys[y]);
                if point_segment_distance(q, a, b) <= room as f64 {
                    self.straight[y * w + x] = true;
                }
            }
        }
        if a.x == b.x || a.y == b.y {
            return;
        }
        for y in steps_y {
            for x in steps_x.clone() {
                let q = Point::new(self.xs[x], self.ys[y]);
                if let Some(&to) = self.xs.get(x + 1) {
                    if segments_intersect(q, Point::new(to, q.y), a, b) {
                        add(&mut self.right[y * w + x], CROSS);
                    }
                }
                if let Some(&to) = self.ys.get(y + 1) {
                    if segments_intersect(q, Point::new(q.x, to), a, b) {
                        add(&mut self.up[y * w + x], CROSS);
                    }
                }
            }
        }
    }

    fn outside(&mut self, page: &Area) {
        let w = self.xs.len();
        for i in 0..self.right.len() {
            let (x, y) = (self.xs[i % w], self.ys[i / w]);
            if x < page.x0 || x > page.x1 || y < page.y0 || y > page.y1 {
                add(&mut self.right[i], OFF_PAGE);
                add(&mut self.up[i], OFF_PAGE);
            }
        }
    }

    /// Dijkstra over (node, direction). The result holds the two ends and the corners.
    fn search(&self, from: &[usize], to: &[usize]) -> Option<Vec<Point>> {
        const START: usize = 4;
        let w = self.xs.len();
        let n = self.right.len();
        let mut goal = vec![false; n];
        for &i in to {
            goal[i] = true;
        }
        let mut best = vec![u32::MAX; n * 5];
        let mut back = vec![usize::MAX; n * 5];
        let mut heap = BinaryHeap::new();
        for &i in from {
            best[i * 5 + START] = 0;
            heap.push(Reverse((0u32, i * 5 + START)));
        }
        while let Some(Reverse((cost, state))) = heap.pop() {
            if cost > best[state] {
                continue;
            }
            let (i, dir) = (state / 5, state % 5);
            if goal[i] {
                return Some(self.corners(&back, state));
            }
            for next in 0..START {
                let turned = dir != START && dir != next;
                // Directions: right, up, left, down.
                if turned && (self.straight[i] || dir % 2 == next % 2) {
                    continue;
                }
                let (j, step) = match next {
                    0 => (i + 1, self.right[i]),
                    1 => (i + w, self.up[i]),
                    2 if i % w > 0 => (i - 1, self.right[i - 1]),
                    3 if i >= w => (i - w, self.up[i - w]),
                    _ => continue,
                };
                if step == BLOCKED {
                    continue;
                }
                // Of two equal routes the one that leaves sideways.
                let first = u32::from(dir == START && next % 2 == 1);
                let bend = if turned { BEND } else { 0 };
                let total = cost.saturating_add(step).saturating_add(bend + first);
                let to = j * 5 + next;
                if total < best[to] {
                    best[to] = total;
                    back[to] = state;
                    heap.push(Reverse((total, to)));
                }
            }
        }
        None
    }

    fn corners(&self, back: &[usize], end: usize) -> Vec<Point> {
        let w = self.xs.len();
        let at = |s: usize| Point::new(self.xs[s / 5 % w], self.ys[s / 5 / w]);
        let mut path = vec![at(end)];
        let mut state = end;
        while back[state] != usize::MAX {
            let before = back[state];
            if back[before] == usize::MAX || before % 5 != state % 5 {
                path.push(at(before));
            }
            state = before;
        }
        path.reverse();
        path
    }
}

fn add(cost: &mut u32, more: u32) {
    *cost = cost.saturating_add(more);
}

/// `at`, then the points of the wires of `own` that hang together with it, where a wire may end.
fn joined(p: &Project, sheet: &str, nets: &Nets, own: &BTreeSet<String>, at: Point) -> Vec<Point> {
    let mine =
        |w: &&Wire| w.sheet_id == sheet && nets.wire.get(&w.id).is_some_and(|n| own.contains(n));
    let mut rest: Vec<Leg> = p
        .schematic
        .wires
        .values()
        .filter(mine)
        .map(|w| (w.a, w.b))
        .collect();
    let mut found: Vec<Leg> = vec![];
    loop {
        let near = |l: &Leg| {
            let meets = |o: &Leg| on(l.0, *o) || on(l.1, *o) || on(o.0, *l) || on(o.1, *l);
            on(at, *l) || found.iter().any(meets)
        };
        let (hit, others): (Vec<Leg>, Vec<Leg>) = rest.into_iter().partition(near);
        if hit.is_empty() {
            break;
        }
        found.extend(hit);
        rest = others;
    }
    let mut points = vec![at];
    for (a, b) in found {
        points.extend([a, b]);
        let (lo, hi) = (a.min(b), a.max(b));
        let steps = |lo: Nm, hi: Nm| (lo.div_euclid(G) + 1..=hi.div_euclid(G)).map(|k| k * G);
        if a.y == b.y {
            points.extend(steps(lo.x, hi.x).map(|x| Point::new(x, a.y)));
        } else if a.x == b.x {
            points.extend(steps(lo.y, hi.y).map(|y| Point::new(a.x, y)));
        }
    }
    points
}

/// The wires that join `a` and `b`, of the nets `own`, on one sheet. No legs when wires join them
/// already; `None` when there is no way that does not touch another net.
pub(crate) fn connect(
    p: &Project,
    sheet: &str,
    nets: &Nets,
    own: &BTreeSet<String>,
    a: Point,
    b: Point,
) -> Option<Route> {
    let scene = Scene::new(p, sheet, nets, own);
    let ends = |at: Point| -> Vec<Point> {
        let all = joined(p, sheet, nets, own, at).into_iter();
        all.enumerate()
            .filter(|(i, q)| *i == 0 || scene.is_free(*q))
            .map(|(_, q)| q)
            .collect()
    };
    scene.route(&ends(a), &ends(b))
}

/// The net of a pin.
pub(crate) fn net_of(nets: &Nets, symbol: &str, pin: &str) -> Option<String> {
    nets.pin.get(&(symbol.into(), pin.into())).cloned()
}

// ---- wires that follow a symbol

struct Pin {
    old: Point,
    new: Point,
    net: String,
    /// Unit direction away from the body, before and after.
    out: (Point, Point),
}

impl Pin {
    fn moved(&self) -> bool {
        self.old != self.new
    }
}

/// Wires, pins, labels and bus entries that hang together on a sheet without the help of names.
#[derive(Default)]
struct Island {
    wires: Vec<Id>,
    pins: Vec<usize>,
    labels: Vec<Id>,
    /// Bus entries, and labels on a bus: these stay where they are.
    fixed: Vec<Point>,
}

/// Redraw the wiring of the symbols `moved` between `before` and `p`, so that every pin and label
/// stays on its net. Returns the new wires and warnings.
pub(crate) fn follow(
    p: &mut Project,
    before: &Project,
    moved: &BTreeSet<Id>,
) -> Result<(Vec<Id>, Vec<String>), CommandError> {
    let nl = netlist::build(before);
    let mut nets = Nets::of(&nl);
    let (mut created, mut warnings) = (vec![], vec![]);
    let sheets: BTreeSet<Id> = moved
        .iter()
        .filter_map(|id| Some(before.schematic.symbols.get(id)?.sheet_id.clone()))
        .collect();
    for sheet in &sheets {
        let pins = pins_of(before, p, sheet, &nets);
        let islands = islands(before, sheet, &pins);
        let mut links: Vec<(Point, Point, String)> = vec![];
        let mut freed: BTreeMap<String, Vec<Id>> = BTreeMap::new();
        // What hangs on moved pins alone moves along; the rest is taken off the pins first, so
        // that nothing old is in the way.
        let mut along = vec![];
        for island in &islands {
            match shift_of(island, &pins, before) {
                Some(way) => along.push((island, way)),
                None => take_off(p, island, &pins, &mut links, &mut freed),
            }
        }
        for (island, way) in &along {
            shift(p, before, island, way);
        }
        let stuck: Vec<bool> = along
            .iter()
            .map(|(island, _)| {
                let own = BTreeSet::from([pins[island.pins[0]].net.clone()]);
                let sch = &p.schematic;
                let legs = island.wires.iter().filter_map(|id| sch.wires.get(id));
                let legs: Vec<Leg> = legs.map(|w| (w.a, w.b)).collect();
                let names = island.labels.iter().filter_map(|id| sch.labels.get(id));
                let points: Vec<Point> = names.map(|l| l.position).collect();
                !Scene::new(p, sheet, &nets, &own).takes(&legs, &points)
            })
            .collect();
        for ((island, _), stuck) in along.iter().zip(stuck) {
            if stuck {
                shift(p, before, island, &|q: Point| q);
                take_off(p, island, &pins, &mut links, &mut freed);
            }
        }
        links.sort_by_key(|(a, b, _)| ((a.x - b.x).abs() + (a.y - b.y).abs(), *a, *b));
        for (from, to, net) in links {
            let own = BTreeSet::from([net.clone()]);
            let Some(route) = connect(p, sheet, &nets, &own, from, to) else {
                return Err(refusal(&net));
            };
            if let Some(over) = route.over {
                warnings.push(format!("the wire of net {net} runs over {over}; use MoveSymbol to make room, or LayoutSchematic to redraw the sheet"));
            }
            for (a, b) in route.legs {
                let old = freed.get_mut(&net).and_then(Vec::pop);
                let id = old.unwrap_or_else(|| {
                    let id = new_id("wir");
                    created.push(id.clone());
                    id
                });
                nets.wire.insert(id.clone(), net.clone());
                let sheet_id = sheet.clone();
                let wire = Wire {
                    id: id.clone(),
                    sheet_id,
                    a,
                    b,
                };
                p.schematic.wires.insert(id, wire);
            }
        }
    }
    // The proof: nothing that was together is apart now.
    let now = Nets::of(&netlist::build(p));
    let mut joined: BTreeMap<&String, BTreeSet<&String>> = BTreeMap::new();
    for net in nl.nets.values() {
        let pins = net.pins.iter();
        let pins = pins.map(|q| now.pin.get(&(q.symbol_id.clone(), q.pin.clone())));
        let labels = net.label_ids.iter().map(|id| now.label.get(id));
        let after: BTreeSet<Option<&String>> = pins.chain(labels).collect();
        if after.len() > 1 {
            return Err(refusal(&net.name));
        }
        if let Some(Some(name)) = after.first() {
            joined.entry(*name).or_default().insert(&net.name);
        }
    }
    for old in joined.values().filter(|old| old.len() > 1) {
        let names: Vec<&str> = old.iter().map(|n| n.as_str()).collect();
        warnings.push(format!(
            "{} are now ONE net, because a moved pin touches a pin or wire of another net; Undo if you do not want that",
            names.join(" and ")
        ));
    }
    Ok((created, warnings))
}

fn refusal(net: &str) -> CommandError {
    CommandError::Precondition(format!(
        "move: from there no wire reaches the rest of net {net} without touching another net; call MoveSymbol with a position that has a free grid step around its pins, or LayoutSchematic to redraw the sheet. Nothing was changed"
    ))
}

fn pins_of(before: &Project, after: &Project, sheet: &str, nets: &Nets) -> Vec<Pin> {
    let mut v = vec![];
    for s in before.schematic.symbols.values() {
        let (Some(def), Some(now)) = (
            before.library.get(&s.component_id),
            after.schematic.symbols.get(&s.id),
        ) else {
            continue;
        };
        if s.sheet_id != sheet {
            continue;
        }
        let old = draw::placed_pins(&def.symbol, s);
        let new = draw::placed_pins(&def.symbol, now);
        for (a, b) in old.iter().zip(&new) {
            let away = |q: &draw::PlacedPin| {
                let (x, y) = q.direction();
                Point::new(-x.round() as Nm, -y.round() as Nm)
            };
            v.push(Pin {
                old: a.at,
                new: b.at,
                net: net_of(nets, &s.id, &a.number).unwrap_or_default(),
                out: (away(a), away(b)),
            });
        }
    }
    v
}

/// The islands with a pin that moved and anything else.
fn islands(p: &Project, sheet: &str, pins: &[Pin]) -> Vec<Island> {
    let sch = &p.schematic;
    let here = |id: &Id| id == sheet;
    let wires: Vec<&Wire> = sch.wires.values().filter(|w| here(&w.sheet_id)).collect();
    let labels: Vec<&NetLabel> = sch.labels.values().filter(|l| here(&l.sheet_id)).collect();
    let entries: Vec<Point> = sch
        .bus_entries
        .values()
        .filter(|e| here(&e.sheet_id))
        .map(|e| e.wire_point)
        .collect();
    let on_bus = |q: Point| {
        let mut buses = sch.buses.values().filter(|b| here(&b.sheet_id));
        buses.any(|b| b.touches(q, ON_SEGMENT_TOL_NM))
    };
    let mut seen = vec![false; pins.len()];
    let mut out = vec![];
    for (first, start) in pins.iter().enumerate() {
        if seen[first] || !start.moved() {
            continue;
        }
        let at = start.old;
        let mut legs: Vec<Leg> = vec![];
        let mut taken: BTreeSet<&Id> = BTreeSet::new();
        loop {
            let near = |w: &&&Wire| {
                let l = (w.a, w.b);
                let meets = |o: &Leg| on(l.0, *o) || on(l.1, *o) || on(o.0, l) || on(o.1, l);
                !taken.contains(&w.id) && (on(at, l) || legs.iter().any(meets))
            };
            let hit: Vec<&&Wire> = wires.iter().filter(near).collect();
            if hit.is_empty() {
                break;
            }
            for w in hit {
                taken.insert(&w.id);
                legs.push((w.a, w.b));
            }
        }
        let touches = |q: Point| q == at || legs.iter().any(|l| on(q, *l));
        let mut island = Island {
            wires: taken.into_iter().cloned().collect(),
            ..Island::default()
        };
        for (i, q) in pins.iter().enumerate() {
            if touches(q.old) {
                seen[i] = true;
                island.pins.push(i);
            }
        }
        for l in labels.iter().filter(|l| touches(l.position)) {
            island.labels.push(l.id.clone());
            if on_bus(l.position) {
                island.fixed.push(l.position);
            }
        }
        let bound = entries.iter().copied().filter(|q| touches(*q));
        island.fixed.extend(bound);
        let alone = island.wires.is_empty()
            && island.labels.is_empty()
            && island.fixed.is_empty()
            && island.pins.len() == 1;
        if !alone {
            out.push(island);
        }
    }
    out
}

type Way = Box<dyn Fn(Point) -> Point>;

/// How an island moves as a whole: with its pins when they all move alike, turned with a single
/// pin whose symbol was turned. `None` when a part of it has to stay.
fn shift_of(island: &Island, pins: &[Pin], before: &Project) -> Option<Way> {
    let first = &pins[island.pins[0]];
    let by = first.new.minus(first.old);
    let alike = |i: &usize| {
        let q = &pins[*i];
        q.new.minus(q.old) == by && q.out.0 == q.out.1
    };
    if !island.fixed.is_empty() {
        return None;
    }
    if island.pins.iter().all(alike) {
        return Some(Box::new(move |q: Point| q.plus(by)));
    }
    let (old, new, (from, to)) = (first.old, first.new, first.out);
    if island.pins.len() > 1 || from == Point::new(0, 0) || to == Point::new(0, 0) {
        return None;
    }
    // (cos, sin) of the turn.
    let c = from.x * to.x + from.y * to.y;
    let s = from.x * to.y - from.y * to.x;
    let turn = move |q: Point| {
        let d = q.minus(old);
        new.plus(Point::new(c * d.x - s * d.y, s * d.x + c * d.y))
    };
    // A port is always drawn upright: its wire must not arrive from the side it is drawn on.
    let wrong = island.labels.iter().any(|id| {
        let l = &before.schematic.labels[id];
        let away = turn(l.position).minus(new);
        let up = draw::power_style(l) == PowerStyle::Rail;
        l.kind == LabelKind::Power && away.x == 0 && if up { away.y < 0 } else { away.y > 0 }
    });
    (!wrong).then(|| Box::new(turn) as Way)
}

/// Put the wires and labels of an island where `way` takes them from their place in `before`.
fn shift(p: &mut Project, before: &Project, island: &Island, way: &dyn Fn(Point) -> Point) {
    for id in &island.wires {
        let old = &before.schematic.wires[id];
        if let Some(w) = p.schematic.wires.get_mut(id) {
            (w.a, w.b) = (way(old.a), way(old.b));
        }
    }
    let turned = |v: Point| way(v).minus(way(Point::new(0, 0)));
    for id in &island.labels {
        let old = &before.schematic.labels[id];
        if let Some(l) = p.schematic.labels.get_mut(id) {
            l.position = way(old.position);
            l.orientation = old.orientation.and_then(|o| {
                let v = match o {
                    LabelOrientation::Right => Point::new(1, 0),
                    LabelOrientation::Left => Point::new(-1, 0),
                    LabelOrientation::Up => Point::new(0, 1),
                    LabelOrientation::Down => Point::new(0, -1),
                };
                LabelOrientation::towards(turned(v))
            });
        }
    }
}

/// Take the wires off the moved pins of an island, back to the first point that something else
/// uses, and note what each pin has to be joined to again.
fn take_off(
    p: &mut Project,
    island: &Island,
    pins: &[Pin],
    links: &mut Vec<(Point, Point, String)>,
    freed: &mut BTreeMap<String, Vec<Id>>,
) {
    let sch = &mut p.schematic;
    let own: Vec<&Pin> = island.pins.iter().map(|i| &pins[*i]).collect();
    let mut wires: Vec<Id> = island.wires.clone();
    let mut held: Vec<Point> = island.fixed.clone();
    held.extend(island.labels.iter().map(|id| sch.labels[id].position));
    held.extend(own.iter().filter(|q| !q.moved()).map(|q| q.old));
    let movers = |at: Point, but: &Pin| {
        let mut others = own.iter().filter(|q| q.moved() && !std::ptr::eq(**q, but));
        others.find(|q| q.old == at).map(|q| q.new)
    };
    for pin in own.iter().filter(|q| q.moved()) {
        let mut at = pin.old;
        let to = loop {
            let leg = |id: &Id| (sch.wires[id].a, sch.wires[id].b);
            let ends = |id: &&Id| leg(id).0 == at || leg(id).1 == at;
            let through = wires.iter().any(|id| !ends(&id) && on(at, leg(id)));
            let here: Vec<Id> = wires.iter().filter(ends).cloned().collect();
            if held.contains(&at) || through || here.len() > 1 {
                break Some(at);
            }
            // Of two pins in one place the first takes the wire along, the other follows it.
            if at != pin.old || here.is_empty() {
                if let Some(new) = movers(at, pin) {
                    break Some(new);
                }
            }
            let Some(id) = here.first() else {
                break None;
            };
            let (a, b) = leg(id);
            at = if a == at { b } else { a };
            wires.retain(|w| w != id);
            sch.wires.remove(id);
            freed.entry(pin.net.clone()).or_default().push(id.clone());
        };
        if let Some(to) = to.filter(|to| *to != pin.new) {
            links.push((pin.new, to, pin.net.clone()));
        }
    }
}
