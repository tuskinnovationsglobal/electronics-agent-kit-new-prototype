//! `TidySheet`: re-arrange the symbols of one sheet without changing a single connection.
//!
//! 1. The sheet's wiring is split into *islands*: pins, labels, bus entries and wires joined by
//!    geometry alone. The netlist builder itself finds them, so the rules cannot drift apart.
//! 2. Symbols are packed from the top of the sheet in natural designator order, two-pin parts
//!    beside the IC they share nets with, on the grid, inside the sheet, clear of what stays put.
//! 3. An island whose pins all moved alike moves with them. Any other island is wired again pin
//!    to pin. A wire may cross foreign wires but never touch a foreign pin, wire end, label or
//!    symbol body; where no such wire exists both sides get a label of the same net instead. Of
//!    the wires that exist it takes one that runs through no power port of another net, if any.
//! 4. The netlist of the result is compared with the original. Any difference refuses the
//!    command. All work happens on a copy, so a refusal leaves the project untouched.
//!
//! All this is for sheets `LayoutSchematic` refuses, such as those with buses. On any other sheet
//! `TidySheet` is that layout (ADR-0112): moving parts and wires as they are cannot draw a sheet
//! better than laying it out from its netlist, and used to ruin sheets that were laid out. It
//! never adds a readability error.

use crate::command::{connection_points_of, symbol_bounds_nm, Applied, CommandError};
use crate::schematic_layout::layout_sheet;
use eak_core::geom::{point_segment_distance, to_mm};
use eak_core::*;
use eak_engineering::netlist::{self, Netlist};
use eak_engineering::schematic_draw::{self as draw, pos, Bounds};
use eak_validation::{readability, report::Severity};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// Placement grid (2.54 mm).
const GRID: Nm = 2_540_000;
/// Smallest symbol cell side.
const MIN_CELL: Nm = 4 * GRID;
/// (sheet margin, gap between blocks) in grid steps, roomiest first.
const SPACINGS: [(Nm, Nm); 5] = [(10, 6), (10, 4), (5, 3), (5, 2), (5, 1)];
/// Height parts may stack to beside a small IC: three two-pin parts.
const STACK: Nm = 17 * GRID;
/// How far, in grid steps, a wire may detour around obstacles.
const DETOUR: Nm = 16;
/// Designator prefixes of parts that belong beside the IC they serve.
const SATELLITES: [&str; 8] = ["C", "R", "L", "D", "FB", "F", "X", "Y"];

fn snap_down(v: Nm) -> Nm {
    v - v.rem_euclid(GRID)
}

fn snap_up(v: Nm) -> Nm {
    -snap_down(-v)
}

/// Designator order people expect: C2 before C10.
pub(crate) fn natural_key(refdes: &str) -> (String, u64, String) {
    let digits = refdes
        .find(|c: char| c.is_ascii_digit())
        .unwrap_or(refdes.len());
    let (prefix, rest) = refdes.split_at(digits);
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let (number, suffix) = rest.split_at(end);
    let number = if number.is_empty() {
        0
    } else {
        number.parse().unwrap_or(u64::MAX)
    };
    let prefix = prefix.trim_end_matches('?').to_uppercase();
    (prefix, number, suffix.to_string())
}

pub(crate) fn tidy_sheet(p: &mut Project, sheet: &Id) -> Result<Applied, CommandError> {
    if !p.schematic.symbols.values().any(|s| s.sheet_id == *sheet) {
        return Err(CommandError::NothingTo("tidy: sheet has no symbols".into()));
    }
    match layout_sheet(p, sheet) {
        Ok(done) => Ok(done),
        Err(CommandError::NothingTo(_)) => Err(CommandError::NothingTo(
            "tidy: the sheet is laid out already".into(),
        )),
        Err(first) => pack_sheet(p, sheet).map_err(|e| match e {
            CommandError::Precondition(why) => {
                CommandError::Precondition(format!("{why}. The layout says: {first}"))
            }
            e => e,
        }),
    }
}

/// Pack the symbols and keep the drawing's own wiring where it can stay.
fn pack_sheet(p: &mut Project, sheet: &Id) -> Result<Applied, CommandError> {
    let before = netlist::build(p);
    let geometry = islands(p, sheet);
    let mut next = p.clone();
    for (id, at) in layout(p, sheet, &before, &geometry)? {
        if let Some(s) = next.schematic.symbols.get_mut(&id) {
            s.position = at;
        }
    }
    let applied = rewire(p, &mut next, sheet, &before, &geometry)?;
    if next.schematic == p.schematic {
        return Err(CommandError::NothingTo(
            "tidy: every symbol and wire is where this command puts it".into(),
        ));
    }
    prove_unchanged(&before, &netlist::build(&next))?;
    let was = readability::run(p, Some(sheet)).report.errors;
    let found = readability::run(&next, Some(sheet)).report;
    let is = found.errors;
    if is > was {
        let mut worst = found.findings.iter();
        let worst = worst.find(|f| f.severity == Severity::Error);
        let worst = worst.map(|f| f.message.as_str()).unwrap_or_default();
        return Err(CommandError::Precondition(format!(
            "tidy: the new drawing would have {is} readability error(s), the present one has {was}: {worst}. Nothing was changed"
        )));
    }
    *p = next;
    Ok(applied)
}

/// Refuse a result whose connectivity, net names included, is not exactly the original one.
pub(crate) fn prove_unchanged(before: &Netlist, after: &Netlist) -> Result<(), CommandError> {
    let mut changed: BTreeSet<&str> = BTreeSet::new();
    for (a, b) in [(before, after), (after, before)] {
        for net in a.nets.values() {
            let same = b
                .nets
                .get(&net.name)
                .is_some_and(|n| n.pins == net.pins && n.has_power_port == net.has_power_port);
            if !same {
                changed.insert(&net.name);
            }
        }
    }
    let buses_same = before.buses == after.buses && before.bus_entries == after.bus_entries;
    if changed.is_empty() && buses_same {
        return Ok(());
    }
    let mut what: Vec<&str> = changed.iter().take(5).copied().collect();
    if changed.len() > what.len() {
        what.push("...");
    }
    if !buses_same {
        what.push("bus connections");
    }
    Err(CommandError::Integrity(format!(
        "the new drawing would change connectivity ({} net(s): {}); nothing was changed",
        changed.len(),
        what.join(", ")
    )))
}

/// The sheet's netlist when labels join nothing by name: each net is one island.
pub(crate) fn islands(p: &Project, sheet: &Id) -> Netlist {
    let mut q = p.clone();
    let s = &mut q.schematic;
    s.symbols.retain(|_, x| x.sheet_id == *sheet);
    s.wires.retain(|_, x| x.sheet_id == *sheet);
    s.labels.retain(|_, x| x.sheet_id == *sheet);
    s.buses.retain(|_, x| x.sheet_id == *sheet);
    s.bus_entries.retain(|_, x| x.sheet_id == *sheet);
    for l in s.labels.values_mut() {
        l.name = format!("tidy:{}", l.id);
        l.kind = LabelKind::Net;
        l.scope = NetScope::Local;
    }
    netlist::build(&q)
}

/// Labels that are bus ports. They name a bus, not a net, and stay on it.
fn port_labels(geometry: &Netlist) -> BTreeSet<&Id> {
    geometry
        .buses
        .values()
        .flat_map(|b| &b.port_label_ids)
        .collect()
}

// ---- placement

struct Part {
    id: Id,
    key: (String, u64, String),
    pins: usize,
    /// Bounds relative to the symbol origin.
    left: Nm,
    top: Nm,
    /// Cell size, on the grid, with one step to spare for snapping the origin.
    w: Nm,
    h: Nm,
}

/// Parts placed as one unit: (part, x, y down from the top left corner).
struct Block {
    cells: Vec<(usize, Nm, Nm)>,
    w: Nm,
    h: Nm,
}

/// New symbol origins, or why the sheet cannot be laid out.
fn layout(
    p: &Project,
    sheet: &Id,
    before: &Netlist,
    geometry: &Netlist,
) -> Result<BTreeMap<Id, Point>, CommandError> {
    let mut parts: Vec<Part> = p
        .schematic
        .symbols
        .values()
        .filter(|s| s.sheet_id == *sheet)
        .map(|s| {
            let (min_x, min_y, max_x, max_y) = symbol_bounds_nm(p, s);
            Part {
                id: s.id.clone(),
                key: natural_key(&s.refdes),
                pins: connection_points_of(p, s).len(),
                left: min_x - s.position.x,
                top: max_y - s.position.y,
                w: snap_up((max_x - min_x).max(MIN_CELL)) + GRID,
                h: snap_up((max_y - min_y).max(MIN_CELL)) + GRID,
            }
        })
        .collect();
    parts.sort_by(|a, b| (&a.key, &a.id).cmp(&(&b.key, &b.id)));
    let groups = group_parts(&parts, before);
    let fixed = fixed_areas(p, sheet, geometry);
    let sh = &p.schematic.sheets[sheet];
    SPACINGS
        .iter()
        .find_map(|(margin, gap)| pack(&parts, &groups, sh, &fixed, margin * GRID, gap * GRID))
        .ok_or_else(|| {
            CommandError::Precondition(format!(
                "tidy: the {} symbol(s) of sheet '{}' do not fit on it ({:.0} x {:.0} mm); enlarge the sheet or move symbols to another one. Nothing was changed",
                parts.len(),
                sh.name,
                to_mm(sh.width),
                to_mm(sh.height)
            ))
        })
}

/// Each multi-pin part followed by the two-pin parts that serve it, then the parts on their own.
fn group_parts(parts: &[Part], before: &Netlist) -> Vec<(usize, Vec<usize>)> {
    let mut nets_of: BTreeMap<&Id, BTreeSet<&str>> = BTreeMap::new();
    for net in before.nets.values() {
        for pin in &net.pins {
            nets_of.entry(&pin.symbol_id).or_default().insert(&net.name);
        }
    }
    let none = BTreeSet::new();
    let nets = |i: usize| nets_of.get(&parts[i].id).unwrap_or(&none);
    let mut served: BTreeMap<usize, Vec<usize>> = (0..parts.len())
        .filter(|&i| parts[i].pins > 2)
        .map(|i| (i, vec![]))
        .collect();
    let anchors: Vec<usize> = served.keys().copied().collect();
    let mut alone = vec![];
    for (i, part) in parts.iter().enumerate() {
        if part.pins > 2 {
            continue;
        }
        let satellite = part.pins == 2 && SATELLITES.contains(&part.key.0.as_str());
        // A net shared with few pins says more about where a part belongs than a supply rail.
        let score = |anchor: usize| -> usize {
            nets(i)
                .intersection(nets(anchor))
                .map(|n| 1_000_000 / before.nets[*n].pins.len().max(1))
                .sum()
        };
        let best = anchors
            .iter()
            .filter(|_| satellite)
            .map(|&a| (score(a), parts[a].pins, Reverse(a)))
            .filter(|(score, ..)| *score > 0)
            .max();
        match best {
            Some((_, _, Reverse(a))) => served.entry(a).or_default().push(i),
            None => alone.push((i, vec![])),
        }
    }
    served.into_iter().chain(alone).collect()
}

/// Areas of the sheet that hold drawings a tidy does not move: buses, bus entries, and wires
/// and labels that reach no pin.
fn fixed_areas(p: &Project, sheet: &Id, geometry: &Netlist) -> Vec<Rect> {
    let s = &p.schematic;
    let moving: BTreeSet<&Id> = geometry
        .nets
        .values()
        .filter(|n| !n.pins.is_empty())
        .flat_map(|n| n.wire_ids.iter().chain(&n.label_ids))
        .collect();
    let mut runs: Vec<Vec<Point>> = vec![];
    for w in s.wires.values() {
        if w.sheet_id == *sheet && !moving.contains(&w.id) {
            runs.push(vec![w.a, w.b]);
        }
    }
    for l in s.labels.values() {
        if l.sheet_id == *sheet && !moving.contains(&l.id) {
            runs.push(vec![l.position]);
        }
    }
    for e in s.bus_entries.values().filter(|e| e.sheet_id == *sheet) {
        runs.push(vec![e.bus_point, e.wire_point]);
    }
    for b in s.buses.values().filter(|b| b.sheet_id == *sheet) {
        runs.extend(b.points.windows(2).map(<[Point]>::to_vec));
    }
    runs.iter()
        .filter_map(|r| Rect::from_points(r))
        .map(|r| r.inflate(GRID))
        .collect()
}

/// One anchor with its parts in columns beside it; columns grow until the block is narrow enough.
fn arrange(
    parts: &[Part],
    group: &(usize, Vec<usize>),
    gap: Nm,
    max_w: Nm,
    max_h: Nm,
) -> Option<Block> {
    let anchor = &parts[group.0];
    let inner = gap.min(3 * GRID);
    let mut column = anchor.h.max(STACK).min(max_h);
    loop {
        let mut block = Block {
            cells: vec![(group.0, 0, 0)],
            w: anchor.w,
            h: anchor.h,
        };
        let mut x = anchor.w + inner;
        let mut y: Nm = 0;
        let mut column_w: Nm = 0;
        for &i in &group.1 {
            let part = &parts[i];
            if y > 0 && y + part.h > column {
                x += column_w + inner;
                y = 0;
                column_w = 0;
            }
            block.cells.push((i, x, y));
            block.w = block.w.max(x + part.w);
            block.h = block.h.max(y + part.h);
            column_w = column_w.max(part.w);
            y += part.h + GRID;
        }
        if block.w <= max_w && block.h <= max_h {
            return Some(block);
        }
        if column >= max_h {
            return None;
        }
        column = (column + MIN_CELL).min(max_h);
    }
}

/// Fill rows from the top left of the sheet. `None` when the parts do not fit.
fn pack(
    parts: &[Part],
    groups: &[(usize, Vec<usize>)],
    sheet: &Sheet,
    fixed: &[Rect],
    margin: Nm,
    gap: Nm,
) -> Option<BTreeMap<Id, Point>> {
    let (right, bottom) = (sheet.width - margin, sheet.height - margin);
    let (mut x, mut y) = (margin, margin);
    let mut row_h: Nm = 0;
    let mut out = BTreeMap::new();
    for group in groups {
        let block = arrange(parts, group, gap, right - margin, bottom - margin)?;
        loop {
            if y + block.h > bottom {
                return None;
            }
            if x + block.w > right {
                x = margin;
                y += if row_h > 0 { row_h + gap } else { GRID };
                row_h = 0;
                continue;
            }
            let area = Rect {
                min: Point::new(x, sheet.height - y - block.h),
                max: Point::new(x + block.w, sheet.height - y),
            };
            match fixed.iter().find(|f| f.intersects(&area)) {
                Some(f) => x = snap_up(f.max.x),
                None => break,
            }
        }
        for &(i, cx, cy) in &block.cells {
            let part = &parts[i];
            let at = Point::new(
                snap_up(x + cx - part.left),
                snap_down(sheet.height - y - cy - part.top),
            );
            out.insert(part.id.clone(), at);
        }
        x += block.w + gap;
        row_h = row_h.max(block.h);
    }
    Some(out)
}

// ---- wiring

/// A place an island must reach: a pin, or the wire side of a bus entry (which never moves).
struct Terminal {
    old: Point,
    at: Point,
    /// Unit step away from the symbol body; zero for a bus entry.
    out: Point,
}

impl Terminal {
    fn escape(&self, steps: Nm) -> Point {
        Point::new(
            self.at.x + self.out.x * steps * GRID,
            self.at.y + self.out.y * steps * GRID,
        )
    }
}

fn pin_terminal(p: &Project, old: &SymbolInstance, new: &SymbolInstance, pin: &str) -> Terminal {
    let at = p.pin_position(new, pin).unwrap_or(new.position);
    let mut out = Point::new(0, 0);
    if let Some(def) = p.library.get(&new.component_id) {
        if let Some(pin) = def.pin(pin) {
            let at = pin.position;
            let (w, h) = (def.symbol.body_half_w, def.symbol.body_half_h);
            let towards_body = if at.x < -w {
                PinOrientation::Right
            } else if at.x > w {
                PinOrientation::Left
            } else if at.y > h {
                PinOrientation::Down
            } else if at.y < -h {
                PinOrientation::Up
            } else {
                pin.orientation
            };
            let local = match towards_body {
                PinOrientation::Right => Point::new(-1, 0),
                PinOrientation::Left => Point::new(1, 0),
                PinOrientation::Down => Point::new(0, 1),
                PinOrientation::Up => Point::new(0, -1),
            };
            out = new.place(local).minus(new.position);
        }
    }
    Terminal {
        old: p.pin_position(old, pin).unwrap_or(old.position),
        at,
        out,
    }
}

/// Body and pin envelope of a placed symbol.
fn hull(p: &Project, s: &SymbolInstance) -> Option<Rect> {
    let def = &p.library.get(&s.component_id)?.symbol;
    let (w, h) = (def.body_half_w, def.body_half_h);
    let mut pts = vec![s.place(Point::new(-w, -h)), s.place(Point::new(w, h))];
    pts.extend(connection_points_of(p, s));
    Rect::from_points(&pts)
}

/// The box around a power port and its name; `None` for a net label.
fn port_box(l: &NetLabel) -> Option<Bounds> {
    let drawn = draw::draw_label(l);
    let ink = drawn.iter().map(|d| d.shape.bounds());
    ink.reduce(Bounds::union)
        .filter(|_| l.kind == LabelKind::Power)
}

/// Pins, wires and labels joined by geometry.
struct Island {
    /// Unique key of the island on this sheet.
    key: String,
    terminals: Vec<Terminal>,
    symbols: BTreeSet<Id>,
    wires: Vec<Wire>,
    labels: Vec<NetLabel>,
    /// The displacement of the whole island when it can move as it is.
    shift: Option<Point>,
    /// The name of the net in the full netlist.
    net: String,
}

impl Island {
    /// Where a label goes when the island is wired again: the terminal it was closest to.
    fn home(&self, l: &NetLabel) -> Point {
        let near = |t: &&Terminal| manhattan(t.old, l.position);
        let home = self.terminals.iter().min_by_key(near);
        home.map_or(l.position, |t| t.at)
    }
}

pub(crate) fn near(q: Point, a: Point, b: Point) -> bool {
    let tol = ON_SEGMENT_TOL_NM as Nm;
    q.x >= a.x.min(b.x) - tol
        && q.x <= a.x.max(b.x) + tol
        && q.y >= a.y.min(b.y) - tol
        && q.y <= a.y.max(b.y) + tol
        && point_segment_distance(q, a, b) <= ON_SEGMENT_TOL_NM
}

/// Whether the netlist would join two wires. Wires that merely cross are not joined.
pub(crate) fn wires_join(a: Point, b: Point, c: Point, d: Point) -> bool {
    near(a, c, d) || near(b, c, d) || near(c, a, b) || near(d, a, b)
}

/// What is on the sheet so far, each item owned by an island ("" = something that stays put).
struct Canvas {
    width: Nm,
    height: Nm,
    points: Vec<(Point, String)>,
    wires: Vec<(Point, Point, String)>,
    bodies: Vec<(Id, Rect)>,
    buses: Vec<Bus>,
    bus_points: Vec<Point>,
    /// Texts of symbols, and power ports with their names. Those of an island that is not drawn yet are where they are
    /// expected.
    ports: Vec<(Bounds, String)>,
}

impl Canvas {
    fn inside(&self, q: Point) -> bool {
        (0..=self.width).contains(&q.x) && (0..=self.height).contains(&q.y)
    }

    /// A wire a-b of island `key` touches nothing that belongs to another island.
    fn wire_clear(&self, a: Point, b: Point, key: &str) -> bool {
        for (q, owner) in &self.points {
            if owner != key && near(*q, a, b) {
                return false;
            }
        }
        for (c, d, owner) in &self.wires {
            if owner != key && wires_join(a, b, *c, *d) {
                return false;
            }
        }
        true
    }

    /// An axis-parallel wire a-b crosses no symbol, `own` symbols aside.
    fn body_clear(&self, a: Point, b: Point, own: &BTreeSet<Id>) -> bool {
        self.bodies.iter().all(|(id, r)| {
            own.contains(id)
                || a.x.max(b.x) <= r.min.x
                || a.x.min(b.x) >= r.max.x
                || a.y.max(b.y) <= r.min.y
                || a.y.min(b.y) >= r.max.y
        })
    }

    /// A label at `q` joins island `key` only, and is no bus port.
    fn label_clear(&self, q: Point, key: &str) -> bool {
        for b in &self.buses {
            if b.touches(q, ON_SEGMENT_TOL_NM) {
                return false;
            }
        }
        let on_bus_entry = self.bus_points.iter().any(|b| near(q, *b, *b));
        !on_bus_entry && self.wire_clear(q, q, key)
    }

    fn path_clear(&self, path: &[Point], key: &str) -> bool {
        let own = BTreeSet::new();
        for w in path.windows(2) {
            let (a, b) = (w[0], w[1]);
            let inside = self.inside(a) && self.inside(b);
            if !inside || !self.body_clear(a, b, &own) || !self.wire_clear(a, b, key) {
                return false;
            }
        }
        true
    }

    /// How many power ports of other islands a path runs through.
    fn ports_crossed(&self, path: &[Point], key: &str) -> usize {
        let through = |b: &Bounds| {
            let mut legs = path.windows(2);
            legs.any(|w| b.length_inside(pos(w[0]), pos(w[1])) > 0.0)
        };
        let foreign = self.ports.iter().filter(|(_, owner)| owner != key);
        foreign.filter(|(b, _)| through(b)).count()
    }

    /// Shortest clean wire from `a` to `b` with at most five segments, of those that run through
    /// the fewest power ports.
    fn route(&self, a: &Terminal, b: &Terminal, key: &str) -> Option<Vec<Point>> {
        let mut found: Vec<(Nm, Vec<Point>)> = vec![];
        for (i, j) in [(0, 0), (1, 1), (0, 1), (1, 0), (2, 2)] {
            let (p, q) = (a.escape(i), b.escape(j));
            for k in -DETOUR..=DETOUR {
                let d = k * GRID;
                for y in [p.y + d, q.y + d] {
                    let (c, e) = (Point::new(p.x, y), Point::new(q.x, y));
                    found.extend(simplify(&[a.at, p, c, e, q, b.at]));
                }
                for x in [p.x + d, q.x + d] {
                    let (c, e) = (Point::new(x, p.y), Point::new(x, q.y));
                    found.extend(simplify(&[a.at, p, c, e, q, b.at]));
                }
            }
        }
        found.sort();
        found.dedup();
        let mut best: Option<(usize, Vec<Point>)> = None;
        for (_, path) in found {
            let least = best.as_ref().map_or(usize::MAX, |(n, _)| *n);
            if least == 0 {
                break;
            }
            let crossed = self.ports_crossed(&path, key);
            if crossed < least && self.path_clear(&path, key) {
                best = Some((crossed, path));
            }
        }
        best.map(|(_, path)| path)
    }

    /// Whether `island` can move by `shift` with its wires and labels as they are.
    fn shift_clear(&self, island: &Island, shift: Point) -> bool {
        let still = shift == Point::new(0, 0);
        for w in &island.wires {
            let (a, b) = (w.a.plus(shift), w.b.plus(shift));
            let inside = still || (self.inside(a) && self.inside(b));
            let clear = self.body_clear(a, b, &island.symbols);
            if !inside || !clear || !self.wire_clear(a, b, &island.key) {
                return false;
            }
        }
        for l in &island.labels {
            let q = l.position.plus(shift);
            let inside = still || self.inside(q);
            if !inside || !self.label_clear(q, &island.key) {
                return false;
            }
        }
        true
    }
}

/// Drop repeated points and merge straight runs; `None` for a path that doubles back. The cost
/// is the length plus two grid steps per bend.
fn simplify(path: &[Point]) -> Option<(Nm, Vec<Point>)> {
    let dir = |a: Point, b: Point| ((b.x - a.x).signum(), (b.y - a.y).signum());
    let mut out: Vec<Point> = vec![];
    for &q in path {
        if out.last() == Some(&q) {
            continue;
        }
        if let [.., u, v] = out[..] {
            let (d1, d2) = (dir(u, v), dir(v, q));
            if d1 == d2 {
                out.pop();
            } else if d1 == (-d2.0, -d2.1) {
                return None;
            }
        }
        out.push(q);
    }
    let length: Nm = out.windows(2).map(|w| manhattan(w[0], w[1])).sum();
    Some((length + 2 * GRID * out.len() as Nm, out))
}

fn manhattan(a: Point, b: Point) -> Nm {
    (a.x - b.x).abs() + (a.y - b.y).abs()
}

fn collect_islands(
    p: &Project,
    next: &Project,
    before: &Netlist,
    geometry: &Netlist,
) -> Vec<Island> {
    let mut out = vec![];
    for net in geometry.nets.values().filter(|n| !n.pins.is_empty()) {
        let mut terminals: Vec<Terminal> = vec![];
        let mut symbols = BTreeSet::new();
        for pin in &net.pins {
            let old = &p.schematic.symbols[&pin.symbol_id];
            let new = &next.schematic.symbols[&pin.symbol_id];
            terminals.push(pin_terminal(p, old, new, &pin.pin));
            symbols.insert(pin.symbol_id.clone());
        }
        for (id, reached) in &geometry.bus_entries {
            if reached.as_ref() == Some(&net.name) {
                let at = p.schematic.bus_entries[id].wire_point;
                terminals.push(Terminal {
                    old: at,
                    at,
                    out: Point::new(0, 0),
                });
            }
        }
        let wires: Vec<Wire> = net
            .wire_ids
            .iter()
            .map(|id| p.schematic.wires[id].clone())
            .collect();
        // Exactly one of the two holds for a wire along one axis: neither for a zero-length
        // wire, both for a diagonal one.
        let straight = wires.iter().all(|w| (w.a.x != w.b.x) != (w.a.y != w.b.y));
        let shift = terminals[0].at.minus(terminals[0].old);
        let rigid = terminals.iter().all(|t| t.at.minus(t.old) == shift);
        let first = &net.pins[0];
        let name = before
            .pin_net
            .get(&(first.symbol_id.clone(), first.pin.clone()));
        out.push(Island {
            key: net.name.clone(),
            terminals,
            symbols,
            wires,
            labels: net
                .label_ids
                .iter()
                .map(|id| p.schematic.labels[id].clone())
                .collect(),
            shift: (straight && rigid).then_some(shift),
            net: name.cloned().unwrap_or_default(),
        });
    }
    // What stays put goes first, then what moves whole, then what is wired again, small first.
    out.sort_by_key(|i| {
        let rank = match i.shift {
            Some(s) if s == Point::new(0, 0) => 0,
            Some(_) => 1,
            None => 2,
        };
        (rank, i.terminals.len(), i.key.clone())
    });
    out
}

/// Move or redo the wiring of every island that reaches a pin.
fn rewire(
    p: &Project,
    next: &mut Project,
    sheet: &Id,
    before: &Netlist,
    geometry: &Netlist,
) -> Result<Applied, CommandError> {
    let all = collect_islands(p, next, before, geometry);
    for island in &all {
        for w in &island.wires {
            next.schematic.wires.remove(&w.id);
        }
        for l in &island.labels {
            next.schematic.labels.remove(&l.id);
        }
    }
    let mut canvas = canvas_of(next, sheet, geometry, &all);
    let mut created = vec![];
    let mut labelled = vec![];
    for island in &all {
        let (wires, labels) = match island.shift.filter(|s| canvas.shift_clear(island, *s)) {
            Some(shift) => shifted(island, shift),
            None => {
                let (wires, labels, split) = redo(p, &canvas, sheet, island, &mut created)?;
                if split {
                    labelled.push(island.net.as_str());
                }
                (wires, labels)
            }
        };
        for w in wires {
            canvas.wires.push((w.a, w.b, island.key.clone()));
            next.schematic.wires.insert(w.id.clone(), w);
        }
        canvas.ports.retain(|(_, owner)| *owner != island.key);
        for l in labels {
            let port = port_box(&l).map(|b| (b, island.key.clone()));
            canvas.ports.extend(port);
            canvas.points.push((l.position, island.key.clone()));
            next.schematic.labels.insert(l.id.clone(), l);
        }
    }
    drop_repeated_labels(next, sheet, &port_labels(geometry));
    let s = &next.schematic;
    created.retain(|id| s.wires.contains_key(id) || s.labels.contains_key(id));
    let mut warnings = vec![];
    if !labelled.is_empty() {
        warnings.push(format!(
            "tidy: no clean wire route for {} connection group(s), now joined by net labels: {}",
            labelled.len(),
            labelled.join(", ")
        ));
    }
    Ok(Applied {
        created,
        warnings,
        route: None,
        replication: None,
    })
}

/// The sheet with the symbols in their new places and only the fixed wiring on it.
fn canvas_of(next: &Project, sheet: &Id, geometry: &Netlist, all: &[Island]) -> Canvas {
    let s = &next.schematic;
    let sh = &s.sheets[sheet];
    let ports = port_labels(geometry);
    let mut points: Vec<(Point, String)> = vec![];
    for island in all {
        points.extend(island.terminals.iter().map(|t| (t.at, island.key.clone())));
    }
    for l in s.labels.values().filter(|l| l.sheet_id == *sheet) {
        if !ports.contains(&l.id) {
            points.push((l.position, String::new()));
        }
    }
    let fixed = s.labels.values().filter(|l| l.sheet_id == *sheet);
    let mut boxes: Vec<(Bounds, String)> = fixed
        .filter_map(|l| Some((port_box(l)?, String::new())))
        .collect();
    for island in all {
        for l in &island.labels {
            let position = match island.shift {
                Some(shift) => l.position.plus(shift),
                None => island.home(l),
            };
            let port = port_box(&NetLabel {
                position,
                ..l.clone()
            });
            boxes.extend(port.map(|b| (b, island.key.clone())));
        }
    }
    // References and values, which no wire may strike through.
    for x in s.symbols.values().filter(|x| x.sheet_id == *sheet) {
        let texts = draw::draw_symbol(next, x).into_iter();
        let texts = texts.filter(|d| matches!(d.shape, draw::Shape::Text { .. }));
        let room = |d: draw::Drawn| d.shape.bounds().inflate(draw::TEXT_CLEAR);
        boxes.extend(texts.map(|d| (room(d), String::new())));
    }
    let mut bus_points = vec![];
    for e in s.bus_entries.values().filter(|e| e.sheet_id == *sheet) {
        bus_points.push(e.bus_point);
        // The entries of the islands are terminals and are listed above.
        if !points.iter().any(|(q, _)| *q == e.wire_point) {
            points.push((e.wire_point, String::new()));
        }
    }
    Canvas {
        width: sh.width,
        height: sh.height,
        points,
        wires: s
            .wires
            .values()
            .filter(|w| w.sheet_id == *sheet)
            .map(|w| (w.a, w.b, String::new()))
            .collect(),
        bodies: s
            .symbols
            .values()
            .filter(|x| x.sheet_id == *sheet)
            .filter_map(|x| hull(next, x).map(|r| (x.id.clone(), r)))
            .collect(),
        buses: s
            .buses
            .values()
            .filter(|b| b.sheet_id == *sheet)
            .cloned()
            .collect(),
        bus_points,
        ports: boxes,
    }
}

fn shifted(island: &Island, shift: Point) -> (Vec<Wire>, Vec<NetLabel>) {
    let wires = island.wires.iter().map(|w| Wire {
        a: w.a.plus(shift),
        b: w.b.plus(shift),
        ..w.clone()
    });
    let labels = island.labels.iter().map(|l| NetLabel {
        position: l.position.plus(shift),
        ..l.clone()
    });
    (wires.collect(), labels.collect())
}

/// Wire an island again. Returns its wires, its labels and whether labels had to replace wires.
fn redo(
    p: &Project,
    canvas: &Canvas,
    sheet: &Id,
    island: &Island,
    created: &mut Vec<Id>,
) -> Result<(Vec<Wire>, Vec<NetLabel>, bool), CommandError> {
    let key = island.key.as_str();
    let mut segments: Vec<(Point, Point)> = vec![];
    // Grow one wired tree from the first terminal, nearest terminal first; a terminal without a
    // clean route becomes a cluster of its own.
    let mut clusters: Vec<Vec<&Terminal>> = vec![vec![&island.terminals[0]]];
    let mut rest: Vec<&Terminal> = island.terminals[1..].iter().collect();
    while !rest.is_empty() {
        let nearest = |t: &Terminal| clusters[0].iter().map(|c| manhattan(c.at, t.at)).min();
        let pick = (0..rest.len())
            .min_by_key(|&i| nearest(rest[i]))
            .unwrap_or_default();
        let t = rest.remove(pick);
        if clusters.iter().flatten().any(|c| c.at == t.at) {
            continue;
        }
        let mut from = clusters[0].clone();
        from.sort_by_key(|c| manhattan(c.at, t.at));
        let path = from.iter().take(3).find_map(|c| canvas.route(c, t, key));
        match path {
            Some(path) => {
                for w in path.windows(2) {
                    if !segments.contains(&(w[0], w[1])) {
                        segments.push((w[0], w[1]));
                    }
                }
                clusters[0].push(t);
            }
            None => clusters.push(vec![t]),
        }
    }

    // A label keeps naming the net from the terminal it was closest to.
    let mut labels: Vec<NetLabel> = vec![];
    for l in &island.labels {
        labels.push(NetLabel {
            position: island.home(l),
            orientation: None,
            ..l.clone()
        });
    }
    let split = clusters.len() > 1;
    if split {
        let template = match island.labels.first() {
            Some(l) => l.clone(),
            None => net_name_label(p, sheet, &island.net)?,
        };
        for cluster in &clusters {
            let named = labels
                .iter()
                .any(|l| l.name == template.name && cluster.iter().any(|t| t.at == l.position));
            if named {
                continue;
            }
            let t = cluster[0];
            let end = t.escape(1);
            let stub =
                end != t.at && canvas.path_clear(&[t.at, end], key) && canvas.label_clear(end, key);
            if stub {
                segments.push((t.at, end));
            }
            let id = new_id("lbl");
            created.push(id.clone());
            labels.push(NetLabel {
                id,
                position: if stub { end } else { t.at },
                orientation: None,
                ..template.clone()
            });
        }
    }

    // Keep the ids of the old wires as far as they go, so groups keep their members.
    let mut ids = island.wires.iter().map(|w| w.id.clone());
    let mut wires = vec![];
    for (a, b) in segments {
        let id = ids.next().unwrap_or_else(|| {
            let id = new_id("wir");
            created.push(id.clone());
            id
        });
        wires.push(Wire {
            id,
            sheet_id: sheet.clone(),
            a,
            b,
        });
    }
    Ok((wires, labels, split))
}

/// The label that spells out the automatic name of a net without labels. It is global because a
/// global label's net has exactly the label's name, so the PCB and the constraints still match.
fn net_name_label(p: &Project, sheet: &Id, net: &str) -> Result<NetLabel, CommandError> {
    if net.is_empty() || p.schematic.labels.values().any(|l| l.name == net) {
        return Err(CommandError::Precondition(format!(
            "tidy: net '{net}' has no clean wire route and its automatic name is already used by a label; label the net first. Nothing was changed"
        )));
    }
    Ok(NetLabel {
        id: String::new(),
        sheet_id: sheet.clone(),
        name: net.to_string(),
        position: Point::new(0, 0),
        kind: LabelKind::Net,
        scope: NetScope::Global,
        power_style: None,
        orientation: None,
    })
}

/// Of labels alike in everything but their id, keep the first.
fn drop_repeated_labels(next: &mut Project, sheet: &Id, ports: &BTreeSet<&Id>) {
    let mut kept: Vec<NetLabel> = vec![];
    next.schematic.labels.retain(|id, l| {
        if l.sheet_id != *sheet || ports.contains(id) {
            return true;
        }
        let repeated = kept.iter().any(|k| {
            k.position == l.position
                && k.name == l.name
                && k.kind == l.kind
                && k.scope == l.scope
                && k.power_style == l.power_style
        });
        if !repeated {
            kept.push(l.clone());
        }
        !repeated
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn designators_sort_by_number() {
        let mut names = vec!["C10", "U1", "C2", "R1", "C2A", "C?"];
        names.sort_by_key(|n| natural_key(n));
        assert_eq!(names, ["C?", "C2", "C2A", "C10", "R1", "U1"]);
    }

    #[test]
    fn snapping_goes_to_the_grid_in_both_directions() {
        assert_eq!(snap_down(GRID + 1), GRID);
        assert_eq!(snap_up(GRID + 1), 2 * GRID);
        assert_eq!(snap_up(2 * GRID), 2 * GRID);
        assert_eq!(snap_down(-1), -GRID);
    }

    #[test]
    fn paths_merge_straight_runs_and_never_double_back() {
        let q = |x: Nm, y: Nm| Point::new(x * GRID, y * GRID);
        let (_, path) = simplify(&[q(0, 0), q(1, 0), q(1, 0), q(3, 0), q(3, 2)]).unwrap();
        assert_eq!(path, vec![q(0, 0), q(3, 0), q(3, 2)]);
        assert!(simplify(&[q(0, 0), q(2, 0), q(1, 0)]).is_none());
    }

    #[test]
    fn a_result_that_shorts_two_nets_is_refused() {
        let mut p = Project::new("proof");
        let sheet = p.first_sheet_id().unwrap().clone();
        let def = builtin::get("R_0603").unwrap();
        p.library.insert(def.id.clone(), def);
        let s = SymbolInstance {
            id: "sym_r1".into(),
            sheet_id: sheet.clone(),
            component_id: "R_0603".into(),
            refdes: "R1".into(),
            value: "1k".into(),
            position: Point::mm(50.8, 50.8),
            rotation: Rotation::R0,
            mirror: false,
            field_visibility: Default::default(),
            field_placement: Default::default(),
            tolerance_pct: None,
            pin_uses: Default::default(),
            converter_output: None,
        };
        let (a, b) = (
            p.pin_position(&s, "1").unwrap(),
            p.pin_position(&s, "2").unwrap(),
        );
        p.schematic.symbols.insert(s.id.clone(), s);
        let before = netlist::build(&p);
        assert_eq!(prove_unchanged(&before, &before), Ok(()));
        p.schematic.wires.insert(
            "wir_short".into(),
            Wire {
                id: "wir_short".into(),
                sheet_id: sheet,
                a,
                b,
            },
        );
        let refused = prove_unchanged(&before, &netlist::build(&p));
        match refused {
            Err(CommandError::Integrity(m)) => assert!(m.contains("N_R1_2"), "{m}"),
            other => panic!("expected an integrity refusal, got {other:?}"),
        }
    }
}
