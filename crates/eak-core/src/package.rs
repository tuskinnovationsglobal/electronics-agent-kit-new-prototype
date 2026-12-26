//! Land patterns by package name (ADR-0103): an agent names the package and the dimensions its
//! datasheet gives, EAK draws the pads.
//!
//! Every pattern is calculated here from body and lead dimensions with the IPC-7351 idea of toe,
//! heel and side fillets at nominal density, or from the usual outline of a named JEDEC/EIA case.
//! Pin 1, the counter-clockwise order and the courtyard are right by construction. A dimension
//! that differs between parts of one package name (exposed pad, body) is asked for and never
//! guessed, and each result lists what it assumed. Nothing here has been compared with a
//! manufacturer's drawing.

use crate::courtyard::{BodyCavity, CourtyardLoop, CourtyardRegion};
use crate::geom::{mm, Point, Rect};
use crate::library::{FootprintDef, PadDef, PadKind, PadShape};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Courtyard excess around body and pads, IPC-7351 nominal density.
const EXCESS: f64 = 0.25;
/// Row letters of a ball grid: JEDEC leaves out I, O, Q, S, X and Z.
const BALL_ROWS: &str = "ABCDEFGHJKLMNPRTUVWY";

/// Every form of name [`generate`] understands, with an example.
pub const FAMILIES: &[(&str, &str)] = &[
    ("chip resistor, capacitor, inductor", "0201 0402 0603 0805 1206 1210 1812 2010 2512"),
    ("small transistor", "SOT-23, SOT-23-5, SOT-23-6, SOT-323, SOT-353, SOT-363, SOT-89, SOT-223"),
    ("two rows of leads", "SOIC-8, SOIC-16W, TSSOP-20, MSOP-10, SSOP-20 (pins, optional EP2.5x3)"),
    ("four rows of leads", "LQFP-64 10x10 P0.5"),
    ("leadless", "QFN-32 5x5 P0.5 EP3.45x3.45, DFN-8 3x3 P0.65 EP1.6x2.4"),
    ("ball grid", "BGA-256 14x14 P0.8 (rows, columns, omit for a depopulated grid)"),
    ("land grid", "LGA-16 P0.5 with rows, columns, pad_mm; pads along the edge only: LGA-14 border 2.5x3 P0.5 with rows 4, columns 3"),
    ("dual in line", "DIP-8"),
    ("power transistor", "DPAK, D2PAK, D2PAK-7, TO-220-2, TO-220-3, TO-247-3, TDSON-8, LFPAK56, TSDSON-8"),
    ("diode", "SMA, SMB, SMC, SOD-123, SOD-323, SOD-523"),
    ("four-terminal shunt", "SHUNT4-2512, SHUNT4-1206"),
    ("moulded capacitor", "EIA-3216, EIA-3528, EIA-6032, EIA-7343"),
    ("electrolytic capacitor", "CAP-SMD-8x10 (diameter x height), CAP-RADIAL-10 P5"),
    ("power inductor", "IND-5x5 (body)"),
    ("crystal", "XTAL-2016, XTAL-2520, XTAL-3225, XTAL-5032, XTAL-3215"),
    ("pin header", "HEADER-1x04 P2.54, HEADER-2x05 P1.27"),
    ("screw or pluggable terminal", "TERMINAL-1x02 P5.08"),
    ("cable-lug or bolt terminal", "LUG-M3, LUG-M4, LUG-M5"),
    ("mounting hole, fiducial, test pad", "HOLE-M3, FIDUCIAL-1, TESTPAD-1.5, POGO-1x04 P2.54"),
    ("shield can", "SHIELD-20x15 W1 H6 C5.8 (outer size; W wall land, H height, C clear height inside or OPEN without a lid)"),
];

/// What the caller knows about a package. Fields override what the name says.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct PackageSpec {
    pub name: String,
    pub pins: Option<usize>,
    pub pitch_mm: Option<f64>,
    /// Body along X (across the lead rows of a two-row package).
    pub body_x_mm: Option<f64>,
    pub body_y_mm: Option<f64>,
    /// Lead tip to lead tip across a gull-wing package.
    pub span_mm: Option<f64>,
    /// Length of the soldered part of a lead.
    pub lead_length_mm: Option<f64>,
    pub ep_x_mm: Option<f64>,
    pub ep_y_mm: Option<f64>,
    pub height_mm: Option<f64>,
    pub rows: Option<usize>,
    pub columns: Option<usize>,
    /// Balls or pads the grid does not have: `C3`, or a block `C3:F6`.
    pub omit: Vec<String>,
    pub ball_mm: Option<f64>,
    pub pad_mm: Option<f64>,
    pub drill_mm: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalVias {
    pub pad: String,
    pub columns: usize,
    pub rows: usize,
    pub pitch_mm: f64,
    pub drill_mm: f64,
    pub diameter_mm: f64,
}

/// How the inner balls of a grid can leave it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Fanout {
    pub pad_mm: f64,
    /// Largest via pad between four balls that keeps 0.1 mm of clearance.
    pub dogbone_via_mm: f64,
    /// `dogbone` or `via_in_pad`.
    pub escape: &'static str,
    /// 0.1 mm tracks that fit between two neighbouring pads.
    pub tracks_between_pads: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Package {
    pub footprint: FootprintDef,
    /// Convention and assumptions, one line each.
    pub basis: Vec<String>,
    pub exposed_pad: Option<String>,
    pub thermal_vias: Option<ThermalVias>,
    pub fanout: Option<Fanout>,
}

fn round(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

fn pad(number: impl ToString, x: f64, y: f64, w: f64, h: f64) -> PadDef {
    PadDef {
        number: number.to_string(),
        kind: PadKind::Smd,
        shape: PadShape::Rect,
        position: Point::mm(round(x), round(y)),
        size_x: mm(round(w)),
        size_y: mm(round(h)),
        drill: None,
        mask_expansion: None,
        paste_expansion: None,
        slot: None,
        plated: true,
        side: Default::default(),
    }
}

fn hole(
    number: impl ToString,
    x: f64,
    y: f64,
    size: (f64, f64),
    drill: f64,
    first: bool,
) -> PadDef {
    let shape = match size.0 == size.1 {
        _ if first => PadShape::Rect,
        true => PadShape::Circle,
        false => PadShape::Oval,
    };
    PadDef {
        kind: PadKind::Tht,
        shape,
        drill: Some(mm(drill)),
        ..pad(number, x, y, size.0, size.1)
    }
}

/// The pads around a body of `body` mm centred on the origin of `pads`; everything is moved so
/// that the courtyard, which EAK keeps symmetric, is centred on the pads.
fn finish(name: String, mut pads: Vec<PadDef>, body: (f64, f64), height: f64) -> FootprintDef {
    let edge = |f: fn(&PadDef) -> i64, max: bool| {
        let all = pads.iter().map(f);
        let found = if max { all.max() } else { all.min() };
        found.unwrap_or(0)
    };
    let (x0, x1) = (
        edge(|p| p.position.x - p.size_x / 2, false),
        edge(|p| p.position.x + p.size_x / 2, true),
    );
    let (y0, y1) = (
        edge(|p| p.position.y - p.size_y / 2, false),
        edge(|p| p.position.y + p.size_y / 2, true),
    );
    let middle = Point::new((x0 + x1) / 2, (y0 + y1) / 2);
    for p in &mut pads {
        p.position = p.position.minus(middle);
    }
    let half = |from: i64, to: i64, body: f64| {
        let need = ((to - from + 1) / 2).max(mm(body / 2.0)) + mm(EXCESS);
        // On the 0.05 mm grid, rounded up.
        (need + 49_999) / 50_000 * 50_000
    };
    FootprintDef {
        name,
        courtyard_half_w: half(x0, x1, body.0),
        courtyard_half_h: half(y0, y1, body.1),
        pads,
        body_height: Some(mm(height)),
        ..Default::default()
    }
}

/// The name split at its separators, with `7x7mm`, `P0.5mm` and `EP5.6x5.6mm` read.
#[derive(Debug, Default, PartialEq)]
struct Parsed {
    /// `QFN`, `TO`, `CAP`; for a chip the size code.
    words: Vec<String>,
    body: Option<(f64, f64)>,
    pitch: Option<f64>,
    ep: Option<(f64, f64)>,
}

fn pair(s: &str) -> Option<(f64, f64)> {
    let s = s.strip_suffix("MM").unwrap_or(s);
    let (a, b) = s.split_once('X')?;
    Some((a.parse().ok()?, b.parse().ok()?))
}

fn parse(name: &str) -> Parsed {
    let mut out = Parsed::default();
    let upper = name.to_uppercase();
    for word in upper.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')) {
        let plain = word.strip_suffix("MM").unwrap_or(word);
        let number = |s: Option<&str>| s.and_then(|s| s.parse::<f64>().ok());
        if word.is_empty() || word == "1EP" {
            continue;
        }
        if let Some(p) = number(plain.strip_prefix('P')) {
            out.pitch = Some(p);
        } else if let Some(ep) = word.strip_prefix("EP").and_then(pair) {
            out.ep = Some(ep);
        } else if let Some(b) = pair(word) {
            out.body = Some(b);
        } else {
            out.words.push(word.to_string());
        }
    }
    out
}

struct Ask<'a> {
    spec: &'a PackageSpec,
    name: Parsed,
}

impl Ask<'_> {
    fn positive(&self, field: &str, v: Option<f64>) -> Result<Option<f64>, String> {
        match v {
            Some(v) if !(v.is_finite() && v > 0.0 && v <= 200.0) => {
                Err(format!("{field} must be between 0 and 200 mm, got {v}"))
            }
            v => Ok(v),
        }
    }

    fn pitch(&self, default: Option<f64>) -> Result<f64, String> {
        let v = self.spec.pitch_mm.or(self.name.pitch);
        let v = self.positive("pitch_mm", v)?.or(default);
        v.ok_or_else(|| self.missing("the pitch", "pitch_mm, or P0.5 in the name"))
    }

    fn body(&self, default: Option<(f64, f64)>) -> Result<(f64, f64), String> {
        let x = self.spec.body_x_mm.or(self.name.body.map(|b| b.0));
        let y = self.spec.body_y_mm.or(self.name.body.map(|b| b.1));
        let x = self.positive("body_x_mm", x)?.or(default.map(|d| d.0));
        let y = self.positive("body_y_mm", y)?.or(default.map(|d| d.1));
        match (x, y) {
            (Some(x), Some(y)) => Ok((x, y)),
            _ => Err(self.missing(
                "the body size",
                "body_x_mm and body_y_mm, or 7x7 in the name",
            )),
        }
    }

    fn exposed(&self) -> Result<Option<(f64, f64)>, String> {
        let x = self.spec.ep_x_mm.or(self.name.ep.map(|b| b.0));
        let y = self.spec.ep_y_mm.or(self.name.ep.map(|b| b.1));
        match (self.positive("ep_x_mm", x)?, self.positive("ep_y_mm", y)?) {
            (Some(x), Some(y)) => Ok(Some((x, y))),
            (None, None) => Ok(None),
            _ => Err("give both ep_x_mm and ep_y_mm".into()),
        }
    }

    fn number(&self, i: usize) -> Option<f64> {
        self.name.words.get(i)?.parse().ok()
    }

    /// Lead count from the field or from word `i` of the name (`SOIC-16W`).
    fn pins(&self, i: usize) -> Result<usize, String> {
        let word = self.name.words.get(i);
        let named = word.and_then(|w| w.trim_end_matches(['W', 'N']).parse::<usize>().ok());
        let n = self.spec.pins.or(named);
        let n = n.ok_or_else(|| self.missing("the number of leads", "pins, or SOIC-8"))?;
        if !(2..=2000).contains(&n) {
            return Err(format!("{n} leads is not a package"));
        }
        Ok(n)
    }

    /// `1x04` after the family name.
    fn grid(&self) -> Result<(usize, usize), String> {
        let named = self.name.body.map(|(r, c)| (r as usize, c as usize));
        let rows = self.spec.rows.or(named.map(|g| g.0));
        let columns = self.spec.columns.or(named.map(|g| g.1));
        match (rows, columns) {
            (Some(r), Some(c)) if r >= 1 && c >= 1 && r * c <= 500 => Ok((r, c)),
            _ => Err(self.missing("the rows and contacts per row", "1x04 in the name")),
        }
    }

    fn missing(&self, what: &str, how: &str) -> String {
        format!(
            "{}: {what} is not known; read it from the datasheet's package drawing and give {how}",
            self.spec.name
        )
    }
}

/// Draws the package `spec` names. The error says what is missing or which names are understood.
pub fn generate(spec: &PackageSpec) -> Result<Package, String> {
    let ask = Ask {
        spec,
        name: parse(&spec.name),
    };
    let words: Vec<&str> = ask.name.words.iter().map(String::as_str).collect();
    let Some(first) = words.first().copied() else {
        return Err(unknown(&spec.name));
    };
    let second = words.get(1).copied().unwrap_or("");
    let mut p = match (first, second) {
        (_, _) if chip_body(first).is_some() => chip(first),
        ("R" | "C" | "L" | "CHIP", _) if chip_body(second).is_some() => chip(second),
        ("SOT" | "TSOT", "23") => sot23(&ask),
        ("SOT", "323" | "353" | "363") | ("SC", "70") => sc70(&ask),
        ("SOT", "89") => Ok(sot89()),
        ("SOT", "223") => Ok(sot223()),
        ("SOD", _) | ("SMA" | "SMB" | "SMC", _) | ("DO", "214AC" | "214AA" | "214AB") => {
            diode(first, second)
        }
        ("DPAK", _) | ("TO", "252") => Ok(dpak()),
        ("D2PAK", "7") => Ok(d2pak(7)),
        ("TO", "263") if words.get(2) == Some(&"7") => Ok(d2pak(7)),
        ("D2PAK", _) | ("TO", "263") => Ok(d2pak(3)),
        ("TO", "220") => Ok(to220(if words.get(2) == Some(&"2") { 2 } else { 3 })),
        ("TO", "247") if words.get(2).is_none_or(|w| *w == "3") => Ok(to247()),
        ("TDSON" | "PQFN", "8") | ("POWERPAK", _) => Ok(power_son(true)),
        ("TSDSON", "8") => Ok(power_son(false)),
        ("LFPAK56" | "LFPAK", _) => Ok(lfpak56()),
        ("SHUNT4", _) => shunt4(second),
        ("EIA", _) => moulded(second),
        ("CAP", "SMD") => can(&ask),
        ("CAP", "RADIAL") => radial(&ask),
        ("IND", _) => inductor(&ask),
        ("XTAL" | "CRYSTAL", _) => crystal(second),
        ("HEADER", _) => header(&ask),
        ("TERMINAL", _) => terminal(&ask),
        ("LUG", _) => lug(second),
        ("HOLE", _) => mounting_hole(second),
        ("SHIELD", _) => shield(&ask),
        ("FIDUCIAL", _) => fiducial(ask.number(1).unwrap_or(1.0)),
        ("TESTPAD", _) => test_pad(ask.number(1).unwrap_or(1.5)),
        ("POGO", _) => pogo(&ask),
        ("DIP" | "PDIP", _) => dip(&ask),
        (
            "TSOP" | "SOIC" | "SO" | "SOP" | "SSOP" | "TSSOP" | "MSOP" | "VSSOP" | "HSOIC"
            | "HTSSOP" | "HVSSOP" | "HMSOP",
            _,
        ) => gull_dual(&ask, first),
        ("QFP" | "LQFP" | "TQFP" | "HTQFP", _) => gull_quad(&ask, first),
        ("QFN" | "VQFN" | "WQFN" | "UQFN" | "TQFN" | "HVQFN" | "LFCSP", _) => {
            leadless(&ask, first, true)
        }
        ("DFN" | "WSON" | "VSON" | "SON" | "WDFN" | "UDFN" | "TDFN", _) => {
            leadless(&ask, first, false)
        }
        _ if first.ends_with("BGA") || first == "WLCSP" => grid(&ask, first, true),
        ("LGA", _) if words.contains(&"BORDER") => leadless(&ask, first, true),
        ("LGA", _) => grid(&ask, first, false),
        _ => Err(unknown(&spec.name)),
    }?;
    if let Some(h) = ask.positive("height_mm", spec.height_mm)? {
        p.footprint.body_height = Some(mm(h));
    } else if first != "SHIELD" {
        p.basis.push(format!(
            "body height {:.2} mm assumed; give height_mm from the datasheet",
            p.footprint.body_height.map_or(0.0, crate::geom::to_mm)
        ));
    }
    Ok(p)
}

fn unknown(name: &str) -> String {
    let list: Vec<String> = FAMILIES.iter().map(|(w, e)| format!("{w}: {e}")).collect();
    format!(
        "no generator for package {name:?}. Known names: {}. For anything else import the footprint from the KiCad library (import_kicad_part)",
        list.join("; ")
    )
}

fn plain(footprint: FootprintDef, basis: &[&str]) -> Package {
    Package {
        footprint,
        basis: basis.iter().map(|s| s.to_string()).collect(),
        exposed_pad: None,
        thermal_vias: None,
        fanout: None,
    }
}

/// Vias of 0.3 mm on a 1 mm grid, 0.35 mm inside the pad.
fn vias(pad: &str, x: f64, y: f64) -> Option<ThermalVias> {
    let along = |v: f64| {
        if v < 1.0 {
            0
        } else {
            ((v - 0.7) / 1.0).floor() as usize + 1
        }
    };
    let (columns, rows) = (along(x), along(y));
    (columns > 0 && rows > 0).then(|| ThermalVias {
        pad: pad.into(),
        columns,
        rows,
        pitch_mm: 1.0,
        drill_mm: 0.3,
        diameter_mm: 0.5,
    })
}

// ---- two terminals

/// Body length, width, terminal length and height of a chip.
fn chip_body(code: &str) -> Option<(f64, f64, f64, f64)> {
    Some(match code {
        "0201" => (0.6, 0.3, 0.15, 0.33),
        "0402" => (1.0, 0.5, 0.25, 0.55),
        "0603" => (1.6, 0.8, 0.35, 0.9),
        "0805" => (2.0, 1.25, 0.45, 1.35),
        "1206" => (3.2, 1.6, 0.5, 1.7),
        "1210" => (3.2, 2.5, 0.5, 2.6),
        "1812" => (4.5, 3.2, 0.6, 2.6),
        "2010" => (5.0, 2.5, 0.6, 0.7),
        "2512" => (6.3, 3.2, 0.6, 0.7),
        _ => return None,
    })
}

/// Two equal pads reaching `outer` from the centre and starting at `inner`.
fn ends(outer: f64, inner: f64, h: f64) -> Vec<PadDef> {
    let (at, w) = ((outer + inner) / 2.0, outer - inner);
    vec![pad(1, -at, 0.0, w, h), pad(2, at, 0.0, w, h)]
}

fn chip(code: &str) -> Result<Package, String> {
    let (l, w, t, height) = chip_body(code).ok_or_else(|| unknown(code))?;
    // Toe, heel and side fillet shrink with the body.
    let (toe, heel, side) = match code {
        "0201" => (0.25, 0.05, 0.05),
        "0402" => (0.3, 0.05, 0.05),
        _ => (0.4, 0.15, 0.075),
    };
    let pads = ends(l / 2.0 + toe, l / 2.0 - t - heel, w + 2.0 * side);
    Ok(plain(
        finish(format!("CHIP_{code}"), pads, (l, w), height),
        &["EIA chip size; fillets after IPC-7351 nominal density; height is the tallest common part of this size"],
    ))
}

fn moulded(code: &str) -> Result<Package, String> {
    let (l, w, t, tw, height) = match code {
        "3216" => (3.2, 1.6, 0.8, 1.2, 1.8),
        "3528" => (3.5, 2.8, 0.8, 2.2, 2.1),
        "6032" => (6.0, 3.2, 1.3, 2.2, 2.8),
        "7343" => (7.3, 4.3, 1.3, 2.4, 3.1),
        _ => return Err(unknown(&format!("EIA-{code}"))),
    };
    let pads = ends(l / 2.0 + 0.5, l / 2.0 - t - 0.3, tw + 0.2);
    Ok(plain(
        finish(format!("CP_EIA-{code}"), pads, (l, w), height),
        &["EIA moulded case; pad 1 is the positive end (the bar on the case)"],
    ))
}

fn diode(first: &str, second: &str) -> Result<Package, String> {
    // name, body with leads, body width, pad outer, inner, height of the pad, body height
    let (name, l, w, outer, inner, h, height) = match (first, second) {
        ("SMA", _) | ("DO", "214AC") => ("D_SMA", 5.2, 2.6, 3.15, 0.95, 1.8, 2.3),
        ("SMB", _) | ("DO", "214AA") => ("D_SMB", 5.4, 3.6, 3.4, 0.95, 2.3, 2.4),
        ("SMC", _) | ("DO", "214AB") => ("D_SMC", 7.9, 5.9, 4.65, 2.15, 3.3, 2.4),
        ("SOD", "123") => ("D_SOD-123", 3.7, 1.6, 2.1, 1.2, 1.2, 1.2),
        ("SOD", "323") => ("D_SOD-323", 2.5, 1.25, 1.45, 0.75, 0.6, 1.0),
        ("SOD", "523") => ("D_SOD-523", 1.6, 0.8, 1.05, 0.5, 0.6, 0.65),
        _ => return Err(unknown(&format!("{first}-{second}"))),
    };
    Ok(plain(
        finish(name.into(), ends(outer, inner, h), (l, w), height),
        &["pad 1 is the cathode (the band)"],
    ))
}

fn inductor(ask: &Ask) -> Result<Package, String> {
    let (x, y) = ask.body(None)?;
    let len = 0.3 * x + 0.2;
    let pads = ends(x / 2.0 + 0.2, x / 2.0 + 0.2 - len, 0.9 * y);
    Ok(plain(
        finish(format!("L_{x}x{y}mm"), pads, (x, y), 0.6 * x),
        &["calculated for terminals 0.3 of the body long and 0.9 wide; series differ, compare with the land pattern of the chosen one"],
    ))
}

fn can(ask: &Ask) -> Result<Package, String> {
    let (d, h) = ask.body(None)?;
    // Gap, pad length and width by case diameter.
    let (gap, len, width) = match d {
        d if d <= 4.1 => (1.0, 2.6, 1.6),
        d if d <= 5.1 => (1.4, 3.0, 1.6),
        d if d <= 6.6 => (1.9, 3.5, 1.6),
        d if d <= 8.1 => (3.1, 4.2, 2.2),
        d if d <= 10.1 => (4.5, 4.4, 2.2),
        _ => {
            return Err(format!(
                "no land known for a {d} mm can; give a chip or import the footprint"
            ))
        }
    };
    let pads = ends(gap / 2.0 + len, gap / 2.0, width);
    let base = d + 0.3;
    Ok(plain(
        finish(format!("CP_SMD_D{d}x{h}mm"), pads, (base, base), h),
        &["vertical chip-type aluminium can (electrolytic or polymer); pad 1 is the positive end; lands by diameter as most makers recommend them"],
    ))
}

fn radial(ask: &Ask) -> Result<Package, String> {
    let d = ask
        .number(2)
        .ok_or_else(|| ask.missing("the diameter", "CAP-RADIAL-10"))?;
    let usual = match d {
        d if d <= 5.0 => 2.0,
        d if d <= 6.3 => 2.5,
        d if d <= 8.0 => 3.5,
        d if d <= 13.0 => 5.0,
        _ => 7.5,
    };
    let pitch = ask.pitch(Some(usual))?;
    let drill: f64 = if d <= 8.0 { 0.8 } else { 1.0 };
    let size = (drill + 1.0).min(pitch - 0.5);
    if size < drill + 0.5 {
        return Err(format!("{pitch} mm is too close for {drill} mm holes"));
    }
    let pads = vec![
        hole(1, -pitch / 2.0, 0.0, (size, size), drill, true),
        hole(2, pitch / 2.0, 0.0, (size, size), drill, false),
    ];
    Ok(plain(
        finish(format!("CP_Radial_D{d}mm_P{pitch}mm"), pads, (d, d), 1.25 * d.max(8.0)),
        &["pad 1 (square) is positive; lead spacing is the usual one for the diameter unless given"],
    ))
}

fn crystal(code: &str) -> Result<Package, String> {
    if code == "3215" {
        let pads = ends(1.75, 0.75, 1.8);
        return Ok(plain(
            finish("Crystal_SMD_3215-2Pin".into(), pads, (3.2, 1.5), 0.9),
            &["two-terminal 32.768 kHz case"],
        ));
    }
    // Body, pad centre, pad size, height.
    let (body, x, y, w, h, height) = match code {
        "2016" => ((2.0, 1.6), 0.7, 0.55, 0.9, 0.8, 0.5),
        "2520" => ((2.5, 2.0), 0.875, 0.7, 1.1, 0.95, 0.6),
        "3225" => ((3.2, 2.5), 1.1, 0.8, 1.4, 1.2, 0.8),
        "5032" => ((5.0, 3.2), 1.85, 1.15, 1.9, 1.3, 1.1),
        _ => return Err(unknown(&format!("XTAL-{code}"))),
    };
    let pads = vec![
        pad(1, -x, -y, w, h),
        pad(2, x, -y, w, h),
        pad(3, x, y, w, h),
        pad(4, -x, y, w, h),
    ];
    Ok(plain(
        finish(format!("Crystal_SMD_{code}-4Pin"), pads, body, height),
        &["pads count counter-clockwise from the lower left; on most parts 1 and 3 are the crystal and 2 and 4 the case: check the chosen part"],
    ))
}

/// A shield can: a land around the outside, parts inside. The room under the lid is only as high
/// as the caller says; without `C` or `OPEN` it stays unknown and nothing inside passes DRC-007.
fn shield(ask: &Ask) -> Result<Package, String> {
    let (x, y) = ask.body(None)?;
    let word = |letter: char| {
        let mut words = ask.name.words.iter().skip(1);
        words.find_map(|w| w.strip_prefix(letter)?.parse::<f64>().ok())
    };
    let wall = ask.positive("W", word('W'))?;
    let wall = wall.ok_or_else(|| ask.missing("the width of the wall land", "W1 in the name"))?;
    let height = ask.positive("H", ask.spec.height_mm.or(word('H')))?;
    let height = height.ok_or_else(|| ask.missing("the height", "height_mm, or H6 in the name"))?;
    let clear = ask.positive("C", word('C'))?;
    let open_top = ask.name.words.iter().any(|w| w == "OPEN");
    let inner = (x / 2.0 - wall - EXCESS, y / 2.0 - wall - EXCESS);
    if inner.0 <= 0.0 || inner.1 <= 0.0 {
        return Err(format!("{}: the walls leave no room inside", ask.spec.name));
    }
    // The side lands end a little before the corners, which the long ones cover.
    let (side, gap) = (y - 2.0 * wall, 0.3);
    let pads = vec![
        pad(1, 0.0, (y - wall) / 2.0, x, wall),
        pad(2, -(x - wall) / 2.0, 0.0, wall, side - 2.0 * gap),
        pad(3, 0.0, -(y - wall) / 2.0, x, wall),
        pad(4, (x - wall) / 2.0, 0.0, wall, side - 2.0 * gap),
    ];
    let mut f = finish(format!("Shield_{x}x{y}mm"), pads, (x, y), height);
    let room = Point::mm(round(inner.0), round(inner.1));
    f.courtyard = vec![CourtyardRegion {
        outline: CourtyardLoop::rect(f.courtyard_box()),
        holes: vec![CourtyardLoop::rect(Rect::centered(
            Point::new(0, 0),
            2 * room.x,
            2 * room.y,
        ))],
    }];
    f.body_cavity = Some(BodyCavity {
        clear_height: clear.map(mm),
        open_top,
        ..Default::default()
    });
    let mut out = plain(
        f,
        &["continuous land around the frame, pads 1 to 4; map one pin to all four"],
    );
    if clear.is_none() && !open_top {
        out.basis.push(
            "clear height inside not given: whether a part fits under the lid stays UNKNOWN; add C5.8 (or OPEN) to the name"
                .into(),
        );
    }
    Ok(out)
}

/// Two current lands with a separate sense land on each end.
fn shunt4(code: &str) -> Result<Package, String> {
    let Some((l, w, t, _)) = chip_body(code).filter(|b| b.1 >= 1.6) else {
        return Err("a four-terminal shunt land needs a 1206 or larger body".into());
    };
    let (outer, inner) = (l / 2.0 + 0.6, l / 2.0 - 1.6 * t);
    let (at, len) = ((outer + inner) / 2.0, outer - inner);
    let (gap, sense) = (0.3, 0.4);
    let force = w - sense - gap + 0.15;
    let bottom = -(w + 0.15) / 2.0;
    let force_y = bottom + force / 2.0;
    let sense_y = bottom + force + gap + sense / 2.0;
    let pads = vec![
        pad(1, -at, force_y, len, force),
        pad(2, at, force_y, len, force),
        pad(3, at, sense_y, len, sense),
        pad(4, -at, sense_y, len, sense),
    ];
    Ok(plain(
        finish(format!("R_Shunt_{code}_4T"), pads, (l, w), 1.0),
        &["land for an ordinary two-terminal metal shunt with each end split: 1 and 2 carry the current, 4 (at 1) and 3 (at 2) are the sense taps; it is not the land of a shunt with four terminals of its own"],
    ))
}

// ---- small and power transistors

fn sot23(ask: &Ask) -> Result<Package, String> {
    let n = ask.pins(2).unwrap_or(3);
    let thin = ask.name.words[0] == "TSOT";
    let height = if thin { 1.0 } else { 1.45 };
    let (name, pads) = match n {
        3 => (
            "SOT-23".to_string(),
            vec![
                pad(1, -1.1, 0.95, 1.3, 0.6),
                pad(2, -1.1, -0.95, 1.3, 0.6),
                pad(3, 1.1, 0.0, 1.3, 0.6),
            ],
        ),
        5 | 6 => {
            let mut pads = dual(3, 0.95, 1.1, 1.1, 0.6);
            if n == 5 {
                // Lead 5 stands where lead 6 of the six-lead version does.
                pads.remove(4);
                pads[4].number = "5".into();
            }
            (format!("{}-23-{n}", ask.name.words[0]), pads)
        }
        _ => return Err(format!("SOT-23 has 3, 5 or 6 leads, not {n}")),
    };
    Ok(plain(
        finish(name, pads, (1.6, 2.9), height),
        &["JEDEC MO-178 / TO-236"],
    ))
}

fn sc70(ask: &Ask) -> Result<Package, String> {
    let n = match ask.name.words[1].as_str() {
        "323" => 3,
        "353" => 5,
        "363" => 6,
        _ => ask.pins(2).unwrap_or(3),
    };
    let (name, pads) = match n {
        3 => (
            "SOT-323_SC-70",
            vec![
                pad(1, -0.9, 0.65, 0.95, 0.45),
                pad(2, -0.9, -0.65, 0.95, 0.45),
                pad(3, 0.9, 0.0, 0.95, 0.45),
            ],
        ),
        5 | 6 => {
            let mut pads = dual(3, 0.65, 0.9, 0.95, 0.4);
            if n == 5 {
                pads.remove(4);
                pads[4].number = "5".into();
            }
            (
                if n == 5 {
                    "SOT-353_SC-70-5"
                } else {
                    "SOT-363_SC-70-6"
                },
                pads,
            )
        }
        _ => return Err(format!("SC-70 has 3, 5 or 6 leads, not {n}")),
    };
    Ok(plain(
        finish(name.into(), pads, (1.25, 2.0), 1.0),
        &["JEDEC MO-203 / EIAJ SC-70"],
    ))
}

fn sot223() -> Package {
    let pads = vec![
        pad(1, -2.3, -3.15, 1.0, 2.0),
        pad(2, 0.0, -3.15, 1.0, 2.0),
        pad(3, 2.3, -3.15, 1.0, 2.0),
        pad(4, 0.0, 3.15, 3.3, 2.0),
    ];
    plain(
        finish("SOT-223".into(), pads, (6.5, 3.5), 1.8),
        &["JEDEC TO-261 AA; pad 4 is the tab, usually joined to lead 2"],
    )
}

fn sot89() -> Package {
    let pads = vec![
        pad(1, -1.95, 1.5, 1.3, 0.9),
        pad(2, -1.95, 0.0, 1.3, 0.9),
        pad(3, -1.95, -1.5, 1.3, 0.9),
        pad(4, 0.45, 0.0, 3.1, 1.7),
    ];
    let mut p = plain(
        finish("SOT-89-3".into(), pads, (4.2, 4.5), 1.5),
        &["JEDEC TO-243; pad 4 is the tab, inside the part one piece with lead 2: put both on one pin"],
    );
    p.thermal_vias = vias("4", 3.1, 1.7);
    p
}

fn tab(mut p: Package, number: &str, x: f64, y: f64) -> Package {
    p.thermal_vias = vias(number, x, y);
    p
}

fn dpak() -> Package {
    let pads = vec![
        pad(1, -5.0, 2.28, 2.2, 1.2),
        pad(2, 1.25, 0.0, 6.4, 5.8),
        pad(3, -5.0, -2.28, 2.2, 1.2),
    ];
    let p = plain(
        finish("TO-252-2_DPAK".into(), pads, (9.9, 6.6), 2.3),
        &["JEDEC TO-252 AA; pad 2 is the tab and stands for the cut middle lead"],
    );
    tab(p, "2", 6.4, 5.8)
}

fn d2pak(leads: usize) -> Package {
    let big = (9.4, 10.8);
    let (name, pads, number) = if leads == 7 {
        let mut pads: Vec<PadDef> = (0..7)
            .map(|i| pad(i + 1, -7.65, 3.81 - 1.27 * i as f64, 4.6, 0.8))
            .collect();
        pads.push(pad(8, 1.5, 0.0, big.0, big.1));
        ("TO-263-7_D2PAK", pads, "8")
    } else {
        let pads = vec![
            pad(1, -7.65, 2.54, 4.6, 1.1),
            pad(2, 1.5, 0.0, big.0, big.1),
            pad(3, -7.65, -2.54, 4.6, 1.1),
        ];
        ("TO-263-2_D2PAK", pads, "2")
    };
    let basis = if leads == 7 {
        "JEDEC TO-263 CB; pad 8 is the tab; the middle lead 4 is cut or joined to the tab on most parts"
    } else {
        "JEDEC TO-263 AB; pad 2 is the tab and stands for the cut middle lead"
    };
    let p = plain(finish(name.into(), pads, (15.5, 10.3), 4.6), &[basis]);
    tab(p, number, big.0, big.1)
}

fn to220(leads: usize) -> Package {
    let pitch = if leads == 2 { 5.08 } else { 2.54 };
    let pads = (0..leads)
        .map(|i| {
            let x = pitch * (i as f64 - (leads - 1) as f64 / 2.0);
            hole(i + 1, x, 0.0, (1.9, 2.4), 1.1, i == 0)
        })
        .collect();
    plain(
        finish(format!("TO-220-{leads}_Vertical"), pads, (10.2, 6.8), 20.0),
        &["standing part, leads 1 to 3 from left to right seen from the front; the tab is behind the leads; the courtyard covers the body on either side, so the heatsink must be added"],
    )
}

fn to247() -> Package {
    let pads = (0..3)
        .map(|i| hole(i + 1, 5.45 * (i as f64 - 1.0), 0.0, (2.5, 4.5), 1.5, i == 0))
        .collect();
    plain(
        finish("TO-247-3_Vertical".into(), pads, (15.9, 5.2), 25.0),
        &["standing part, leads 1 to 3 from left to right seen from the front; the heatsink is not in the courtyard"],
    )
}

/// 5 x 6 mm or 3.3 x 3.3 mm power package: source on 1 to 3, gate on 4, one drain land.
fn power_son(large: bool) -> Package {
    let (name, pitch, lead, drain, body) = if large {
        (
            "TDSON-8_5x6mm",
            1.27,
            (-2.9, 0.85, 0.5),
            (1.05, 4.55, 4.4),
            (6.0, 5.0),
        )
    } else {
        (
            "TSDSON-8_3.3x3.3mm",
            0.65,
            (-1.5, 0.7, 0.4),
            (0.6, 2.5, 2.35),
            (3.3, 3.3),
        )
    };
    let mut pads: Vec<PadDef> = (0..4)
        .map(|i| pad(i + 1, lead.0, pitch * (1.5 - i as f64), lead.1, lead.2))
        .collect();
    pads.push(pad(5, drain.0, 0.0, drain.1, drain.2));
    let p = plain(
        finish(name.into(), pads, body, 1.0),
        &["pads 1 to 4 are the leads on one side, pad 5 is the drain land that also takes leads 5 to 8; makers' drawings differ (PQFN, PowerPAK, SuperSO8, SON), compare the chosen one"],
    );
    tab(p, "5", drain.1, drain.2)
}

fn lfpak56() -> Package {
    let mut pads: Vec<PadDef> = (0..4)
        .map(|i| pad(i + 1, -2.7, 1.27 * (1.5 - i as f64), 1.15, 0.7))
        .collect();
    pads.push(pad(5, 1.25, 0.0, 4.4, 4.2));
    let p = plain(
        finish("LFPAK56".into(), pads, (6.2, 5.1), 1.1),
        &["SOT669 outline; leads 1 to 3 are the source, 4 the gate, pad 5 the drain tab"],
    );
    tab(p, "5", 4.4, 4.2)
}

// ---- rows of leads

/// Two rows of `rows` leads: pad 1 at the upper left, down, then up the right side.
fn dual(rows: usize, pitch: f64, centre: f64, len: f64, width: f64) -> Vec<PadDef> {
    let top = pitch * (rows - 1) as f64 / 2.0;
    (0..2 * rows)
        .map(|i| {
            let (x, y) = if i < rows {
                (-centre, top - pitch * i as f64)
            } else {
                (centre, -top + pitch * (i - rows) as f64)
            };
            pad(i + 1, x, y, len, width)
        })
        .collect()
}

/// Four rows, pad 1 at the top of the left side, counter-clockwise. `at` holds the row distance
/// of the left/right and of the top/bottom rows, `n` their lead counts.
fn quad(n: (usize, usize), pitch: f64, at: (f64, f64), len: f64, width: f64) -> Vec<PadDef> {
    let mut pads = vec![];
    for (side, count) in [n.0, n.1, n.0, n.1].into_iter().enumerate() {
        for i in 0..count {
            let along = pitch * ((count as f64 - 1.0) / 2.0 - i as f64);
            let number = pads.len() + 1;
            pads.push(match side {
                0 => pad(number, -at.0, along, len, width),
                1 => pad(number, -along, -at.1, width, len),
                2 => pad(number, at.0, -along, len, width),
                _ => pad(number, along, at.1, width, len),
            });
        }
    }
    pads
}

/// Pad width for a lead pitch.
fn lead_width(pitch: f64) -> f64 {
    match pitch {
        p if p >= 1.2 => 0.6,
        p if p >= 0.79 => 0.45,
        p if p >= 0.64 => 0.4,
        p if p >= 0.49 => 0.3,
        p => 0.5 * p,
    }
}

/// Adds the exposed pad, number after the last lead, and its via pattern.
fn expose(p: &mut Package, ep: (f64, f64), number: usize, room: (f64, f64)) -> Result<(), String> {
    if ep.0 > room.0 + 1e-6 || ep.1 > room.1 + 1e-6 {
        return Err(format!(
            "an exposed pad of {} x {} mm leaves less than 0.2 mm to the leads; there is room for {:.2} x {:.2} mm: check the dimensions (body, exposed pad)",
            ep.0, ep.1, room.0, room.1
        ));
    }
    let number = number.to_string();
    p.footprint.pads.push(pad(&number, 0.0, 0.0, ep.0, ep.1));
    p.thermal_vias = vias(&number, ep.0, ep.1);
    p.exposed_pad = Some(number);
    p.basis.push(
        "the stencil opening of the exposed pad is the whole pad; split it to 50 to 80 % coverage in production"
            .into(),
    );
    Ok(())
}

fn ep_name(ep: Option<(f64, f64)>) -> (&'static str, String) {
    match ep {
        Some((x, y)) => ("-1EP", format!("_EP{x}x{y}mm")),
        None => ("", String::new()),
    }
}

fn gull_dual(ask: &Ask, family: &str) -> Result<Package, String> {
    let n = ask.pins(1)?;
    if n % 2 != 0 {
        return Err(format!("{family} has an even number of leads, not {n}"));
    }
    let wide = ask.name.words.get(1).is_some_and(|w| w.ends_with('W'));
    let rows = n / 2;
    // Pitch, body width, lead span, soldered lead length, height.
    let (pitch, across, span, foot, height) = match family {
        "SOIC" | "SO" | "SOP" | "HSOIC" if wide => (1.27, 7.5, 10.3, 0.84, 2.65),
        "SOIC" | "SO" | "SOP" | "HSOIC" => (1.27, 3.9, 6.0, 0.84, 1.75),
        "SSOP" => (0.65, 5.3, 7.8, 0.75, 2.0),
        "TSSOP" | "HTSSOP" => (0.65, 4.4, 6.4, 0.6, 1.2),
        "TSOP" => (0.8, 10.16, 11.76, 0.5, 1.2),
        _ => (if n > 8 { 0.5 } else { 0.65 }, 3.0, 4.9, 0.6, 1.1),
    };
    let pitch = ask.pitch(Some(pitch))?;
    // The usual body length: SOIC-8 is 4.9 mm, TSSOP-20 6.5 mm.
    let length = match family {
        "MSOP" | "VSSOP" | "HMSOP" | "HVSSOP" => 3.0,
        "TSSOP" | "HTSSOP" => pitch * rows as f64,
        "SSOP" => pitch * rows as f64 + 0.7,
        _ => match n {
            8 => 4.9,
            14 => 8.65,
            16 if !wide => 9.9,
            _ => pitch * rows as f64 + 0.1,
        },
    };
    let (bx, by) = ask.body(Some((across, round(length))))?;
    let span = match ask.positive("span_mm", ask.spec.span_mm)? {
        Some(s) => s,
        // A body given in the name moves the leads with it.
        None => bx + (span - across),
    };
    let foot = ask
        .positive("lead_length_mm", ask.spec.lead_length_mm)?
        .unwrap_or(foot);
    let (outer, inner) = (span / 2.0 + 0.45, span / 2.0 - foot - 0.45);
    if inner <= 0.2 {
        return Err(format!(
            "a lead span of {span} mm leaves no room between the rows"
        ));
    }
    let ep = ask.exposed()?;
    if ep.is_none() && family.starts_with('H') {
        return Err(ask.missing(
            "the exposed pad",
            "ep_x_mm and ep_y_mm, or EP2.5x3 in the name",
        ));
    }
    let width = lead_width(pitch);
    let pads = dual(rows, pitch, (outer + inner) / 2.0, outer - inner, width);
    let (tag, tail) = ep_name(ep);
    let name = format!("{family}-{n}{tag}_{bx}x{by}mm_P{pitch}mm{tail}");
    let mut p = plain(
        finish(name, pads, (span, by), height),
        &["gull-wing leads, toe and heel 0.45 mm beyond the nominal foot (IPC-7351 nominal density with lead tolerance)"],
    );
    p.basis.push(format!(
        "lead span {span:.2} mm, foot {foot:.2} mm, body {bx} x {by} mm: compare with the drawing"
    ));
    if let Some(ep) = ep {
        expose(&mut p, ep, n + 1, (2.0 * inner - 0.4, by + 1.0))?;
    }
    Ok(p)
}

fn gull_quad(ask: &Ask, family: &str) -> Result<Package, String> {
    let n = ask.pins(1)?;
    if n % 4 != 0 {
        return Err(format!("{family} has a multiple of four leads, not {n}"));
    }
    let (bx, by) = ask.body(None)?;
    let pitch = ask.pitch(None)?;
    let foot = ask
        .positive("lead_length_mm", ask.spec.lead_length_mm)?
        .unwrap_or(0.6);
    // The leads of LQFP and TQFP end 1 mm outside the body.
    let extra = match ask.positive("span_mm", ask.spec.span_mm)? {
        Some(s) => s - bx,
        None => 2.0,
    };
    let row = |body: f64| (body + extra) / 2.0;
    let len = foot + 0.9;
    let centre = |body: f64| row(body) + 0.45 - len / 2.0;
    let reach = pitch * (n / 4 - 1) as f64 / 2.0 + lead_width(pitch) / 2.0;
    if reach + 0.2 > centre(bx.min(by)) - len / 2.0 {
        return Err(format!(
            "{} leads at {pitch} mm do not fit on a side of {} mm",
            n / 4,
            bx.min(by)
        ));
    }
    let ep = ask.exposed()?;
    if ep.is_none() && family.starts_with('H') {
        return Err(ask.missing(
            "the exposed pad",
            "ep_x_mm and ep_y_mm, or EP5x5 in the name",
        ));
    }
    let side = (n / 4, n / 4);
    let pads = quad(
        side,
        pitch,
        (centre(bx), centre(by)),
        len,
        lead_width(pitch),
    );
    let (tag, tail) = ep_name(ep);
    let name = format!("{family}-{n}{tag}_{bx}x{by}mm_P{pitch}mm{tail}");
    let mut p = plain(
        finish(name, pads, (bx + extra, by + extra), 1.6),
        &["JEDEC MS-026: leads end 1 mm outside the body unless span_mm is given; toe and heel 0.45 mm beyond the 0.6 mm foot"],
    );
    if let Some(ep) = ep {
        let room = |body: f64| 2.0 * (centre(body) - len / 2.0) - 0.4;
        expose(&mut p, ep, n + 1, (room(bx), room(by)))?;
    }
    Ok(p)
}

fn leadless(ask: &Ask, family: &str, four: bool) -> Result<Package, String> {
    let n = ask.pins(1)?;
    // Leads on the left (and right) and on the bottom (and top) side.
    let side = match (four, ask.spec.rows, ask.spec.columns) {
        (true, Some(r), Some(c)) => (r, c),
        (true, ..) => (n / 4, n / 4),
        _ => (n / 2, 0),
    };
    if 2 * (side.0 + side.1) != n || side.0 == 0 {
        return Err(format!(
            "{family} with {n} leads: give rows (leads on the left side) and columns (leads on the bottom side); twice their sum must be {n}"
        ));
    }
    let (bx, by) = ask.body(None)?;
    let pitch = ask.pitch(None)?;
    let lead = ask
        .positive("lead_length_mm", ask.spec.lead_length_mm)?
        .unwrap_or(0.4);
    let len = lead + 0.4;
    let width = match pitch {
        p if p >= 1.2 => 0.5,
        p if p >= 0.64 => 0.35,
        p if p >= 0.49 => 0.25,
        p => 0.5 * p,
    };
    let centre = |body: f64| body / 2.0 + 0.35 - len / 2.0;
    let reach = |count: usize| pitch * count.saturating_sub(1) as f64 / 2.0 + width / 2.0;
    // Neighbouring pads at a corner stay clear of each other: one row must end before the other
    // begins, seen along either axis.
    let inner = |body: f64| centre(body) - len / 2.0;
    let fits = if side.1 == 0 {
        reach(side.0) <= by / 2.0 + 1e-6
    } else {
        let gap = (inner(bx) - reach(side.1)).max(inner(by) - reach(side.0));
        let inside = reach(side.0) <= by / 2.0 && reach(side.1) <= bx / 2.0;
        inside && gap >= 0.1 - 1e-6
    };
    if !fits {
        return Err(format!(
            "{} leads at {pitch} mm do not fit on a side of a {bx} x {by} mm body with leads of {lead} mm; check pitch, body and lead_length_mm",
            side.0.max(side.1)
        ));
    }
    let ep = ask.exposed()?;
    let none = family == "LGA" || ask.name.words.iter().any(|w| w == "NOEP");
    if ep.is_none() && !none {
        return Err(ask.missing(
            "the exposed pad",
            "ep_x_mm and ep_y_mm, or EP3.45x3.45 in the name (NoEP when the drawing shows none)",
        ));
    }
    let pads = if four {
        quad(side, pitch, (centre(bx), centre(by)), len, width)
    } else {
        dual(n / 2, pitch, centre(bx), len, width)
    };
    let (tag, tail) = ep_name(ep);
    let tail = if none { "_NoEP".to_string() } else { tail };
    let name = format!("{family}-{n}{tag}_{bx}x{by}mm_P{pitch}mm{tail}");
    let mut p = plain(
        finish(name, pads, (bx, by), if four { 0.9 } else { 0.8 }),
        &["leadless: pads reach 0.35 mm outside the body for a visible fillet and 0.05 mm under the lead's inner end"],
    );
    p.basis
        .push(format!("lead length {lead} mm: compare with the drawing"));
    if let Some(ep) = ep {
        let room = |body: f64| 2.0 * (centre(body) - len / 2.0) - 0.4;
        let y = if four { room(by) } else { by };
        expose(&mut p, ep, n + 1, (room(bx), y))?;
    }
    Ok(p)
}

// ---- grids

fn row_name(mut i: usize) -> String {
    let n = BALL_ROWS.len();
    let mut out = String::new();
    loop {
        out.insert(0, char::from(BALL_ROWS.as_bytes()[i % n]));
        if i < n {
            return out;
        }
        i = i / n - 1;
    }
}

/// `C3` as (row, column), both from 0.
fn ball(name: &str) -> Option<(usize, usize)> {
    let digits = name.trim_start_matches(|c: char| c.is_ascii_uppercase());
    let letters = &name[..name.len() - digits.len()];
    let column: usize = digits.parse().ok()?;
    let row = (0..500).find(|i| row_name(*i) == letters)?;
    Some((row, column.checked_sub(1)?))
}

fn omitted(list: &[String]) -> Result<BTreeSet<(usize, usize)>, String> {
    let mut out = BTreeSet::new();
    for item in list {
        let upper = item.trim().to_uppercase();
        let (a, b) = upper.split_once(':').unwrap_or((&upper, &upper));
        let (Some(a), Some(b)) = (ball(a.trim()), ball(b.trim())) else {
            return Err(format!(
                "omit: {item:?} is not a ball like C3 or a block like C3:F6"
            ));
        };
        for row in a.0.min(b.0)..=a.0.max(b.0) {
            out.extend((a.1.min(b.1)..=a.1.max(b.1)).map(|column| (row, column)));
        }
    }
    Ok(out)
}

fn grid(ask: &Ask, family: &str, balls: bool) -> Result<Package, String> {
    let stated = ask.pins(1).ok();
    let pitch = ask.pitch(None)?;
    let square = stated.map(|n| (n as f64).sqrt().round() as usize);
    let full = square.filter(|s| Some(s * s) == stated);
    let rows = ask.spec.rows.or(full);
    let columns = ask.spec.columns.or(full);
    let (Some(rows), Some(columns)) = (rows, columns) else {
        return Err(ask.missing(
            "the ball matrix",
            "rows and columns, and in omit the positions without a ball",
        ));
    };
    if rows == 0 || columns == 0 || rows * columns > 4000 {
        return Err(format!("a grid of {rows} x {columns} is not a package"));
    }
    let body = ask.body(Some((
        round(pitch * columns as f64 + 0.2),
        round(pitch * rows as f64 + 0.2),
    )))?;
    let size = match (ask.spec.pad_mm, ask.spec.ball_mm) {
        (Some(p), _) => p,
        // A non-solder-mask-defined land is 20 % smaller than the ball.
        (None, Some(b)) => round(0.8 * b),
        (None, None) if balls => match pitch {
            p if p >= 0.99 => 0.45,
            p if p >= 0.79 => 0.4,
            p if p >= 0.64 => 0.32,
            p => 0.5 * p,
        },
        (None, None) => return Err(ask.missing("the pad size", "pad_mm")),
    };
    if !(size > 0.0 && size < pitch) {
        return Err(format!("pads of {size} mm touch at a pitch of {pitch} mm"));
    }
    let without = omitted(&ask.spec.omit)?;
    let mut pads = vec![];
    for row in 0..rows {
        for column in 0..columns {
            if without.contains(&(row, column)) {
                continue;
            }
            let x = pitch * (column as f64 - (columns - 1) as f64 / 2.0);
            let y = pitch * ((rows - 1) as f64 / 2.0 - row as f64);
            let mut p = pad(format!("{}{}", row_name(row), column + 1), x, y, size, size);
            p.shape = if balls {
                PadShape::Circle
            } else {
                PadShape::Rect
            };
            pads.push(p);
        }
    }
    if let Some(n) = stated.filter(|n| *n != pads.len()) {
        return Err(format!(
            "{family}-{n} should have {n} positions, the {rows} x {columns} grid without the omitted ones has {}: correct rows, columns or omit",
            pads.len()
        ));
    }
    let count = pads.len();
    let name = format!("{family}-{count}_{}x{}mm_P{pitch}mm", body.0, body.1);
    let mut p = plain(
        finish(name, pads, body, 1.2),
        &["seen from above with A1 at the upper left (a datasheet's bottom view is the mirror image); rows skip I, O, Q, S, X and Z"],
    );
    let via = round(pitch * std::f64::consts::SQRT_2 - size - 0.2);
    let channel = pitch - size;
    p.fanout = Some(Fanout {
        pad_mm: size,
        dogbone_via_mm: via,
        // 0.2 mm holes with a 0.1 mm ring.
        escape: if via >= 0.4 { "dogbone" } else { "via_in_pad" },
        tracks_between_pads: ((channel - 0.1) / 0.2 + 1e-6).floor().max(0.0) as usize,
    });
    p.basis.push(format!(
        "pads of {size} mm for a pitch of {pitch} mm, not solder-mask defined"
    ));
    Ok(p)
}

// ---- through-hole

fn dip(ask: &Ask) -> Result<Package, String> {
    let n = ask.pins(1)?;
    if n % 2 != 0 || n < 4 {
        return Err(format!("a DIP has an even number of leads, not {n}"));
    }
    let row = if n > 22 { 15.24 } else { 7.62 };
    let row = ask.positive("span_mm", ask.spec.span_mm)?.unwrap_or(row);
    let mut pads = dual(n / 2, 2.54, row / 2.0, 2.4, 1.6);
    for (i, p) in pads.iter_mut().enumerate() {
        p.kind = PadKind::Tht;
        p.drill = Some(mm(0.8));
        p.shape = if i == 0 {
            PadShape::Rect
        } else {
            PadShape::Oval
        };
    }
    let body = (row, 1.27 * n as f64);
    Ok(plain(
        finish(format!("DIP-{n}_W{row}mm"), pads, body, 4.5),
        &["2.54 mm pitch, 7.62 mm between the rows up to 22 leads and 15.24 mm above; give span_mm for another"],
    ))
}

// ---- connectors and mechanical

fn header(ask: &Ask) -> Result<Package, String> {
    let (rows, n) = ask.grid()?;
    if rows > 2 {
        return Err("a header has one or two rows".into());
    }
    let pitch = ask.pitch(Some(2.54))?;
    let (drill, size) = match pitch {
        p if p >= 2.5 => (1.0, 1.7),
        p if p >= 1.9 => (0.8, 1.35),
        p if p >= 1.2 => (0.65, 1.0),
        p => return Err(format!("no through-hole header at {p} mm")),
    };
    let top = pitch * (n - 1) as f64 / 2.0;
    let mut pads = vec![];
    for i in 0..n {
        for row in 0..rows {
            let x = pitch * (row as f64 - (rows - 1) as f64 / 2.0);
            let number = i * rows + row + 1;
            let y = top - pitch * i as f64;
            pads.push(hole(number, x, y, (size, size), drill, number == 1));
        }
    }
    let body = (pitch * rows as f64, pitch * n as f64);
    let mut p = plain(
        finish(
            format!("PinHeader_{rows}x{n:02}_P{pitch}mm"),
            pads,
            body,
            3.3 * pitch.max(1.9),
        ),
        &["square posts; pad 1 is square at the top left, and two-row headers count 1 2 / 3 4"],
    );
    if (size - drill) / 2.0 < 0.25 {
        p.basis.push(format!(
            "the ring is {:.3} mm, below the 0.25 mm of EAK's default fabrication profile: check the fabricator's limit",
            (size - drill) / 2.0
        ));
    }
    Ok(p)
}

fn terminal(ask: &Ask) -> Result<Package, String> {
    let (rows, n) = ask.grid()?;
    if rows != 1 {
        return Err("a terminal block has one row".into());
    }
    let pitch = ask.pitch(None)?;
    let (drill, size): (f64, f64) = match pitch {
        p if p >= 9.0 => (1.8, 3.6),
        p if p >= 7.0 => (1.5, 3.0),
        p if p >= 4.9 => (1.3, 2.6),
        p if p >= 3.4 => (1.2, 2.2),
        p => return Err(format!("no terminal block at {p} mm")),
    };
    let drill = ask
        .positive("drill_mm", ask.spec.drill_mm)?
        .unwrap_or(drill);
    let size = ask
        .positive("pad_mm", ask.spec.pad_mm)?
        .unwrap_or(size.max(drill + 1.0));
    let (length, depth) = (pitch * n as f64, 1.7 * pitch);
    let depth = ask
        .positive("body_y_mm", ask.spec.body_y_mm)?
        .unwrap_or(depth.clamp(7.0, 16.0));
    let left = pitch * (n - 1) as f64 / 2.0;
    let pads = (0..n)
        .map(|i| {
            hole(
                i + 1,
                -left + pitch * i as f64,
                0.0,
                (size, size),
                drill,
                i == 0,
            )
        })
        .collect();
    let mut p = plain(
        finish(format!("TerminalBlock_1x{n:02}_P{pitch}mm"), pads, (length, depth), 1.6 * pitch.max(5.0)),
        &["pad 1 is square at the left with the wires entering at the bottom; the courtyard is centred on the pins, real bodies sit off centre: compare with the drawing"],
    );
    p.basis.push(format!(
        "{drill} mm holes assumed for the pin; the current rating is the part's, not the land's"
    ));
    Ok(p)
}

/// Clearance hole and lug or washer diameter of a metric screw.
fn screw(code: &str) -> Option<(f64, f64)> {
    Some(match code {
        "M2" => (2.2, 5.0),
        "M2.5" => (2.7, 6.0),
        "M3" => (3.2, 7.0),
        "M4" => (4.3, 9.0),
        "M5" => (5.3, 11.0),
        _ => return None,
    })
}

fn lug(code: &str) -> Result<Package, String> {
    let (drill, outer) = screw(code).ok_or_else(|| unknown(&format!("LUG-{code}")))?;
    let pads = vec![hole(1, 0.0, 0.0, (outer, outer), drill, false)];
    Ok(plain(
        finish(format!("Lug_{code}"), pads, (outer, outer), 6.0),
        &["plated bolt hole with copper for a ring lug; the current it carries depends on the lug, the bolt torque and the copper around it, so it has no rating"],
    ))
}

fn mounting_hole(code: &str) -> Result<Package, String> {
    let (drill, head) = screw(code).ok_or_else(|| unknown(&format!("HOLE-{code}")))?;
    let mut h = hole("MPH1", 0.0, 0.0, (drill, drill), drill, false);
    h.plated = false;
    Ok(plain(
        finish(format!("MountingHole_{code}"), vec![h], (head, head), 3.0),
        &["bare clearance hole; the courtyard is the screw head"],
    ))
}

fn round_pad(name: String, d: f64, mask: Option<f64>, body: f64) -> Result<Package, String> {
    if !(0.3..=20.0).contains(&d) {
        return Err(format!("a pad of {d} mm is not sensible"));
    }
    let mut p = pad(1, 0.0, 0.0, d, d);
    p.shape = PadShape::Circle;
    p.mask_expansion = mask.map(mm);
    // Bare copper: a stencil aperture shrunk to almost nothing.
    p.paste_expansion = Some(-mm(round(d / 2.0 - 0.01)).min(mm(1.0)));
    Ok(plain(finish(name, vec![p], (body, body), 0.1), &[]))
}

fn fiducial(d: f64) -> Result<Package, String> {
    let clear = (d / 2.0).min(1.0);
    let mut p = round_pad(format!("Fiducial_{d}mm"), d, Some(clear), 2.0 * d)?;
    p.basis
        .push("bare copper dot with a mask opening of twice its diameter, no paste".into());
    Ok(p)
}

fn test_pad(d: f64) -> Result<Package, String> {
    let mut p = round_pad(format!("TestPad_D{d}mm"), d, None, d)?;
    p.basis.push("copper pad for a probe, no paste".into());
    Ok(p)
}

fn pogo(ask: &Ask) -> Result<Package, String> {
    let (rows, n) = ask.grid()?;
    let pitch = ask.pitch(Some(2.54))?;
    let d = ask
        .positive("pad_mm", ask.spec.pad_mm)?
        .unwrap_or((0.6 * pitch).min(2.0));
    let mut pads = vec![];
    for i in 0..n {
        for row in 0..rows {
            let x = pitch * (row as f64 - (rows - 1) as f64 / 2.0);
            let y = pitch * ((n - 1) as f64 / 2.0 - i as f64);
            let mut p = pad(i * rows + row + 1, x, y, d, d);
            p.shape = PadShape::Circle;
            p.paste_expansion = Some(-mm(round(d / 2.0 - 0.01)).min(mm(1.0)));
            pads.push(p);
        }
    }
    let body = (pitch * rows as f64, pitch * n as f64);
    Ok(plain(
        finish(format!("PogoPads_{rows}x{n:02}_P{pitch}mm"), pads, body, 0.1),
        &["bare pads for spring contacts, no paste; ask for gold plating where they are touched often"],
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::to_mm;

    fn made(name: &str) -> Package {
        let spec = PackageSpec {
            name: name.into(),
            ..Default::default()
        };
        generate(&spec).unwrap_or_else(|e| panic!("{name}: {e}"))
    }

    fn at(p: &Package, number: &str) -> (f64, f64) {
        let pad = p.footprint.pads.iter().find(|x| x.number == number);
        let q = pad.unwrap_or_else(|| panic!("no pad {number}")).position;
        (to_mm(q.x), to_mm(q.y))
    }

    #[test]
    fn names_are_read_in_the_usual_spellings() {
        let p = parse("QFN-48-1EP_7x7mm_P0.5mm_EP5.6x5.6mm");
        assert_eq!(p.words, ["QFN", "48"]);
        assert_eq!((p.body, p.pitch), (Some((7.0, 7.0)), Some(0.5)));
        assert_eq!(p.ep, Some((5.6, 5.6)));
        assert_eq!(parse("header-2x05 p1.27").body, Some((2.0, 5.0)));
        assert_eq!(parse("SOIC-16W").words, ["SOIC", "16W"]);
    }

    /// The outer edges stay within 0.35 mm of the usual published lands of these packages.
    #[test]
    fn dimensions_are_the_usual_ones() {
        for (name, number, x, y) in [
            ("SOIC-8", "1", -2.475, 1.905),
            ("SOIC-16W", "9", 4.65, -4.445),
            ("TSSOP-20", "20", 2.86, 2.925),
            ("MSOP-10", "1", -2.1, 1.0),
            ("LQFP-100 14x14 P0.5", "26", -6.0, -7.675),
            ("QFN-20 4x4 P0.5 EP2.5x2.5", "20", -1.0, 1.94),
            ("DFN-8 3x3 P0.65 EP1.55x2.4", "8", 1.55, 0.975),
            ("2512", "2", 2.96, 0.0),
        ] {
            let p = made(name);
            let (px, py) = at(&p, number);
            assert!(
                (px - x).abs() < 0.2 && (py - y).abs() < 0.2,
                "{name} pad {number}: {px}, {py}"
            );
        }
    }

    #[test]
    fn a_ball_grid_counts_rows_down_and_columns_right() {
        let p = made("BGA-256 14x14 P0.8");
        assert_eq!(p.footprint.pads.len(), 256);
        assert_eq!(at(&p, "A1"), (-6.0, 6.0));
        assert_eq!(at(&p, "T16"), (6.0, -6.0));
        let fan = p.fanout.unwrap();
        assert_eq!((fan.escape, fan.tracks_between_pads), ("dogbone", 1));
        let fine = made("BGA-100 P0.4").fanout.unwrap();
        assert_eq!((fine.escape, fine.tracks_between_pads), ("via_in_pad", 0));
        assert_eq!((row_name(19), row_name(20)), ("Y".into(), "AA".into()));
        assert_eq!(ball("AA3"), Some((20, 2)));

        let mut spec = PackageSpec {
            name: "BGA-60 P0.8".into(),
            rows: Some(8),
            columns: Some(8),
            omit: vec!["D4:E5".into()],
            ..Default::default()
        };
        assert_eq!(generate(&spec).unwrap().footprint.pads.len(), 60);
        spec.omit.clear();
        assert!(generate(&spec).unwrap_err().contains("omit"));
    }

    #[test]
    fn what_differs_between_parts_is_asked_for() {
        let err = |name: &str| {
            let spec = PackageSpec {
                name: name.into(),
                ..Default::default()
            };
            generate(&spec).unwrap_err()
        };
        for (name, want) in [
            ("QFN-32 5x5 P0.5", "exposed pad"),
            ("QFN-32 P0.5 EP3x3", "body size"),
            ("LQFP-64 10x10", "pitch"),
            ("QFN-32 5x5 P0.5 EP4.5x4.5", "check the dimensions"),
            ("QFN-64 5x5 P0.5 EP3x3", "do not fit"),
            ("BGA-100x P0.8", "matrix"),
            ("HTSSOP-20", "exposed pad"),
            ("FLUX-9", "Known names"),
            ("", "Known names"),
        ] {
            let e = err(name);
            assert!(e.contains(want), "{name}: {e}");
        }
    }

    #[test]
    fn an_exposed_pad_brings_its_via_pattern() {
        let p = made("QFN-48 7x7 P0.5 EP5.6x5.6");
        assert_eq!(p.exposed_pad.as_deref(), Some("49"));
        let v = p.thermal_vias.unwrap();
        assert_eq!((v.columns, v.rows, v.pad.as_str()), (5, 5, "49"));
        assert_eq!(p.footprint.name, "QFN-48-1EP_7x7mm_P0.5mm_EP5.6x5.6mm");
    }
}
