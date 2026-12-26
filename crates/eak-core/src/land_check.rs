//! Land-pattern plausibility of a component definition (ADR-0103).
//!
//! [`ComponentDef::validate`] answers "is this record well formed"; it also runs when a project is
//! opened, so it cannot get stricter without locking people out of their files. This module asks
//! the next question, "can this land pattern be right", when a definition is new: overlapping
//! pads, a courtyard inside the pads, a mirrored package, a missing exposed pad, a pitch that is
//! not the one in the name, no room for solder mask.
//!
//! It compares the definition with itself and with the conventions its package name implies. It
//! never sees a datasheet, so a clean result is not a verified part, and whatever it cannot decide
//! is [`Level::NotChecked`], never a pass.

use crate::courtyard::Headroom;
use crate::geom::{mm, to_mm, Nm, Point};
use crate::library::{ComponentDef, FootprintDef, PadDef, PadKind, PadShape};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{PI, TAU};

/// Solder-mask expansion assumed for a pad that states none (the board default of a new project).
const MASK_EXPANSION: Nm = 50_000;
/// Narrowest strip of solder mask between two pads that common processes keep.
pub const MIN_MASK_WEB: Nm = 75_000;
/// Smallest courtyard excess in IPC-7351 (density level C).
pub const MIN_COURTYARD_EXCESS: Nm = 100_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// The part cannot work as drawn; a new definition is refused.
    Error,
    /// Probably wrong, or hard to build: compare with the datasheet.
    Warning,
    /// Could not be decided from the definition. Not a pass.
    NotChecked,
    Pass,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LandCheck {
    pub code: &'static str,
    pub level: Level,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    /// At least one error.
    Rejected,
    /// No error, at least one warning.
    Suspect,
    /// Nothing wrong found, but something could not be checked.
    NotFullyChecked,
    /// Every check ran and passed. Still not compared with a datasheet.
    Consistent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LandReport {
    pub verdict: Verdict,
    pub checks: Vec<LandCheck>,
}

impl LandReport {
    pub fn messages(&self, level: Level) -> Vec<String> {
        let at = self.checks.iter().filter(|c| c.level == level);
        at.map(|c| format!("{}: {}", c.code, c.message)).collect()
    }

    /// `Some(false)` when something is wrong or suspect, `None` when something is unknown.
    pub fn valid(&self) -> Option<bool> {
        match self.verdict {
            Verdict::Rejected | Verdict::Suspect => Some(false),
            Verdict::NotFullyChecked => None,
            Verdict::Consistent => Some(true),
        }
    }
}

struct Checks(Vec<LandCheck>);

impl Checks {
    fn add(&mut self, code: &'static str, level: Level, message: impl Into<String>) {
        self.0.push(LandCheck {
            code,
            level,
            message: message.into(),
        });
    }

    /// The findings of one check, or its pass.
    fn close(&mut self, code: &'static str, found: Vec<(Level, String)>, pass: &str) {
        if found.is_empty() {
            self.add(code, Level::Pass, pass);
        }
        for (level, message) in found {
            self.add(code, level, message);
        }
    }
}

/// Every land-pattern check of `def`.
pub fn check(def: &ComponentDef) -> LandReport {
    let mut c = Checks(vec![]);
    let package = Package::of(&def.footprint.name);
    let pads: Vec<&PadDef> = def.footprint.pads.iter().collect();
    overlaps(&mut c, def, &pads);
    courtyard(&mut c, &def.footprint);
    unused_pads(&mut c, def);
    mask_web(&mut c, def, &pads);
    if let Some(shape) = Outline::of(&def.footprint) {
        package_rules(&mut c, def, package.as_ref(), &shape);
        pitch(&mut c, &def.footprint, &shape);
    }
    ceramic(&mut c, def);
    ratings(&mut c, def);
    let any = |l: Level| c.0.iter().any(|x| x.level == l);
    let verdict = if any(Level::Error) {
        Verdict::Rejected
    } else if any(Level::Warning) {
        Verdict::Suspect
    } else if any(Level::NotChecked) {
        Verdict::NotFullyChecked
    } else {
        Verdict::Consistent
    };
    LandReport {
        verdict,
        checks: c.0,
    }
}

// ---- geometry

/// Half extents of the pad's straight core and the radius around it: a rectangle has no radius, a
/// circle no core.
fn core(p: &PadDef) -> (f64, f64, f64) {
    let (x, y) = (p.size_x as f64 / 2.0, p.size_y as f64 / 2.0);
    let r = x.min(y);
    match p.shape {
        PadShape::Rect => (x, y, 0.0),
        PadShape::Circle => (0.0, 0.0, r),
        PadShape::Oval => (x - r, y - r, r),
    }
}

/// Distance between two pad outlines in nm; zero or less when they touch or overlap.
fn gap(a: &PadDef, b: &PadDef) -> f64 {
    let ((ax, ay, ar), (bx, by, br)) = (core(a), core(b));
    let dx = ((a.position.x - b.position.x).abs() as f64 - ax - bx).max(0.0);
    let dy = ((a.position.y - b.position.y).abs() as f64 - ay - by).max(0.0);
    dx.hypot(dy) - ar - br
}

/// The pads share a copper layer: THT pads are on all of them.
fn same_side(a: &PadDef, b: &PadDef) -> bool {
    a.side == b.side || a.kind == PadKind::Tht || b.kind == PadKind::Tht
}

fn text(v: Nm) -> String {
    format!("{:.3} mm", to_mm(v))
}

/// Names of the pins on each pad.
fn pins_on(def: &ComponentDef) -> BTreeMap<&str, Vec<(&str, &str)>> {
    let mut on: BTreeMap<&str, Vec<(&str, &str)>> = BTreeMap::new();
    for pin in &def.symbol.pins {
        for pad in def.pin_map.get(&pin.number).into_iter().flatten() {
            let pins = on.entry(pad.as_str()).or_default();
            pins.push((pin.number.as_str(), pin.name.as_str()));
        }
    }
    on
}

/// The pads belong to one node: the same pin, or pins with the same real name (`GND`, `D`).
fn joined(on: &BTreeMap<&str, Vec<(&str, &str)>>, a: &PadDef, b: &PadDef) -> bool {
    let of = |p: &PadDef| on.get(p.number.as_str()).cloned().unwrap_or_default();
    let (a, b) = (of(a), of(b));
    let named = |n: &str| n.chars().any(char::is_alphabetic);
    a.iter()
        .any(|x| b.iter().any(|y| x.0 == y.0 || (x.1 == y.1 && named(x.1))))
}

// ---- checks that need no package name

fn overlaps(c: &mut Checks, def: &ComponentDef, pads: &[&PadDef]) {
    let on = pins_on(def);
    let twins = def.footprint.stacked_pads();
    let stacked = |a: &PadDef, b: &PadDef| {
        let hit = |(x, y): &(&PadDef, &PadDef)| x.number == a.number && y.number == b.number;
        twins.iter().any(hit)
    };
    let mut found = vec![];
    for (i, a) in pads.iter().enumerate() {
        for b in &pads[i + 1..] {
            if a.number == b.number || !same_side(a, b) || gap(a, b) > 0.0 {
                continue;
            }
            let what = format!(
                "pads {} and {} overlap ({} at {:.3}, {:.3} and {} at {:.3}, {:.3} mm)",
                a.number,
                b.number,
                size(a),
                to_mm(a.position.x),
                to_mm(a.position.y),
                size(b),
                to_mm(b.position.x),
                to_mm(b.position.y),
            );
            let used = |p: &PadDef| on.contains_key(p.number.as_str());
            if !a.has_copper() || !b.has_copper() {
                found.push((Level::Error, format!("{what}; one is a bare hole")));
            } else if stacked(a, b) {
                found.push((
                    Level::Error,
                    format!("{what}; they lie exactly on each other: give the pad of the far side \"side\": \"back\", or remove the duplicate"),
                ));
            } else if joined(&on, a, b) {
                // Copper built from several shapes of one pin.
            } else if used(a) && used(b) {
                found.push((
                    Level::Error,
                    format!("{what}; they carry different pins, so the part shorts them"),
                ));
            } else {
                found.push((Level::Warning, format!("{what}; one of them has no pin")));
            }
        }
    }
    c.close("PAD-OVERLAP", found, "no pads of different pins overlap");
}

fn size(p: &PadDef) -> String {
    format!("{:.3} x {:.3} mm", to_mm(p.size_x), to_mm(p.size_y))
}

fn courtyard(c: &mut Checks, fp: &FootprintDef) {
    let reach_x = |p: &PadDef| p.position.x.abs() + p.size_x / 2;
    let reach_y = |p: &PadDef| p.position.y.abs() + p.size_y / 2;
    let (Some(x), Some(y)) = (
        fp.pads.iter().max_by_key(|p| reach_x(p)),
        fp.pads.iter().max_by_key(|p| reach_y(p)),
    ) else {
        return c.add("COURTYARD", Level::Error, "the footprint has no pads");
    };
    let need = format!(
        "half extents of at least {:.3} x {:.3} mm keep the {} minimum of IPC-7351 level C",
        to_mm(reach_x(x) + MIN_COURTYARD_EXCESS),
        to_mm(reach_y(y) + MIN_COURTYARD_EXCESS),
        text(MIN_COURTYARD_EXCESS)
    );
    let mut found = vec![];
    for (axis, pad, reach, half) in [
        ("X", x, reach_x(x), fp.courtyard_half_w),
        ("Y", y, reach_y(y), fp.courtyard_half_h),
    ] {
        let what = format!(
            "pad {} reaches {} from the origin in {axis} and the courtyard half extent is {}; {need}",
            pad.number,
            text(reach),
            text(half)
        );
        if reach > half {
            let what = format!("the courtyard is smaller than the pads: {what}");
            found.push((Level::Error, what));
        } else if half - reach < MIN_COURTYARD_EXCESS {
            found.push((Level::Warning, format!("the courtyard is tight: {what}")));
        }
    }
    if fp.cavity().is_some_and(|c| c.headroom == Headroom::Unknown) {
        found.push((
            Level::NotChecked,
            "the courtyard has room inside for other parts, but nobody stated how high it is: set body_cavity.clear_height (or open_top)".into(),
        ));
    }
    if fp.body_height_assumed {
        let what = "the body height was read from a name or description: compare it with the datasheet, then clear body_height_assumed";
        found.push((Level::NotChecked, what.into()));
    }
    c.close("COURTYARD", found, "the courtyard surrounds every pad");
}

fn unused_pads(c: &mut Checks, def: &ComponentDef) {
    let on = pins_on(def);
    let copper = def.footprint.pads.iter().filter(|p| p.has_copper());
    let bare: Vec<&str> = copper
        .map(|p| p.number.as_str())
        .filter(|n| !on.contains_key(n))
        .collect();
    let mut found = vec![];
    if !bare.is_empty() {
        found.push((
            Level::Warning,
            format!(
                "{} pads carry no symbol pin: {}; add the pins (type no_connect when the datasheet says so) and map them",
                bare.len(),
                list(&bare)
            ),
        ));
    }
    c.close("PAD-PINS", found, "every copper pad carries a symbol pin");
}

fn list(names: &[&str]) -> String {
    let shown = names[..names.len().min(12)].join(", ");
    match names.len() {
        n if n > 12 => format!("{shown} and {} more", n - 12),
        _ => shown,
    }
}

fn mask_web(c: &mut Checks, def: &ComponentDef, pads: &[&PadDef]) {
    let on = pins_on(def);
    let mut worst: Option<(f64, &PadDef, &PadDef)> = None;
    let mut count = 0;
    for (i, a) in pads.iter().enumerate() {
        for b in &pads[i + 1..] {
            let copper = gap(a, b);
            if copper <= 0.0
                || !same_side(a, b)
                || !a.has_copper()
                || !b.has_copper()
                || joined(&on, a, b)
            {
                continue;
            }
            let opening = a.mask_expansion_or(MASK_EXPANSION) + b.mask_expansion_or(MASK_EXPANSION);
            let web = copper - opening as f64;
            if web + 0.5 >= MIN_MASK_WEB as f64 {
                continue;
            }
            count += 1;
            if worst.is_none_or(|w| web < w.0) {
                worst = Some((web, a, b));
            }
        }
    }
    let mut found = vec![];
    if let Some((web, a, b)) = worst {
        found.push((
            Level::Warning,
            format!(
                "{count} pad pairs leave less than {} of solder mask; the worst, {} and {}, are {} apart and leave {}: narrow the pads or set a smaller mask_expansion, or solder will bridge them",
                text(MIN_MASK_WEB),
                a.number,
                b.number,
                text(gap(a, b).round() as Nm),
                text(web.round().max(0.0) as Nm)
            ),
        ));
    }
    c.close(
        "MASK-WEB",
        found,
        "solder mask fits between neighbouring pads",
    );
}

// ---- the package its name states

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Two rows of leads.
    Dual,
    /// Four rows of leads.
    Quad,
    /// Balls named by row letter and column number.
    Grid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Package {
    family: String,
    kind: Kind,
    leads: Option<usize>,
    /// The name states an exposed pad on the board side.
    exposed: bool,
    /// The name says there is none.
    no_exposed: bool,
    /// Sold with mirrored numbering on purpose.
    reverse: bool,
}

const DUAL: &[&str] = &[
    "SOIC", "SOP", "SO", "SSOP", "TSSOP", "HTSSOP", "MSOP", "HMSOP", "VSSOP", "HVSSOP", "QSOP",
    "TSOP", "HSOIC", "HSOP", "HTSOP", "DFN", "WDFN", "UDFN", "TDFN", "VDFN", "SON", "WSON", "VSON",
    "X2SON", "USON", "DIP", "PDIP",
];
const QUAD: &[&str] = &[
    "QFN", "VQFN", "WQFN", "UQFN", "HVQFN", "TQFN", "LFCSP", "MLF", "QFP", "LQFP", "TQFP", "HTQFP",
    "PLCC",
];
const GRID: &[&str] = &[
    "BGA", "FBGA", "UFBGA", "TFBGA", "LFBGA", "VFBGA", "FCBGA", "WLCSP", "DSBGA", "CABGA",
];
/// Families whose name alone means an exposed pad.
const ALWAYS_EXPOSED: &[&str] = &[
    "HSOIC", "HSOP", "HTSOP", "HTSSOP", "HVSSOP", "HMSOP", "HTQFP", "HVQFN",
];
/// Families that nearly always have one.
const USUALLY_EXPOSED: &[&str] = &[
    "QFN", "VQFN", "WQFN", "TQFN", "LFCSP", "MLF", "WSON", "VSON", "WDFN", "TDFN", "VDFN",
];

impl Package {
    fn of(name: &str) -> Option<Package> {
        let upper = name.to_uppercase();
        let words: Vec<&str> = upper
            .split(|c: char| !c.is_ascii_alphanumeric() && c != '.')
            .filter(|w| !w.is_empty())
            .collect();
        let number = |w: Option<&&str>| w.and_then(|w| w.parse::<usize>().ok());
        for (i, word) in words.iter().enumerate() {
            let letters = word.trim_end_matches(|c: char| c.is_ascii_digit());
            let attached = &word[letters.len()..];
            let mut after = &words[i + 1..];
            let (kind, leads);
            if matches!(letters, "SOT" | "TSOT") {
                // SOT-23 is a body, not a lead count; SOT-23-6 has six.
                let body = if attached.is_empty() {
                    let body = after.first().copied();
                    after = after.get(1..).unwrap_or_default();
                    body
                } else {
                    Some(attached)
                };
                if body != Some("23") {
                    return None;
                }
                kind = Kind::Dual;
                leads = number(after.first()).or((letters == "SOT").then_some(3));
            } else {
                kind = if DUAL.contains(&letters) {
                    Kind::Dual
                } else if QUAD.contains(&letters) {
                    Kind::Quad
                } else if GRID.contains(&letters) {
                    Kind::Grid
                } else {
                    continue;
                };
                leads = if attached.is_empty() {
                    let first = after.first().map(|w| w.trim_end_matches(['W', 'N', 'L']));
                    // MSOP-12-16: twelve leads in a sixteen-lead body, which one is not clear.
                    let ambiguous = number(after.get(1)).is_some();
                    number(first.as_ref()).filter(|_| !ambiguous)
                } else {
                    // DFN1006 states a body size.
                    attached.parse().ok().filter(|_| attached.len() <= 3)
                };
            }
            let says_exposed = |w: &&str| {
                let w = w.trim_start_matches(|c: char| c.is_ascii_digit());
                w.strip_prefix("EP")
                    .is_some_and(|r| r.is_empty() || r.starts_with(|c: char| c.is_ascii_digit()))
                    || matches!(w, "POWERPAD" | "THERMALPAD")
            };
            let up = words
                .iter()
                .any(|w| w.starts_with("TOPEP") || *w == "SLUGUP");
            let no_exposed = words.contains(&"NOEP");
            return Some(Package {
                family: letters.to_string(),
                kind,
                leads,
                exposed: !up
                    && !no_exposed
                    && (ALWAYS_EXPOSED.contains(&letters) || words.iter().any(says_exposed)),
                no_exposed: up || no_exposed,
                reverse: words.contains(&"REVERSE"),
            });
        }
        None
    }

    fn label(&self) -> String {
        match self.leads {
            Some(n) => format!("{}-{n}", self.family),
            None => self.family.clone(),
        }
    }
}

/// The pads by position: the numbered leads around the outside, and the rest.
struct Outline<'a> {
    centre: Point,
    /// Copper pads with plain numbers, in number order, without exposed pads.
    leads: Vec<(u32, &'a PadDef)>,
    /// Copper pads over the middle of the pattern.
    inner: Vec<&'a PadDef>,
    /// Copper pads without a plain number (`MP`, `S1`, `A1`, `33_2`).
    named: Vec<&'a PadDef>,
}

impl Outline<'_> {
    fn of(fp: &FootprintDef) -> Option<Outline<'_>> {
        let copper: Vec<&PadDef> = fp.pads.iter().filter(|p| p.has_copper()).collect();
        let x0 = copper.iter().map(|p| p.position.x - p.size_x / 2).min()?;
        let x1 = copper.iter().map(|p| p.position.x + p.size_x / 2).max()?;
        let y0 = copper.iter().map(|p| p.position.y - p.size_y / 2).min()?;
        let y1 = copper.iter().map(|p| p.position.y + p.size_y / 2).max()?;
        let centre = Point::new((x0 + x1) / 2, (y0 + y1) / 2);
        let half = ((x1 - x0) as f64 / 2.0, (y1 - y0) as f64 / 2.0);
        let middle = |p: &PadDef| {
            let d = p.position.minus(centre);
            (d.x as f64).abs() <= 0.35 * half.0 && (d.y as f64).abs() <= 0.35 * half.1
        };
        let mut areas: Vec<f64> = copper.iter().map(|p| area(p)).collect();
        areas.sort_by(f64::total_cmp);
        let median = areas[areas.len() / 2];
        let (mut leads, mut inner, mut named) = (vec![], vec![], vec![]);
        for p in copper {
            // Two pads have no middle; a pad between two others is a lead, unless it is large.
            let number = p.number.parse::<u32>();
            let is_inner =
                areas.len() > 3 && middle(p) && (number.is_err() || area(p) >= 1.5 * median);
            match number {
                _ if is_inner => inner.push(p),
                Ok(n) => leads.push((n, p)),
                Err(_) => named.push(p),
            }
        }
        leads.sort_by_key(|(n, _)| *n);
        Some(Outline {
            centre,
            leads,
            inner,
            named,
        })
    }

    /// A pad well larger than a lead, wherever it is.
    fn has_large_pad(&self) -> bool {
        let mut areas: Vec<f64> = self.leads.iter().map(|(_, p)| area(p)).collect();
        areas.sort_by(f64::total_cmp);
        let Some(median) = areas.get(areas.len() / 2).copied() else {
            return false;
        };
        let named = self.named.iter().map(|p| area(p));
        named.chain(areas).any(|a| a >= 2.0 * median)
    }
}

fn area(p: &PadDef) -> f64 {
    p.size_x as f64 * p.size_y as f64
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Turn {
    CounterClockwise,
    Clockwise,
    /// The numbers do not go once around.
    Neither,
}

/// Which way the numbers run around `centre`, seen from the component side with Y up.
fn turn(at: &[Point], centre: Point) -> Turn {
    let angle = |p: &Point| ((p.y - centre.y) as f64).atan2((p.x - centre.x) as f64);
    let (mut total, mut forward, mut back) = (0.0, false, false);
    for (i, p) in at.iter().enumerate() {
        let mut step = angle(&at[(i + 1) % at.len()]) - angle(p);
        if step > PI {
            step -= TAU;
        } else if step <= -PI {
            step += TAU;
        }
        total += step;
        forward |= step > 1e-6;
        back |= step < -1e-6;
    }
    if !back && (total - TAU).abs() < 0.01 {
        Turn::CounterClockwise
    } else if !forward && (total + TAU).abs() < 0.01 {
        Turn::Clockwise
    } else {
        Turn::Neither
    }
}

fn is_connector(def: &ComponentDef) -> bool {
    let text = format!("{} {}", def.category, def.footprint.name).to_uppercase();
    [
        "CONN", "HEADER", "JST", "USB", "TERMINAL", "SOCKET", "MOLEX", "FFC", "FPC", "RJ45",
        "HDMI", "MEZZ",
    ]
    .iter()
    .any(|w| text.contains(w))
}

fn package_rules(c: &mut Checks, def: &ComponentDef, package: Option<&Package>, o: &Outline) {
    match package {
        Some(p) if p.kind == Kind::Grid => grid(c, &def.footprint, p),
        Some(p) => leaded(c, p, o),
        None if is_connector(def) => connector(c, def, o),
        None => unnamed(c, def, o),
    }
}

const MIRRORED: &str = "seen from the component side with Y up they must run counter-clockwise; the land pattern is mirrored (KiCad files measure Y downwards), so negate X or Y of every pad";

fn leaded(c: &mut Checks, p: &Package, o: &Outline) {
    let label = p.label();
    // Lead count.
    let have = o.leads.len();
    // An exposed pad off the middle still has the number after the last lead.
    let spare = |n: usize| have == n + 1 && o.inner.is_empty() && o.has_large_pad();
    match p.leads {
        None => c.add(
            "PACKAGE-PINS",
            Level::NotChecked,
            format!("the footprint name does not say how many leads {label} has"),
        ),
        Some(n) if have == n || spare(n) => c.add(
            "PACKAGE-PINS",
            Level::Pass,
            format!("{label} has {n} numbered leads"),
        ),
        Some(n) => c.add(
            "PACKAGE-PINS",
            Level::Warning,
            format!("{label} has {n} leads by its name, the footprint has {have} numbered pads around the outside"),
        ),
    }
    // Exposed pad.
    let usual = USUALLY_EXPOSED.contains(&p.family.as_str()) && have >= 8;
    let present = !o.inner.is_empty() || o.has_large_pad();
    if present || p.no_exposed || !(p.exposed || usual) {
        let what = if present {
            "the exposed pad is drawn"
        } else {
            "the package name implies no exposed pad"
        };
        c.add("EXPOSED-PAD", Level::Pass, what);
    } else if p.exposed {
        c.add(
            "EXPOSED-PAD",
            Level::Error,
            format!("the name of {label} states an exposed pad and the footprint has none: add it at the centre with its own number and map it to its pin"),
        );
    } else {
        c.add(
            "EXPOSED-PAD",
            Level::Warning,
            format!("{label} packages nearly always have an exposed pad and the footprint has none; add it, or put NoEP in the footprint name when the datasheet shows none"),
        );
    }
    // Numbering.
    if have < 3 {
        return c.add(
            "PAD-ORDER",
            Level::NotChecked,
            format!("{label} has {have} numbered pads; their order was not checked"),
        );
    }
    let at: Vec<Point> = o.leads.iter().map(|(_, p)| p.position).collect();
    match turn(&at, o.centre) {
        Turn::CounterClockwise => {
            c.add(
                "PAD-ORDER",
                Level::Pass,
                "pads run counter-clockwise from above",
            );
            pin_one(c, p, o, &at);
        }
        Turn::Clockwise if p.reverse => c.add(
            "PAD-ORDER",
            Level::Pass,
            "pads run clockwise, as the reverse package in the name does",
        ),
        Turn::Clockwise => c.add(
            "PAD-ORDER",
            Level::Error,
            format!("the pads of {label} are numbered clockwise; {MIRRORED}"),
        ),
        Turn::Neither => c.add(
            "PAD-ORDER",
            Level::Warning,
            format!("the pad numbers of {label} do not run once around the package; pin 1 is at the top left, and the numbers go down the left side and on counter-clockwise"),
        ),
    }
}

/// Pin 1 at the upper left with the numbers going down, or at the lower left with the numbers
/// going right: the two zero orientations of IEC 61188-7.
fn pin_one(c: &mut Checks, p: &Package, o: &Outline, at: &[Point]) {
    if p.family == "PLCC" {
        return c.add("PIN-1", Level::Pass, "PLCC starts in the middle of a side");
    }
    let first = at[0].minus(o.centre);
    let (dx, dy) = (at[1].x - at[0].x, at[1].y - at[0].y);
    let down = dy < 0 && first.x < 0 && first.y > 0;
    let right = dx > 0 && first.x < 0 && first.y < 0;
    // Two pads share a side when they line up one pitch apart.
    let last = at[at.len() - 1];
    let pitch = at[0].dist(at[1]);
    let same_side =
        at.len() > 4 && (last.x == at[0].x || last.y == at[0].y) && at[0].dist(last) <= 1.2 * pitch;
    if same_side {
        c.add(
            "PIN-1",
            Level::Warning,
            format!(
                "pad 1 stands in the middle of a row, next to pad {}; it belongs at the end of one",
                o.leads[o.leads.len() - 1].0
            ),
        );
    } else if down || right {
        c.add("PIN-1", Level::Pass, "pad 1 is at the left end of its row");
    } else {
        let side = |v: Nm, a: &'static str, b: &'static str| if v > 0 { a } else { b };
        c.add(
            "PIN-1",
            Level::Warning,
            format!(
                "pad 1 is at the {} {}; the convention is the upper left with the numbers going down",
                side(first.y, "upper", "lower"),
                side(first.x, "right", "left")
            ),
        );
    }
}

/// A ball name as (row, column): `A1` is (1, 1), `AA3` is (21, 3). JEDEC skips I, O, Q, S, X, Z.
fn ball(name: &str) -> Option<(f64, f64)> {
    const ROWS: &str = "ABCDEFGHJKLMNPRTUVWY";
    let digits = name.trim_start_matches(|c: char| c.is_ascii_uppercase());
    let letters = &name[..name.len() - digits.len()];
    if letters.is_empty() {
        return None;
    }
    let row = letters.chars().try_fold(0usize, |row, ch| {
        Some(row * ROWS.len() + ROWS.find(ch)? + 1)
    })?;
    Some((row as f64, digits.parse::<u32>().ok()? as f64))
}

fn grid(c: &mut Checks, fp: &FootprintDef, p: &Package) {
    let label = p.label();
    // (row, column, x, y)
    let balls: Vec<[f64; 4]> = fp
        .pads
        .iter()
        .filter_map(|p| {
            let (row, column) = ball(&p.number)?;
            Some([row, column, p.position.x as f64, p.position.y as f64])
        })
        .collect();
    let copper = fp.pads.iter().filter(|p| p.has_copper()).count();
    if balls.len() < 4 || balls.len() < copper {
        return c.add(
            "PAD-ORDER",
            Level::Warning,
            format!("only {} of {copper} pads of {label} have a ball name (row letter without I, O, Q, S, X or Z, then the column)", balls.len()),
        );
    }
    match p.leads {
        None => c.add(
            "PACKAGE-PINS",
            Level::NotChecked,
            format!("the footprint name does not say how many balls {label} has"),
        ),
        Some(n) if n == copper => c.add(
            "PACKAGE-PINS",
            Level::Pass,
            format!("{label} has {n} balls"),
        ),
        Some(n) => c.add(
            "PACKAGE-PINS",
            Level::Warning,
            format!("{label} has {n} balls by its name, the footprint has {copper}"),
        ),
    }
    let mean = |k: usize| balls.iter().map(|b| b[k]).sum::<f64>() / balls.len() as f64;
    let m = [mean(0), mean(1), mean(2), mean(3)];
    let together =
        |a: usize, b: usize| -> f64 { balls.iter().map(|q| (q[a] - m[a]) * (q[b] - m[b])).sum() };
    let (row_x, row_y, col_x, col_y) = (
        together(0, 2),
        together(0, 3),
        together(1, 2),
        together(1, 3),
    );
    let hand = col_x * row_y - row_x * col_y;
    if hand == 0.0 {
        c.add(
            "PAD-ORDER",
            Level::NotChecked,
            format!("the balls of {label} form one line; their order was not checked"),
        );
    } else if hand > 0.0 {
        c.add(
            "PAD-ORDER",
            Level::Error,
            format!("the balls of {label} are mirrored: seen from the component side with Y up, columns count to the right while rows A, B, C go down; negate X or Y of every pad (a datasheet's bottom view is the mirror image)"),
        );
    } else {
        c.add("PAD-ORDER", Level::Pass, "the ball grid is not mirrored");
        if col_x > 0.0 && row_y < 0.0 {
            c.add("PIN-1", Level::Pass, "ball A1 is at the upper left");
        } else {
            c.add(
                "PIN-1",
                Level::Warning,
                "the ball grid is turned: A1 belongs at the upper left",
            );
        }
    }
}

// ---- capacitor plausibility

/// Rated voltages of the columns in [`CERAMIC_X5R`] and [`CERAMIC_X7R`].
const CERAMIC_VOLTS: [f64; 6] = [6.3, 10.0, 16.0, 25.0, 50.0, 100.0];
/// Largest capacitance (µF) of a ceramic capacitor by case size and rated voltage: X5R and similar.
/// EAK estimates of what is on the market, on the generous side and not taken from a catalogue; they
/// exist to catch parts that nobody makes.
const CERAMIC_X5R: [(&str, [f64; 6]); 6] = [
    ("0201", [10.0, 4.7, 2.2, 2.2, 0.47, 0.1]),
    ("0402", [47.0, 22.0, 10.0, 4.7, 2.2, 0.47]),
    ("0603", [100.0, 47.0, 22.0, 10.0, 4.7, 1.0]),
    ("0805", [100.0, 100.0, 47.0, 22.0, 10.0, 4.7]),
    ("1206", [220.0, 220.0, 100.0, 47.0, 22.0, 10.0]),
    ("1210", [330.0, 330.0, 220.0, 100.0, 22.0, 22.0]),
];
/// The same for X7R, X7S and X7T.
const CERAMIC_X7R: [(&str, [f64; 6]); 6] = [
    ("0201", [1.0, 0.47, 0.1, 0.1, 0.047, 0.01]),
    ("0402", [4.7, 2.2, 2.2, 1.0, 0.47, 0.1]),
    ("0603", [22.0, 10.0, 10.0, 4.7, 2.2, 1.0]),
    ("0805", [47.0, 47.0, 22.0, 22.0, 10.0, 4.7]),
    ("1206", [100.0, 47.0, 47.0, 22.0, 10.0, 4.7]),
    ("1210", [220.0, 100.0, 100.0, 47.0, 22.0, 10.0]),
];

/// Why no ceramic capacitor of `farad` and `volts` fits the case, or `None` when one may exist or
/// the case is not in the table.
pub fn ceramic_problem(
    case: &str,
    farad: f64,
    volts: f64,
    dielectric: Option<&str>,
) -> Option<String> {
    let table = match dielectric {
        Some("X7R" | "X7S" | "X7T") => &CERAMIC_X7R,
        _ => &CERAMIC_X5R,
    };
    let row = table.iter().find(|(c, _)| *c == case)?;
    let microfarad = farad * 1e6;
    let column = CERAMIC_VOLTS.iter().position(|v| volts <= *v * 1.001);
    // Above 100 V the 100 V figure is already generous.
    let most = row.1[column.unwrap_or(CERAMIC_VOLTS.len() - 1)];
    (microfarad > most * 1.001).then(|| {
        format!(
            "no ceramic capacitor of {microfarad} µF at {volts} V{} is made in {case}; the most is about {most} µF: use a larger case, a lower voltage or several in parallel",
            dielectric.map(|d| format!(" {d}")).unwrap_or_default()
        )
    })
}

/// The chip size in a footprint name or id: `C_0603`, `C_0805_50V_X7R`.
pub fn chip_case(name: &str) -> Option<&'static str> {
    let mut words = name.split(|c: char| !c.is_ascii_alphanumeric());
    words.find_map(|w| CERAMIC_X5R.iter().map(|(c, _)| *c).find(|c| *c == w))
}

/// Ratings no rule reads, and an inductor without the one its converter needs.
fn ratings(c: &mut Checks, def: &ComponentDef) {
    let named = def.ratings.iter();
    let mut found: Vec<(Level, String)> = named
        .filter_map(|r| crate::rating_names::problem(&r.name, &r.unit))
        .map(|m| (Level::Warning, m))
        .collect();
    let has = |n: &str| def.ratings.iter().any(|r| r.name == n);
    if def.category == "Inductor" && !has("saturation_current") {
        found.push((
            Level::NotChecked,
            "the inductor has no saturation_current; in a converter it must be above the highest current limit".into(),
        ));
    }
    c.close("RATINGS", found, "every rating has a name the rules read");
}

fn ceramic(c: &mut Checks, def: &ComponentDef) {
    let polarised = def.symbol.pins.iter().any(|p| p.name == "+");
    if def.category != "Capacitor" || polarised {
        return;
    }
    let Some(case) = chip_case(&def.footprint.name).or_else(|| chip_case(&def.id)) else {
        return;
    };
    let volts = def
        .ratings
        .iter()
        .find(|r| r.name == "voltage" && r.unit == "V")
        .map(|r| r.value);
    let farad = crate::units::parse_value(&def.default_value);
    let (Some(volts), Some(farad)) = (volts, farad) else {
        return c.add(
            "CERAMIC",
            Level::NotChecked,
            "without a voltage rating and a capacitance in default_value nobody can tell whether this capacitor exists",
        );
    };
    match ceramic_problem(case, farad, volts, def.dielectric()) {
        Some(why) => c.add("CERAMIC", Level::Error, why),
        None => c.add(
            "CERAMIC",
            Level::Pass,
            "capacitance and voltage are plausible for the case",
        ),
    }
}

// ---- connectors and packages without a known name

/// `values` in at most two groups that lie within `tolerance`, or `None`.
fn rows(values: &[Nm], tolerance: Nm) -> Option<Vec<usize>> {
    let mut centres: Vec<Nm> = vec![];
    values
        .iter()
        .map(|v| {
            if let Some(i) = centres.iter().position(|c| (c - v).abs() <= tolerance) {
                return Some(i);
            }
            centres.push(*v);
            (centres.len() <= 2).then_some(centres.len() - 1)
        })
        .collect()
}

/// +1 or -1 when `along` only rises or only falls, 0 for a single value.
fn direction(along: &[Nm]) -> Option<i64> {
    let steps: BTreeSet<i64> = along.windows(2).map(|w| (w[1] - w[0]).signum()).collect();
    match steps.len() {
        0 => Some(0),
        1 => steps.first().copied().filter(|s| *s != 0),
        _ => None,
    }
}

fn connector(c: &mut Checks, def: &ComponentDef, o: &Outline) {
    const CODE: &str = "PAD-ORDER";
    let undecided = "a connector's geometry does not show which end is pin 1: compare pin 1 and the mating side with the drawing, a swap reverses the supply";
    if o.leads.len() < 2 {
        return c.add(CODE, Level::NotChecked, undecided);
    }
    let xs: Vec<Nm> = o.leads.iter().map(|(_, p)| p.position.x).collect();
    let ys: Vec<Nm> = o.leads.iter().map(|(_, p)| p.position.y).collect();
    let tolerance = mm(0.1);
    // Rows run along the longer extent.
    let extent = |v: &[Nm]| v.iter().max().unwrap_or(&0) - v.iter().min().unwrap_or(&0);
    let (row, along) = if extent(&xs) >= extent(&ys) {
        (rows(&ys, tolerance), &xs)
    } else {
        (rows(&xs, tolerance), &ys)
    };
    let Some(row) = row else {
        return c.add(
            CODE,
            Level::NotChecked,
            format!("the pads stand in more than two rows; {undecided}"),
        );
    };
    let of = |r: usize| -> (Vec<u32>, Vec<Nm>) {
        let on = (0..row.len()).filter(|i| row[*i] == r);
        on.map(|i| (o.leads[i].0, along[i])).unzip()
    };
    let (first, second) = (of(0), of(1));
    let (Some(a), Some(b)) = (direction(&first.1), direction(&second.1)) else {
        return c.add(
            CODE,
            Level::Warning,
            "the pad numbers jump back and forth within a row; they must rise from one end to the other",
        );
    };
    let name = def.footprint.name.to_uppercase();
    if second.0.is_empty() {
        return single_row(c, def, o, &name, undecided);
    }
    let parity = |n: &[u32]| n.iter().all(|x| x % 2 == n[0] % 2);
    let zigzag = parity(&first.0) && parity(&second.0) && first.0[0] % 2 != second.0[0] % 2;
    let blocks = first.0.last() < second.0.first() || second.0.last() < first.0.first();
    if !zigzag && !blocks {
        return c.add(
            CODE,
            Level::Warning,
            "the two rows are numbered inconsistently: either odd numbers stand in one row and even in the other, or one row holds the lower half",
        );
    }
    if zigzag && first.0.len() > 1 && a != b && a != 0 && b != 0 {
        return c.add(
            CODE,
            Level::Warning,
            "the odd and the even row count in opposite directions; pad 2 must face pad 1 and pad 4 must face pad 3",
        );
    }
    let header = ["HEADER", "IDC"].iter().any(|w| name.contains(w));
    let find = |n: u32| {
        let hit = o.leads.iter().find(|(x, _)| *x == n);
        hit.map(|(_, p)| p.position)
    };
    if let (true, true, Some(p1), Some(p2), Some(p3)) = (header, zigzag, find(1), find(2), find(3))
    {
        let (across, on) = (p2.minus(p1), p3.minus(p1));
        let hand = across.x as f64 * on.y as f64 - across.y as f64 * on.x as f64;
        if hand > 0.0 {
            return c.add(
                CODE,
                Level::Warning,
                "the dual-row header is mirrored: with pad 1 at the top left, pad 2 is to its right and pad 3 below it",
            );
        }
        return c.add(CODE, Level::Pass, "odd pads left, even pads right");
    }
    c.add(CODE, Level::NotChecked, undecided);
}

/// One row of contacts. A wire-to-board connector with solder tabs has a front and a back, so the
/// end of pin 1 can be checked for the JST families that share one drawing convention.
fn single_row(c: &mut Checks, def: &ComponentDef, o: &Outline, name: &str, undecided: &str) {
    const CODE: &str = "PAD-ORDER";
    let tabs: Vec<Point> = o
        .named
        .iter()
        .filter(|p| p.kind == PadKind::Smd)
        .map(|p| p.position)
        .collect();
    let same = def.footprint.pads.iter().all(|p| p.kind == PadKind::Tht);
    if name.contains("HEADER") && same {
        return c.add(
            CODE,
            Level::Pass,
            "a straight single-row header reads the same from both ends",
        );
    }
    let side = if name.contains("HORIZONTAL") {
        1.0
    } else if name.contains("VERTICAL") {
        -1.0
    } else {
        0.0
    };
    let other = ["ACH", "AUH"].iter().any(|s| name.contains(s));
    if !name.contains("JST") || side == 0.0 || other || tabs.is_empty() {
        let hint = if name.contains("JST") && !tabs.is_empty() && !other {
            "; put Horizontal or Vertical in the footprint name to have the JST convention checked"
        } else {
            ""
        };
        return c.add(CODE, Level::NotChecked, format!("{undecided}{hint}"));
    }
    let mean = |v: &[Point]| {
        let n = v.len() as f64;
        (
            v.iter().map(|p| p.x as f64).sum::<f64>() / n,
            v.iter().map(|p| p.y as f64).sum::<f64>() / n,
        )
    };
    let contacts: Vec<Point> = o.leads.iter().map(|(_, p)| p.position).collect();
    let (tab, contact) = (mean(&tabs), mean(&contacts));
    let run = contacts[contacts.len() - 1].minus(contacts[0]);
    let hand = (tab.0 - contact.0) * run.y as f64 - (tab.1 - contact.1) * run.x as f64;
    if hand * side > 0.0 {
        c.add(
            CODE,
            Level::Pass,
            "pin 1 is at the end the JST convention gives it",
        );
    } else {
        let end = if side > 0.0 { "left" } else { "right" };
        c.add(
            CODE,
            Level::Error,
            format!("the connector is mirrored, which reverses the supply: seen from above with the contacts at the top and the solder tabs at the bottom, pin 1 of a JST part of this kind is at the {end} end"),
        );
    }
}

fn unnamed(c: &mut Checks, def: &ComponentDef, o: &Outline) {
    const CODE: &str = "PAD-ORDER";
    let polar = def.symbol.pins.iter().any(|p| {
        let n = p.name.to_uppercase();
        matches!(n.as_str(), "K" | "A" | "+" | "-" | "CATHODE" | "ANODE")
    });
    if o.leads.len() + o.named.len() + o.inner.len() < 3 {
        if polar {
            let on = def.symbol.pins.iter().find_map(|p| {
                let first = def.pin_map.get(&p.number)?.first()?;
                Some(format!("pin {} ({}) is on pad {first}", p.number, p.name))
            });
            return c.add(
                CODE,
                Level::NotChecked,
                format!(
                    "polarity is not visible in the geometry: {}; compare it with the drawing",
                    on.unwrap_or_default()
                ),
            );
        }
        return c.add(CODE, Level::Pass, "two pads or fewer have no turning order");
    }
    let at: Vec<Point> = o.leads.iter().map(|(_, p)| p.position).collect();
    // The middle lead of a DPAK is the tab on the other side, so 1, tab, 3 runs clockwise.
    let name = def.footprint.name.to_uppercase();
    let tabbed = at.len() == 3
        && ["TO-252", "TO-263", "DPAK"]
            .iter()
            .any(|w| name.contains(w));
    let how = if at.len() < 3 {
        Turn::Neither
    } else if tabbed {
        match turn(&at, o.centre) {
            Turn::Clockwise => Turn::CounterClockwise,
            Turn::CounterClockwise => Turn::Clockwise,
            Turn::Neither => Turn::Neither,
        }
    } else {
        turn(&at, o.centre)
    };
    match how {
        Turn::CounterClockwise => c.add(
            CODE,
            Level::Pass,
            "pads run counter-clockwise from above",
        ),
        Turn::Clockwise => c.add(
            CODE,
            Level::Warning,
            format!("the pads are numbered clockwise, so the pattern is likely mirrored; {MIRRORED}"),
        ),
        Turn::Neither => c.add(
            CODE,
            Level::NotChecked,
            "the footprint name states no known package and the numbers do not run around it, so a mirrored pattern would not be noticed: compare pin 1 and the pad order with the drawing",
        ),
    }
}

/// The pitch a name states (`_P0.5mm`) against the closest numbered pads.
fn pitch(c: &mut Checks, fp: &FootprintDef, o: &Outline) {
    let stated = fp.name.split(['_', ' ']).find_map(|w| {
        let w = w.strip_prefix(['P', 'p'])?;
        let v: f64 = w.strip_suffix("mm").unwrap_or(w).parse().ok()?;
        w.contains('.').then_some(v).filter(|v| *v > 0.0)
    });
    let Some(stated) = stated else {
        return;
    };
    let at: Vec<Point> = if o.leads.len() > 1 {
        o.leads.iter().map(|(_, p)| p.position).collect()
    } else {
        o.named.iter().map(|p| p.position).collect()
    };
    let pairs = at.iter().enumerate();
    let nearest = pairs
        .flat_map(|(i, a)| at[i + 1..].iter().map(move |b| a.dist(*b)))
        .min_by(f64::total_cmp);
    let Some(nearest) = nearest else {
        return;
    };
    let measured = nearest / 1e6;
    if (measured - stated).abs() > 0.02 * stated {
        c.add(
            "PITCH",
            Level::Warning,
            format!("the name states a pitch of {stated} mm; the closest pads are {measured:.3} mm apart"),
        );
    } else {
        c.add(
            "PITCH",
            Level::Pass,
            format!("the pads are {stated} mm apart, as named"),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtin;

    fn part(id: &str) -> ComponentDef {
        builtin::get(id).unwrap_or_else(|| panic!("{id} missing"))
    }

    /// The level and message of `code`; the most severe when it reports several.
    fn found(def: &ComponentDef, code: &str) -> (Level, String) {
        let report = check(def);
        let hits = report.checks.iter().filter(|c| c.code == code);
        let worst = hits.min_by_key(|c| c.level);
        let worst = worst.unwrap_or_else(|| panic!("no {code} in {report:?}"));
        (worst.level, worst.message.clone())
    }

    fn rejects(def: &ComponentDef, code: &str, words: &str) {
        let (level, message) = found(def, code);
        assert_eq!(level, Level::Error, "{code}: {message}");
        assert!(message.contains(words), "{message}");
        assert_eq!(check(def).verdict, Verdict::Rejected);
        assert_eq!(check(def).valid(), Some(false));
        // The record itself is well formed: only this check sees the fault.
        assert_eq!(def.validate(), Vec::<String>::new());
    }

    fn warns(def: &ComponentDef, code: &str, words: &str) {
        let (level, message) = found(def, code);
        assert_eq!(level, Level::Warning, "{code}: {message}");
        assert!(message.contains(words), "{message}");
        assert_eq!(check(def).valid(), Some(false));
    }

    fn mirror(def: &mut ComponentDef) {
        for p in &mut def.footprint.pads {
            p.position.x = -p.position.x;
        }
    }

    #[test]
    fn every_built_in_part_is_free_of_errors_and_warnings() {
        for def in builtin::components() {
            let r = check(&def);
            let bad = [r.messages(Level::Error), r.messages(Level::Warning)].concat();
            assert!(bad.is_empty(), "{}: {bad:?}", def.id);
        }
        assert_eq!(check(&part("LM358_SOIC-8")).valid(), Some(true));
        assert_eq!(check(&part("STM32L432KC_QFN-32")).valid(), Some(true));
    }

    #[test]
    fn overlapping_pads_of_different_pins_are_rejected() {
        let mut d = part("R_0603");
        d.footprint.pads[1].position.x = d.footprint.pads[0].position.x;
        rejects(&d, "PAD-OVERLAP", "pads 1 and 2 overlap");
        // Copper built from two shapes of one pin is not a short.
        let mut d = part("AMS1117-3.3_SOT-223");
        d.footprint.pads[3].position = d.footprint.pads[1].position;
        d.footprint.pads[3].size_x = d.footprint.pads[1].size_x + 200_000;
        assert_eq!(found(&d, "PAD-OVERLAP").0, Level::Pass);
        // The same shape twice in one place is: the pads of an edge connector that lost their side.
        d.footprint.pads[3] = PadDef {
            number: d.footprint.pads[3].number.clone(),
            ..d.footprint.pads[1].clone()
        };
        rejects(&d, "PAD-OVERLAP", "exactly on each other");
        d.footprint.pads[3].side = crate::library::PadSide::Back;
        assert_eq!(found(&d, "PAD-OVERLAP").0, Level::Pass);
    }

    #[test]
    fn round_pads_are_measured_as_round() {
        // Two 1 mm circles on a diagonal: their bounding squares overlap, their copper does not.
        let mut d = part("CONN_1x02_P2.54");
        for (p, at) in d.footprint.pads.iter_mut().zip([0.0, 0.8]) {
            p.shape = PadShape::Circle;
            (p.size_x, p.size_y, p.drill) = (mm(1.0), mm(1.0), Some(mm(0.4)));
            p.position = Point::mm(at, at);
        }
        assert_eq!(found(&d, "PAD-OVERLAP").0, Level::Pass);
        d.footprint.pads[1].position = Point::mm(0.7, 0.7);
        rejects(&d, "PAD-OVERLAP", "overlap");
    }

    #[test]
    fn a_courtyard_inside_the_pads_is_rejected_and_a_tight_one_is_named() {
        let mut d = part("R_0603");
        d.footprint.courtyard_half_w = mm(0.1);
        d.footprint.courtyard_half_h = mm(0.1);
        rejects(&d, "COURTYARD", "smaller than the pads");
        d = part("R_0603");
        d.footprint.courtyard_half_w = mm(1.25);
        warns(&d, "COURTYARD", "tight");
    }

    #[test]
    fn mirrored_packages_are_rejected() {
        for id in [
            "STM32L432KC_QFN-32",
            "STM32F103CB_LQFP-48",
            "LM358_SOIC-8",
            "TPS563200_SOT-23-6",
            "AO3400A_SOT-23",
        ] {
            let mut d = part(id);
            assert_eq!(found(&d, "PAD-ORDER").0, Level::Pass, "{id}");
            mirror(&mut d);
            rejects(&d, "PAD-ORDER", "clockwise");
        }
    }

    #[test]
    fn a_mirrored_pattern_without_a_package_name_is_suspect() {
        let mut d = part("LM358_SOIC-8");
        d.footprint.name = "MyAmplifier".into();
        assert_eq!(check(&d).valid(), Some(true));
        mirror(&mut d);
        warns(&d, "PAD-ORDER", "likely mirrored");
    }

    #[test]
    fn rows_numbered_side_by_side_are_not_a_package() {
        let mut d = part("LM358_SOIC-8");
        let at: Vec<Point> = d.footprint.pads.iter().map(|p| p.position).collect();
        // 5 to 8 down the right side instead of up.
        for i in 4..8 {
            d.footprint.pads[i].position = at[11 - i];
        }
        warns(&d, "PAD-ORDER", "do not run once around");
    }

    #[test]
    fn pin_one_in_the_middle_of_a_side_or_on_the_right_is_named() {
        let turned = |by: usize| {
            let mut d = part("STM32F103CB_LQFP-48");
            let lands: Vec<PadDef> = d.footprint.pads.clone();
            for (i, p) in d.footprint.pads.iter_mut().enumerate() {
                *p = PadDef {
                    number: p.number.clone(),
                    ..lands[(i + by) % 48].clone()
                };
            }
            d
        };
        warns(&turned(5), "PIN-1", "middle of a row");
        warns(&turned(24), "PIN-1", "lower right");
    }

    #[test]
    fn a_missing_exposed_pad_is_rejected_when_the_name_states_one() {
        let mut d = part("LMR33630_HSOIC-8");
        d.footprint.pads.retain(|p| p.number != "9");
        d.symbol.pins.retain(|p| p.number != "9");
        d.pin_map.remove("9");
        rejects(&d, "EXPOSED-PAD", "exposed pad");
        let mut d = part("STM32L432KC_QFN-32");
        d.footprint.pads.retain(|p| p.number != "33");
        d.symbol.pins.retain(|p| p.number != "33");
        d.pin_map.remove("33");
        d.footprint.name = "QFN-32_5x5mm_P0.5mm".into();
        warns(&d, "EXPOSED-PAD", "nearly always");
        d.footprint.name = "QFN-32_5x5mm_P0.5mm_NoEP".into();
        assert_eq!(found(&d, "EXPOSED-PAD").0, Level::Pass);
    }

    #[test]
    fn lead_count_and_pitch_are_held_against_the_name() {
        let mut d = part("LM358_SOIC-8");
        d.footprint.name = "SOIC-14_3.9x8.7mm_P1.27mm".into();
        warns(&d, "PACKAGE-PINS", "14 leads by its name");
        d.footprint.name = "SOIC-8_3.9x4.9mm_P1.00mm".into();
        warns(&d, "PITCH", "1.270 mm apart");
    }

    #[test]
    fn a_pad_without_a_pin_is_named() {
        let mut d = part("LM358_SOIC-8");
        d.symbol.pins.retain(|p| p.number != "8");
        d.pin_map.remove("8");
        warns(&d, "PAD-PINS", "8");
    }

    #[test]
    fn pads_too_wide_for_their_pitch_leave_no_solder_mask() {
        let mut d = part("STM32F103CB_LQFP-48");
        for p in &mut d.footprint.pads {
            if p.size_x > p.size_y {
                p.size_y = mm(0.4);
            } else {
                p.size_x = mm(0.4);
            }
        }
        warns(&d, "MASK-WEB", "bridge");
    }

    /// A battery connector: contacts at the top, solder tabs at the bottom, pin 1 at the left.
    fn jst_sh(pin_one_left: bool) -> ComponentDef {
        let mut d = part("CONN_1x02_P2.54");
        let left = if pin_one_left { -0.5 } else { 0.5 };
        let pad = |n: &str, x: f64, y: f64, w: f64, h: f64| PadDef {
            number: n.into(),
            kind: PadKind::Smd,
            shape: PadShape::Rect,
            position: Point::mm(x, y),
            size_x: mm(w),
            size_y: mm(h),
            drill: None,
            ..part("CONN_1x02_P2.54").footprint.pads[0].clone()
        };
        d.footprint.name = "JST_SH_SM02B_1x02_P1.00mm_Horizontal".into();
        d.footprint.pads = vec![
            pad("1", left, 2.0, 0.6, 1.55),
            pad("2", -left, 2.0, 0.6, 1.55),
            pad("MP1", -1.8, -1.875, 1.2, 1.8),
            pad("MP2", 1.8, -1.875, 1.2, 1.8),
        ];
        d.footprint.courtyard_half_w = mm(2.9);
        d.footprint.courtyard_half_h = mm(3.3);
        let tabs = ["1", "MP1", "MP2"].map(String::from).to_vec();
        d.pin_map.insert("1".into(), tabs);
        d
    }

    #[test]
    fn a_mirrored_jst_connector_is_rejected_and_an_unknown_one_is_never_valid() {
        assert_eq!(check(&jst_sh(true)).valid(), Some(true));
        rejects(&jst_sh(false), "PAD-ORDER", "reverses the supply");
        let mut other = jst_sh(false);
        other.footprint.name = "BatteryPlug_1x02_P1.00mm".into();
        other.category = "Connector".into();
        assert_eq!(check(&other).verdict, Verdict::NotFullyChecked);
        assert_eq!(check(&other).valid(), None);
    }

    #[test]
    fn dual_row_headers_must_be_numbered_one_way() {
        let mut d = part("CONN_2x05_P2.54");
        assert_eq!(found(&d, "PAD-ORDER").0, Level::Pass);
        mirror(&mut d);
        warns(&d, "PAD-ORDER", "mirrored");
        // The even row counts the other way.
        let mut d = part("CONN_2x05_P2.54");
        for p in d.footprint.pads.iter_mut().filter(|p| p.position.x > 0) {
            p.position.y = -p.position.y;
        }
        warns(&d, "PAD-ORDER", "opposite directions");
    }

    #[test]
    fn a_mirrored_ball_grid_is_rejected() {
        let mut d = part("LM358_SOIC-8");
        d.footprint.name = "BGA-9_3x3mm_Layout3x3_P0.8mm".into();
        d.footprint.pads.clear();
        d.symbol.pins.truncate(1);
        d.pin_map.clear();
        for (r, row) in ["A", "B", "C"].iter().enumerate() {
            for col in 1..=3 {
                let mut p = part("LM358_SOIC-8").footprint.pads[0].clone();
                p.number = format!("{row}{col}");
                p.shape = PadShape::Circle;
                (p.size_x, p.size_y) = (mm(0.4), mm(0.4));
                p.position = Point::mm(0.8 * (col as f64 - 2.0), 0.8 * (1.0 - r as f64));
                d.footprint.pads.push(p);
            }
        }
        let all: Vec<String> = d.footprint.pads.iter().map(|p| p.number.clone()).collect();
        d.pin_map.insert(d.symbol.pins[0].number.clone(), all);
        assert_eq!(check(&d).valid(), Some(true), "{:?}", check(&d));
        mirror(&mut d);
        rejects(&d, "PAD-ORDER", "mirrored");
    }

    #[test]
    fn capacitors_nobody_makes_are_rejected() {
        let cap = |id: &str, value: &str, volts: f64| {
            let mut d = part("C_0603");
            d.id = id.into();
            d.default_value = value.into();
            d.ratings[0].value = volts;
            d
        };
        rejects(
            &cap("C_0603_50V_X7R", "4.7u", 50.0),
            "CERAMIC",
            "larger case",
        );
        rejects(&cap("C_0603", "10uF", 50.0), "CERAMIC", "0603");
        // 10 µF 25 V X5R in 0603 is an ordinary part.
        assert_eq!(
            check(&cap("C_0603_25V_X5R", "10u", 25.0)).valid(),
            Some(true)
        );
        assert_eq!(check(&cap("C_0603", "10 parrots", 25.0)).valid(), None);
        assert_eq!(ceramic_problem("2220", 1.0, 100.0, None), None);
    }

    #[test]
    fn package_names_are_read() {
        let of = |n: &str| Package::of(n).map(|p| (p.kind, p.leads, p.exposed));
        assert_eq!(
            of("SOIC-8_3.9x4.9mm_P1.27mm"),
            Some((Kind::Dual, Some(8), false))
        );
        assert_eq!(of("SOT-23-6"), Some((Kind::Dual, Some(6), false)));
        assert_eq!(of("SOT-23"), Some((Kind::Dual, Some(3), false)));
        assert_eq!(of("SOT-223-3_TabPin2"), None);
        assert_eq!(
            of("QFN-48-1EP_6x6mm_P0.4mm"),
            Some((Kind::Quad, Some(48), true))
        );
        assert_eq!(of("MSOP-12-16-1EP_3x4mm"), Some((Kind::Dual, None, true)));
        assert_eq!(
            of("HTSSOP-44_TopEP4.1x7mm"),
            Some((Kind::Dual, Some(44), false))
        );
        assert_eq!(of("Diodes_DFN1006-3"), Some((Kind::Dual, None, false)));
        assert_eq!(of("R_0603"), None);
        assert_eq!(ball("AA3"), Some((21.0, 3.0)));
        assert_eq!(ball("I1"), None);
    }
}
