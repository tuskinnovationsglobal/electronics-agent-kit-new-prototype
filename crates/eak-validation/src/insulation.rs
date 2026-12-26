//! DRC-029: clearance and creepage between nets that need insulation, measured on the board
//! (ADR-0110). `eak_engineering::insulation` says what two nets need; this module measures the
//! copper (pads, tracks, vias, zone fills) and reports the two objects that are too close.
//!
//! It judges pairs across an isolation barrier, mains-class nets against the rest of the board and
//! nets more than 60 V apart. DRC-002 reads the same requirement through [`Voltages`].

use crate::report::{finding, Finding, Severity};
use crate::requirements::entry_number;
use eak_core::requirements::ReqStatus;
use eak_core::{Constraints, CopperLayer, InsulationKind, Point, Project, Rect};
use eak_engineering::board::BoardGeometry;
use eak_engineering::copper::{self, distance, CopperItem, Core, ItemKind, Shape, ZoneFill};
use eak_engineering::fill_view::rects_of;
use eak_engineering::insulation::{self, NetFacts, Place, Spacing, JUDGED_ABOVE_V};
use eak_engineering::isolation::{self, Circuit};
use eak_engineering::placement_intel::{classify, Role};
use eak_engineering::power::net_voltage;
use eak_engineering::spatial::Grid;
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const PARAMETERS: &str = "copper of two nets across an isolation barrier, of a mains-class net (over 120 V) and any other, or of nets more than 60 V apart: distance on every layer, pads, tracks, vias and zone fills, against the clearance and the creepage of the voltage between the two nets (not of the highest voltage on the board)";
pub(crate) const SOURCE: &str = "Functional: IPC-2221B Table 6-1 (B1, B2/B3, B4; pads of one part A6/A7) and the printed-wiring creepage of IEC 60664-1 Table F.4; basic and reinforced: IEC 60664-1 Tables F.1, F.2, A.2 and F.4 (tables not verified against the standard text)";
pub(crate) const LIMITATIONS: [&str; 3] = [
    "DRC-029: creepage is measured as the straight distance on the layer; a slot or cut-out between the copper gets no credit, so a board that relies on one is reported and never passed. Paths round the board edge and from one side to the other are not measured",
    "DRC-029: basic and reinforced distances also hold on inner layers (no credit for a bonded joint); solid insulation through the board, parts bodies, screws and copper without a net are not checked, and coating reduces functional distances only",
    "DRC-029: two AC nets declared with the same peak voltage count as 0 V apart; declare nets of different phases with voltages of opposite sign",
];

/// Names shown in one message.
const SHOWN: usize = 6;

fn some_of(names: &BTreeSet<String>) -> String {
    let shown: Vec<&str> = names.iter().take(SHOWN).map(String::as_str).collect();
    match names.len().saturating_sub(SHOWN) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

/// What two nets need, from what is declared and from the bounds derived for undeclared nets.
#[derive(Debug, Clone, Default)]
pub(crate) struct Need {
    /// Holds whatever the undeclared voltages turn out to be.
    pub(crate) firm: Option<Spacing>,
    /// The most it can be, given the bounds of undeclared nets.
    pub(crate) bound: Option<Spacing>,
}

impl Need {
    fn largest(&self) -> Option<&Spacing> {
        self.bound.as_ref().or(self.firm.as_ref())
    }
}

/// The voltages and isolation domains of a board as DRC-002 and DRC-029 read them.
pub(crate) struct Voltages {
    /// The declared constraints with the domain of every net filled in.
    pub(crate) c: Constraints,
    pub(crate) circuit: Circuit,
}

impl Voltages {
    pub(crate) fn new(p: &Project) -> Voltages {
        let circuit = isolation::circuit(p);
        Voltages {
            c: isolation::with_domains(&p.constraints, &circuit),
            circuit,
        }
    }

    /// Whether anything says what voltage `net` carries.
    pub(crate) fn known(&self, net: &str) -> bool {
        net_voltage(&self.c, net).is_some() || self.circuit.derived.contains_key(net)
    }

    /// The voltages `net` may have, when it is not declared and a bound is known.
    fn ends(&self, net: &str) -> Option<[f64; 2]> {
        let undeclared = net_voltage(&self.c, net).is_none();
        let d = self.circuit.derived.get(net).filter(|_| undeclared)?;
        Some([d.low, d.high])
    }

    pub(crate) fn need(&self, a: &str, b: &str, layer: CopperLayer, place: Place) -> Need {
        if a == b || a.is_empty() || b.is_empty() {
            return Need::default();
        }
        let (fa, fb) = (insulation::facts(&self.c, a), insulation::facts(&self.c, b));
        let firm = insulation::spacing(&self.c, fa, fb, layer, place);
        let (ea, eb) = (self.ends(a), self.ends(b));
        if ea.is_none() && eb.is_none() {
            return Need { firm, bound: None };
        }
        let all = |f: NetFacts, ends: Option<[f64; 2]>| match ends {
            Some(ends) => ends.map(Some).to_vec(),
            None => vec![f.volts],
        };
        let mut bound: Option<Spacing> = None;
        for va in all(fa, ea) {
            for vb in all(fb, eb) {
                let (x, y) = (NetFacts { volts: va, ..fa }, NetFacts { volts: vb, ..fb });
                let s = insulation::spacing(&self.c, x, y, layer, place);
                let more = |s: &Spacing| {
                    let have = bound.as_ref().map_or(-1.0, Spacing::straight_mm);
                    s.straight_mm() > have
                };
                if let Some(s) = s.filter(more) {
                    bound = Some(s);
                }
            }
        }
        Need { firm, bound }
    }

    /// The undeclared ones of `nets`, for a message that asks for their voltage.
    pub(crate) fn undeclared<'n>(&self, nets: [&'n str; 2]) -> Vec<&'n str> {
        let open = nets.into_iter().filter(|n| self.ends(n).is_some());
        open.collect()
    }

    /// How the voltages of undeclared nets were bounded, one line per supply.
    pub(crate) fn derivation(&self, nets: &BTreeSet<String>) -> Vec<String> {
        let mut by_rail: BTreeMap<(&str, String), BTreeSet<String>> = BTreeMap::new();
        for net in nets.iter().filter(|n| net_voltage(&self.c, n).is_none()) {
            if let Some(d) = self.circuit.derived.get(net) {
                let range = format!("{} to {} V", d.low, d.high);
                let same = by_rail.entry((d.from.as_str(), range)).or_default();
                same.insert(net.clone());
            }
        }
        let line = |((from, range), nets): ((&str, String), BTreeSet<String>)| {
            format!(
                "Voltages of undeclared nets for DRC-002 and DRC-029: {} taken as {range}, the range of the supplies of the parts on them (highest {from}); SetNetVoltage replaces this",
                some_of(&nets)
            )
        };
        by_rail.into_iter().map(line).collect()
    }
}

/// One conductor: an item, or the copper of a zone fill.
#[derive(Clone, Copy)]
enum Piece<'a> {
    Item(&'a CopperItem),
    Fill(&'a ZoneFill),
}

impl Piece<'_> {
    fn object(&self) -> &str {
        match self {
            Piece::Item(i) => &i.object_id,
            Piece::Fill(f) => &f.zone_id,
        }
    }

    fn label(&self, p: &Project) -> String {
        match self {
            Piece::Item(i) if i.kind == ItemKind::Pad => {
                let fp = p.pcb.footprints.get(&i.object_id);
                let part = fp.map_or(i.object_id.as_str(), |f| f.refdes.as_str());
                format!("pad {part}.{}", i.sub)
            }
            Piece::Item(i) => i.label(),
            Piece::Fill(f) => format!("the copper of zone {}", f.zone_id),
        }
    }
}

/// The closest offending copper of one pair of nets on one layer.
struct Worst<'a> {
    pieces: [Piece<'a>; 2],
    nets: [&'a str; 2],
    layer: CopperLayer,
    have: f64,
    spacing: Spacing,
    at: Point,
    same_part: bool,
    /// How many pairs of objects are too close.
    count: usize,
}

type Findings<'a> = BTreeMap<(&'a str, &'a str, CopperLayer), Worst<'a>>;

fn keep<'a>(all: &mut Findings<'a>, new: Worst<'a>) {
    let [a, b] = new.nets;
    let key = (a.min(b), a.max(b), new.layer);
    let short = |w: &Worst| w.spacing.straight_mm() - w.have;
    match all.get_mut(&key) {
        None => {
            all.insert(key, new);
        }
        Some(old) => {
            let count = old.count + 1;
            if short(&new) > short(old) {
                *old = new;
            }
            old.count = count;
        }
    }
}

/// The needs of each pair of nets on outer and inner layers, worked out once.
struct Cache<'a> {
    rules: &'a Voltages,
    seen: BTreeMap<(&'a str, &'a str, bool, bool), Need>,
}

impl<'a> Cache<'a> {
    /// `None` for a pair this rule does not judge.
    fn need(&mut self, a: &'a str, b: &'a str, layer: CopperLayer, place: Place) -> Option<&Need> {
        let key = (a.min(b), a.max(b), layer.is_outer(), place == Place::Apart);
        let rules = self.rules;
        let need: &Need = self
            .seen
            .entry(key)
            .or_insert_with(|| rules.need(a, b, layer, place));
        need.largest().is_some_and(Spacing::judged).then_some(need)
    }
}

/// The middle of the gap between two boxes.
fn between(a: &Rect, b: &Rect) -> Point {
    let mid = |a0: i64, a1: i64, b0: i64, b1: i64| (a0.max(b0) + a1.min(b1)) / 2;
    Point::new(
        mid(a.min.x, a.max.x, b.min.x, b.max.x),
        mid(a.min.y, a.max.y, b.min.y, b.max.y),
    )
}

/// The filled rectangles of a zone (`fill_view::rects_of`) with a grid to find the near ones.
pub(crate) struct FillRects {
    pub(crate) all: Vec<[i64; 4]>,
    grid: Grid,
}

fn cell(r: &[i64; 4]) -> Rect {
    Rect {
        min: Point::new(r[0], r[1]),
        max: Point::new(r[2], r[3]),
    }
}

impl FillRects {
    pub(crate) fn new(fill: &ZoneFill) -> FillRects {
        let all = rects_of(fill);
        let grid = Grid::new(all.iter().map(cell).collect());
        FillRects { all, grid }
    }

    /// The smallest distance (nm) from `shape` to the copper below `limit`, and where.
    pub(crate) fn nearest(&self, shape: &Shape, limit: f64) -> Option<(f64, Point)> {
        let bb = shape.bbox();
        let near = bb.inflate(limit.ceil() as i64 + 1);
        let mut best: Option<(f64, Point)> = None;
        for i in self.grid.near(&near) {
            let r = &self.all[i];
            let cell = cell(r);
            let corners = vec![
                cell.min,
                Point::new(r[2], r[1]),
                cell.max,
                Point::new(r[0], r[3]),
            ];
            let square = Shape {
                core: Core::Polygon(corners),
                radius: 0.0,
            };
            let d = distance(shape, &square);
            if d < limit && best.is_none_or(|b| d < b.0) {
                best = Some((d, between(&bb, &cell)));
            }
        }
        best
    }
}

/// Files a measured distance under what it breaks: the declared rule, or only the bound.
fn judge<'a>(
    need: &Need,
    broken: &mut Findings<'a>,
    open: &mut Findings<'a>,
    measured: impl Fn(Spacing) -> Worst<'a>,
    have: f64,
) {
    let short = |s: &&Spacing| have + 1e-6 < s.straight_mm();
    if let Some(s) = need.firm.as_ref().filter(short) {
        keep(broken, measured(s.clone()));
    } else if let Some(s) = need.bound.as_ref().filter(short) {
        keep(open, measured(s.clone()));
    }
}

/// Whether two items are pads of one part that is no isolation barrier.
fn place(p: &Project, a: &CopperItem, b: &CopperItem) -> Place {
    let pads = a.kind == ItemKind::Pad && b.kind == ItemKind::Pad;
    if !pads || a.object_id != b.object_id {
        return Place::Apart;
    }
    let fp = p.pcb.footprints.get(&a.object_id);
    let def = fp.and_then(|f| p.library.get(&f.component_id));
    if def.is_some_and(isolation::is_barrier) {
        Place::Apart
    } else {
        Place::SamePart
    }
}

/// Checks the parts across a barrier with a declared test voltage: an isolating part needs a rating
/// for it and a capacitor a safety class. Returns the parts without a rating.
fn across_barriers(p: &Project, rules: &Voltages, f: &mut Vec<Finding>) -> Vec<String> {
    let c = &rules.c;
    let part = |symbol: &str| {
        let s = p.schematic.symbols.get(symbol)?;
        Some((s, p.library.get(&s.component_id)?))
    };
    let mut unrated = vec![];
    for b in &rules.circuit.barriers {
        let Some((s, def)) = part(&b.symbol) else {
            continue;
        };
        let nets = b.nets.iter().filter_map(|n| c.isolation_domain(n));
        let domains: BTreeSet<&str> = nets.map(|d| d.name.as_str()).collect();
        let list: Vec<&str> = domains.into_iter().collect();
        let mut test: Option<(f64, &str, &str)> = None;
        for (k, x) in list.iter().enumerate() {
            for y in &list[k + 1..] {
                let volts = c.isolation_barrier(x, y).and_then(|b| b.test_v_rms);
                if let Some(v) = volts.filter(|v| test.is_none_or(|t| *v > t.0)) {
                    test = Some((v, *x, *y));
                }
            }
        }
        // A class Y capacitor is made for this place; its class says what it withstands.
        let Some((need, x, y)) = test.filter(|_| !isolation::is_y_capacitor(def)) else {
            continue;
        };
        let ratings = def
            .ratings
            .iter()
            .filter(|r| r.name.starts_with("isolation_voltage"));
        let volts = ratings.map(|r| match r.unit.to_ascii_lowercase().starts_with("kv") {
            true => r.value * 1000.0,
            false => r.value,
        });
        match volts.reduce(f64::max) {
            None => unrated.push(format!("{} ({x} / {y}, {need:.0} V rms)", b.refdes)),
            Some(have) if have < need => f.push(
                finding(
                    "DRC-029",
                    Severity::Error,
                    format!("{} separates {x} and {y}, which are tested with {need:.0} V rms, but is rated for {have:.0} V of isolation", b.refdes),
                    vec![b.symbol.clone()],
                    Some(s.position),
                )
                .key("isolation-rating")
                .fix(format!("Use a part with an isolation rating of at least {need:.0} V rms in place of {}.", b.refdes)),
            ),
            Some(_) => {}
        }
    }
    unrated
}

/// Measures every judged pair of nets: what breaks the rule, and what breaks it only when an
/// undeclared net really has the highest voltage it may have.
fn measure<'a>(
    p: &Project,
    geo: &'a BoardGeometry,
    rules: &'a Voltages,
) -> (Findings<'a>, Findings<'a>) {
    let mut broken = Findings::new();
    let mut open = Findings::new();
    let mut cache = Cache {
        rules,
        seen: BTreeMap::new(),
    };
    let window = (insulation::largest_mm(&rules.c) * 1e6).ceil() as i64 + 1;
    let items: Vec<(&CopperItem, Rect)> = {
        let live = geo.copper.iter().filter(|i| !i.net.is_empty());
        let mut v: Vec<_> = live.map(|i| (i, i.shape.bbox())).collect();
        v.sort_by_key(|x| x.1.min.x);
        v
    };
    for (k, &(a, abox)) in items.iter().enumerate() {
        let reach = abox.inflate(window);
        for &(b, bbox) in &items[k + 1..] {
            if bbox.min.x > reach.max.x {
                break;
            }
            if a.layer != b.layer || a.net == b.net || !reach.intersects(&bbox) {
                continue;
            }
            let place = place(p, a, b);
            let same_part = place == Place::SamePart;
            let Some(need) = cache.need(&a.net, &b.net, a.layer, place) else {
                continue;
            };
            let have = distance(&a.shape, &b.shape).max(0.0) / 1e6;
            let worst = |spacing| Worst {
                pieces: [Piece::Item(a), Piece::Item(b)],
                nets: [&a.net, &b.net],
                layer: a.layer,
                have,
                spacing,
                at: between(&abox, &bbox),
                same_part,
                count: 1,
            };
            judge(need, &mut broken, &mut open, worst, have);
        }
    }
    for (k, f) in geo.fills.iter().enumerate() {
        let rects = LazyCell::new(|| FillRects::new(f));
        for &(i, _) in items
            .iter()
            .filter(|x| x.0.layer == f.layer && x.0.net != f.net)
        {
            let Some(need) = cache.need(&f.net, &i.net, f.layer, Place::Apart) else {
                continue;
            };
            let limit = need.largest().map_or(0.0, |s| s.straight_mm() * 1e6);
            let Some((d, at)) = rects.nearest(&i.shape, limit) else {
                continue;
            };
            let have = d.max(0.0) / 1e6;
            let worst = |spacing| Worst {
                pieces: [Piece::Item(i), Piece::Fill(f)],
                nets: [&i.net, &f.net],
                layer: f.layer,
                have,
                spacing,
                at,
                same_part: false,
                count: 1,
            };
            judge(need, &mut broken, &mut open, worst, have);
        }
        for g in &geo.fills[k + 1..] {
            if g.layer != f.layer || g.net == f.net {
                continue;
            }
            let Some(need) = cache.need(&f.net, &g.net, f.layer, Place::Apart) else {
                continue;
            };
            let limit = need.largest().map_or(0.0, |s| s.straight_mm() * 1e6);
            let Some((d, at)) = copper::fill_gap(f, g, limit) else {
                continue;
            };
            let have = d.max(0.0) / 1e6;
            let worst = |spacing| Worst {
                pieces: [Piece::Fill(f), Piece::Fill(g)],
                nets: [&f.net, &g.net],
                layer: f.layer,
                have,
                spacing,
                at,
                same_part: false,
                count: 1,
            };
            judge(need, &mut broken, &mut open, worst, have);
        }
    }
    (broken, open)
}

/// The voltage and the insulation of a pair, in words.
fn why(s: &Spacing) -> String {
    let volts = if (s.peak_v - s.rms_v).abs() < 0.5 {
        format!("{:.0} V", s.peak_v)
    } else {
        format!("{:.0} V rms, {:.0} V peak", s.rms_v, s.peak_v)
    };
    let assumed = match (s.kind, s.declared) {
        (InsulationKind::Functional, _) | (_, true) => "",
        _ => " (assumed)",
    };
    let mut need = format!(
        "clearance {:.3} mm [{}]",
        s.clearance_mm,
        s.clearance_basis()
    );
    if s.creepage_mm > 0.0 {
        let basis = s.creepage_basis();
        need += &format!(" and creepage {:.3} mm [{basis}]", s.creepage_mm);
    }
    format!(
        "{} insulation{assumed} for {volts} needs {need}",
        s.kind.label()
    )
}

fn message(p: &Project, w: &Worst) -> String {
    let [a, b] = w.nets;
    let [x, y] = w.pieces.map(|o| o.label(p));
    let more = match w.count {
        1 => String::new(),
        n => format!("; {} more places between these nets", n - 1),
    };
    format!(
        "{x} ({a}) is {:.3} mm from {y} ({b}) on {}: {}{more}",
        w.have,
        w.layer.name(),
        why(&w.spacing)
    )
}

fn fix(w: &Worst) -> String {
    let need = w.spacing.straight_mm();
    let [a, b] = w.nets;
    if w.same_part {
        return format!(
            "These are two pads of one part, so no routing change helps: use a package with at least {need:.3} mm between the pads, or coat the assembly and declare it (SetEngineeringInputs, insulation.coated). Check that the declared voltages of {a} and {b} are right."
        );
    }
    let kind = match (w.spacing.kind, w.spacing.across) {
        (InsulationKind::Functional, _) => "",
        (_, true) => " The insulation comes from the barrier between their domains (SetIsolationBarrier).",
        _ => " If they are one circuit, or need reinforced insulation, declare it (SetIsolationDomain, SetIsolationBarrier).",
    };
    format!(
        "Move this copper so {a} and {b} are at least {need:.3} mm apart here; the routers and zone fills keep that distance on their own, so reroute or refill. Leave the board's minimum clearance as it is: only these nets need the distance.{kind}"
    )
}

/// Whether a rating name gives the voltage a connector or contact is made for, and its limit.
fn hazardous(name: &str, value: f64) -> bool {
    let ac = name.contains("_ac");
    let volts = name.contains("voltage") && !name.contains("isolation") && !name.contains("coil");
    volts && value > if ac { 30.0 } else { 60.0 }
}

/// Copper nets on relay contacts and connectors made for a dangerous voltage of which nobody said
/// what they carry.
fn undeclared_hazards(p: &Project, rules: &Voltages, nets: &BTreeSet<String>) -> Vec<String> {
    let nl = eak_engineering::netlist::build(p);
    let mut out: BTreeMap<&str, String> = BTreeMap::new();
    for s in p.schematic.symbols.values() {
        let Some(def) = p.library.get(&s.component_id) else {
            continue;
        };
        let connector = classify(&s.refdes, Some(def)) == Role::Connector;
        let rated = def.ratings.iter().filter(|r| hazardous(&r.name, r.value));
        let Some(rating) = rated.max_by(|a, b| a.value.total_cmp(&b.value)) else {
            continue;
        };
        for pin in &def.symbol.pins {
            if !(connector || isolation::is_contact(def, &pin.name)) {
                continue;
            }
            let Some(net) = nl.pin_net.get(&(s.id.clone(), pin.number.clone())) else {
                continue;
            };
            let said = rules.known(net) || rules.c.isolation_domain(net).is_some();
            if !said && nets.contains(net) {
                let text = format!("{net} ({}, made for {} V)", s.refdes, rating.value);
                out.entry(net).or_insert(text);
            }
        }
    }
    out.into_values().collect()
}

/// DRC-029 on `geo`. Returns why part of it could not be decided.
pub(crate) fn check(
    p: &Project,
    geo: &BoardGeometry,
    rules: &Voltages,
    f: &mut Vec<Finding>,
) -> Option<String> {
    let c = &rules.c;
    let mut unknown: Vec<String> = vec![];
    let items = geo.copper.iter().map(|i| &i.net);
    let nets: BTreeSet<String> = items
        .chain(geo.fills.iter().map(|z| &z.net))
        .filter(|n| !n.is_empty())
        .cloned()
        .collect();

    let field = |path: &str| p.requirement_set.fields.get(path);
    let working = field("safety.max_working_voltage").and_then(entry_number);
    let highest = c
        .net_voltages_v
        .values()
        .fold(0.0f64, |m, v| m.max(v.abs()));
    let highest = c
        .isolation_domains
        .iter()
        .fold(highest, |m, d| m.max(d.working_v_rms));
    match working.map(f64::abs) {
        Some(v) if v > JUDGED_ABOVE_V && v > highest + 0.5 => {
            let entry = field("safety.max_working_voltage");
            let open = entry.is_some_and(|e| e.status == ReqStatus::NeedsConfirmation);
            let open = if open { " (not confirmed)" } else { "" };
            f.push(
                finding(
                    "DRC-029",
                    Severity::Error,
                    format!("the design works with up to {v:.0} V{open}, but the highest voltage declared for a net is {highest:.0} V: the nets that carry it are not known, so their spacing cannot be checked"),
                    vec![],
                    None,
                )
                .key("working-voltage")
                .fix("Declare which nets carry this voltage: SetNetVoltage {\"net\": ..., \"volts\": ...}, and SetIsolationDomain for a circuit that insulation separates from the rest."),
            );
        }
        None if c.net_voltages_v.is_empty() && c.isolation_domains.is_empty() => unknown.push(
            "safety.max_working_voltage is not recorded and no net_voltages_v are declared".into(),
        ),
        _ => {}
    }

    // What the rule asks for between the nets of this board.
    let mut judged = false;
    let mut assumed = BTreeSet::new();
    let mut outside = BTreeSet::new();
    let list: Vec<&String> = nets.iter().collect();
    for (k, a) in list.iter().enumerate() {
        for b in &list[k + 1..] {
            let need = rules.need(a, b, CopperLayer::Top, Place::Apart);
            let Some(s) = need.largest().filter(|s| s.judged()) else {
                continue;
            };
            judged = true;
            if s.kind != InsulationKind::Functional && !s.declared {
                let side = |net: &str| match c.isolation_domain(net) {
                    Some(d) if s.across => d.name.clone(),
                    _ => net.to_string(),
                };
                assumed.insert(format!("{} / {}", side(a), side(b)));
            }
            if let Some(e) = &s.unknown {
                outside.insert(e.to_string());
            }
        }
    }
    if nets.is_empty() && (highest > JUDGED_ABOVE_V || !c.isolation_domains.is_empty()) {
        unknown.push("no copper on the board: no distance was measured".into());
    }
    if judged && c.insulation.is_none() {
        unknown.push("no insulation environment declared (SetEngineeringInputs, insulation): pollution degree 2, material group IIIa, sea level and no coating were assumed".into());
    }
    unknown.extend(outside);
    let altitude = field("environment.altitude").and_then(entry_number);
    let covered = c
        .insulation
        .as_ref()
        .map_or(0.0, |i| i.altitude_m)
        .max(2000.0);
    if let Some(m) = altitude.filter(|m| judged && *m > covered) {
        unknown.push(format!("the requirements say {m:.0} m of altitude, the insulation environment only covers {covered:.0} m (SetEngineeringInputs, insulation.altitude_m)"));
    }
    if !assumed.is_empty() {
        f.push(
            finding(
                "DRC-029",
                Severity::Warning,
                format!("nobody declared the insulation between {}: basic insulation is assumed, which does not protect a person who can touch the other side", some_of(&assumed)),
                vec![],
                None,
            )
            .key("assumed-insulation")
            .fix("Name the circuits with SetIsolationDomain and state functional, basic or reinforced insulation between them with SetIsolationBarrier."),
        );
    }

    let hazards = undeclared_hazards(p, rules, &nets);
    if !hazards.is_empty() {
        unknown.push(format!(
            "no declared voltage for nets that may carry mains: {}; declare it (SetNetVoltage)",
            some_of(&hazards.into_iter().collect())
        ));
    }
    if c.isolation_domains.is_empty() {
        let open = rules.circuit.barriers.iter().filter(|b| !b.low_voltage);
        let parts: BTreeSet<String> = open.map(|b| b.refdes.clone()).collect();
        if !parts.is_empty() {
            unknown.push(format!("{} separate circuits, but no isolation domains are declared (SetIsolationDomain, SetIsolationBarrier): the distance across them is not checked", some_of(&parts)));
        }
    } else {
        let outside = |n: &&String| c.isolation_domain(n).is_none();
        // A net of no-connect pins only is no part of a circuit.
        let real = |n: &&String| rules.circuit.nets.contains(*n) || p.schematic.symbols.is_empty();
        let loose: BTreeSet<String> = nets.iter().filter(outside).filter(real).cloned().collect();
        if !loose.is_empty() {
            unknown.push(format!(
                "nets in no isolation domain: {} (SetIsolationDomain)",
                some_of(&loose)
            ));
        }
    }
    let unrated = across_barriers(p, rules, f);
    if !unrated.is_empty() {
        unknown.push(format!(
            "no isolation_voltage rating on parts across a tested barrier: {}",
            some_of(&unrated.into_iter().collect())
        ));
    }
    for b in &rules.circuit.bridges {
        let ([x, y], [m, n]) = (&b.nets, &b.domains);
        let symbol = p.schematic.symbols.get(&b.symbol);
        let def = symbol.and_then(|s| p.library.get(&s.component_id));
        let capacitor = def.is_some_and(|d| d.category.to_ascii_lowercase().contains("capacitor"));
        let barrier = c.isolation_barrier(m, n);
        let safety = barrier
            .is_some_and(|b| b.insulation != InsulationKind::Functional || b.test_v_rms.is_some());
        // An ordinary capacitor may fail short, which joins the circuits.
        let severity = if capacitor && safety {
            Severity::Error
        } else {
            Severity::Warning
        };
        f.push(
            finding(
                "DRC-029",
                severity,
                format!("{} joins the isolation domains {m} ({x}) and {n} ({y}) and is no isolating part EAK knows", b.refdes),
                vec![b.symbol.clone()],
                p.schematic.symbols.get(&b.symbol).map(|s| s.position),
            )
            .key("bridge")
            .fix("Use a part rated to bridge the insulation (a safety capacitor, a resistor chain), or correct the nets of the two domains (SetIsolationDomain)."),
        );
    }

    let (broken, open) = measure(p, geo, rules);
    for w in broken.values() {
        let need = w.spacing.straight_mm();
        let objects = w.pieces.map(|x| x.object().to_string()).to_vec();
        let key = format!("{}|{}|{}", w.nets[0], w.nets[1], w.layer.name());
        f.push(
            finding(
                "DRC-029",
                Severity::Error,
                message(p, w),
                objects,
                Some(w.at),
            )
            .key(&key)
            .mm_min(w.have, need)
            .fix(fix(w)),
        );
    }
    let mut closest: Vec<&Worst> = open.values().collect();
    closest.sort_by(|a, b| a.have.total_cmp(&b.have));
    if let Some(w) = closest.first() {
        let more = match closest.len() {
            1 => String::new(),
            n => format!(" (and {} more pairs of nets)", n - 1),
        };
        unknown.push(format!(
            "depends on the voltage of {}, which is only bounded by the supplies: {}{more}; declare it (SetNetVoltage)",
            rules.undeclared(w.nets).join(" and "),
            message(p, w)
        ));
    }
    (!unknown.is_empty()).then(|| unknown.join("; "))
}
