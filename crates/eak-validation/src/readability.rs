//! Schematic readability report (ADR-0073): is the sheet neat enough for a person to read?
//!
//! Deterministic and purely geometric. It measures the shapes of
//! `eak_engineering::schematic_draw`, the same ones the SVG/PDF export draws, so a finding is
//! something visible in the export. ERC decides whether the circuit is electrically sound; this
//! report never does, and a neat sheet can still be a wrong circuit.
//!
//! | Rule | Finding | Severity |
//! |---|---|---|
//! | SCH-001 | object outside the sheet; outside the border or over the title block | error; warning |
//! | SCH-002 | symbol origin off the 1.27 mm grid | warning |
//! | SCH-003 | symbol bodies overlap | error |
//! | SCH-004 | wire runs through a symbol body | error |
//! | SCH-005 | two wires cross without joining; many crossings on one sheet | info; warning |
//! | SCH-006 | wire is neither horizontal nor vertical | warning |
//! | SCH-007 | text, port outline or power glyph over a symbol body or pin | warning |
//! | SCH-008 | text over a wire or a bus; over a port symbol or a pin line | error; warning |
//! | SCH-009 | text over other text | warning |
//! | SCH-010 | same-name labels stacked on each other | warning |
//! | SCH-011 | most signal pins connected by a label alone, no wire | warning; error from 90 % |
//! | SCH-012 | floating symbol: no pin on a wire | warning |
//! | SCH-013 | decoupling capacitor far from the supply pin it serves | warning |
//! | SCH-014 | power port of the wrong kind, or drawn back over its own conductor | warning |
//! | SCH-015 | sheet too dense; almost empty | warning; info |
//! | SCH-016 | symbol pin, port or label touches a wire, pin or port of another net, or a wire crosses the box of a port or label of another net | error |
//! | SCH-017 | the drawing is pushed to one side, fills the sheet, or needs a smaller one | warning |
//! | SCH-018 | sheet of many parts without a title over any function | warning |
//! | SCH-019 | parts side by side on one line at different heights | warning |
//! | SCH-020 | wire takes a long way round | warning |
//! | SCH-021 | crystal joined to its IC by labels only, or far from it | warning |
//!
//! `neat` is the one value an orchestrator can gate on. Error-level findings hold the PCB gate for
//! agents (ADR-0083). The rules are not in `eak_core::RULE_FAMILIES`, so a project cannot
//! disable or re-grade them.

use crate::erc::is_ground_net;
use crate::report::{finding, rule, Bound, Finding, Report, Severity::*};
use crate::state::CheckState;
use eak_core::geom::{mm, point_segment_distance, segment_segment_distance, segments_intersect};
use eak_core::{
    Id, LabelKind, NetLabel, Nm, PinType, Point, PowerStyle, Project, Rect, Sheet, SymbolInstance,
    Wire, ON_SEGMENT_TOL_NM,
};
use eak_engineering::calc::parse_value;
use eak_engineering::netlist::{self, Netlist};
use eak_engineering::schematic_draw::{self as draw, Bounds, Drawn, PlacedPin, Pos, Role, Shape};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// Schematic grid (the editor's default), nm.
pub const GRID: Nm = 1_270_000;
/// Farthest a decoupling capacitor may sit from the supply pin it serves, mm.
pub const DECOUPLING_MM: f64 = 30.0;
/// Farthest a crystal may stand from the pins it is connected to, mm.
const CRYSTAL_MM: f64 = 40.0;
/// Largest share of signal pins connected by a label alone, and the share that is an error.
pub const LABEL_ONLY_MAX: f64 = 0.5;
pub const LABEL_ONLY_ERROR: f64 = 0.9;
/// Fewest label-only pins that count as a pattern (warning, error).
const LABEL_ONLY_PINS: (usize, usize) = (4, 10);
/// Share of the usable sheet area covered by symbols and labels.
pub const DENSE: f64 = 0.5;
pub const SPARSE: f64 = 0.01;
/// Same-name labels closer than this are stacked, mm.
const STACKED_MM: f64 = 1.27;
/// Overlaps shallower than this are touching, not overlapping, mm.
const TOUCH: f64 = 0.1;
/// Lines of two nets closer than this look connected, mm: their strokes are 0.25 mm wide.
const APART: f64 = 0.2;

/// Largest share of the usable sheet a drawing may cover and still count as pushed aside, and how
/// far its middle is then from the middle of the sheet (sum of the shares of width and height).
const PUSHED: (f64, f64) = (0.5, 0.25);
/// Fewest symbols of a sheet that needs balance, and of one that needs titles.
const BALANCED_FROM: usize = 5;
const TITLED_FROM: usize = 10;
/// Most ICs on a sheet without titles.
const UNTITLED_ICS: usize = 3;
/// Largest share of the sheet a drawing may cover, and the most of a smaller sheet it covers when
/// that would do.
const STUFFED: f64 = 0.85;
const SMALLER: f64 = 0.6;
/// Sheets a drawing can move down to, mm.
const SHEETS: [Pos; 3] = [(297.0, 210.0), (420.0, 297.0), (594.0, 420.0)];
/// Crossings a sheet may have before they are a warning: this many, or one for four symbols.
const CROSSINGS: usize = 8;
/// Parts on one line nearer to each other than this belong to one row, mm.
const ROW_MM: f64 = 26.0;
/// Farthest two parts of a row may be out of line and still look meant to be in it, mm.
const RAGGED_MM: f64 = 12.7;
/// A wire is a detour when it is this many times as long as needed, and this much longer, mm.
const DETOUR: (f64, f64) = (2.0, 60.0);
/// Smallest capacitance that serves a whole supply and may stand anywhere on it, farad.
const BULK_F: f64 = 9.9e-6;
/// Room between texts of two objects on one line, mm.
const TEXT_GAP: f64 = 0.4;

const RULES: [(&str, &str, &str); 21] = [
    (
        "SCH-001",
        "Object outside the sheet, its border or over the title block",
        "every drawn object, text included; border 4 mm inside the sheet edge",
    ),
    ("SCH-002", "Symbol off the grid", "origin on 1.27 mm"),
    ("SCH-003", "Symbol bodies overlap", "drawn body extents"),
    (
        "SCH-004",
        "Wire through a symbol body",
        "more than 0.1 mm inside",
    ),
    (
        "SCH-005",
        "Wires cross without joining",
        "each crossing; per sheet at most 8, or one for four symbols",
    ),
    ("SCH-006", "Wire not horizontal or vertical", "each wire"),
    (
        "SCH-007",
        "Text or port drawing over a symbol",
        "Helvetica text extents as exported",
    ),
    (
        "SCH-008",
        "Text over a wire, bus, port symbol or pin line",
        "Helvetica text extents as exported",
    ),
    (
        "SCH-009",
        "Text over other text",
        "Helvetica text extents as exported",
    ),
    ("SCH-010", "Stacked duplicate labels", "within 1.27 mm"),
    (
        "SCH-011",
        "Label-only connectivity",
        "at most 50 % of signal pins, from 4 pins; error from 90 % and 10 pins",
    ),
    ("SCH-012", "Floating symbol", "no pin on a wire"),
    (
        "SCH-013",
        "Decoupling capacitor far from its supply pin",
        "at most 30 mm on the same sheet; a row of capacitors on one supply wire may stand anywhere on it",
    ),
    (
        "SCH-014",
        "Power port wrong way round",
        "ground down, supply up, conductor on the other side",
    ),
    (
        "SCH-015",
        "Sheet occupancy",
        "1 % to 50 % of the area inside the border",
    ),
    (
        "SCH-016",
        "Symbol, port or label touches a wire of another net",
        "pin lines, port drawings and label points at least 0.2 mm from the wires, pins and ports of other nets; no wire of another net in the box around a port or label and its name; no wire over the cross of an unconnected pin",
    ),
    (
        "SCH-017",
        "Drawing pushed to one side of the sheet",
        "from 5 symbols: covers at most 85 % of the sheet; when less than half, its middle is within 25 % of the middle of the sheet and no smaller sheet holds it",
    ),
    (
        "SCH-018",
        "Functions without a title",
        "from 10 symbols or 4 ICs: at least one text on the sheet",
    ),
    (
        "SCH-019",
        "Parts of a row out of line",
        "two-pin parts on one wire, turned the same way and within 26 mm, at one height",
    ),
    (
        "SCH-020",
        "Wire detour",
        "at most twice the length its pins and labels need, or 60 mm more",
    ),
    (
        "SCH-021",
        "Crystal joined by labels only",
        "wired to the IC it clocks when both are on one sheet, at most 40 mm from its pins",
    ),
];

/// Counts and ratios of one sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SheetMetrics {
    pub sheet_id: Id,
    pub sheet: String,
    /// 1-based position in the sheet order.
    pub number: usize,
    /// Drawn size, nm.
    pub width: Nm,
    pub height: Nm,
    pub symbols: usize,
    pub wires: usize,
    pub labels: usize,
    /// Extent of everything drawn on the sheet, nm.
    pub content: Option<Rect>,
    /// Objects outside the sheet, the border or over the title block.
    pub misplaced_objects: usize,
    pub off_grid_symbols: usize,
    pub body_overlaps: usize,
    pub wires_through_bodies: usize,
    pub wire_crossings: usize,
    pub non_orthogonal_wires: usize,
    /// Text over a symbol, a wire or other text.
    pub text_overlaps: usize,
    pub stacked_labels: usize,
    /// Pins on a wire or on a net label (pins carrying a power port directly are not counted).
    pub signal_pins: usize,
    /// Signal pins whose only connection is a label, placed on the pin or at the end of a wire
    /// that reaches no other part.
    pub label_only_pins: usize,
    /// `label_only_pins / signal_pins`; `None` without signal pins.
    pub label_only_ratio: Option<f64>,
    pub floating_symbols: usize,
    pub distant_decoupling: usize,
    pub misdirected_power_ports: usize,
    /// Pins, ports and labels drawn on something of another net.
    pub false_connections: usize,
    /// Symbol and label extents over the area inside the border less the title block.
    pub occupancy: f64,
}

/// The readability report of a project or of one sheet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Readability {
    #[serde(flatten)]
    pub report: Report,
    /// Every rule was evaluated and none reported a warning or an error. The value to gate on;
    /// says nothing about electrical correctness.
    pub neat: bool,
    /// 0 to 100, falling with the findings per symbol (error 5, warning 1, info 0.1); at most 89
    /// with a warning and at most 50 with an error, so a sheet that is not neat never looks nearly
    /// perfect. `None` when nothing is drawn.
    pub score: Option<f64>,
    pub sheets: Vec<SheetMetrics>,
}

/// Check every sheet, or only `only` (a sheet id).
pub fn run(p: &Project, only: Option<&str>) -> Readability {
    let sheet = only.map_or("every sheet".to_string(), |id| format!("sheet {id}"));
    crate::memo::result("readability", &sheet, p, || evaluate(p, only))
}

fn evaluate(p: &Project, only: Option<&str>) -> Readability {
    let nl = netlist::build(p);
    let mut findings = vec![];
    let mut sheets = vec![];
    for (i, s) in p.sheets_in_order().into_iter().enumerate() {
        if only.is_none_or(|id| id == s.id) {
            eak_core::budget::checkpoint();
            let (f, m) = check_sheet(p, &nl, s, i + 1);
            findings.extend(f);
            sheets.push(m);
        }
    }
    let shown: BTreeSet<&str> = sheets.iter().map(|m| m.sheet_id.as_str()).collect();
    let placed = || p.schematic.symbols.values();
    let checked = placed().filter(|s| shown.contains(s.sheet_id.as_str()));
    let missing: Vec<&str> = checked
        .filter(|s| !p.library.contains_key(&s.component_id))
        .map(|s| s.refdes.as_str())
        .collect();
    let objects: usize = sheets.iter().map(|m| m.symbols + m.wires + m.labels).sum();
    let symbols: usize = sheets.iter().map(|m| m.symbols).sum();
    let rules = RULES
        .iter()
        .map(|(id, what, how)| rule(id, what, *how, "EAK drawing practice (ADR-0073)"))
        .collect();
    let mut report = Report::new("SCH", p, rules, findings, not_implemented(), limitations());
    for (id, _, _) in RULES {
        if symbols == 0 {
            report = report.degrade(id, CheckState::Unknown, "no symbol on the checked sheets");
        } else if !missing.is_empty() {
            let why = format!("no library definition for {}", missing.join(", "));
            report = report.degrade(id, CheckState::Unknown, &why);
        }
    }
    let infos = report.findings.len() - report.errors - report.warnings;
    let weight = 5.0 * report.errors as f64 + report.warnings as f64 + 0.1 * infos as f64;
    let n = symbols.max(1) as f64;
    let best = match (report.errors, report.warnings) {
        (0, 0) => 100.0,
        (0, _) => 89.0,
        _ => 50.0,
    };
    let score = (100.0 * n / (n + weight)).min(best);
    let score = (objects > 0).then_some((10.0 * score).round() / 10.0);
    Readability {
        neat: report.overall == CheckState::Pass,
        report,
        score,
        sheets,
    }
}

fn not_implemented() -> Vec<String> {
    [
        "Signal flow (inputs left, outputs right; radio source left, antenna right) and functional grouping of parts",
        "Needless bends of short wires and wires that run on top of each other",
        "Even spacing of rows and columns of parts, and alignment of parts that share no wire",
        "Whether a title says what the function under it does",
        "Net names, reference designator order and other naming quality",
        "Electrical correctness (run ERC)",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn limitations() -> Vec<String> {
    [
        "Text is measured with Helvetica metrics at the positions of the SVG/PDF export; the desktop canvas uses the same positions with another font",
        "Bodies are bounding boxes, so a wire through the empty corner of a round or triangular body counts as inside it",
        "SCH-011 judges labels placed on the pins themselves; label_only_ratio also counts pins whose wire only leads to a label",
        "A capacitor from 10 uF serves its whole supply: SCH-013 asks only that it is on the sheet",
        "Only two-pin capacitors between ground and a net with a power pin are taken as decoupling; the nearest power pin, or pin of a larger part of its group, is assumed to be the one served",
        "Occupancy adds up extents, so overlapping objects count twice",
        "SCH-016 leaves a wire through a symbol body to SCH-004 and two wires that cross to SCH-005; a wire through the name of another net's label is reported by SCH-008 too",
        "Thresholds are EAK drawing practice, not a published standard",
    ]
    .into_iter()
    .map(String::from)
    .collect()
}

fn at_mm((x, y): Pos) -> Option<Point> {
    Some(Point::mm(x, y))
}

/// A symbol of the sheet whose definition is known.
struct Part<'a> {
    s: &'a SymbolInstance,
    body: Bounds,
    pins: Vec<PlacedPin>,
}

/// A text with the object it belongs to.
struct Text<'a> {
    owner: &'a Id,
    role: Role,
    text: &'a str,
    b: Bounds,
}

impl Text<'_> {
    fn on_pin(&self) -> bool {
        matches!(self.role, Role::PinName | Role::PinNumber)
    }
}

/// Wires that hang together, with the pins (part, pin) and labels on them.
struct Island<'a> {
    wires: Vec<&'a Wire>,
    pins: Vec<(usize, usize)>,
    labels: Vec<&'a NetLabel>,
}

fn islands<'a>(wires: &[&'a Wire], parts: &[Part], labels: &[&'a NetLabel]) -> Vec<Island<'a>> {
    let near = |p: Point, w: &Wire| point_segment_distance(p, w.a, w.b) <= ON_SEGMENT_TOL_NM;
    let joined = |v: &Wire, w: &Wire| near(v.a, w) || near(v.b, w) || near(w.a, v) || near(w.b, v);
    let mut rest: Vec<&'a Wire> = wires.to_vec();
    let mut out = vec![];
    while let Some(first) = rest.pop() {
        let mut found = vec![first];
        let mut next = 0;
        while next < found.len() {
            let w = found[next];
            let (hit, other): (Vec<&Wire>, Vec<&Wire>) =
                rest.into_iter().partition(|o| joined(o, w));
            found.extend(hit);
            rest = other;
            next += 1;
        }
        let on = |p: Point| found.iter().any(|w| near(p, w));
        let mut pins = vec![];
        for (i, part) in parts.iter().enumerate() {
            let own = part.pins.iter().enumerate();
            pins.extend(own.filter(|(_, q)| on(q.at)).map(|(k, _)| (i, k)));
        }
        let labels = labels.iter().copied().filter(|l| on(l.position));
        let labels = labels.collect();
        out.push(Island {
            wires: found,
            pins,
            labels,
        });
    }
    out
}

/// Everything one sheet's rules look at.
struct View<'a> {
    islands: Vec<Island<'a>>,
    p: &'a Project,
    sheet: &'a Sheet,
    drawn: &'a [Drawn],
    parts: Vec<Part<'a>>,
    wires: Vec<&'a Wire>,
    labels: Vec<&'a NetLabel>,
    texts: Vec<Text<'a>>,
}

impl View<'_> {
    /// Name of an object for a message.
    fn name(&self, id: &str) -> String {
        let sch = &self.p.schematic;
        if let Some(s) = sch.symbols.get(id) {
            s.refdes.clone()
        } else if let Some(l) = sch.labels.get(id) {
            format!("label {}", l.name)
        } else if let Some(b) = sch.buses.get(id) {
            format!("bus {}", b.name)
        } else if sch.wires.contains_key(id) {
            "a wire".into()
        } else {
            "a sheet drawing".into()
        }
    }

    fn on_wire(&self, at: Point) -> bool {
        self.wires
            .iter()
            .any(|w| point_segment_distance(at, w.a, w.b) <= ON_SEGMENT_TOL_NM)
    }
}

fn check_sheet(p: &Project, nl: &Netlist, s: &Sheet, n: usize) -> (Vec<Finding>, SheetMetrics) {
    let sch = &p.schematic;
    let drawn = draw::draw_sheet(p, Some(&s.id));
    let on = |id: &Id| *id == s.id;
    let placed = sch.symbols.values().filter(|x| on(&x.sheet_id));
    let symbols = placed.clone().count();
    let parts: Vec<Part> = placed
        .filter_map(|x| {
            let def = &p.library.get(&x.component_id)?.symbol;
            Some(Part {
                s: x,
                body: draw::symbol_body(def, x),
                pins: draw::placed_pins(def, x),
            })
        })
        .collect();
    let wires_on: Vec<&Wire> = sch.wires.values().filter(|x| on(&x.sheet_id)).collect();
    let labels_on: Vec<&NetLabel> = sch.labels.values().filter(|x| on(&x.sheet_id)).collect();
    let v = View {
        p,
        sheet: s,
        drawn: &drawn,
        islands: islands(&wires_on, &parts, &labels_on),
        parts,
        wires: wires_on,
        labels: labels_on,
        texts: drawn
            .iter()
            .filter_map(|d| match (&d.shape, &d.object) {
                (Shape::Text { text, .. }, Some(owner)) => Some(Text {
                    owner,
                    role: d.role,
                    text,
                    b: d.shape.bounds(),
                }),
                _ => None,
            })
            .collect(),
    };
    let mut f = vec![];
    off_sheet(&v, &mut f);
    off_grid(&v, &mut f);
    bodies(&v, &mut f);
    wires(&v, &mut f);
    many_crossings(&v, &mut f);
    text_over_symbols(&v, &mut f);
    text_over_wires(&v, &mut f);
    text_over_text(&v, &mut f);
    stacked_labels(&v, &mut f);
    let (signal_pins, label_only_pins) = connectivity(&v, &mut f);
    decoupling(&v, nl, &mut f);
    power_ports(&v, &mut f);
    let occupancy = occupancy(&v, &mut f);
    false_connections(&v, nl, &mut f);
    crossed_out_pins(&v, &mut f);
    balance(&v, &mut f);
    titles(&v, &mut f);
    rows(&v, &mut f);
    detours(&v, &mut f);
    crystals(&v, nl, &mut f);
    let count = |rules: &[&str]| {
        f.iter()
            .filter(|x| rules.contains(&x.rule_id.as_str()))
            .count()
    };
    let (w, h) = draw::page_size(s);
    let metrics = SheetMetrics {
        sheet_id: s.id.clone(),
        sheet: s.name.clone(),
        number: n,
        width: mm(w),
        height: mm(h),
        symbols,
        wires: v.wires.len(),
        labels: v.labels.len(),
        content: drawn
            .iter()
            .map(|d| d.shape.bounds())
            .reduce(Bounds::union)
            .map(Bounds::to_rect),
        misplaced_objects: count(&["SCH-001"]),
        off_grid_symbols: count(&["SCH-002"]),
        body_overlaps: count(&["SCH-003"]),
        wires_through_bodies: count(&["SCH-004"]),
        wire_crossings: f
            .iter()
            .filter(|x| x.rule_id == "SCH-005" && x.severity == Info)
            .count(),
        non_orthogonal_wires: count(&["SCH-006"]),
        text_overlaps: count(&["SCH-007", "SCH-008", "SCH-009"]),
        stacked_labels: count(&["SCH-010"]),
        signal_pins,
        label_only_pins,
        label_only_ratio: ratio(label_only_pins, signal_pins),
        floating_symbols: count(&["SCH-012"]),
        distant_decoupling: count(&["SCH-013"]),
        misdirected_power_ports: count(&["SCH-014"]),
        false_connections: count(&["SCH-016"]),
        occupancy,
    };
    (f, metrics)
}

fn ratio(part: usize, all: usize) -> Option<f64> {
    (all > 0).then(|| (1000.0 * part as f64 / all as f64).round() / 1000.0)
}

/// Extent of each object's ink.
fn extents<'a>(drawn: &'a [Drawn], roles: &dyn Fn(Role) -> bool) -> BTreeMap<&'a Id, Bounds> {
    let mut m: BTreeMap<&Id, Bounds> = BTreeMap::new();
    for d in drawn.iter().filter(|d| roles(d.role)) {
        if let Some(id) = &d.object {
            let b = d.shape.bounds();
            m.entry(id).and_modify(|x| *x = x.union(b)).or_insert(b);
        }
    }
    m
}

/// SCH-001.
fn off_sheet(v: &View, f: &mut Vec<Finding>) {
    let size = draw::page_size(v.sheet);
    let page = Bounds::new(0.0, 0.0, size.0, size.1);
    let format = v.sheet.format.as_ref();
    let border = draw::border(size);
    let has_border = format.is_none_or(|x| x.border);
    let (block, _) = draw::title_block(size, draw::title_rows(format).len());
    for (id, b) in extents(v.drawn, &|_| true) {
        let (severity, place) = if !b.inside(&page) {
            (Error, "outside the page")
        } else if has_border && !b.inside(&border) {
            (Warning, "outside the border")
        } else if b.overlaps(&block) {
            (Warning, "over the title block")
        } else {
            continue;
        };
        f.push(
            finding(
                "SCH-001",
                severity,
                format!("{} is {place} of sheet '{}'", v.name(id), v.sheet.name),
                vec![id.clone()],
                at_mm(b.center()),
            )
            .fix("Move it inside the border and clear of the title block, or put it on another sheet."),
        );
    }
}

/// SCH-002.
fn off_grid(v: &View, f: &mut Vec<Finding>) {
    for part in &v.parts {
        let at = part.s.position;
        if at.x % GRID != 0 || at.y % GRID != 0 {
            let near = |c: Nm| (c as f64 / GRID as f64).round() as Nm * GRID;
            f.push(
                finding(
                    "SCH-002",
                    Warning,
                    format!("{} is off the 1.27 mm grid", part.s.refdes),
                    vec![part.s.id.clone()],
                    Some(at),
                )
                .fix(format!(
                    "Move it to x {}, y {} nm with its wires and labels.",
                    near(at.x),
                    near(at.y)
                )),
            );
        }
    }
}

/// SCH-003 and SCH-004.
fn bodies(v: &View, f: &mut Vec<Finding>) {
    for (i, a) in v.parts.iter().enumerate() {
        let inner = a.body.inflate(-TOUCH / 2.0);
        for b in &v.parts[i + 1..] {
            if inner.overlaps(&b.body.inflate(-TOUCH / 2.0)) {
                f.push(
                    finding(
                        "SCH-003",
                        Error,
                        format!("{} and {} overlap", a.s.refdes, b.s.refdes),
                        vec![a.s.id.clone(), b.s.id.clone()],
                        at_mm(b.body.center()),
                    )
                    .fix("Move one of them until the bodies, pins and texts are apart."),
                );
            }
        }
        for w in &v.wires {
            let inside = inner.length_inside(draw::pos(w.a), draw::pos(w.b));
            if inside > TOUCH {
                f.push(
                    finding(
                        "SCH-004",
                        Error,
                        format!("a wire runs through the body of {}", a.s.refdes),
                        vec![w.id.clone(), a.s.id.clone()],
                        at_mm(a.body.center()),
                    )
                    .fix(format!("Route the wire around {}.", a.s.refdes)),
                );
            }
        }
    }
}

/// SCH-005 and SCH-006.
fn wires(v: &View, f: &mut Vec<Finding>) {
    for (i, w) in v.wires.iter().enumerate() {
        if w.a.x != w.b.x && w.a.y != w.b.y {
            f.push(
                finding(
                    "SCH-006",
                    Warning,
                    "a wire is neither horizontal nor vertical",
                    vec![w.id.clone()],
                    Some(w.a),
                )
                .fix("Replace it with horizontal and vertical segments."),
            );
        }
        for o in &v.wires[i + 1..] {
            if let Some(at) = crossing(w, o) {
                f.push(
                    finding(
                        "SCH-005",
                        Info,
                        "two wires cross without joining",
                        vec![w.id.clone(), o.id.clone()],
                        Some(at),
                    )
                    .fix("Reroute one wire or move a part if the crossing can be avoided."),
                );
            }
        }
    }
}

/// SCH-005 for the whole sheet.
fn many_crossings(v: &View, f: &mut Vec<Finding>) {
    let n = f.iter().filter(|x| x.rule_id == "SCH-005").count();
    let most = CROSSINGS.max(v.parts.len() / 4);
    if n > most {
        let name = &v.sheet.name;
        f.push(
            finding(
                "SCH-005",
                Warning,
                format!("wires cross {n} times on sheet '{name}'"),
                vec![v.sheet.id.clone()],
                None,
            )
            .measured(n as f64, "crossings")
            .required(Bound::Max, most as f64, "crossings")
            .fix("Run LayoutSchematic on this sheet, or replace long wires by net labels."),
        );
    }
}

/// Where two wires cross in both interiors (an end on the other wire is a junction).
fn crossing(w: &Wire, o: &Wire) -> Option<Point> {
    let touches = |p: Point, s: &Wire| point_segment_distance(p, s.a, s.b) <= ON_SEGMENT_TOL_NM;
    if !segments_intersect(w.a, w.b, o.a, o.b)
        || touches(w.a, o)
        || touches(w.b, o)
        || touches(o.a, w)
        || touches(o.b, w)
    {
        return None;
    }
    let ((ax, ay), (bx, by)) = (draw::pos(w.a), draw::pos(w.b));
    let ((cx, cy), (dx, dy)) = (draw::pos(o.a), draw::pos(o.b));
    let (rx, ry, sx, sy) = (bx - ax, by - ay, dx - cx, dy - cy);
    let t = ((cx - ax) * sy - (cy - ay) * sx) / (rx * sy - ry * sx);
    at_mm((ax + t * rx, ay + t * ry))
}

/// SCH-007: texts over bodies and pins; port outlines and power glyphs over bodies.
fn text_over_symbols(v: &View, f: &mut Vec<Finding>) {
    let ports = extents(v.drawn, &|r| matches!(r, Role::PortShape | Role::PowerPort));
    for part in &v.parts {
        let body = part.body.inflate(-TOUCH);
        let mut hits: BTreeSet<&Id> = ports
            .iter()
            .filter(|(_, b)| b.overlaps(&body))
            .map(|(id, _)| *id)
            .collect();
        for t in v.texts.iter().filter(|t| !t.on_pin()) {
            if t.role == Role::SymbolText {
                continue;
            }
            let b = t.b.inflate(-TOUCH);
            let over_pin = |q: &PlacedPin| b.length_inside(draw::pos(q.at), q.inner) > 0.0;
            if b.overlaps(&body) || part.pins.iter().any(over_pin) {
                hits.insert(t.owner);
            }
        }
        for id in hits {
            let mut objects = vec![id.clone()];
            if *id != part.s.id {
                objects.push(part.s.id.clone());
            }
            let at = v.texts.iter().find(|t| t.owner == id);
            f.push(
                finding(
                    "SCH-007",
                    Warning,
                    format!("{} is drawn over {}", v.name(id), part.s.refdes),
                    objects,
                    at.and_then(|t| at_mm(t.b.center())),
                )
                .fix("Move the label onto a short wire away from the symbol, or move the symbol."),
            );
        }
    }
}

/// SCH-008.
fn text_over_wires(v: &View, f: &mut Vec<Finding>) {
    let mut lines: Vec<(&Id, Pos, Pos)> = vec![];
    for w in &v.wires {
        lines.push((&w.id, draw::pos(w.a), draw::pos(w.b)));
    }
    for b in v.p.schematic.buses.values() {
        if b.sheet_id == v.sheet.id {
            for q in b.points.windows(2) {
                lines.push((&b.id, draw::pos(q[0]), draw::pos(q[1])));
            }
        }
    }
    // The strokes of ports and of pins, for every text but those of the pins.
    let mut strokes: Vec<(&Id, Pos, Pos)> = vec![];
    for d in v.drawn {
        let (Some(id), Shape::Line { a, b, .. }) = (&d.object, &d.shape) else {
            continue;
        };
        if matches!(d.role, Role::PowerPort | Role::Pin) {
            strokes.push((id, *a, *b));
        }
    }
    for t in &v.texts {
        let b = t.b.inflate(-TOUCH);
        // A label over a pin is SCH-007.
        let is_label = v.p.schematic.labels.contains_key(t.owner);
        let pin = |id: &Id| v.p.schematic.symbols.contains_key(id);
        let own = |id: &Id| *id == *t.owner && is_label;
        let strokes = strokes
            .iter()
            .filter(|(id, ..)| !t.on_pin() && !own(id) && !(is_label && pin(id)));
        // The strokes have a width: a wire along the edge of a reference or value strikes it.
        let field = !t.on_pin() && pin(t.owner);
        let near = t.b.inflate(if field { TOUCH } else { -TOUCH });
        let struck = lines
            .iter()
            .filter(|(_, p, q)| near.length_inside(*p, *q) > 0.0);
        let over: BTreeSet<&Id> = strokes
            .filter(|(_, p, q)| b.length_inside(*p, *q) > 0.0)
            .chain(struck)
            .map(|(id, _, _)| *id)
            .collect();
        if over.is_empty() {
            continue;
        }
        let wire = lines.iter().any(|(id, ..)| over.contains(id));
        let mut objects = vec![t.owner.clone()];
        objects.extend(over.into_iter().cloned());
        f.push(
            finding(
                "SCH-008",
                if wire { Error } else { Warning },
                format!("the text '{}' is crossed by a wire, port or pin", t.text),
                objects,
                at_mm(t.b.center()),
            )
            .key(&format!("{:?} {}", t.role, t.text))
            .fix("Move the wire or the object the text belongs to."),
        );
    }
}

/// Whether two labels are the same name in the same place.
fn stacked(a: &NetLabel, b: &NetLabel) -> bool {
    a.name.trim() == b.name.trim() && a.position.dist(b.position) < mm(STACKED_MM) as f64
}

/// SCH-009: one finding per pair of objects.
fn text_over_text(v: &View, f: &mut Vec<Finding>) {
    let labels = &v.p.schematic.labels;
    let mut seen: BTreeSet<(&Id, &Id)> = BTreeSet::new();
    for (i, a) in v.texts.iter().enumerate() {
        let ab = a.b.inflate(-TOUCH);
        for b in &v.texts[i + 1..] {
            if a.owner == b.owner {
                continue;
            }
            // Two texts on one line read as one word when nothing is between them.
            let line = !a.on_pin()
                && !b.on_pin()
                && a.b.y1.min(b.b.y1) - a.b.y0.max(b.b.y0) > (a.b.y1 - a.b.y0) / 2.0;
            let gap = if line { TEXT_GAP } else { -TOUCH };
            let wide = Bounds::new(a.b.x0 - gap, ab.y0, a.b.x1 + gap, ab.y1);
            if !wide.overlaps(&b.b.inflate(-TOUCH)) {
                continue;
            }
            let pair = labels.get(a.owner).zip(labels.get(b.owner));
            if pair.is_some_and(|(x, y)| stacked(x, y)) {
                continue; // SCH-010
            }
            let key = (a.owner.min(b.owner), a.owner.max(b.owner));
            if !seen.insert(key) {
                continue;
            }
            f.push(
                finding(
                    "SCH-009",
                    Warning,
                    format!("the texts '{}' and '{}' overlap or touch", a.text, b.text),
                    vec![a.owner.clone(), b.owner.clone()],
                    at_mm(a.b.center()),
                )
                .fix("Move one of the two objects."),
            );
        }
    }
}

/// SCH-010: one finding per stack.
fn stacked_labels(v: &View, f: &mut Vec<Finding>) {
    let mut used: BTreeSet<&Id> = BTreeSet::new();
    for (i, a) in v.labels.iter().enumerate() {
        if used.contains(&a.id) {
            continue;
        }
        let same: Vec<&Id> = v.labels[i + 1..]
            .iter()
            .filter(|b| stacked(a, b) && !used.contains(&b.id))
            .map(|b| &b.id)
            .collect();
        if same.is_empty() {
            continue;
        }
        used.extend(same.iter().copied());
        let mut objects = vec![a.id.clone()];
        objects.extend(same.into_iter().cloned());
        f.push(
            finding(
                "SCH-010",
                Warning,
                format!("{} labels '{}' are stacked", objects.len(), a.name),
                objects,
                Some(a.position),
            )
            .fix("Delete all but one of them."),
        );
    }
}

/// How one pin is connected on its sheet.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    /// On a wire, or directly on another symbol's pin.
    Drawn,
    Label,
    PowerPort,
    Open,
}

/// SCH-011 and SCH-012. Returns (signal pins, label-only pins).
fn connectivity(v: &View, f: &mut Vec<Finding>) -> (usize, usize) {
    let sch = &v.p.schematic;
    let nc: BTreeSet<(&Id, &str)> = sch
        .no_connects
        .values()
        .map(|n| (&n.symbol_id, n.pin.as_str()))
        .collect();
    // Pins whose wire reaches another part, and pins whose wire ends at a power port or a label.
    let mut wired: BTreeMap<(usize, usize), Link> = BTreeMap::new();
    for island in &v.islands {
        let parts: BTreeSet<usize> = island.pins.iter().map(|q| q.0).collect();
        let port = island.labels.iter().any(|l| l.kind == LabelKind::Power);
        let to = match island.labels.is_empty() {
            _ if parts.len() > 1 => Link::Drawn,
            true => Link::Open,
            false if port => Link::PowerPort,
            false => Link::Label,
        };
        wired.extend(island.pins.iter().map(|q| (*q, to)));
    }
    let (mut drawn, mut label_only, mut stubs) = (0, 0, 0);
    for (i, part) in v.parts.iter().enumerate() {
        let links: Vec<Link> = part
            .pins
            .iter()
            .filter(|q| !nc.contains(&(&part.s.id, q.number.as_str())))
            .map(|q| link(v, part, q.at))
            .collect();
        let count = |k: Link| links.iter().filter(|l| **l == k).count();
        drawn += count(Link::Drawn);
        label_only += count(Link::Label);
        // What each pin reaches in the end.
        let ends: Vec<Link> = (0..part.pins.len())
            .filter_map(|k| wired.get(&(i, k)).copied())
            .collect();
        stubs += ends.iter().filter(|l| **l == Link::Label).count();
        let reached = |k: Link| ends.contains(&k);
        // A small part whose wires all end at labels stands alone as much as one without wires. An
        // IC or a connector may.
        let small = part.pins.len() < 4 && !is_connector(v, part);
        let alone = small && reached(Link::Label) && !reached(Link::Drawn);
        let touching = count(Link::Drawn) > ends.len();
        // A part between power ports only (a bypass capacitor) is complete as it is, and so is a
        // pull-up or pull-down: a resistor from a supply to a named signal.
        let loose = count(Link::Drawn) == 0 && count(Link::PowerPort) < links.len();
        let pull = part.pins.len() == 2 && is_kind(v, part, "resistor");
        let pulled = (reached(Link::PowerPort) || count(Link::PowerPort) > 0)
            && (reached(Link::Label) || count(Link::Label) > 0);
        if pull && pulled {
            continue;
        }
        if !is_mechanical(v, part) && (loose || alone && !touching) {
            f.push(
                finding(
                    "SCH-012",
                    Warning,
                    format!("{} floats: no wire joins it to another part", part.s.refdes),
                    vec![part.s.id.clone()],
                    Some(part.s.position),
                )
                .fix("Place it next to the part it works with and wire them together."),
            );
        }
    }
    let signal = drawn + label_only;
    let share = label_only as f64 / signal.max(1) as f64;
    let (warn, fail) = LABEL_ONLY_PINS;
    if share > LABEL_ONLY_MAX && label_only >= warn {
        let severity = if share >= LABEL_ONLY_ERROR && label_only >= fail {
            Error
        } else {
            Warning
        };
        let name = &v.sheet.name;
        f.push(
            finding(
                "SCH-011",
                severity,
                format!("{label_only} of {signal} signal pins on sheet '{name}' are connected by a label alone"),
                vec![v.sheet.id.clone()],
                None,
            )
            .measured((share * 1000.0).round() / 1000.0, "ratio")
            .required(Bound::Max, LABEL_ONLY_MAX, "ratio")
            .fix("Draw wires between parts of one function; keep labels for nets that cross the sheet or leave it."),
        );
    }
    (signal, label_only + stubs)
}

fn is_kind(v: &View, part: &Part, kind: &str) -> bool {
    let def = v.p.library.get(&part.s.component_id);
    def.is_some_and(|d| d.category.to_ascii_lowercase().contains(kind))
}

fn is_connector(v: &View, part: &Part) -> bool {
    is_kind(v, part, "connector")
}

/// Fiducials, mounting holes and test points: complete without a wire.
fn is_mechanical(v: &View, part: &Part) -> bool {
    let def = v.p.library.get(&part.s.component_id);
    let kind = def.map(|d| d.category.to_ascii_lowercase());
    let kind = kind.unwrap_or_default();
    ["mechanical", "fiducial", "test point", "mounting"]
        .iter()
        .any(|k| kind.contains(k))
}

fn link(v: &View, part: &Part, at: Point) -> Link {
    let touching = |o: &Part| o.s.id != part.s.id && o.pins.iter().any(|q| q.at == at);
    if v.on_wire(at) || v.parts.iter().any(touching) {
        return Link::Drawn;
    }
    let mut here = v.labels.iter().filter(|l| l.position == at).peekable();
    if here.peek().is_none() {
        Link::Open
    } else if here.any(|l| l.kind == LabelKind::Power) {
        Link::PowerPort
    } else {
        Link::Label
    }
}

/// The pin at `at` and the ends of all wires that hang together with it.
fn wired_to(v: &View, at: Point) -> Vec<Point> {
    let mut points = vec![at];
    let mut rest: Vec<&Wire> = v.wires.clone();
    loop {
        let on = |w: &&Wire| {
            let near =
                |p: Point, a: Point, b: Point| point_segment_distance(p, a, b) <= ON_SEGMENT_TOL_NM;
            points.iter().any(|p| near(*p, w.a, w.b))
        };
        let (hit, others): (Vec<&Wire>, Vec<&Wire>) = rest.into_iter().partition(on);
        if hit.is_empty() {
            return points;
        }
        points.extend(hit.iter().flat_map(|w| [w.a, w.b]));
        rest = others;
    }
}

/// Whether another capacitor of the same height hangs on the wire at `at`.
fn in_bank(v: &View, cap: &Part, at: Point) -> bool {
    let me = cap.body.center().1;
    let beside = |x: &Part| {
        let kind = v.p.library.get(&x.s.component_id).map(|d| &d.category);
        let is_cap = kind.is_some_and(|c| c.to_ascii_lowercase().contains("capacitor"));
        is_cap && x.s.id != cap.s.id && (x.body.center().1 - me).abs() < TOUCH
    };
    let on = |p: Point, w: &&Wire| point_segment_distance(p, w.a, w.b) <= ON_SEGMENT_TOL_NM;
    let island = v.islands.iter().find(|n| n.wires.iter().any(|w| on(at, w)));
    island.is_some_and(|n| n.pins.iter().any(|q| beside(&v.parts[q.0])))
}

/// Whether the wire at `at` leads to anything but capacitors.
fn serves_here(v: &View, cap: &Part, at: Point) -> bool {
    let on = |w: &&Wire| point_segment_distance(at, w.a, w.b) <= ON_SEGMENT_TOL_NM;
    let island = v.islands.iter().find(|n| n.wires.iter().any(&on));
    let other = |x: &Part| {
        let kind = v.p.library.get(&x.s.component_id).map(|d| &d.category);
        let is_cap = kind.is_some_and(|c| c.to_ascii_lowercase().contains("capacitor"));
        x.s.id != cap.s.id && !is_cap
    };
    island.is_some_and(|n| n.pins.iter().any(|q| other(&v.parts[q.0])))
}

/// SCH-013.
fn decoupling(v: &View, nl: &Netlist, f: &mut Vec<Finding>) {
    for cap in &v.parts {
        let category = v.p.library.get(&cap.s.component_id).map(|d| &d.category);
        let is_cap = category.is_some_and(|c| c.to_ascii_lowercase().contains("capacitor"));
        if !is_cap || cap.pins.len() != 2 {
            continue;
        }
        let net = |q: &PlacedPin| nl.pin_net.get(&(cap.s.id.clone(), q.number.clone()));
        let (Some(a), Some(b)) = (net(&cap.pins[0]), net(&cap.pins[1])) else {
            continue;
        };
        let (rail, pin) = match (is_ground_net(a), is_ground_net(b)) {
            (false, true) => (a, &cap.pins[0]),
            (true, false) => (b, &cap.pins[1]),
            _ => continue,
        };
        // In a group (a circuit block) it may also serve a part without a power pin, such as the
        // connector a supply comes in on.
        let group = v.p.schematic.group_of(&cap.s.id);
        let mate = |id: &Id| {
            let big = |x: &Part| x.s.id == *id && x.pins.len() > 2;
            group.is_some_and(|g| g.members.contains(id)) && v.parts.iter().any(big)
        };
        let served: Vec<_> = nl
            .nets
            .get(rail)
            .map(|n| n.pins.as_slice())
            .unwrap_or_default()
            .iter()
            .filter(|q| {
                matches!(q.electrical_type, PinType::PowerIn | PinType::PowerOut)
                    || mate(&q.symbol_id)
            })
            .collect();
        // Capacitors in a row on one supply line are as near as the nearest of them.
        let row = wired_to(v, pin.at);
        let nearest = served
            .iter()
            .filter_map(|q| {
                let part = v.parts.iter().find(|x| x.s.id == q.symbol_id)?;
                let at = part.pins.iter().find(|x| x.number == q.pin)?.at;
                let far = row
                    .iter()
                    .map(|p| at.dist(*p))
                    .fold(f64::INFINITY, f64::min);
                Some((far / 1e6, *q))
            })
            .min_by(|x, y| x.0.total_cmp(&y.0));
        let c = &cap.s.refdes;
        let found = match (nearest, served.first()) {
            // A bank: capacitors side by side at one height on one wire serve the supply together.
            (Some(_), _) if in_bank(v, cap, pin.at) => continue,
            (Some(_), _)
                if parse_value(&cap.s.value).is_some_and(|c| (BULK_F..0.1).contains(&c)) =>
            {
                continue
            }
            (Some((d, q)), _) if d > DECOUPLING_MM => finding(
                "SCH-013",
                Warning,
                format!("{c} on {rail} is {d:.1} mm from {} pin {}", q.refdes, q.pin),
                vec![cap.s.id.clone(), q.symbol_id.clone()],
                Some(cap.s.position),
            )
            .measured((d * 1000.0).round() / 1000.0, "mm")
            .required(Bound::Max, DECOUPLING_MM, "mm"),
            // It serves a part on this sheet that is wired to it, such as the regulator or connector
            // the supply comes from; the ICs that use the supply elsewhere have their own.
            (None, _) if serves_here(v, cap, pin.at) => continue,
            (None, Some(q)) => finding(
                "SCH-013",
                Warning,
                format!(
                    "{c} on {rail} is not on the sheet of {}, the part it serves",
                    q.refdes
                ),
                vec![cap.s.id.clone(), q.symbol_id.clone()],
                Some(cap.s.position),
            ),
            _ => continue,
        };
        f.push(found.fix("Move the capacitor next to the supply pin it decouples."));
    }
}

/// Whether a net name reads as a positive supply (`+5V`, `3V3`, `VCC`).
fn looks_like_supply(name: &str) -> bool {
    let n = name.trim().to_ascii_uppercase();
    let volts = n.starts_with(|c: char| c.is_ascii_digit()) && n.contains('V');
    !draw::looks_like_ground(&n)
        && (n.starts_with('+')
            || volts
            || ["VCC", "VDD", "VIN", "VBUS", "VBAT", "VSYS"]
                .iter()
                .any(|p| n.starts_with(p)))
}

/// SCH-014. A port has no rotation in the IR: ground glyphs point down and rails up, so a
/// conductor leaving the same way is drawn over.
fn power_ports(v: &View, f: &mut Vec<Finding>) {
    for l in v.labels.iter().filter(|l| l.kind == LabelKind::Power) {
        let up = draw::points_up(l);
        let ground = draw::power_style(l) != PowerStyle::Rail;
        let what = if up && draw::looks_like_ground(&l.name) {
            "is a ground drawn as a supply rail, pointing up"
        } else if ground && looks_like_supply(&l.name) {
            "is a supply drawn as a ground, pointing down"
        } else if runs_into(v, l.position, up) {
            if up {
                "points up into its own conductor; bring the conductor in from below"
            } else {
                "points down into its own conductor; bring the conductor in from above"
            }
        } else {
            continue;
        };
        f.push(
            finding(
                "SCH-014",
                Warning,
                format!("power port {} {what}", l.name),
                vec![l.id.clone()],
                Some(l.position),
            )
            .fix("Use the port style of the net, and end the wire so that grounds hang below it and supplies stand above it."),
        );
    }
}

/// Whether a wire or a pin leaves `at` upwards (`up`) or downwards.
fn runs_into(v: &View, at: Point, up: bool) -> bool {
    let sign = if up { 1 } else { -1 };
    let wire = v.wires.iter().any(|w| {
        w.a.x == at.x
            && w.b.x == at.x
            && point_segment_distance(at, w.a, w.b) <= ON_SEGMENT_TOL_NM
            && [w.a, w.b].iter().any(|e| (e.y - at.y) * sign > 0)
    });
    let mut pins = v.parts.iter().flat_map(|x| &x.pins);
    wire || pins.any(|q| q.at == at && q.direction().1 * sign as f64 > 0.5)
}

/// SCH-015. Returns the occupancy.
fn occupancy(v: &View, f: &mut Vec<Finding>) -> f64 {
    let size = draw::page_size(v.sheet);
    let rows = draw::title_rows(v.sheet.format.as_ref()).len();
    let usable = draw::border(size).area() - draw::title_block(size, rows).0.area();
    let sch = &v.p.schematic;
    let covered: f64 = extents(v.drawn, &|_| true)
        .into_iter()
        .filter(|(id, _)| sch.symbols.contains_key(*id) || sch.labels.contains_key(*id))
        .map(|(_, b)| b.area())
        .sum();
    let share = (1000.0 * covered / usable.max(1.0)).round() / 1000.0;
    let name = &v.sheet.name;
    let found = if share > DENSE {
        finding(
            "SCH-015",
            Warning,
            format!("sheet '{name}' is crowded"),
            vec![v.sheet.id.clone()],
            None,
        )
        .required(Bound::Max, DENSE, "ratio")
        .fix("Split the sheet by function or use a larger one.")
    } else if share < SPARSE && !v.parts.is_empty() {
        finding(
            "SCH-015",
            Info,
            format!("sheet '{name}' is almost empty"),
            vec![v.sheet.id.clone()],
            None,
        )
        .required(Bound::Min, SPARSE, "ratio")
        .fix("Use a smaller sheet, or merge it with a related one.")
    } else {
        return share;
    };
    f.push(found.measured(share, "ratio"));
    share
}

/// A line of the drawing that belongs to a net.
struct Trace<'a> {
    owner: &'a Id,
    net: &'a str,
    wire: bool,
    a: Point,
    b: Point,
}

/// SCH-016: what the drawing shows as connected and the netlist does not. One finding per pair of
/// objects.
fn false_connections(v: &View, nl: &Netlist, f: &mut Vec<Finding>) {
    let mut net_of: BTreeMap<&Id, &str> = BTreeMap::new();
    for n in nl.nets.values() {
        let ids = n.wire_ids.iter().chain(&n.label_ids);
        net_of.extend(ids.map(|id| (id, n.name.as_str())));
    }
    let mut traces: Vec<Trace> = vec![];
    for w in &v.wires {
        if let Some(net) = net_of.get(&w.id).copied() {
            traces.push(Trace {
                owner: &w.id,
                net,
                wire: true,
                a: w.a,
                b: w.b,
            });
        }
    }
    for part in &v.parts {
        for q in &part.pins {
            let key = (part.s.id.clone(), q.number.clone());
            if let Some(net) = nl.pin_net.get(&key) {
                traces.push(Trace {
                    owner: &part.s.id,
                    net,
                    wire: false,
                    a: q.at,
                    b: Point::mm(q.inner.0, q.inner.1),
                });
            }
        }
    }
    for d in v.drawn {
        let Some(owner) = &d.object else { continue };
        let Some(net) = net_of.get(owner).copied() else {
            continue;
        };
        let points: Vec<Pos> = match (&d.shape, d.role) {
            (Shape::Line { a, b, .. }, Role::PowerPort) => vec![*a, *b],
            (Shape::Path { points, .. }, Role::PortShape) => {
                points.iter().chain(points.first()).copied().collect()
            }
            _ => continue,
        };
        traces.extend(points.windows(2).map(|q| Trace {
            owner,
            net,
            wire: false,
            a: Point::mm(q[0].0, q[0].1),
            b: Point::mm(q[1].0, q[1].1),
        }));
    }
    // The point a net label names.
    for l in v.labels.iter().filter(|l| l.kind == LabelKind::Net) {
        if let Some(net) = net_of.get(&l.id).copied() {
            traces.push(Trace {
                owner: &l.id,
                net,
                wire: false,
                a: l.position,
                b: l.position,
            });
        }
    }
    let mut seen: BTreeSet<(&Id, &Id)> = BTreeSet::new();
    let mut boxes = extents(v.drawn, &|_| true);
    boxes.retain(|id, _| v.p.schematic.labels.contains_key(*id));
    for (id, b) in boxes {
        let Some(net) = net_of.get(id).copied() else {
            continue;
        };
        let inner = b.inflate(-TOUCH);
        for w in traces.iter().filter(|t| t.wire && t.net != net) {
            let inside = inner.length_inside(draw::pos(w.a), draw::pos(w.b)) > 0.0;
            if !inside || !seen.insert((id.min(w.owner), id.max(w.owner))) {
                continue;
            }
            f.push(
                finding(
                    "SCH-016",
                    Error,
                    format!(
                        "a wire of net {} runs through {}: it looks connected and is not",
                        w.net,
                        v.name(id)
                    ),
                    vec![id.clone(), w.owner.clone()],
                    at_mm(b.center()),
                )
                .fix("Route the wire around the port or label and its name."),
            );
        }
    }
    for (i, x) in traces.iter().enumerate() {
        for y in &traces[i + 1..] {
            if x.net == y.net || (x.wire && y.wire) || x.owner == y.owner {
                continue;
            }
            if segment_segment_distance(x.a, x.b, y.a, y.b) >= mm(APART) as f64 {
                continue;
            }
            // Name the pin, port or label first.
            let (x, y) = if x.wire { (y, x) } else { (x, y) };
            if !seen.insert((x.owner.min(y.owner), x.owner.max(y.owner))) {
                continue;
            }
            f.push(
                finding(
                    "SCH-016",
                    Error,
                    format!(
                        "{} (net {}) is drawn touching {} of net {}: it looks connected and is not",
                        v.name(x.owner),
                        x.net,
                        v.name(y.owner),
                        y.net
                    ),
                    vec![x.owner.clone(), y.owner.clone()],
                    Some(x.a),
                )
                .fix("Move one of them so that at least one grid step (1.27 mm) stays free between the two nets."),
            );
        }
    }
}

/// SCH-016 for pins marked as not connected: a wire over the cross.
fn crossed_out_pins(v: &View, f: &mut Vec<Finding>) {
    let mut crosses = extents(v.drawn, &|r| r == Role::NoConnect);
    crosses.retain(|id, _| v.p.schematic.no_connects.contains_key(*id));
    for (id, b) in crosses {
        let inner = b.inflate(-TOUCH);
        let over = |w: &&&Wire| inner.length_inside(draw::pos(w.a), draw::pos(w.b)) > 0.0;
        let Some(w) = v.wires.iter().find(over) else {
            continue;
        };
        let nc = &v.p.schematic.no_connects[id];
        let part = v.name(&nc.symbol_id);
        f.push(
            finding(
                "SCH-016",
                Warning,
                format!(
                    "a wire runs over the no-connect cross of {part} pin {}",
                    nc.pin
                ),
                vec![id.clone(), w.id.clone(), nc.symbol_id.clone()],
                at_mm(b.center()),
            )
            .fix("Route the wire around the cross."),
        );
    }
}

/// SCH-017.
fn balance(v: &View, f: &mut Vec<Finding>) {
    let sch = &v.p.schematic;
    let boxes = extents(v.drawn, &|_| true).into_iter();
    let objects = boxes.filter(|(id, _)| !sch.sheets.contains_key(*id));
    let Some(all) = objects.map(|(_, b)| b).reduce(Bounds::union) else {
        return;
    };
    let page = draw::border(draw::page_size(v.sheet));
    let (w, h) = (page.x1 - page.x0, page.y1 - page.y0);
    let covered = (all.x1 - all.x0) * (all.y1 - all.y0) / (w * h).max(1.0);
    let ((ax, ay), (px, py)) = (all.center(), page.center());
    let off = (ax - px).abs() / w + (ay - py).abs() / h;
    if v.parts.len() < BALANCED_FROM {
        return;
    }
    let name = &v.sheet.name;
    let mut say = |message: String, share: f64, most: f64, fix: &str| {
        f.push(
            finding(
                "SCH-017",
                Warning,
                message,
                vec![v.sheet.id.clone()],
                at_mm(all.center()),
            )
            .measured((1000.0 * share).round() / 1000.0, "ratio")
            .required(Bound::Max, most, "ratio")
            .fix(fix),
        );
    };
    let percent = 100.0 * covered;
    if covered > STUFFED {
        return say(
            format!("the drawing fills {percent:.0} % of sheet '{name}'"),
            covered,
            STUFFED,
            "Run LayoutSchematic on this sheet: it takes a larger sheet or a second one. Or set a larger sheet with SetSheetSize.",
        );
    }
    if covered >= PUSHED.0 {
        return;
    }
    if off <= PUSHED.1 {
        let size = draw::page_size(v.sheet);
        let holds = |s: &&Pos| {
            let b = draw::border(**s);
            let (sw, sh) = (b.x1 - b.x0, b.y1 - b.y0);
            let less = s.0 < size.0 && s.1 < size.1;
            let (dw, dh) = (all.x1 - all.x0, all.y1 - all.y0);
            less && dw <= sw && dh <= sh && dw * dh <= SMALLER * sw * sh
        };
        if let Some((sw, sh)) = SHEETS.iter().find(holds) {
            say(
                format!("the drawing covers {percent:.0} % of sheet '{name}' and fits a sheet of {sw:.0} x {sh:.0} mm"),
                SMALLER,
                SMALLER,
                "Set the smaller sheet with SetSheetSize, then run LayoutSchematic on it.",
            );
        }
        return;
    }
    let side = |d: f64, low: &'static str, high: &'static str| if d < 0.0 { low } else { high };
    let (across, up) = (
        side(ax - px, "left", "right"),
        side(ay - py, "bottom", "top"),
    );
    say(
        format!(
            "the drawing covers {percent:.0} % of sheet '{name}' and sits at its {up} {across}"
        ),
        off,
        PUSHED.1,
        "Run LayoutSchematic on this sheet: it spreads the functions over the page.",
    );
}

/// SCH-018.
fn titles(v: &View, f: &mut Vec<Finding>) {
    let drawings = v.p.schematic.graphics.values();
    let mut own = drawings.filter(|g| g.sheet_id == v.sheet.id);
    let real = v.parts.iter().filter(|q| !is_mechanical(v, q)).count();
    let text = |g: &eak_core::SheetGraphic| matches!(g.graphic, eak_core::Graphic::Text { .. });
    let ic = |q: &&Part| q.s.refdes.starts_with('U') && q.pins.len() > 2;
    let ics = v.parts.iter().filter(ic).count();
    if (real < TITLED_FROM && ics <= UNTITLED_ICS) || own.any(text) {
        return;
    }
    let name = &v.sheet.name;
    f.push(
        finding(
            "SCH-018",
            Warning,
            format!("none of the functions on sheet '{name}' has a title"),
            vec![v.sheet.id.clone()],
            None,
        )
        .fix("Run LayoutSchematic on this sheet: it frames each function and names it. Group the parts of a function first to choose its name."),
    );
}

/// SCH-019: one finding per wire.
fn rows(v: &View, f: &mut Vec<Finding>) {
    for island in &v.islands {
        // (x, height of the body and of the pin, part) of the upright two-pin parts on the wire.
        let mut row: Vec<(f64, [f64; 2], usize, bool)> = vec![];
        for &(i, k) in &island.pins {
            let part = &v.parts[i];
            let [a, b] = &part.pins[..] else { continue };
            // A crystal stands between its capacitors, not in a row with them.
            let other_kind = is_connector(v, part) || is_kind(v, part, "crystal");
            if a.at.x == b.at.x && !other_kind {
                let other = if k == 0 { b } else { a };
                let above = part.pins[k].at.y > other.at.y;
                let (x, y) = part.body.center();
                row.push((x, [y, draw::pos(part.pins[k].at).1], i, above));
            }
        }
        row.sort_by(|a, b| a.0.total_cmp(&b.0));
        let out = |w: &&[(f64, [f64; 2], usize, bool)]| {
            // Parts of different length are level when their pins are.
            let off = |i: usize| (w[1].1[i] - w[0].1[i]).abs();
            let (dx, dy) = (w[1].0 - w[0].0, off(0).min(off(1)));
            w[0].3 == w[1].3 && dx > 1.0 && dx <= ROW_MM && dy > TOUCH && dy <= RAGGED_MM
        };
        let mut off: BTreeSet<usize> = BTreeSet::new();
        for w in row.windows(2).filter(out) {
            off.extend([w[0].2, w[1].2]);
        }
        if off.is_empty() {
            continue;
        }
        let names: Vec<&str> = off.iter().map(|i| v.parts[*i].s.refdes.as_str()).collect();
        let first = off.iter().next().map(|i| v.parts[*i].s.position);
        f.push(
            finding(
                "SCH-019",
                Warning,
                format!("{} hang on one wire at different heights", names.join(", ")),
                off.iter().map(|i| v.parts[*i].s.id.clone()).collect(),
                first,
            )
            .fix("Put them in one row at one height, or run LayoutSchematic on this sheet."),
        );
    }
}

/// SCH-020.
fn detours(v: &View, f: &mut Vec<Finding>) {
    for island in &v.islands {
        let ends: Vec<Pos> = island
            .pins
            .iter()
            .map(|&(i, k)| draw::pos(v.parts[i].pins[k].at))
            .chain(island.labels.iter().map(|l| draw::pos(l.position)))
            .collect();
        if ends.len() < 2 || island.pins.is_empty() {
            continue;
        }
        let b = Bounds::of(&ends);
        // A branch for every end over the shorter side is the most a comb needs.
        let (w, h) = (b.x1 - b.x0, b.y1 - b.y0);
        let need = w.max(h) + w.min(h) * (ends.len() as f64 - 1.0);
        let long: f64 = island.wires.iter().map(|w| w.a.dist(w.b) / 1e6).sum();
        if long <= DETOUR.0 * need || long <= need + DETOUR.1 {
            continue;
        }
        let net = island.labels.first().map(|l| format!(" of net {}", l.name));
        f.push(
            finding(
                "SCH-020",
                Warning,
                format!(
                    "a wire{} takes a long way round: {long:.0} mm where {need:.0} mm would do",
                    net.unwrap_or_default()
                ),
                island.wires.iter().map(|w| w.id.clone()).collect(),
                Some(island.wires[0].a),
            )
            .fix("Move the parts it joins next to each other, or replace it by a net label at each end."),
        );
    }
}

/// SCH-021.
fn crystals(v: &View, nl: &Netlist, f: &mut Vec<Finding>) {
    for (i, part) in v.parts.iter().enumerate() {
        let kind = v.p.library.get(&part.s.component_id).map(|d| &d.category);
        let kind = kind.map(|c| c.to_ascii_lowercase()).unwrap_or_default();
        if !kind.contains("crystal") && !kind.contains("resonator") {
            continue;
        }
        let wired = |j: usize| {
            let on = |n: &Island, i: usize| n.pins.iter().any(|q| q.0 == i);
            v.islands.iter().any(|n| on(n, i) && on(n, j))
        };
        let net = |x: &Part, q: &PlacedPin| {
            let key = (x.s.id.clone(), q.number.clone());
            nl.pin_net.get(&key).cloned()
        };
        let mine: BTreeSet<String> = part.pins.iter().filter_map(|q| net(part, q)).collect();
        let shares = |x: &Part| {
            let all: BTreeSet<String> = x.pins.iter().filter_map(|q| net(x, q)).collect();
            all.intersection(&mine)
                .filter(|n| !is_ground_net(n))
                .count()
                > 1
        };
        let ics = v.parts.iter().enumerate();
        let ic = ics.filter(|(j, x)| *j != i && x.pins.len() > 3 && shares(x));
        let Some((j, ic)) = ic.min_by_key(|(j, _)| (!wired(*j), *j)) else {
            continue;
        };
        // The farther of its signal pins from the nearest pin of the IC on the same net.
        let far = part.pins.iter().filter_map(|q| {
            let n = net(part, q).filter(|n| !is_ground_net(n))?;
            let same = ic.pins.iter().filter(|x| net(ic, x).as_ref() == Some(&n));
            same.map(|x| x.at.dist(q.at) / 1e6).min_by(f64::total_cmp)
        });
        let far = far.fold(0.0, f64::max);
        if wired(j) && far <= CRYSTAL_MM {
            continue;
        }
        f.push(
            finding(
                "SCH-021",
                Warning,
                if wired(j) {
                    format!("{} is {far:.0} mm from its pins on {}", part.s.refdes, ic.s.refdes)
                } else {
                    format!("{} is joined to {} by labels only", part.s.refdes, ic.s.refdes)
                },
                vec![part.s.id.clone(), ic.s.id.clone()],
                Some(part.s.position),
            )
            .fix("Draw the crystal beside the pins it is connected to and wire it, or run LayoutSchematic on this sheet."),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{builtin, Rotation};

    /// Grid steps (1.27 mm) to a sheet point.
    fn g(x: i64, y: i64) -> Point {
        Point::new(x * GRID, y * GRID)
    }

    struct Fixture {
        p: Project,
        sheet: Id,
        n: usize,
    }

    impl Fixture {
        fn new() -> Fixture {
            let mut p = Project::new("readability");
            for s in p.schematic.sheets.values_mut() {
                s.format = None;
            }
            let sheet = p.first_sheet_id().cloned().expect("a sheet");
            Fixture { p, sheet, n: 0 }
        }

        /// A part with its reference designator as id. Two-pin parts have pins 4 steps left and
        /// right of the origin.
        fn part(&mut self, refdes: &str, comp: &str, at: Point) {
            let def = builtin::get(comp).expect("built-in part");
            self.p.library.insert(comp.into(), def);
            self.p.schematic.symbols.insert(
                refdes.into(),
                SymbolInstance {
                    id: refdes.into(),
                    sheet_id: self.sheet.clone(),
                    component_id: comp.into(),
                    refdes: refdes.into(),
                    value: "1".into(),
                    position: at,
                    rotation: Rotation::R0,
                    mirror: false,
                    field_visibility: Default::default(),
                    field_placement: Default::default(),
                    tolerance_pct: None,
                    pin_uses: Default::default(),
                    converter_output: None,
                },
            );
        }

        fn wire(&mut self, a: Point, b: Point) {
            self.n += 1;
            let id = format!("w{}", self.n);
            let wire = Wire {
                id: id.clone(),
                sheet_id: self.sheet.clone(),
                a,
                b,
            };
            self.p.schematic.wires.insert(id, wire);
        }

        fn label(&mut self, name: &str, at: Point, kind: LabelKind) -> &mut NetLabel {
            self.n += 1;
            let id = format!("l{}", self.n);
            let label = NetLabel {
                id: id.clone(),
                sheet_id: self.sheet.clone(),
                name: name.into(),
                position: at,
                kind,
                scope: Default::default(),
                power_style: None,
                orientation: None,
            };
            self.p.schematic.labels.entry(id).or_insert(label)
        }

        fn run(&self) -> Readability {
            run(&self.p, None)
        }

        fn found(&self, rule: &str) -> Vec<Finding> {
            let all = self.run().report.findings;
            all.into_iter().filter(|f| f.rule_id == rule).collect()
        }
    }

    /// Two resistors in series between a supply and ground, wired, clear of each other.
    fn neat() -> Fixture {
        let mut x = Fixture::new();
        x.part("R1", "R_0603", g(60, 100));
        x.part("R2", "R_0603", g(80, 100));
        x.wire(g(64, 100), g(76, 100));
        x.wire(g(56, 100), g(50, 100));
        x.wire(g(84, 100), g(90, 100));
        x.label("+5V", g(50, 100), LabelKind::Power);
        x.label("GND", g(90, 100), LabelKind::Power);
        x
    }

    #[test]
    fn a_tidy_sheet_is_neat() {
        let r = neat().run();
        let bad: Vec<_> = r.report.findings.iter().map(|f| &f.message).collect();
        assert!(r.neat, "{bad:?}");
        assert!(r.score.is_some_and(|s| s > 95.0), "{:?}", r.score);
        assert_eq!(r.report.rule_results.len(), RULES.len());
        assert!(!r.report.not_implemented.is_empty());
        let m = &r.sheets[0];
        assert_eq!((m.symbols, m.wires, m.labels), (2, 3, 2));
        assert_eq!((m.signal_pins, m.label_only_pins), (4, 0));
        assert_eq!(m.label_only_ratio, Some(0.0));
        // Ids and order do not depend on the instance.
        let x = neat();
        assert_eq!(x.run(), run(&x.p.clone(), None));
    }

    #[test]
    fn an_empty_or_undefined_sheet_is_never_neat() {
        let r = Fixture::new().run();
        assert!(!r.neat);
        assert_eq!(r.score, None);
        assert_eq!(r.report.overall, CheckState::Unknown);

        let mut x = neat();
        x.p.library.clear();
        let r = x.run();
        assert!(!r.neat);
        assert_eq!(r.report.state_of("SCH-003"), CheckState::Unknown);
    }

    #[test]
    fn sch_001_off_sheet_border_and_title_block() {
        let mut x = Fixture::new();
        x.part("R1", "R_0603", g(-20, 100));
        x.part("R2", "R_0603", g(6, 100));
        x.part("R3", "R_0603", g(200, 12));
        x.part("R4", "R_0603", g(100, 100));
        let f = x.found("SCH-001");
        let got: Vec<_> = f.iter().map(|f| (&*f.objects[0], f.severity)).collect();
        assert_eq!(got, [("R1", Error), ("R2", Warning), ("R3", Warning)]);
        assert!(f[0].location.is_some_and(|p| p.x < 0));
    }

    #[test]
    fn sch_002_off_grid() {
        let mut x = neat();
        x.part("R3", "R_0603", Point::mm(100.0, 60.0));
        x.part("R4", "R_0603", g(60, 60));
        let f = x.found("SCH-002");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["R3"]);
    }

    #[test]
    fn sch_003_body_overlap() {
        let mut x = Fixture::new();
        x.part("R1", "R_0603", g(60, 100));
        x.part("R2", "R_0603", g(61, 100));
        x.part("R3", "R_0603", g(60, 80));
        let f = x.found("SCH-003");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["R1", "R2"]);
        assert_eq!(f[0].severity, Error);
    }

    #[test]
    fn sch_004_wire_through_body() {
        let mut x = neat();
        assert!(x.found("SCH-004").is_empty());
        x.wire(g(60, 90), g(60, 110));
        let f = x.found("SCH-004");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["w6", "R1"]);
    }

    #[test]
    fn sch_005_crossing_is_not_a_junction() {
        let mut x = Fixture::new();
        x.wire(g(50, 50), g(70, 50));
        x.wire(g(60, 40), g(60, 60));
        x.wire(g(65, 50), g(65, 60));
        let f = x.found("SCH-005");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].location, Some(g(60, 50)));
        assert_eq!(x.run().sheets[0].wire_crossings, 1);
    }

    #[test]
    fn sch_006_slanted_wire() {
        let mut x = Fixture::new();
        x.wire(g(50, 50), g(70, 50));
        x.wire(g(50, 60), g(70, 70));
        let f = x.found("SCH-006");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["w2"]);
    }

    #[test]
    fn sch_007_label_over_a_symbol() {
        let mut x = neat();
        assert!(x.found("SCH-007").is_empty());
        x.label("SIGNAL", g(58, 100), LabelKind::Net);
        let f = x.found("SCH-007");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["l6", "R1"]);
    }

    #[test]
    fn sch_008_text_over_a_wire() {
        let mut x = neat();
        x.label("SIGNAL", g(60, 60), LabelKind::Net);
        assert!(x.found("SCH-008").is_empty());
        x.wire(g(63, 55), g(63, 65));
        let f = x.found("SCH-008");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["l6", "w7"]);
        assert_eq!(f[0].severity, Error);
    }

    #[test]
    fn sch_009_text_over_text_and_sch_010_stacked_labels() {
        let mut x = Fixture::new();
        x.label("ALPHA", g(60, 60), LabelKind::Net);
        x.label("BRAVO", g(61, 60), LabelKind::Net);
        let f = x.found("SCH-009");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["l1", "l2"]);
        assert!(x.found("SCH-010").is_empty());

        // The same name in the same place is a duplicate, reported once per stack.
        let mut x = Fixture::new();
        for _ in 0..3 {
            x.label("ALPHA", g(60, 60), LabelKind::Net);
        }
        x.label("ALPHA", g(100, 60), LabelKind::Net);
        let f = x.found("SCH-010");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["l1", "l2", "l3"]);
        assert!(x.found("SCH-009").is_empty());
    }

    #[test]
    fn sch_011_label_only_and_sch_012_floating() {
        let mut x = Fixture::new();
        for i in 0..5 {
            let at = g(60, 40 + 20 * i);
            x.part(&format!("R{i}"), "R_0603", at);
            x.label("A", at.plus(g(-4, 0)), LabelKind::Net);
            x.label("B", at.plus(g(4, 0)), LabelKind::Net);
        }
        let f = x.found("SCH-011");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].severity, Error);
        assert_eq!(f[0].measured.as_ref().map(|q| q.value), Some(1.0));
        assert_eq!(x.found("SCH-012").len(), 5);
        let r = x.run();
        let m = &r.sheets[0];
        assert_eq!((m.signal_pins, m.label_only_pins), (10, 10));
        assert_eq!(m.floating_symbols, 5);
        assert!(!r.neat);

        // Wired parts, a part between two power ports, and a pull-up do not float.
        let mut x = neat();
        x.part("R9", "R_0603", g(100, 60));
        x.label("+5V", g(96, 60), LabelKind::Power);
        x.label("SDA", g(104, 60), LabelKind::Net);
        x.part("C1", "C_0603", g(60, 60));
        x.label("+5V", g(56, 60), LabelKind::Power);
        x.label("GND", g(64, 60), LabelKind::Power);
        assert!(x.found("SCH-012").is_empty());
        assert!(x.found("SCH-011").is_empty());
    }

    #[test]
    fn sch_013_distant_decoupling() {
        let far = |x_steps: i64| {
            let mut x = Fixture::new();
            x.part("U1", "LMR33630_HSOIC-8", g(40, 100));
            let def = builtin::get("LMR33630_HSOIC-8").expect("built-in part");
            let vin = def.pin("2").expect("pin 2").position.plus(g(40, 100));
            x.label("VIN", vin, LabelKind::Net);
            x.part("C1", "C_0603", g(x_steps, 82));
            x.label("VIN", g(x_steps - 4, 82), LabelKind::Net);
            x.label("GND", g(x_steps + 4, 82), LabelKind::Power);
            x.found("SCH-013")
        };
        let f = far(120);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects, ["C1", "U1"]);
        assert!(f[0]
            .measured
            .as_ref()
            .is_some_and(|q| q.value > DECOUPLING_MM));
        assert!(far(36).is_empty(), "{:?}", far(36));
    }

    #[test]
    fn sch_013_a_capacitor_grouped_with_a_connector_serves_it() {
        let mut x = Fixture::new();
        x.part("U1", "LMR33630_HSOIC-8", g(40, 100));
        let def = builtin::get("LMR33630_HSOIC-8").expect("built-in part");
        let vin = def.pin("2").expect("pin 2").position.plus(g(40, 100));
        x.label("VIN", vin, LabelKind::Net);
        x.part("J1", "CONN_1x04_P2.54", g(130, 70));
        let def = builtin::get("CONN_1x04_P2.54").expect("built-in part");
        let supply = def.pin("1").expect("pin 1").position.plus(g(130, 70));
        x.label("VIN", supply, LabelKind::Net);
        x.part("C1", "C_0603", g(120, 70));
        x.label("VIN", g(116, 70), LabelKind::Net);
        x.label("GND", g(124, 70), LabelKind::Power);
        assert_eq!(x.found("SCH-013").len(), 1);
        let group = eak_core::SchematicGroup {
            id: "grp".into(),
            sheet_id: x.sheet.clone(),
            name: "power entry".into(),
            members: vec!["C1".into(), "J1".into()],
        };
        x.p.schematic.groups.insert("grp".into(), group);
        assert!(x.found("SCH-013").is_empty());
    }

    #[test]
    fn sch_014_power_port_direction() {
        let mut x = Fixture::new();
        // Wrong glyph for the name.
        x.label("GND", g(40, 40), LabelKind::Power).power_style = Some(PowerStyle::Rail);
        x.label("+5V", g(60, 40), LabelKind::Power).power_style = Some(PowerStyle::Ground);
        // A ground standing on top of its wire, and a supply hanging under one.
        x.label("GND", g(80, 40), LabelKind::Power);
        x.wire(g(80, 40), g(80, 30));
        x.label("+5V", g(100, 40), LabelKind::Power);
        x.wire(g(100, 40), g(100, 50));
        // The right way round.
        x.label("GND", g(120, 40), LabelKind::Power);
        x.wire(g(120, 40), g(120, 50));
        x.label("+5V", g(140, 40), LabelKind::Power);
        x.wire(g(140, 40), g(130, 40));
        let f = x.found("SCH-014");
        let mut ids: Vec<&str> = f.iter().map(|f| f.objects[0].as_str()).collect();
        ids.sort_unstable();
        assert_eq!(ids, ["l1", "l2", "l3", "l5"]);
    }

    #[test]
    fn sch_015_occupancy() {
        let mut x = Fixture::new();
        x.part("R1", "R_0603", g(100, 100));
        let f = x.found("SCH-015");
        assert_eq!((f.len(), f[0].severity), (1, Info));

        // The smallest sheet, filled with regulators.
        let s = x.p.schematic.sheets.values_mut().next().expect("a sheet");
        (s.width, s.height) = (mm(100.0), mm(60.0));
        for (i, id) in ["U1", "U2", "U3", "U4", "U5", "U6"].iter().enumerate() {
            let i = i as i64;
            let at = g(14 + 18 * (i % 3), 14 + 20 * (i / 3));
            x.part(id, "LMR33630_HSOIC-8", at);
        }
        let f = x.found("SCH-015");
        assert_eq!((f.len(), f[0].severity), (1, Warning));
        assert!(x.run().sheets[0].occupancy > DENSE);
    }

    #[test]
    fn sch_016_port_label_or_pin_on_a_wire_of_another_net() {
        // The bar of a supply port one step above (60, 40) lies on the wire.
        let mut x = Fixture::new();
        x.label("LED", g(50, 41), LabelKind::Net);
        x.wire(g(50, 41), g(70, 41));
        x.label("+3V3", g(60, 40), LabelKind::Power);
        x.wire(g(60, 40), g(60, 35));
        let f = x.found("SCH-016");
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!((&*f[0].objects[0], &*f[0].objects[1]), ("l3", "w2"));
        assert_eq!(f[0].severity, Error);
        assert_eq!(x.run().sheets[0].false_connections, 1);
        assert!(!x.run().neat);

        // Lower, with its name below the wire, it is clear, and wires that only cross are SCH-005.
        let mut x = Fixture::new();
        x.label("LED", g(50, 41), LabelKind::Net);
        x.wire(g(50, 41), g(70, 41));
        x.label("+3V3", g(60, 37), LabelKind::Power);
        x.wire(g(60, 37), g(60, 35));
        x.label("SDA", g(65, 35), LabelKind::Net);
        x.wire(g(65, 35), g(65, 45));
        assert!(x.found("SCH-016").is_empty());
        assert_eq!(x.found("SCH-005").len(), 1);

        // The end of a ground bar on a wire that runs down beside it.
        let mut x = Fixture::new();
        x.label("GND", g(60, 40), LabelKind::Power);
        x.label("OSC", g(61, 45), LabelKind::Net);
        x.wire(g(61, 45), g(61, 30));
        assert_eq!(x.found("SCH-016").len(), 1);

        // Between the symbol of a ground port and its name, and through the name of a label.
        let mut x = Fixture::new();
        x.label("GND", g(60, 40), LabelKind::Power);
        x.label("CC1", g(50, 38), LabelKind::Net);
        x.wire(g(50, 38), g(70, 38));
        x.label("SIGNAL", g(80, 40), LabelKind::Net);
        x.label("SDA", g(83, 50), LabelKind::Net);
        x.wire(g(83, 50), g(83, 30));
        let f = x.found("SCH-016");
        let mut hit: Vec<&str> = f.iter().map(|f| &*f.objects[0]).collect();
        hit.sort_unstable();
        assert_eq!(hit, ["l1", "l4"], "{f:?}");

        // A wire across the pin line of a resistor (pins at 56 and 64, body from 58 to 62).
        let mut x = neat();
        assert!(x.found("SCH-016").is_empty());
        x.label("SDA", g(57, 110), LabelKind::Net);
        x.wire(g(57, 110), g(57, 90));
        let f = x.found("SCH-016");
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].objects[0], "R1");
    }

    /// The score follows what a reviewer says, and only a neat sheet comes near 100.
    #[test]
    fn a_warning_and_an_error_cap_the_score() {
        let mut x = neat();
        x.wire(g(50, 60), g(70, 70));
        assert!(x.run().score.is_some_and(|s| s <= 89.0));
        x.part("R9", "R_0603", g(61, 100));
        assert!(x.run().score.is_some_and(|s| s <= 50.0));
    }

    #[test]
    fn sch_012_stubs_to_labels_do_not_join_parts_and_fixings_need_no_wire() {
        // A fuse between two labels at the ends of short wires is an island of its own.
        let mut x = Fixture::new();
        x.part("F1", "R_0603", g(60, 100));
        x.wire(g(64, 100), g(68, 100));
        x.wire(g(56, 100), g(52, 100));
        x.label("BAT", g(52, 100), LabelKind::Net);
        x.label("PACK", g(68, 100), LabelKind::Net);
        assert_eq!(x.found("SCH-012").len(), 1);
        assert_eq!(x.run().sheets[0].label_only_ratio, Some(1.0));

        let mut x = neat();
        x.part("FID1", "CONN_1x02_P2.54", g(120, 60));
        assert_eq!(x.found("SCH-012").len(), 1);
        let def = x.p.library.get_mut("CONN_1x02_P2.54").expect("part");
        def.category = "Mechanical".into();
        assert!(x.found("SCH-012").is_empty());
    }

    /// Upright capacitors on one supply wire far from their IC; `ys` are their heights.
    fn bank(ys: &[i64]) -> Fixture {
        let mut x = Fixture::new();
        x.part("U1", "LMR33630_HSOIC-8", g(40, 100));
        let def = builtin::get("LMR33630_HSOIC-8").expect("built-in part");
        let vin = def.pin("2").expect("pin 2").position.plus(g(40, 100));
        x.label("VIN", vin, LabelKind::Net);
        for (i, y) in ys.iter().enumerate() {
            let at = 130 + 10 * i as i64;
            let id = format!("C{i}");
            x.part(&id, "C_0603", g(at, *y));
            x.p.schematic.symbols.get_mut(&id).expect("part").rotation = Rotation::R270;
            let pins = {
                let s = &x.p.schematic.symbols[&id];
                draw::placed_pins(&x.p.library["C_0603"].symbol, s)
            };
            let top = pins[0].at.max(pins[1].at);
            let low = pins[0].at.min(pins[1].at);
            x.wire(top, g(at, 90));
            x.label("GND", low, LabelKind::Power);
        }
        x.wire(g(130, 90), g(130 + 10 * (ys.len() as i64 - 1), 90));
        x.label("VIN", g(130, 90), LabelKind::Net);
        x
    }

    #[test]
    fn sch_013_and_019_a_bank_in_line_is_right_and_a_staircase_is_not() {
        let x = bank(&[70, 70, 70]);
        assert!(x.found("SCH-013").is_empty(), "{:?}", x.found("SCH-013"));
        assert!(x.found("SCH-019").is_empty());
        let x = bank(&[70, 67, 64]);
        assert_eq!(x.found("SCH-019").len(), 1);
        assert_eq!(x.found("SCH-013").len(), 3);
    }

    #[test]
    fn sch_013_an_output_capacitor_belongs_to_the_part_it_is_wired_to() {
        let mut x = Fixture::new();
        x.part("C1", "C_0603", g(60, 100));
        x.label("GND", g(64, 100), LabelKind::Power);
        x.label("3V3", g(50, 100), LabelKind::Net).scope = eak_core::NetScope::Global;
        x.wire(g(50, 100), g(56, 100));
        // The IC that uses the supply stands on another sheet.
        let sheet = x.sheet.clone();
        let mut other = x.p.schematic.sheets[&sheet].clone();
        other.id = "s2".into();
        other.name = "Load".into();
        other.order = 2;
        x.p.schematic.sheets.insert("s2".into(), other);
        x.sheet = "s2".into();
        x.part("U1", "LMR33630_HSOIC-8", g(40, 100));
        let def = builtin::get("LMR33630_HSOIC-8").expect("built-in part");
        let vin = def.pin("2").expect("pin 2").position.plus(g(40, 100));
        x.label("3V3", vin, LabelKind::Net).scope = eak_core::NetScope::Global;
        x.sheet = sheet;
        assert_eq!(x.found("SCH-013").len(), 1);
        // The inductor of its regulator, or any other part it is wired to.
        x.part("R1", "R_0603", g(46, 100));
        assert!(x.found("SCH-013").is_empty());
    }

    #[test]
    fn sch_008_a_wire_along_the_edge_of_a_value() {
        let mut x = neat();
        x.part("U1", "LMR33630_HSOIC-8", g(120, 60));
        let texts = draw::draw_sheet(&x.p, None);
        let value = texts
            .iter()
            .find_map(|d| match (&d.object, d.role, &d.shape) {
                (Some(id), Role::Value, s) if id == "U1" => Some(s.bounds()),
                _ => None,
            });
        let b = value.expect("the value of U1");
        // Fixed where it is, as a placed field would be.
        let y = b.y1 + 0.05;
        x.wire(Point::mm(b.x0, y), Point::mm(b.x1, y));
        let found = x.found("SCH-008");
        let moved = draw::draw_sheet(&x.p, None).iter().any(|d| {
            d.object.as_deref() == Some("U1") && d.role == Role::Value && d.shape.bounds() != b
        });
        assert!(moved || found.len() == 1, "{found:?}");
    }

    #[test]
    fn sch_016_a_wire_over_a_no_connect_cross() {
        let mut x = neat();
        x.part("J1", "CONN_1x04_P2.54", g(120, 60));
        let def = builtin::get("CONN_1x04_P2.54").expect("built-in part");
        let at = def.pin("1").expect("pin 1").position.plus(g(120, 60));
        let nc = eak_core::NoConnect {
            id: "nc1".into(),
            symbol_id: "J1".into(),
            pin: "1".into(),
        };
        x.p.schematic.no_connects.insert("nc1".into(), nc);
        assert!(x.found("SCH-016").is_empty());
        // Half a millimetre beside the pin.
        let off = Point::new(at.x - 500_000, at.y);
        x.wire(off.plus(g(0, 10)), off.minus(g(0, 10)));
        assert!(!x.found("SCH-016").is_empty());
    }

    #[test]
    fn sch_008_text_under_the_symbol_of_a_port() {
        let mut x = neat();
        x.label("SIGNAL", g(60, 60), LabelKind::Net);
        x.label("GND", g(63, 62), LabelKind::Power);
        assert_eq!(x.found("SCH-008").len(), 1, "{:?}", x.found("SCH-008"));
    }

    #[test]
    fn sch_017_a_drawing_in_the_corner_and_sch_018_no_titles() {
        let at = |x0: i64, y0: i64, step: i64| {
            let mut x = Fixture::new();
            for i in 0..12 {
                let place = g(x0 + step * (i % 4), y0 - step * (i / 4));
                x.part(&format!("R{i}"), "R_0603", place);
            }
            x
        };
        let mut x = at(12, 150, 12);
        assert_eq!(x.found("SCH-017").len(), 1);
        assert_eq!(x.found("SCH-018").len(), 1);
        let title = eak_core::SheetGraphic {
            id: "t".into(),
            sheet_id: x.sheet.clone(),
            graphic: eak_core::Graphic::Text {
                position: g(20, 155),
                text: "Pull-ups".into(),
                size: mm(2.0),
                rotation: Rotation::R0,
            },
        };
        x.p.schematic.graphics.insert("t".into(), title);
        assert!(x.found("SCH-018").is_empty());
        assert!(at(40, 130, 40).found("SCH-017").is_empty());
    }

    #[test]
    fn sch_017_a_full_sheet_and_one_that_is_too_large() {
        let mut x = Fixture::new();
        for i in 0..12 {
            x.part(
                &format!("R{i}"),
                "R_0603",
                g(13 + 69 * (i % 4), 157 - 72 * (i / 4)),
            );
        }
        assert!(x.found("SCH-017")[0].message.contains("fills"));
        // The same drawing in the middle of a sheet of twice the width.
        let mut x = Fixture::new();
        for s in x.p.schematic.sheets.values_mut() {
            (s.width, s.height) = (mm(594.0), mm(420.0));
        }
        for i in 0..12 {
            x.part(
                &format!("R{i}"),
                "R_0603",
                g(180 + 36 * (i % 4), 200 - 30 * (i / 4)),
            );
        }
        let f = x.found("SCH-017");
        assert!(
            f[0].message.contains("fits a sheet of 297 x 210 mm"),
            "{f:?}"
        );
    }

    #[test]
    fn sch_020_a_wire_round_the_sheet() {
        let mut x = neat();
        assert!(x.found("SCH-020").is_empty());
        for (a, b) in [
            ((64, 60), (64, 20)),
            ((64, 20), (120, 20)),
            ((120, 20), (120, 58)),
        ] {
            x.wire(g(a.0, a.1), g(b.0, b.1));
        }
        x.wire(g(120, 58), g(70, 58));
        x.part("R5", "R_0603", g(60, 60));
        x.part("R6", "R_0603", g(74, 58));
        assert_eq!(x.found("SCH-020").len(), 1);
    }

    #[test]
    fn one_sheet_can_be_checked_alone() {
        let mut x = neat();
        let mut other = x.p.schematic.sheets[&x.sheet].clone();
        other.id = "sht_other".into();
        other.name = "Other".into();
        other.order = 1;
        x.p.schematic.sheets.insert(other.id.clone(), other);
        x.sheet = "sht_other".into();
        x.wire(g(50, 60), g(70, 70));
        let first = x.p.first_sheet_id().cloned().expect("a sheet");
        let one = run(&x.p, Some(&first));
        assert_eq!(one.sheets.len(), 1);
        assert!(one.neat);
        let all = x.run();
        assert_eq!(all.sheets.len(), 2);
        assert_eq!(all.sheets[1].non_orthogonal_wires, 1);
        assert!(!all.neat);
    }
}
