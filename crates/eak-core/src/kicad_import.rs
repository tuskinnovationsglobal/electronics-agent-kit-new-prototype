//! Optional one-way "Import from KiCad": converts KiCad-format symbol and footprint text files
//! into EAK-native definitions (ADR-0035, M3). EAK's own library format and IR stay the source of
//! truth; nothing in EAK needs KiCad, KiCad libraries or KiCad file formats to work, and no KiCad
//! library is bundled. Imported records carry provenance and are never marked verified.
//!
//! Independent implementation written from the public, documented S-expression file formats
//! (`.kicad_sym` symbol libraries, `.kicad_mod` footprints); no KiCad source is used. Input is read
//! with the bounded reader in [`crate::sexpr`]. Nothing is executed and no path is opened here.
//!
//! No silent data loss: every element that is not interpreted is counted in
//! [`ImportReport::unsupported`], every skipped or approximated record carries a note, and an
//! unusable record is `Rejected` with a reason rather than dropped. Imported definitions are at
//! most [`crate::libmeta::LibraryMaturity::Imported`]; nothing is verified by importing.
//!
//! Coordinates are taken in millimetres exactly as written. The symbol y-axis direction is not
//! converted (a note says so), because EAK's convention was not changed by this module.

use crate::courtyard::{
    Area, CourtyardLoop, CourtyardRegion, FootprintKeepout, KeepoutLayer, MAX_COURTYARD_POINTS,
};
use crate::geom::{
    point_in_polygon, polygon_area2, polygon_self_intersects, segments_intersect, Nm, Point, Rect,
    Rotation,
};
use crate::graphic::{Graphic, LineStyle, Stroke};
use crate::library::{
    FootprintDef, PadDef, PadKind, PadShape, PadSide, PinOrientation, PinType, Slot, SlotAxis,
    SymbolDef, SymbolPin,
};
use crate::pcb_objects::{arc_points, OutlineArc, RegionObject, ARC_FLATTEN_ERR_NM};
use crate::sexpr::{parse, Limits, Node, ParseError};
use crate::symbol_units::{self, Unit};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportStatus {
    Imported,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportItem {
    pub name: String,
    pub status: ImportStatus,
    pub notes: Vec<String>,
}

/// What an import did, in full.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ImportReport {
    pub format: String,
    pub items: Vec<ImportItem>,
    /// `path -> count` of elements that were present but not interpreted.
    pub unsupported: BTreeMap<String, usize>,
}

impl ImportReport {
    /// What the part has in the file and lacks in EAK, one line each. Empty: nothing was lost.
    pub fn losses(&self) -> Vec<String> {
        let mut out = vec![];
        let on = |suffix: &str| -> usize {
            let hit = self.unsupported.iter().filter(|(k, _)| k.ends_with(suffix));
            hit.map(|(_, n)| n).sum()
        };
        let zones = on("footprint/zone");
        if zones > 0 {
            out.push(format!(
                "{zones} copper or keep-out area(s) of the footprint are not imported: read the datasheet and draw the keep-outs on the board"
            ));
        }
        let silk = on(":F.SilkS") + on(":B.SilkS");
        if silk > 0 {
            out.push(format!("{silk} silkscreen shape(s) are not imported"));
        }
        let notes = self.items.iter().flat_map(|i| &i.notes);
        let (rounded, notes): (Vec<&String>, Vec<&String>) =
            notes.partition(|n| n.contains("roundrect imported as rect"));
        if !rounded.is_empty() {
            out.push(format!(
                "{} rounded pad(s) are drawn as rectangles",
                rounded.len()
            ));
        }
        let lost = [
            "skipped",
            "not imported",
            "imported unrotated",
            "imported centred",
            "imported as rect",
            "anchor rect",
            "not part of an EAK footprint",
        ];
        let kept = notes
            .into_iter()
            .filter(|n| lost.iter().any(|w| n.contains(w)));
        out.extend(kept.cloned());
        out
    }

    pub fn imported(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ImportStatus::Imported)
            .count()
    }
    pub fn rejected(&self) -> usize {
        self.items
            .iter()
            .filter(|i| i.status == ImportStatus::Rejected)
            .count()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolImport {
    /// Name in the source file.
    pub name: String,
    /// Name restricted to the stable item-id charset (see `libmeta::QualifiedId`).
    pub item_id: String,
    pub def: SymbolDef,
    /// Footprint reference text from the symbol's Footprint property (`lib:name`), unresolved.
    pub footprint: Option<String>,
    pub datasheet: Option<String>,
    pub refdes_prefix: Option<String>,
    pub value: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SymbolLibImport {
    pub symbols: Vec<SymbolImport>,
    pub report: ImportReport,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FootprintImport {
    pub item_id: String,
    pub def: FootprintDef,
    pub description: Option<String>,
    /// 3D model path text as written; never opened or trusted.
    pub model_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FootprintFileImport {
    pub footprint: Option<FootprintImport>,
    pub report: ImportReport,
}

/// Restrict a source name to `[A-Za-z0-9._+/-]` (max 128), replacing anything else with `_`.
pub fn sanitize_item_id(name: &str) -> String {
    let mut s: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '+' | '/' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    while s.contains("..") {
        s = s.replace("..", "._");
    }
    s.truncate(128);
    if s.is_empty() {
        s.push('_');
    }
    s
}

fn items(n: &Node) -> &[Node] {
    n.as_list().unwrap_or(&[])
}

fn num_at(n: &Node, idx: usize) -> Option<f64> {
    let v = items(n).get(idx)?.text()?.parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

fn mm_nm(v: f64) -> Nm {
    crate::geom::mm(v)
}

fn count(unsupported: &mut BTreeMap<String, usize>, key: String) {
    *unsupported.entry(key).or_insert(0) += 1;
}

fn track_unknown(
    unsupported: &mut BTreeMap<String, usize>,
    ctx: &str,
    node: &Node,
    known: &[&str],
) {
    for c in items(node) {
        if let Some(h) = c.head() {
            if !known.contains(&h) {
                count(unsupported, format!("{ctx}/{h}"));
            }
        }
    }
}

fn pin_type(t: &str) -> (PinType, Option<&'static str>) {
    match t {
        "input" => (PinType::Input, None),
        "output" => (PinType::Output, None),
        "bidirectional" => (PinType::Bidirectional, None),
        "tri_state" => (
            PinType::Bidirectional,
            Some("tri_state mapped to bidirectional"),
        ),
        "passive" => (PinType::Passive, None),
        "free" => (PinType::Passive, Some("free mapped to passive")),
        "unspecified" => (PinType::Passive, Some("unspecified mapped to passive")),
        "power_in" => (PinType::PowerIn, None),
        "power_out" => (PinType::PowerOut, None),
        "open_collector" => (PinType::OpenCollector, None),
        "open_emitter" => (
            PinType::OpenCollector,
            Some("open_emitter mapped to open_collector"),
        ),
        "no_connect" => (PinType::NoConnect, None),
        _ => (
            PinType::Passive,
            Some("unknown electrical type mapped to passive"),
        ),
    }
}

fn property(sym: &Node, key: &str) -> Option<String> {
    sym.children("property")
        .find(|p| items(p).get(1).and_then(Node::text) == Some(key))
        .and_then(|p| items(p).get(2).and_then(Node::text))
        .map(str::to_string)
        .filter(|s| !s.trim().is_empty())
}

fn rejected(report: &mut ImportReport, name: &str, why: &str) {
    report.items.push(ImportItem {
        name: name.to_string(),
        status: ImportStatus::Rejected,
        notes: vec![why.to_string()],
    });
}

/// Parse a symbol library. A library that does not parse is an `Err`; individual bad symbols are
/// reported as `Rejected` items.
/// Whether a `(pin_names …)` / `(pin_numbers …)` node hides its texts: KiCad 6/7 write a bare
/// `hide`, KiCad 8 writes `(hide yes)`.
fn hides(n: Option<&Node>) -> bool {
    n.is_some_and(|n| {
        items(n).iter().any(|c| match c {
            Node::Atom(a) => a == "hide",
            _ => {
                c.head() == Some("hide")
                    && items(c).get(1).and_then(Node::text).unwrap_or("yes") == "yes"
            }
        })
    })
}

/// A point from a `(start x y)` / `(xy x y)`-style node, in mm.
fn xy(n: Option<&Node>) -> Option<(f64, f64)> {
    let n = n?;
    Some((num_at(n, 1)?, num_at(n, 2)?))
}

fn to_point(p: (f64, f64)) -> Point {
    Point::mm(p.0, p.1)
}

fn stroke_of(g: &Node) -> Stroke {
    let s = g.child("stroke");
    let width = s
        .and_then(|s| s.child("width"))
        .and_then(|w| num_at(w, 1))
        .map_or(0, |w| mm_nm(w).max(0));
    let style = match s
        .and_then(|s| s.child("type"))
        .and_then(|t| items(t).get(1))
        .and_then(Node::text)
    {
        Some("dash") => LineStyle::Dashed,
        Some("dot") => LineStyle::Dotted,
        Some("dash_dot") | Some("dash_dot_dot") => LineStyle::DashDot,
        _ => LineStyle::Solid,
    };
    Stroke { width, style }
}

/// KiCad fills `outline` and `color` are solid; `none` and `background` are not (the renderer
/// gives closed shapes the symbol background).
fn solid_fill(g: &Node) -> bool {
    matches!(
        g.child("fill")
            .and_then(|f| f.child("type"))
            .and_then(|t| items(t).get(1))
            .and_then(Node::text),
        Some("outline") | Some("color")
    )
}

/// Centre and radius of the circle through three points (mm); `None` when they are collinear.
fn circle_through(a: (f64, f64), b: (f64, f64), c: (f64, f64)) -> Option<((f64, f64), f64)> {
    let d = 2.0 * (a.0 * (b.1 - c.1) + b.0 * (c.1 - a.1) + c.0 * (a.1 - b.1));
    if d.abs() < 1e-12 {
        return None;
    }
    let (a2, b2, c2) = (
        a.0 * a.0 + a.1 * a.1,
        b.0 * b.0 + b.1 * b.1,
        c.0 * c.0 + c.1 * c.1,
    );
    let ux = (a2 * (b.1 - c.1) + b2 * (c.1 - a.1) + c2 * (a.1 - b.1)) / d;
    let uy = (a2 * (c.0 - b.0) + b2 * (a.0 - c.0) + c2 * (b.0 - a.0)) / d;
    Some(((ux, uy), (a.0 - ux).hypot(a.1 - uy)))
}

/// One `.kicad_sym` drawing item as a v3 graphic (slice B2). `Err` names the unsupported item
/// for the import report.
fn kicad_graphic(g: &Node) -> Result<Graphic, String> {
    let kind = g.head().unwrap_or("");
    let bad = |what: &str| format!("symbol_graphics/{what}");
    let stroke = stroke_of(g);
    let fill = solid_fill(g);
    match kind {
        "rectangle" => {
            let (s, e) = (xy(g.child("start")), xy(g.child("end")));
            let (Some(s), Some(e)) = (s, e) else {
                return Err(bad("rectangle_without_corners"));
            };
            Ok(Graphic::Rectangle {
                min: to_point((s.0.min(e.0), s.1.min(e.1))),
                max: to_point((s.0.max(e.0), s.1.max(e.1))),
                fill,
                stroke,
            })
        }
        "polyline" => {
            let points: Vec<Point> = g
                .child("pts")
                .map(|pts| {
                    pts.children("xy")
                        .filter_map(|p| xy(Some(p)))
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
                .into_iter()
                .map(to_point)
                .collect();
            Ok(match points.len() {
                2 => Graphic::Line {
                    a: points[0],
                    b: points[1],
                    stroke,
                },
                n if fill && n >= 3 => Graphic::Polygon {
                    points,
                    fill,
                    stroke,
                },
                _ => Graphic::Polyline { points, stroke },
            })
        }
        "circle" => {
            let (Some(c), Some(r)) = (
                xy(g.child("center")),
                g.child("radius").and_then(|r| num_at(r, 1)),
            ) else {
                return Err(bad("circle_without_centre"));
            };
            Ok(Graphic::Circle {
                center: to_point(c),
                radius: mm_nm(r),
                fill,
                stroke,
            })
        }
        "arc" => {
            // KiCad 6+ arcs: start, mid and end points; drawn counter-clockwise through mid.
            let (Some(s), Some(m), Some(e)) =
                (xy(g.child("start")), xy(g.child("mid")), xy(g.child("end")))
            else {
                return Err(bad("arc_without_mid"));
            };
            let Some((c, r)) = circle_through(s, m, e) else {
                return Err(bad("arc_collinear"));
            };
            let deg = |p: (f64, f64)| (p.1 - c.1).atan2(p.0 - c.0).to_degrees();
            let ccw = |from: f64, to: f64| (to - from).rem_euclid(360.0);
            let (a_s, a_m, a_e) = (deg(s), deg(m), deg(e));
            let (start_deg, end_deg) = if ccw(a_s, a_m) < ccw(a_s, a_e) {
                (a_s, a_e)
            } else {
                (a_e, a_s)
            };
            Ok(Graphic::Arc {
                center: to_point(c),
                radius: mm_nm(r),
                start_deg,
                end_deg,
                stroke,
            })
        }
        "text" => {
            let text = items(g).get(1).and_then(Node::text).unwrap_or("");
            let Some(at) = xy(g.child("at")) else {
                return Err(bad("text_without_position"));
            };
            // Symbol text angles are written in tenths of a degree.
            let tenths = g.child("at").and_then(|a| num_at(a, 3)).unwrap_or(0.0);
            let rotation = match ((tenths / 10.0).rem_euclid(360.0) / 90.0).round() as i64 % 4 {
                1 => Rotation::R90,
                2 => Rotation::R180,
                3 => Rotation::R270,
                _ => Rotation::R0,
            };
            let size = g
                .child("effects")
                .and_then(|e| e.child("font"))
                .and_then(|f| f.child("size"))
                .and_then(|s| num_at(s, 1))
                .unwrap_or(1.27);
            Ok(Graphic::Text {
                position: to_point(at),
                text: text.to_string(),
                size: mm_nm(size),
                rotation,
            })
        }
        other => Err(bad(other)),
    }
}

/// Half-extents (mm) of the box centred on the origin that holds every graphic.
fn graphics_half_extents(graphics: &[Graphic]) -> Option<(f64, f64)> {
    let mut hw: Nm = 0;
    let mut hh: Nm = 0;
    let mut grow = |p: Point| {
        hw = hw.max(p.x.abs());
        hh = hh.max(p.y.abs());
    };
    for g in graphics {
        match g {
            Graphic::Line { a, b, .. } => {
                grow(*a);
                grow(*b);
            }
            Graphic::Polyline { points, .. } | Graphic::Polygon { points, .. } => {
                points.iter().for_each(|p| grow(*p));
            }
            Graphic::Arc { center, radius, .. } | Graphic::Circle { center, radius, .. } => {
                grow(Point::new(center.x.abs() + radius, center.y.abs() + radius));
            }
            Graphic::Rectangle { min, max, .. } => {
                grow(*min);
                grow(*max);
            }
            Graphic::Text { position, .. } => grow(*position),
        }
    }
    (hw > 0 && hh > 0).then_some((hw as f64 / 1e6, hh as f64 / 1e6))
}

/// Name and place of every symbol of a library text, without reading the drawings: the stock
/// libraries of large controller families are over 16 MB.
pub fn symbol_index(src: &str) -> Vec<(String, Range<usize>)> {
    let b = src.as_bytes();
    let mut out = vec![];
    let (mut depth, mut i, mut start) = (0usize, 0usize, None);
    while i < b.len() {
        match b[i] {
            b'"' => {
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' => {
                let rest = &b[i + 1..];
                let symbol =
                    rest.starts_with(b"symbol") && rest.get(6).is_some_and(u8::is_ascii_whitespace);
                if depth == 1 && symbol {
                    start = Some(i);
                }
                depth += 1;
            }
            b')' => {
                depth = depth.saturating_sub(1);
                if let Some(s) = start.filter(|_| depth == 1) {
                    if let Some(name) = first_text(&src[s + 7..i]) {
                        out.push((name, s..i + 1));
                    }
                    start = None;
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

/// The word or quoted text `s` starts with.
fn first_text(s: &str) -> Option<String> {
    let s = s.trim_start();
    let Some(quoted) = s.strip_prefix('"') else {
        let end = s.find(|c: char| c.is_whitespace() || c == '(' || c == ')');
        return Some(s[..end.unwrap_or(s.len())].to_string()).filter(|w| !w.is_empty());
    };
    let mut out = String::new();
    let mut chars = quoted.chars();
    loop {
        match chars.next()? {
            '"' => return Some(out),
            '\\' => out.push(chars.next()?),
            c => out.push(c),
        }
    }
}

/// A library text with only `name` and the symbols it derives from, itself first; `None` when the
/// library has no such symbol.
pub fn symbol_text(src: &str, name: &str) -> Option<String> {
    let index = symbol_index(src);
    let of = |name: &str| index.iter().find(|(n, _)| n == name);
    let mut line = vec![of(name)?];
    while let Some((_, range)) = line.last() {
        let text = &src[range.clone()];
        let parent = text
            .find("(extends")
            .and_then(|at| first_text(&text[at + 8..]))
            .and_then(|p| of(&p));
        match parent {
            Some(p) if !line.iter().any(|l| l.0 == p.0) => line.push(p),
            _ => break,
        }
    }
    let parts: Vec<&str> = line.iter().map(|(_, r)| &src[r.clone()]).collect();
    Some(format!("(kicad_symbol_lib\n{}\n)", parts.join("\n")))
}

/// `sym` and the symbols it derives from, itself first. `Err` when a parent is missing.
fn ancestry<'a>(root: &'a Node, sym: &'a Node) -> Result<Vec<&'a Node>, String> {
    let mut line = vec![sym];
    while let Some(parent) = line[line.len() - 1].child("extends") {
        let name = items(parent).get(1).and_then(Node::text).unwrap_or("");
        let named = |s: &&Node| items(s).get(1).and_then(Node::text) == Some(name);
        let Some(next) = root.children("symbol").find(named) else {
            return Err(format!(
                "it extends {name}, which is not in this file; use the complete library file"
            ));
        };
        if line.iter().any(|s| std::ptr::eq(*s, next)) {
            return Err(format!("it extends {name}, which extends it in turn"));
        }
        line.push(next);
    }
    Ok(line)
}

pub fn import_symbol_lib(src: &str, limits: Limits) -> Result<SymbolLibImport, ParseError> {
    let root = parse(src, limits)?;
    let mut report = ImportReport {
        format: "kicad_symbol_lib".into(),
        ..Default::default()
    };
    let mut symbols = Vec::new();
    if root.head() != Some("kicad_symbol_lib") {
        rejected(
            &mut report,
            "(file)",
            "top-level element is not kicad_symbol_lib",
        );
        return Ok(SymbolLibImport { symbols, report });
    }
    track_unknown(
        &mut report.unsupported,
        "lib",
        &root,
        &["version", "generator", "generator_version", "symbol"],
    );
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for sym in root.children("symbol") {
        let name = items(sym)
            .get(1)
            .and_then(Node::text)
            .unwrap_or("")
            .to_string();
        if name.is_empty() {
            rejected(&mut report, "(unnamed)", "symbol has no name");
            continue;
        }
        if !seen.insert(name.clone()) {
            rejected(&mut report, &name, "duplicate symbol name in this library");
            continue;
        }
        // A derived symbol has its parent's drawing and pins, and its own properties.
        let line = match ancestry(&root, sym) {
            Ok(line) => line,
            Err(why) => {
                rejected(&mut report, &name, &why);
                continue;
            }
        };
        let base = line[line.len() - 1];
        let stated = |key: &str| line.iter().find_map(|s| property(s, key));
        track_unknown(
            &mut report.unsupported,
            "symbol",
            sym,
            &[
                "pin_names",
                "pin_numbers",
                "in_bom",
                "on_board",
                "property",
                "symbol",
                "exclude_from_sim",
                "extends",
            ],
        );
        let mut notes: Vec<String> = Vec::new();
        if line.len() > 1 {
            let parent = items(base).get(1).and_then(Node::text).unwrap_or("");
            notes.push(format!("drawing and pins come from its parent {parent}"));
        }
        let mut numbers: BTreeSet<String> = BTreeSet::new();
        let mut body: Option<(f64, f64)> = None;
        // Pins and drawing by unit; unit 0 is what all units share.
        let mut parts: BTreeMap<u32, Unit> = BTreeMap::new();
        let names_hidden = hides(base.child("pin_names"));
        let numbers_hidden = hides(base.child("pin_numbers"));
        let mut units: BTreeSet<u32> = BTreeSet::new();
        for sub in base.children("symbol") {
            // Sub-symbol names are `<name>_<unit>_<style>`; style 2 is the alternate drawing.
            let sname = items(sub).get(1).and_then(Node::text).unwrap_or("");
            let mut it = sname.rsplit('_');
            let style = it.next().and_then(|s| s.parse::<u32>().ok());
            let unit = it.next().and_then(|s| s.parse::<u32>().ok());
            if let Some(u) = unit {
                if u > 0 {
                    units.insert(u);
                }
            }
            if style == Some(2) {
                count(
                    &mut report.unsupported,
                    "symbol/alternate_body_style".into(),
                );
                continue;
            }
            let part = parts.entry(unit.unwrap_or(0)).or_default();
            for g in items(sub) {
                match g.head() {
                    Some("pin") | None => {}
                    Some(kind) => {
                        if kind == "rectangle" {
                            let sx = g.child("start").and_then(|n| num_at(n, 1));
                            let sy = g.child("start").and_then(|n| num_at(n, 2));
                            let ex = g.child("end").and_then(|n| num_at(n, 1));
                            let ey = g.child("end").and_then(|n| num_at(n, 2));
                            if let (Some(sx), Some(sy), Some(ex), Some(ey)) = (sx, sy, ex, ey) {
                                let (w, h) = ((ex - sx).abs() / 2.0, (ey - sy).abs() / 2.0);
                                body = Some(match body {
                                    Some((bw, bh)) => (bw.max(w), bh.max(h)),
                                    None => (w, h),
                                });
                            }
                        }
                        // The drawing itself (slice B2): every graphic v3 can hold is kept.
                        match kicad_graphic(g) {
                            Ok(graphic) => {
                                let problems = graphic.validate();
                                if problems.is_empty() {
                                    part.graphics.push(graphic);
                                } else {
                                    notes
                                        .push(format!("{kind} not drawn: {}", problems.join("; ")));
                                }
                            }
                            Err(why) => count(&mut report.unsupported, why),
                        }
                    }
                }
            }
            for p in sub.children("pin") {
                track_unknown(
                    &mut report.unsupported,
                    "pin",
                    p,
                    &["at", "length", "name", "number", "hide"],
                );
                let tname = items(p).get(1).and_then(Node::text).unwrap_or("");
                let (ty, note) = pin_type(tname);
                if let Some(n) = note {
                    notes.push(format!("pin: {n}"));
                }
                let number = p
                    .child("number")
                    .and_then(|n| items(n).get(1))
                    .and_then(Node::text)
                    .unwrap_or("")
                    .to_string();
                let pname = p
                    .child("name")
                    .and_then(|n| items(n).get(1))
                    .and_then(Node::text)
                    .unwrap_or("")
                    .to_string();
                let (x, y) = match p.child("at") {
                    Some(a) => (num_at(a, 1), num_at(a, 2)),
                    None => (None, None),
                };
                let (Some(x), Some(y)) = (x, y) else {
                    notes.push(format!("pin '{number}' has no usable position; skipped"));
                    continue;
                };
                if number.is_empty() {
                    notes.push("pin without a number skipped".into());
                    continue;
                }
                if !numbers.insert(number.clone()) {
                    notes.push(format!(
                        "pin number {number} repeated (another unit); kept the first"
                    ));
                    continue;
                }
                if p.child("hide").is_some() {
                    notes.push(format!(
                        "pin {number} is hidden in the source; imported as a normal pin"
                    ));
                }
                // KiCad's pin angle is the direction from the connection point to the body.
                let angle = p.child("at").and_then(|a| num_at(a, 3)).unwrap_or(0.0);
                let orientation = match (angle.rem_euclid(360.0) / 90.0).round() as i64 % 4 {
                    1 => PinOrientation::Up,
                    2 => PinOrientation::Left,
                    3 => PinOrientation::Down,
                    _ => PinOrientation::Right,
                };
                let length = p
                    .child("length")
                    .and_then(|l| num_at(l, 1))
                    .map_or(0, |l| mm_nm(l).max(0));
                part.pins.push(SymbolPin {
                    length,
                    orientation,
                    name_visible: !names_hidden,
                    number_visible: !numbers_hidden,
                    number,
                    name: if pname == "~" { String::new() } else { pname },
                    electrical_type: ty,
                    position: Point::mm(x, y),
                });
            }
        }
        let several = units.len() > 1;
        let (pins, graphics) = if several {
            let shared = parts.remove(&0).unwrap_or_default();
            let named = parts.into_iter().map(|(n, own)| Unit {
                name: symbol_units::unit_name(n),
                pins: own.pins,
                graphics: [shared.graphics.clone(), own.graphics].concat(),
            });
            let mut all: Vec<Unit> = named.collect();
            // Every unit shows these pins, but the part has each of them once.
            all.push(Unit {
                pins: shared.pins,
                ..Unit::default()
            });
            let one = symbol_units::arrange(&all);
            notes.extend(one.notes);
            body = None;
            (one.pins, one.graphics)
        } else {
            let (mut pins, mut graphics) = (vec![], vec![]);
            for mut part in parts.into_values() {
                pins.append(&mut part.pins);
                graphics.append(&mut part.graphics);
            }
            (pins, graphics)
        };
        if let Some((a, b)) = symbol_units::clash(&pins) {
            let why = format!(
                "pins {} ({}) and {} ({}) are on one point: a wire to one would join both",
                a.number, a.name, b.number, b.name
            );
            rejected(&mut report, &name, &why);
            continue;
        }
        if pins.is_empty() {
            // Mechanical parts (mounting holes) have a drawing and no pins.
            if graphics.is_empty() && body.is_none() {
                rejected(&mut report, &name, "symbol has no usable pins");
                continue;
            }
            notes.push("no pins: usable only with a footprint of non-plated holes".into());
        }
        let (bw, bh) = match body.or_else(|| graphics_half_extents(&graphics)) {
            Some(b) => b,
            None => {
                notes.push("no body rectangle; size derived from pin positions".into());
                let mx = pins.iter().map(|p| p.position.x.abs()).max().unwrap_or(0) as f64 / 1e6;
                let my = pins.iter().map(|p| p.position.y.abs()).max().unwrap_or(0) as f64 / 1e6;
                (mx.max(1.27), my.max(1.27))
            }
        };
        notes.push(if several {
            "each unit was moved as a whole (y-axis direction not converted)".into()
        } else {
            "coordinates kept as written (y-axis direction not converted)".into()
        });
        let item_id = sanitize_item_id(&name);
        if item_id != name {
            notes.push(format!("item id sanitised to '{item_id}'"));
        }
        let refdes = stated("Reference").filter(|r| r != "#PWR" && !r.contains('?'));
        symbols.push(SymbolImport {
            name: name.clone(),
            item_id,
            def: if graphics.is_empty() {
                SymbolDef::boxed(pins, mm_nm(bw), mm_nm(bh))
            } else {
                SymbolDef {
                    pins,
                    body_half_w: mm_nm(bw),
                    body_half_h: mm_nm(bh),
                    graphics,
                }
            },
            footprint: stated("Footprint"),
            datasheet: stated("Datasheet").filter(|d| d != "~"),
            refdes_prefix: refdes,
            value: stated("Value"),
        });
        report.items.push(ImportItem {
            name,
            status: ImportStatus::Imported,
            notes,
        });
    }
    Ok(SymbolLibImport { symbols, report })
}

fn pad_shape(s: &str) -> (PadShape, Option<&'static str>) {
    match s {
        "rect" => (PadShape::Rect, None),
        "circle" => (PadShape::Circle, None),
        "oval" => (PadShape::Oval, None),
        "roundrect" => (PadShape::Rect, Some("roundrect imported as rect")),
        "trapezoid" => (PadShape::Rect, Some("trapezoid imported as rect")),
        "custom" => (
            PadShape::Rect,
            Some("custom pad imported as its anchor rect"),
        ),
        _ => (PadShape::Rect, Some("unknown pad shape imported as rect")),
    }
}

/// Hole extents (X, Y) of a pad in mm, before its rotation. They differ only for `(drill oval X Y)`.
fn drill_of(pad: &Node) -> Option<(f64, f64)> {
    let d = items(pad.child("drill")?);
    let mut sizes = d
        .iter()
        .skip(1)
        .filter_map(|n| n.text()?.parse::<f64>().ok())
        .filter(|v| v.is_finite() && *v > 0.0);
    let x = sizes.next()?;
    let oval = d.iter().any(|n| n.text() == Some("oval"));
    let y = sizes.next().filter(|_| oval).unwrap_or(x);
    Some((x, y))
}

/// The first of `{prefix}{k}`, `{prefix}{k+1}`, ... that is not a pad number yet.
fn free_number(taken: &BTreeSet<String>, prefix: &str, mut k: u32) -> String {
    loop {
        let n = format!("{prefix}{k}");
        if !taken.contains(&n) {
            return n;
        }
        k += 1;
    }
}

/// Pads that share a number are one terminal in several pieces: a split thermal pad, the two clips
/// of a battery holder, the tabs of a shell. Each piece keeps its copper as `N`, `N_2`, `N_3`, ...;
/// [`crate::pinmap::suggest_by_number`] puts them all on pin `N`.
fn separate_repeats(
    pads: &mut Vec<PadDef>,
    numbers: &mut BTreeSet<String>,
    notes: &mut Vec<String>,
) {
    let lands: Vec<PadDef> = pads
        .iter()
        .filter(|p| p.kind == PadKind::Smd)
        .cloned()
        .collect();
    let mut vias: BTreeMap<String, usize> = BTreeMap::new();
    pads.retain(|p| {
        let inside = |l: &PadDef| {
            let d = p.position.minus(l.position);
            l.number == p.number && d.x.abs() * 2 <= l.size_x && d.y.abs() * 2 <= l.size_y
        };
        let via = p.kind == PadKind::Tht && p.plated && lands.iter().any(inside);
        if via {
            *vias.entry(p.number.clone()).or_default() += 1;
        }
        !via
    });
    for (number, n) in vias {
        notes.push(format!(
            "{n} thermal vias inside pad {number} are not part of an EAK footprint; add them on the board"
        ));
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for p in pads.iter_mut() {
        if seen.insert(p.number.clone()) {
            continue;
        }
        let next = free_number(numbers, &format!("{}_", p.number), 2);
        notes.push(format!(
            "pad number {} repeated; this one is imported as {next}, on the same pin",
            p.number
        ));
        numbers.insert(next.clone());
        p.number = next;
    }
}

/// One drawn piece of a courtyard with Y up: an open edge, or a loop on its own.
enum Drawn {
    Edge(CourtEdge),
    Loop(CourtyardLoop),
}

#[derive(Clone, Copy)]
struct CourtEdge {
    a: Point,
    b: Point,
    /// Turn of an arc from `a` to `b`, counter-clockwise positive.
    sweep_deg: Option<f64>,
}

/// Courtyard lines whose ends are this close meet (KiCad allows the same).
const COURTYARD_JOIN: f64 = 20_000.0;
/// Most lines tried to be joined into loops.
const MAX_COURTYARD_EDGES: usize = 2_000;

/// Sweep of the arc from `a` through `m` to `b`; `None` when they are on one line. The angle at
/// `m` over the chord is half a turn less half the sweep.
fn sweep_through(a: Point, m: Point, b: Point) -> Option<f64> {
    let v = |p: Point| ((p.x - m.x) as f64, (p.y - m.y) as f64);
    let ((ax, ay), (bx, by)) = (v(a), v(b));
    let (cross, dot) = (ax * by - ay * bx, ax * bx + ay * by);
    let sweep = 2.0 * (180.0 - cross.abs().atan2(dot).to_degrees());
    // `a`-`m`-`b` turns left on a counter-clockwise arc, which puts `b` clockwise of `a` from `m`.
    (a != b && (0.01..359.99).contains(&sweep)).then_some(if cross < 0.0 { sweep } else { -sweep })
}

/// The point named `key` of `node`, Y up.
fn point_of(node: &Node, key: &str) -> Option<Point> {
    let n = node.child(key)?;
    Some(Point::mm(num_at(n, 1)?, -num_at(n, 2)?))
}

fn arc_edge(node: &Node) -> Option<CourtEdge> {
    let (start, end) = (point_of(node, "start")?, point_of(node, "end")?);
    if let Some(mid) = point_of(node, "mid") {
        return Some(CourtEdge {
            a: start,
            b: end,
            sweep_deg: sweep_through(start, mid, end),
        });
    }
    // Before KiCad 6: `start` is the centre, `end` the first point, the angle runs clockwise.
    let sweep = -num_at(node.child("angle")?, 1)?;
    let (from, turn) = (end.minus(start), sweep.to_radians());
    let (x, y) = (from.x as f64, from.y as f64);
    let to = Point::new(
        (x * turn.cos() - y * turn.sin()).round() as Nm,
        (x * turn.sin() + y * turn.cos()).round() as Nm,
    );
    Some(CourtEdge {
        a: end,
        b: start.plus(to),
        sweep_deg: Some(sweep),
    })
}

/// The corners of a `(pts ...)` list, Y up; its arcs are flattened.
fn corners_of(node: &Node) -> Vec<Point> {
    let mut out: Vec<Point> = vec![];
    for n in node.child("pts").map_or(&[] as &[Node], items) {
        match n.head() {
            Some("xy") => {
                if let (Some(x), Some(y)) = (num_at(n, 1), num_at(n, 2)) {
                    out.push(Point::mm(x, -y));
                }
            }
            Some("arc") => {
                if let Some(e) = arc_edge(n) {
                    let sweep = e.sweep_deg.unwrap_or(0.0);
                    out.extend(arc_points(e.a, e.b, sweep, ARC_FLATTEN_ERR_NM));
                }
            }
            _ => {}
        }
    }
    out.dedup();
    if out.len() > 1 && out.first() == out.last() {
        out.pop();
    }
    out
}

/// One courtyard graphic, and the points its bounding box needs.
fn courtyard_graphic(g: &Node, drawn: &mut Vec<Drawn>, reach: &mut Vec<Point>) {
    let ends = (point_of(g, "start"), point_of(g, "end"));
    match (g.head().unwrap_or(""), ends) {
        ("fp_line", (Some(a), Some(b))) => {
            reach.extend([a, b]);
            drawn.push(Drawn::Edge(CourtEdge {
                a,
                b,
                sweep_deg: None,
            }));
        }
        ("fp_arc", _) => {
            if let Some(e) = arc_edge(g) {
                let sweep = e.sweep_deg.unwrap_or(0.0);
                reach.extend(arc_points(e.a, e.b, sweep, ARC_FLATTEN_ERR_NM));
                drawn.push(Drawn::Edge(e));
            }
        }
        ("fp_rect", (Some(a), Some(b))) => {
            reach.extend([a, b]);
            let r = Rect::from_points(&[a, b]).expect("two points");
            drawn.push(Drawn::Loop(CourtyardLoop::rect(r)));
        }
        ("fp_circle", (_, Some(on))) => {
            if let Some(c) = point_of(g, "center") {
                let r = c.dist(on).round() as Nm;
                let half = Point::new(r, r);
                reach.extend([c.minus(half), c.plus(half)]);
                drawn.push(Drawn::Loop(CourtyardLoop::circle(c, r)));
            }
        }
        ("fp_poly", _) => {
            let points = corners_of(g);
            reach.extend(&points);
            drawn.push(Drawn::Loop(CourtyardLoop::polygon(points)));
        }
        _ => {}
    }
}

/// The closed loops the pieces make; `None` when a line leads nowhere.
fn closed_loops(drawn: Vec<Drawn>) -> Option<Vec<CourtyardLoop>> {
    let near = |a: Point, b: Point| a.dist(b) <= COURTYARD_JOIN;
    let (mut loops, mut edges) = (vec![], vec![]);
    for d in drawn {
        match d {
            Drawn::Loop(l) => loops.push(l),
            Drawn::Edge(e) if e.sweep_deg.is_none() && near(e.a, e.b) => {}
            Drawn::Edge(e) => edges.push(e),
        }
    }
    if edges.len() > MAX_COURTYARD_EDGES {
        return None;
    }
    while !edges.is_empty() {
        let mut chain = vec![edges.remove(0)];
        let start = chain[0].a;
        let mut end = chain[0].b;
        while !near(end, start) {
            let next = edges
                .iter()
                .position(|e| near(e.a, end) || near(e.b, end))?;
            let mut e = edges.remove(next);
            if !near(e.a, end) {
                e = CourtEdge {
                    a: e.b,
                    b: e.a,
                    sweep_deg: e.sweep_deg.map(|s| -s),
                };
            }
            end = e.b;
            chain.push(e);
        }
        let arc = |(edge, e): (usize, &CourtEdge)| {
            let sweep_deg = e.sweep_deg?;
            Some(OutlineArc { edge, sweep_deg })
        };
        loops.push(CourtyardLoop {
            points: chain.iter().map(|e| e.a).collect(),
            arcs: chain.iter().enumerate().filter_map(arc).collect(),
        });
    }
    Some(loops)
}

/// Loops as regions: a loop inside another is its hole, one inside that a region again. `None`
/// when a loop is no outline or two of them cross or touch, so inside and outside are not clear.
fn nested(mut loops: Vec<CourtyardLoop>) -> Option<Vec<CourtyardRegion>> {
    loops.dedup();
    let flat: Vec<Vec<Point>> = loops.iter().map(CourtyardLoop::flat).collect();
    let corners: usize = flat.iter().map(Vec::len).sum();
    let broken =
        |r: &Vec<Point>| r.len() < 3 || polygon_area2(r) == 0 || polygon_self_intersects(r);
    if corners > MAX_COURTYARD_POINTS || flat.iter().any(broken) {
        return None;
    }
    let edge = |r: &[Point], i: usize| (r[i], r[(i + 1) % r.len()]);
    for (i, p) in flat.iter().enumerate() {
        for q in &flat[i + 1..] {
            for k in 0..p.len() {
                let (a, b) = edge(p, k);
                let hit = |m: usize| {
                    let (c, d) = edge(q, m);
                    segments_intersect(a, b, c, d)
                };
                if (0..q.len()).any(hit) {
                    return None;
                }
            }
        }
    }
    let around = |i: usize| -> Vec<usize> {
        let holds = |j: &usize| *j != i && point_in_polygon(flat[i][0], &flat[*j]);
        (0..flat.len()).filter(holds).collect()
    };
    let depth: Vec<usize> = (0..flat.len()).map(|i| around(i).len()).collect();
    let mut out = vec![];
    for (i, outline) in loops.iter().enumerate().filter(|(i, _)| depth[*i] % 2 == 0) {
        let mine = |j: &usize| depth[*j] == depth[i] + 1 && around(*j).contains(&i);
        let holes = (0..loops.len()).filter(mine).map(|j| loops[j].clone());
        out.push(CourtyardRegion {
            outline: outline.clone(),
            holes: holes.collect(),
        });
    }
    Some(out)
}

/// The keep-out areas of the footprint (`zone` with `keepout`), Y up. Copper areas are counted as
/// not imported.
fn keepouts(
    root: &Node,
    report: &mut ImportReport,
    notes: &mut Vec<String>,
) -> Vec<FootprintKeepout> {
    let mut out = vec![];
    for z in root.children("zone") {
        let polygon = z.child("polygon").map(corners_of).unwrap_or_default();
        let Some(rules) = z.child("keepout").filter(|_| polygon.len() >= 3) else {
            count(&mut report.unsupported, "footprint/zone".into());
            continue;
        };
        let banned = |what: &str| {
            let rule = rules.child(what).and_then(|n| items(n).get(1));
            rule.and_then(Node::text) == Some("not_allowed")
        };
        let forbid: BTreeSet<RegionObject> = [
            ("tracks", RegionObject::Tracks),
            ("vias", RegionObject::Vias),
            ("pads", RegionObject::Components),
            ("footprints", RegionObject::Components),
            ("copperpour", RegionObject::Zones),
        ]
        .into_iter()
        .filter(|(what, _)| banned(what))
        .map(|(_, object)| object)
        .collect();
        if forbid.is_empty() {
            continue; // forbids nothing
        }
        let named = ["layer", "layers"].into_iter().filter_map(|k| z.child(k));
        let names: Vec<&str> = named
            .flat_map(|n| items(n).iter().skip(1).filter_map(Node::text))
            .collect();
        let mut layers = BTreeSet::new();
        for name in &names {
            match *name {
                "F.Cu" => layers.extend([KeepoutLayer::Front]),
                "B.Cu" => layers.extend([KeepoutLayer::Back]),
                "F&B.Cu" => layers.extend([KeepoutLayer::Front, KeepoutLayer::Back]),
                "*.Cu" => {
                    layers.extend([KeepoutLayer::Front, KeepoutLayer::Back, KeepoutLayer::Inner])
                }
                n if n.starts_with("In") && n.ends_with(".Cu") => {
                    layers.extend([KeepoutLayer::Inner])
                }
                _ => {}
            }
        }
        if layers.is_empty() && !names.is_empty() {
            continue; // on no copper layer
        }
        if names.iter().any(|n| n.starts_with("In")) {
            notes.push("a keep-out on some inner layers applies to all of them".into());
        }
        let every = layers.len() == 3;
        out.push(FootprintKeepout {
            outline: polygon,
            layers: layers.into_iter().filter(|_| !every).collect(),
            forbid,
        });
    }
    out
}

/// `text` as a length: a number and, unless `bare` is allowed, its unit.
fn length_mm(text: &str, bare: bool) -> Option<f64> {
    let text = text.trim();
    let end = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(text.len());
    let v = text[..end].parse::<f64>().ok()?;
    let unit = text[end..].trim_start();
    let word: String = unit.chars().take_while(|c| c.is_alphabetic()).collect();
    let mm = match word.as_str() {
        "mm" => v,
        "um" | "µm" => v / 1000.0,
        "" if bare && unit.is_empty() => v,
        _ => return None,
    };
    (0.05..=200.0).contains(&mm).then_some(mm)
}

/// The body height the file states, and where: a height property, `_H5.4mm` in the name of the
/// footprint or of its 3D model, or "height 5.4mm" in the description. The model is not opened.
fn stated_height(
    root: &Node,
    name: &str,
    description: Option<&str>,
    model: Option<&str>,
) -> Option<(Nm, &'static str)> {
    for p in root.children("property") {
        let field = |k: usize| items(p).get(k).and_then(Node::text).unwrap_or("");
        let key = field(1).to_lowercase().replace(['_', '-'], " ");
        let is_height = [
            "height",
            "body height",
            "package height",
            "component height",
            "max height",
            "maximum height",
            "maximum package height",
        ];
        if is_height.contains(&key.trim()) {
            if let Some(h) = length_mm(field(2), true) {
                return Some((mm_nm(h), "a property of the footprint"));
            }
        }
    }
    let file = model.and_then(|m| m.rsplit(['/', '\\']).next());
    for (text, place) in [
        (file, "the name of the 3D model"),
        (Some(name), "the name of the footprint"),
    ] {
        let text = text.unwrap_or("");
        // `CP_Elec_6.3x5.8`: diameter and height of a can.
        let can = text.strip_prefix("CP_Elec_").and_then(|t| {
            let size = t.split('_').next()?;
            let size = size.trim_end_matches(".step").trim_end_matches(".wrl");
            length_mm(size.split_once('x')?.1, true)
        });
        let token = |t: &str| length_mm(t.strip_prefix(['H', 'h'])?, false);
        if let Some(h) = can.or_else(|| text.split('_').find_map(token)) {
            return Some((mm_nm(h), place));
        }
    }
    let text = description.unwrap_or("").to_lowercase();
    for (at, word) in text.match_indices("height") {
        // "pad height", "stacking height" and the like are other heights.
        let before = text[..at].trim_end();
        let last = before.rsplit([' ', '(']).next().unwrap_or("");
        let own = [
            "",
            "body",
            "package",
            "component",
            "max",
            "max.",
            "maximum",
            "overall",
            "total",
        ];
        if !own.contains(&last) && !before.ends_with([',', ';']) {
            continue;
        }
        let after = text[at + word.len()..].trim_start_matches([' ', '=', ':']);
        if let Some(h) = length_mm(after, false) {
            return Some((mm_nm(h), "the description"));
        }
    }
    None
}

/// Parse one footprint file. The file measures Y downwards and EAK upwards, so pad positions are
/// converted here, once, for every caller. EAK's courtyard is centred on the origin, so the origin
/// moves to the middle of the file's courtyard; the report says by how much.
pub fn import_footprint(src: &str, limits: Limits) -> Result<FootprintFileImport, ParseError> {
    let root = parse(src, limits)?;
    let mut report = ImportReport {
        format: "kicad_footprint".into(),
        ..Default::default()
    };
    let head = root.head();
    if head != Some("footprint") && head != Some("module") {
        rejected(&mut report, "(file)", "top-level element is not footprint");
        return Ok(FootprintFileImport {
            footprint: None,
            report,
        });
    }
    let name = items(&root)
        .get(1)
        .and_then(Node::text)
        .unwrap_or("")
        .to_string();
    if name.is_empty() {
        rejected(&mut report, "(unnamed)", "footprint has no name");
        return Ok(FootprintFileImport {
            footprint: None,
            report,
        });
    }
    let mut notes: Vec<String> = Vec::new();
    track_unknown(
        &mut report.unsupported,
        "footprint",
        &root,
        &[
            "pad",
            "model",
            "fp_line",
            "fp_arc",
            "zone",
            "fp_rect",
            "fp_circle",
            "fp_poly",
            "layer",
            "descr",
            "tags",
            "version",
            "generator",
            "generator_version",
            "uuid",
            "tstamp",
            "attr",
            "at",
        ],
    );
    let mut pads: Vec<PadDef> = Vec::new();
    let mut numbers: BTreeSet<String> = BTreeSet::new();
    for p in root.children("pad") {
        track_unknown(
            &mut report.unsupported,
            "pad",
            p,
            &["at", "size", "drill", "layers", "rect_delta"],
        );
        let mut number = items(p)
            .get(1)
            .and_then(Node::text)
            .unwrap_or("")
            .to_string();
        let ptype = items(p).get(2).and_then(Node::text).unwrap_or("");
        let shape_text = items(p).get(3).and_then(Node::text).unwrap_or("");
        let (kind, plated) = match ptype {
            "smd" => (PadKind::Smd, true),
            "thru_hole" => (PadKind::Tht, true),
            "np_thru_hole" => (PadKind::Tht, false),
            other => {
                notes.push(format!(
                    "pad '{number}' of type {other} skipped (mechanical or connect-only)"
                ));
                continue;
            }
        };
        if number.is_empty() {
            if plated {
                notes.push("unnumbered pad skipped".into());
                continue;
            }
            // `MP...` is the number of a mechanical pad throughout EAK.
            number = free_number(&numbers, "MPH", 1);
        }
        let layers: Option<Vec<&str>> = p.child("layers").map(|l| {
            let names = items(l).iter().skip(1);
            names.filter_map(Node::text).collect()
        });
        let on = |ends: &[&str]| {
            let mut names = layers.iter().flatten();
            names.any(|l| ends.iter().any(|e| l.ends_with(e)))
        };
        if plated && layers.is_some() && !on(&[".Cu"]) {
            notes.push(format!(
                "pad {number} is a stencil or mask opening without copper; skipped"
            ));
            continue;
        }
        let side = match kind {
            PadKind::Smd if on(&["B.Cu"]) && !on(&["F.Cu", "*.Cu"]) => PadSide::Back,
            PadKind::Smd if on(&["B.Cu", "*.Cu"]) => {
                notes.push(format!(
                    "pad {number} is on both sides without a hole; the far side is not imported"
                ));
                PadSide::Front
            }
            _ => PadSide::Front,
        };
        numbers.insert(number.clone());
        let (x, y, rot) = match p.child("at") {
            Some(a) => (num_at(a, 1), num_at(a, 2), num_at(a, 3).unwrap_or(0.0)),
            None => (None, None, 0.0),
        };
        let (w, h) = match p.child("size") {
            Some(s) => (num_at(s, 1), num_at(s, 2).or_else(|| num_at(s, 1))),
            None => (None, None),
        };
        let (Some(x), Some(y), Some(mut w), Some(mut h)) = (x, y, w, h) else {
            notes.push(format!("pad {number} lacks position or size; skipped"));
            continue;
        };
        let mut hole = drill_of(p).filter(|_| kind == PadKind::Tht);
        let r = rot.rem_euclid(360.0);
        if (r - 90.0).abs() < 1e-6 || (r - 270.0).abs() < 1e-6 {
            std::mem::swap(&mut w, &mut h);
            hole = hole.map(|(x, y)| (y, x));
        } else if r.abs() > 1e-6 && (r - 180.0).abs() > 1e-6 {
            notes.push(format!(
                "pad {number} rotated {r} degrees imported unrotated"
            ));
        }
        let (mut shape, note) = pad_shape(shape_text);
        if let Some(n) = note {
            notes.push(format!("pad {number}: {n}"));
        }
        if kind == PadKind::Tht && hole.is_none() {
            notes.push(format!("through-hole pad {number} has no drill; skipped"));
            continue;
        }
        let hole = hole.map(|(x, y)| (mm_nm(x), mm_nm(y)));
        let slot = hole.filter(|(x, y)| x != y).map(|(x, y)| Slot {
            length: x.max(y),
            axis: if x > y { SlotAxis::X } else { SlotAxis::Y },
        });
        if hole.is_some() && p.child("drill").and_then(|d| d.child("offset")).is_some() {
            notes.push(format!(
                "pad {number}: the hole is offset from the pad centre in the file; imported centred"
            ));
        }
        let (mut size_x, mut size_y) = (mm_nm(w), mm_nm(h));
        // A non-plated hole is only the hole: EAK gives it no copper.
        if let Some((x, y)) = hole.filter(|_| !plated) {
            if size_x > x || size_y > y {
                notes.push(format!(
                    "non-plated hole {number}: the copper around it is not imported"
                ));
            }
            (size_x, size_y) = (x, y);
            shape = if slot.is_some() {
                PadShape::Oval
            } else {
                PadShape::Circle
            };
        }
        pads.push(PadDef {
            number,
            kind,
            shape,
            position: Point::mm(x, y),
            size_x,
            size_y,
            drill: hole.map(|(x, y)| x.min(y)),
            mask_expansion: None,
            paste_expansion: None,
            slot,
            plated,
            side,
        });
    }
    if pads.is_empty() {
        rejected(&mut report, &name, "footprint has no usable pads");
        return Ok(FootprintFileImport {
            footprint: None,
            report,
        });
    }
    separate_repeats(&mut pads, &mut numbers, &mut notes);
    for pad in &mut pads {
        pad.position.y = -pad.position.y;
    }
    // The courtyard: its box for the origin and the half extents, and its real shape.
    let layer_of = |g: &Node| -> String {
        let l = g.child("layer").and_then(|l| items(l).get(1));
        l.and_then(Node::text).unwrap_or("").to_string()
    };
    let mut corners: Vec<Point> = vec![];
    let mut front: Vec<Drawn> = vec![];
    let mut back: Vec<Drawn> = vec![];
    for g in items(&root) {
        let Some(h) = g.head() else { continue };
        if !matches!(
            h,
            "fp_line" | "fp_arc" | "fp_rect" | "fp_circle" | "fp_poly"
        ) {
            continue;
        }
        let layer = layer_of(g);
        if !layer.ends_with("CrtYd") {
            count(
                &mut report.unsupported,
                format!("footprint_graphics/{h}:{layer}"),
            );
            continue;
        }
        let into = if layer == "B.CrtYd" {
            &mut back
        } else {
            &mut front
        };
        courtyard_graphic(g, into, &mut corners);
    }
    // One shape serves both sides; the side of the part decides.
    let drawn = if front.is_empty() { back } else { front };
    let mut courtyard = vec![];
    if !drawn.is_empty() {
        match closed_loops(drawn).and_then(nested) {
            Some(regions) => courtyard = regions,
            None => notes.push(
                "the courtyard lines do not make closed loops; the rectangle around them is used"
                    .into(),
            ),
        }
    }
    let mut keepouts = keepouts(&root, &mut report, &mut notes);
    if corners.is_empty() {
        notes.push("no courtyard in the file; derived from pad extents plus 0.25 mm".into());
        for p in &pads {
            let half = Point::new(p.size_x / 2 + 250_000, p.size_y / 2 + 250_000);
            // Both sides of the origin: without a drawn courtyard the file's origin stays.
            for corner in [p.position.minus(half), p.position.plus(half)] {
                corners.extend([corner, Point::new(0, 0).minus(corner)]);
            }
        }
    }
    let span = |of: fn(&Point) -> Nm| {
        let low = corners.iter().map(of).min().unwrap_or(0);
        let high = corners.iter().map(of).max().unwrap_or(0);
        ((low + high) / 2, (high - low + 1) / 2)
    };
    let ((mid_x, court_w), (mid_y, court_h)) = (span(|p| p.x), span(|p| p.y));
    let middle = Point::new(mid_x, mid_y);
    // A courtyard that is its own box needs no shape.
    let own = Area::from_regions(&courtyard);
    let plain = own.bbox().is_some_and(|b| {
        let is_box = matches!(&courtyard[..], [r] if r.holes.is_empty()
            && polygon_area2(&r.outline.flat()).abs() == 2 * b.width() as i128 * b.height() as i128);
        is_box && Some(b) == Rect::from_points(&corners)
    });
    if plain {
        courtyard.clear();
    }
    if middle != Point::new(0, 0) {
        for r in &mut courtyard {
            for l in std::iter::once(&mut r.outline).chain(&mut r.holes) {
                *l = l.clone().minus(middle);
            }
        }
        for k in &mut keepouts {
            for q in &mut k.outline {
                *q = q.minus(middle);
            }
        }
        for pad in &mut pads {
            pad.position = pad.position.minus(middle);
        }
        notes.push(format!(
            "the courtyard is not centred on the file's origin; the EAK origin is its middle, {:.3}, {:.3} mm (Y up) from the file's",
            mid_x as f64 / 1e6,
            mid_y as f64 / 1e6
        ));
    }
    let model_path = root
        .child("model")
        .and_then(|m| items(m).get(1))
        .and_then(Node::text)
        .map(str::to_string);
    if root.children("model").count() > 1 {
        notes.push("more than one 3D model; only the first is recorded".into());
    }
    let item_id = sanitize_item_id(&name);
    if item_id != name {
        notes.push(format!("item id sanitised to '{item_id}'"));
    }
    let description = root
        .child("descr")
        .and_then(|d| items(d).get(1))
        .and_then(Node::text)
        .map(str::to_string);
    let height = stated_height(&root, &name, description.as_deref(), model_path.as_deref());
    if let Some((h, place)) = height {
        notes.push(format!(
            "body height {} mm read from {place}; assumed, compare it with the datasheet",
            crate::geom::to_mm(h)
        ));
    }
    if courtyard.iter().any(|r| !r.holes.is_empty()) {
        notes.push(
            "the courtyard is a ring: other parts may stand inside once body_cavity.clear_height is set"
                .into(),
        );
    }
    report.items.push(ImportItem {
        name: name.clone(),
        status: ImportStatus::Imported,
        notes,
    });
    Ok(FootprintFileImport {
        footprint: Some(FootprintImport {
            item_id,
            def: FootprintDef {
                name,
                pads,
                courtyard_half_w: court_w,
                courtyard_half_h: court_h,
                body_height: height.map(|(h, _)| h),
                body_height_assumed: height.is_some(),
                courtyard,
                body_cavity: None,
                keepouts,
            },
            description,
            model_path,
        }),
        report,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SYM: &str = r#"(kicad_symbol_lib (version 20231120) (generator "x")
      (symbol "R_0805" (in_bom yes) (on_board yes)
        (property "Reference" "R" (at 0 0 0))
        (property "Value" "10k" (at 0 0 0))
        (property "Footprint" "Resistor_SMD:R_0805" (at 0 0 0))
        (property "Datasheet" "~" (at 0 0 0))
        (symbol "R_0805_0_1" (rectangle (start -1 -2) (end 1 2) (stroke (width 0)))
          (polyline (pts (xy 0 0) (xy 1 1))))
        (symbol "R_0805_1_1"
          (pin passive line (at 0 3.81 270) (length 1.27) (name "~" (effects (font (size 1 1)))) (number "1" (effects (font (size 1 1)))))
          (pin free line (at 0 -3.81 90) (length 1.27) (name "B") (number "2"))))
      (symbol "EMPTY" (symbol "EMPTY_1_1"))
      (symbol "R_0805"))"#;

    #[test]
    fn symbol_import_maps_pins_and_reports_everything_not_used() {
        let r = import_symbol_lib(SYM, Limits::default()).unwrap();
        assert_eq!(r.symbols.len(), 1);
        let s = &r.symbols[0];
        assert_eq!(s.def.pins.len(), 2);
        assert_eq!(s.def.pins[0].electrical_type, PinType::Passive);
        assert_eq!(s.def.pins[0].name, "");
        assert_eq!(s.def.body_half_w, 1_000_000);
        assert_eq!(s.def.body_half_h, 2_000_000);
        assert_eq!(s.footprint.as_deref(), Some("Resistor_SMD:R_0805"));
        assert_eq!(s.datasheet, None);
        assert_eq!(s.refdes_prefix.as_deref(), Some("R"));
        assert_eq!(r.report.imported(), 1);
        assert_eq!(
            r.report.rejected(),
            2,
            "EMPTY and the duplicate must be rejected visibly"
        );
        // The drawing comes along (slice B2): the body rectangle and the 2-point polyline.
        assert_eq!(
            s.def.graphics,
            vec![
                Graphic::Rectangle {
                    min: Point::mm(-1.0, -2.0),
                    max: Point::mm(1.0, 2.0),
                    fill: false,
                    stroke: Stroke::default(),
                },
                Graphic::Line {
                    a: Point::mm(0.0, 0.0),
                    b: Point::mm(1.0, 1.0),
                    stroke: Stroke::default(),
                },
            ]
        );
        assert!(r
            .report
            .unsupported
            .keys()
            .all(|k| !k.starts_with("symbol_graphics")));
        // Pin geometry: KiCad's angle points from the connection point to the body.
        let p1 = &s.def.pins[0];
        assert_eq!(
            (p1.orientation, p1.length),
            (PinOrientation::Down, 1_270_000)
        );
        let p2 = &s.def.pins[1];
        assert_eq!((p2.orientation, p2.length), (PinOrientation::Up, 1_270_000));
        assert!(p1.name_visible && p1.number_visible);
        let notes = &r.report.items[0].notes;
        assert!(notes.iter().any(|n| n.contains("free mapped to passive")));
    }

    #[test]
    fn symbol_import_keeps_arcs_circles_fills_text_and_hidden_pin_texts() {
        let src = r#"(kicad_symbol_lib (version 20231120) (generator "x")
          (symbol "AMP" (pin_names (offset 0.254) hide) (pin_numbers (hide yes))
            (property "Reference" "U" (at 0 0 0))
            (symbol "AMP_0_1"
              (polyline (pts (xy -2.54 2.54) (xy 2.54 0) (xy -2.54 -2.54))
                (stroke (width 0.254) (type dash)) (fill (type background)))
              (polyline (pts (xy -2.54 2.54) (xy 2.54 0) (xy -2.54 -2.54)) (fill (type outline)))
              (arc (start -1 0) (mid 0 1) (end 1 0) (stroke (width 0)))
              (circle (center 0 0) (radius 0.5) (fill (type outline)))
              (text "+" (at -1.5 1 900) (effects (font (size 1 1))))
              (bezier (pts (xy 0 0) (xy 1 1) (xy 2 0) (xy 3 1))))
            (symbol "AMP_1_1"
              (pin input line (at -5.08 0 0) (length 2.54) (name "IN") (number "1"))
              (pin output line (at 5.08 0 180) (length 2.54) (name "OUT") (number "2")))))"#;
        let r = import_symbol_lib(src, Limits::default()).unwrap();
        let d = &r.symbols[0].def;
        assert_eq!(d.graphics.len(), 5, "{:?}", d.graphics);
        // A filled-background polyline stays open; an outline-filled one is a solid polygon.
        assert!(matches!(
            &d.graphics[0],
            Graphic::Polyline { points, stroke }
                if points.len() == 3 && stroke.style == LineStyle::Dashed && stroke.width == 254_000
        ));
        assert!(
            matches!(&d.graphics[1], Graphic::Polygon { fill: true, points, .. } if points.len() == 3)
        );
        // The arc runs counter-clockwise from 0 to 180 degrees through its mid point (0, 1).
        let Graphic::Arc {
            center,
            radius,
            start_deg,
            end_deg,
            ..
        } = &d.graphics[2]
        else {
            panic!("arc expected: {:?}", d.graphics[2]);
        };
        assert_eq!((*center, *radius), (Point::new(0, 0), 1_000_000));
        assert!(start_deg.abs() < 1e-9 && (end_deg - 180.0).abs() < 1e-9);
        assert!(matches!(
            &d.graphics[3],
            Graphic::Circle {
                fill: true,
                radius: 500_000,
                ..
            }
        ));
        assert_eq!(
            d.graphics[4],
            Graphic::Text {
                position: Point::mm(-1.5, 1.0),
                text: "+".into(),
                size: 1_000_000,
                rotation: Rotation::R90,
            }
        );
        assert_eq!(r.report.unsupported.get("symbol_graphics/bezier"), Some(&1));
        // No rectangle: the box holds the drawing.
        assert_eq!((d.body_half_w, d.body_half_h), (2_540_000, 2_540_000));
        // pin_names hide and pin_numbers (hide yes) hide every pin's texts.
        assert!(d.pins.iter().all(|p| !p.name_visible && !p.number_visible));
        assert_eq!(d.pins[1].orientation, PinOrientation::Left);
        // The imported definition is valid as it stands.
        assert!(d.graphics.iter().all(|g| g.validate().is_empty()));
    }

    /// A made-up quad amplifier: four equal units and one with the supplies.
    const QUAD: &str = r#"(kicad_symbol_lib (version 20231120) (generator "x")
      (symbol "QUADAMP" (property "Reference" "U" (at 0 0 0))
        (symbol "QUADAMP_1_1"
          (polyline (pts (xy -5.08 5.08) (xy 5.08 0) (xy -5.08 -5.08) (xy -5.08 5.08)) (fill (type background)))
          (pin output line (at 7.62 0 180) (length 2.54) (name "OUT1") (number "1"))
          (pin input line (at -7.62 -2.54 0) (length 2.54) (name "IN1-") (number "2"))
          (pin input line (at -7.62 2.54 0) (length 2.54) (name "IN1+") (number "3")))
        (symbol "QUADAMP_2_1"
          (polyline (pts (xy -5.08 5.08) (xy 5.08 0) (xy -5.08 -5.08) (xy -5.08 5.08)) (fill (type background)))
          (pin input line (at -7.62 2.54 0) (length 2.54) (name "IN2+") (number "5"))
          (pin input line (at -7.62 -2.54 0) (length 2.54) (name "IN2-") (number "6"))
          (pin output line (at 7.62 0 180) (length 2.54) (name "OUT2") (number "7")))
        (symbol "QUADAMP_3_1"
          (polyline (pts (xy -5.08 5.08) (xy 5.08 0) (xy -5.08 -5.08) (xy -5.08 5.08)) (fill (type background)))
          (pin output line (at 7.62 0 180) (length 2.54) (name "OUT3") (number "8"))
          (pin input line (at -7.62 -2.54 0) (length 2.54) (name "IN3-") (number "9"))
          (pin input line (at -7.62 2.54 0) (length 2.54) (name "IN3+") (number "10")))
        (symbol "QUADAMP_4_1"
          (polyline (pts (xy -5.08 5.08) (xy 5.08 0) (xy -5.08 -5.08) (xy -5.08 5.08)) (fill (type background)))
          (pin input line (at -7.62 2.54 0) (length 2.54) (name "IN4+") (number "12"))
          (pin input line (at -7.62 -2.54 0) (length 2.54) (name "IN4-") (number "13"))
          (pin output line (at 7.62 0 180) (length 2.54) (name "OUT4") (number "14")))
        (symbol "QUADAMP_5_1"
          (pin power_in line (at -2.54 7.62 270) (length 3.81) (name "V+") (number "4"))
          (pin power_in line (at -2.54 -7.62 90) (length 3.81) (name "V-") (number "11")))))"#;

    /// Regression: the units kept their own coordinates, so pins 1, 7, 8 and 14 were one point.
    #[test]
    fn the_units_of_a_symbol_stand_apart_and_keep_their_order() {
        let r = import_symbol_lib(QUAD, Limits::default()).unwrap();
        assert_eq!(r.report.imported(), 1, "{:?}", r.report);
        let d = &r.symbols[0].def;
        let numbers: Vec<&str> = d.pins.iter().map(|p| p.number.as_str()).collect();
        let order = [
            "1", "2", "3", "5", "6", "7", "8", "9", "10", "12", "13", "14", "4", "11",
        ];
        assert_eq!(numbers, order);
        let places: BTreeSet<Point> = d.pins.iter().map(|p| p.position).collect();
        assert_eq!(places.len(), 14);
        // Each unit is below the one before it, its pins as they were to each other, on the grid.
        let at = |n: &str| d.pins.iter().find(|p| p.number == n).unwrap().position;
        for (above, unit) in [("1", "7"), ("7", "8"), ("8", "14"), ("14", "4")] {
            assert!(at(above).y - at(unit).y >= 10_160_000, "{above} {unit}");
        }
        for (plus, out) in [("3", "1"), ("5", "7"), ("10", "8"), ("12", "14")] {
            assert_eq!(at(plus).minus(at(out)), Point::mm(-15.24, 2.54));
        }
        assert!(places
            .iter()
            .all(|p| p.x % 1_270_000 == 0 && p.y % 1_270_000 == 0));
        // Every pin ends at the outside, the supplies too, which stood at the top and bottom.
        let half = 5_080_000;
        let outside = |p: &SymbolPin| p.position.x.abs() >= half;
        assert!(d.pins.iter().all(outside), "{:?}", d.pins);
        assert_eq!(at("4").y, at("11").y);
        // The units carry their letters, and the report lists their pins.
        let letters = d.graphics.iter().filter_map(|g| match g {
            Graphic::Text { text, .. } => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(letters.collect::<Vec<_>>(), ["A", "B", "C", "D", "E"]);
        let notes = r.report.items[0].notes.join("; ");
        assert!(
            notes.contains("5 units") && notes.contains("unit E: 4, 11"),
            "{notes}"
        );
        assert!(r.report.losses().is_empty(), "{:?}", r.report.losses());
    }

    #[test]
    fn what_all_units_share_is_drawn_in_each_and_its_pins_once() {
        let src = r#"(kicad_symbol_lib (symbol "DUAL"
          (symbol "DUAL_0_1" (rectangle (start -2.54 2.54) (end 2.54 -2.54)))
          (symbol "DUAL_0_0" (pin power_in line (at 0 5.08 270) (length 2.54) (name "V") (number "5")))
          (symbol "DUAL_1_1" (pin input line (at -5.08 0 0) (length 2.54) (name "A") (number "1"))
                             (pin output line (at 5.08 0 180) (length 2.54) (name "Y") (number "2")))
          (symbol "DUAL_2_1" (pin input line (at -5.08 0 0) (length 2.54) (name "B") (number "3"))
                             (pin output line (at 5.08 0 180) (length 2.54) (name "Z") (number "4")))))"#;
        let r = import_symbol_lib(src, Limits::default()).unwrap();
        let d = &r.symbols[0].def;
        let boxes = d.graphics.iter();
        let boxes = boxes.filter(|g| matches!(g, Graphic::Rectangle { .. }));
        assert_eq!((boxes.count(), d.pins.len()), (2, 5));
        assert!(symbol_units::clash(&d.pins).is_none());
    }

    #[test]
    fn pins_of_different_names_on_one_point_are_refused() {
        let with = |second: &str| {
            let src = format!(
                r#"(kicad_symbol_lib (symbol "X" (symbol "X_1_1"
                  (pin power_in line (at 0 0 0) (length 2.54) (name "GND") (number "1"))
                  (pin power_in line (at 0 0 0) (length 2.54) (name "{second}") (number "2")))))"#
            );
            import_symbol_lib(&src, Limits::default()).unwrap()
        };
        let r = with("VCC");
        assert!(r.symbols.is_empty());
        let why = r.report.items[0].notes.join("; ");
        assert!(
            why.contains("1 (GND) and 2 (VCC) are on one point"),
            "{why}"
        );
        // Several grounds drawn as one are one net.
        assert_eq!(with("GND").symbols.len(), 1);
    }

    #[test]
    fn symbol_with_wrong_root_or_extends_is_rejected_not_dropped() {
        let r = import_symbol_lib("(something_else)", Limits::default()).unwrap();
        assert_eq!(r.report.rejected(), 1);
        let r = import_symbol_lib(
            r#"(kicad_symbol_lib (symbol "D" (extends "P")))"#,
            Limits::default(),
        )
        .unwrap();
        assert_eq!(r.report.rejected(), 1);
        assert!(import_symbol_lib("(kicad_symbol_lib", Limits::default()).is_err());
    }

    const FP: &str = r#"(footprint "R_0805" (version 20240108) (layer "F.Cu") (descr "resistor 0805")
      (fp_text reference "REF**" (at 0 0) (layer "F.SilkS"))
      (fp_line (start -1.7 -0.95) (end 1.7 -0.95) (layer "F.CrtYd") (width 0.05))
      (fp_line (start 1.7 -0.95) (end 1.7 0.95) (layer "F.CrtYd") (width 0.05))
      (fp_line (start -1 -0.5) (end 1 -0.5) (layer "F.SilkS"))
      (pad "1" smd roundrect (at -0.9125 0) (size 1.025 1.4) (layers "F.Cu" "F.Paste" "F.Mask"))
      (pad "2" smd roundrect (at 0.9125 0 90) (size 1.025 1.4) (layers "F.Cu"))
      (pad "2" smd rect (at 5 0) (size 1 1))
      (pad "" np_thru_hole circle (at 0 3) (size 1 1) (drill 1))
      (model "${KIPRJMOD}/r.step" (offset (xyz 0 0 0))))"#;

    #[test]
    fn footprint_import_keeps_pads_courtyard_and_reports_skips() {
        let r = import_footprint(FP, Limits::default()).unwrap();
        let f = r.footprint.expect("imported");
        // Two pads, the second piece of pad 2 and the unnumbered non-plated hole.
        assert_eq!(f.def.pads.len(), 4);
        assert_eq!(f.def.pads[2].number, "2_2");
        let bare = &f.def.pads[3];
        assert_eq!((bare.number.as_str(), bare.plated), ("MPH1", false));
        assert_eq!((bare.kind, bare.drill), (PadKind::Tht, Some(1_000_000)));
        assert_eq!(f.def.pads[0].shape, PadShape::Rect);
        // Second pad was rotated 90 degrees: width and height swap.
        assert_eq!(f.def.pads[1].size_x, 1_400_000);
        assert_eq!(f.def.pads[1].size_y, 1_025_000);
        assert_eq!(f.def.courtyard_half_w, 1_700_000);
        assert_eq!(f.def.courtyard_half_h, 950_000);
        assert_eq!(f.model_path.as_deref(), Some("${KIPRJMOD}/r.step"));
        assert_eq!(f.description.as_deref(), Some("resistor 0805"));
        let notes = &r.report.items[0].notes;
        assert!(notes.iter().any(|n| n.contains("repeated")));
        assert_eq!(r.report.unsupported.get("footprint/fp_text"), Some(&1));
        assert_eq!(
            r.report
                .unsupported
                .get("footprint_graphics/fp_line:F.SilkS"),
            Some(&1)
        );
    }

    #[test]
    fn oval_drills_and_non_plated_holes_keep_their_shape() {
        let src = r#"(footprint "USB_C"
          (pad "A1" smd rect (at 0 -4) (size 0.3 1.1) (layers "F.Cu"))
          (pad "S1" thru_hole oval (at -4.3 0) (size 1 2.1) (drill oval 0.6 1.7) (layers "*.Cu"))
          (pad "S1" thru_hole oval (at 4.3 0 90) (size 2.1 1) (drill oval 1.7 0.6) (layers "*.Cu"))
          (pad "" np_thru_hole circle (at -2.9 -3) (size 0.65 0.65) (drill 0.65) (layers "*.Cu"))
          (pad "" np_thru_hole oval (at 2.9 -3) (size 1.4 1) (drill oval 1.4 1) (layers "*.Cu")))"#;
        let f = import_footprint(src, Limits::default())
            .unwrap()
            .footprint
            .expect("imported");
        let slot = |length, axis| Some(Slot { length, axis });
        let got: Vec<_> = f
            .def
            .pads
            .iter()
            .map(|p| (p.number.as_str(), p.drill, p.slot, p.plated))
            .collect();
        assert_eq!(
            got,
            vec![
                ("A1", None, None, true),
                ("S1", Some(600_000), slot(1_700_000, SlotAxis::Y), true),
                ("S1_2", Some(600_000), slot(1_700_000, SlotAxis::Y), true),
                ("MPH1", Some(650_000), None, false),
                ("MPH2", Some(1_000_000), slot(1_400_000, SlotAxis::X), false),
            ]
        );
        assert!(f.def.pads.iter().all(|p| p.hole_problems().is_empty()));
        // The file is Y down: holes move with their pads, and a slot keeps its axis.
        assert_eq!(f.def.pads[0].position, Point::mm(0.0, 4.0));
        assert_eq!(f.def.pads[3].position, Point::mm(-2.9, 3.0));
        assert_eq!(f.def.pads[4].position, Point::mm(2.9, 3.0));
    }

    /// A buck's thermal pad drawn in two pieces with vias, and an opening only in the stencil.
    #[test]
    fn copper_that_repeats_a_number_is_kept_on_one_pin() {
        let src = r#"(footprint "SPLIT"
          (pad "1" smd rect (at -2 0) (size 1 0.6) (layers "F.Cu" "F.Paste" "F.Mask"))
          (pad "9" thru_hole circle (at 0 0.5) (size 0.5 0.5) (drill 0.2) (layers "*.Cu"))
          (pad "9" smd rect (at 0 -0.5) (size 2 0.9) (layers "F.Cu" "F.Mask"))
          (pad "9" smd rect (at 0 0.5) (size 2 0.9) (layers "F.Cu" "F.Mask"))
          (pad "9" smd rect (at 0 0) (size 0.8 0.8) (layers "F.Paste")))"#;
        let r = import_footprint(src, Limits::default()).unwrap();
        let def = r.footprint.expect("imported").def;
        let numbers: Vec<&str> = def.pads.iter().map(|p| p.number.as_str()).collect();
        assert_eq!(numbers, ["1", "9", "9_2"]);
        assert!(def.is_surface_mount());
        let notes = r.report.items[0].notes.join("; ");
        assert!(notes.contains("1 thermal vias inside pad 9"), "{notes}");
        assert!(notes.contains("stencil"), "{notes}");
        let pin = |n: &str| SymbolPin::new(n, n, PinType::Passive, Point::new(0, 0));
        let symbol = SymbolDef::boxed(vec![pin("1"), pin("9")], 1, 1);
        let map = crate::pinmap::suggest_by_number(&symbol, &def);
        assert_eq!(map["9"], ["9", "9_2"]);
    }

    /// A barrel jack: pad 1 at the origin, the body to one side.
    #[test]
    fn a_courtyard_off_the_origin_keeps_its_size() {
        let src = r#"(footprint "JACK"
          (fp_rect (start -1.5 -4) (end 12.5 6) (layer "F.CrtYd"))
          (pad "1" thru_hole rect (at 0 0) (size 2 2) (drill 1) (layers "*.Cu")))"#;
        let r = import_footprint(src, Limits::default()).unwrap();
        let def = r.footprint.expect("imported").def;
        assert_eq!(
            (def.courtyard_half_w, def.courtyard_half_h),
            (7_000_000, 5_000_000)
        );
        // The file's courtyard middle is (5.5, 1) with Y down, so pad 1 is at (-5.5, +1).
        assert_eq!(def.pads[0].position, Point::mm(-5.5, 1.0));
        assert!(r.report.items[0].notes[0].contains("not centred"));
    }

    fn footprint_of(body: &str) -> (FootprintImport, ImportReport) {
        let src = format!(
            r#"(footprint "T" {body} (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu" "F.Mask")))"#
        );
        let r = import_footprint(&src, Limits::default()).unwrap();
        (r.footprint.expect("imported"), r.report)
    }

    /// Regression: the courtyard of a shield frame came in as its filled bounding box, so every
    /// part inside it was reported as an overlap.
    #[test]
    fn a_ring_courtyard_comes_in_as_a_ring() {
        let square = |r: f64| {
            let c = [(-r, -r), (r, -r), (r, r), (-r, r)];
            let line = |i: usize| {
                let ((x0, y0), (x1, y1)) = (c[i], c[(i + 1) % 4]);
                format!(r#"(fp_line (start {x0} {y0}) (end {x1} {y1}) (layer "F.CrtYd"))"#)
            };
            // Out of order, as libraries write them.
            [2, 0, 3, 1].map(line).concat()
        };
        let (f, report) = footprint_of(&(square(10.0) + &square(8.5)));
        assert_eq!(f.def.courtyard.len(), 1);
        assert_eq!(f.def.courtyard[0].holes.len(), 1);
        assert_eq!(f.def.courtyard_half_w, 10_000_000);
        let area = f.def.courtyard_area();
        assert!(!area.contains(Point::mm(0.0, 0.0)) && area.contains(Point::mm(9.0, 0.0)));
        assert!(f.def.cavity().is_some());
        assert_eq!(f.def.shape_problems(), Vec::<String>::new());
        assert!(report.losses().is_empty(), "{:?}", report.losses());
        // One plain square needs no shape of its own.
        assert!(footprint_of(&square(10.0)).0.def.courtyard.is_empty());
    }

    #[test]
    fn circles_and_arcs_of_a_courtyard_are_kept() {
        let (f, _) = footprint_of(
            r#"(fp_circle (center 2 0) (end 5 0) (layer "F.CrtYd")) (fp_circle (center 2 0) (end 4 0) (layer "F.CrtYd"))"#,
        );
        let ring = &f.def.courtyard[0];
        let radius = |l: &CourtyardLoop| l.as_circle().map(|c| c.1);
        assert_eq!(radius(&ring.outline), Some(3_000_000));
        assert_eq!(radius(&ring.holes[0]), Some(2_000_000));
        // A slot shape: two lines and two half circles, in both ways KiCad writes an arc.
        let slot = |arcs: &str| {
            format!(
                r#"(fp_line (start -2 -1) (end 2 -1) (layer "F.CrtYd")) (fp_line (start 2 1) (end -2 1) (layer "F.CrtYd")) {arcs}"#
            )
        };
        for arcs in [
            r#"(fp_arc (start 2 -1) (mid 3 0) (end 2 1) (layer "F.CrtYd")) (fp_arc (start -2 1) (mid -3 0) (end -2 -1) (layer "F.CrtYd"))"#,
            r#"(fp_arc (start 2 0) (end 2 -1) (angle 180) (layer "F.CrtYd")) (fp_arc (start -2 0) (end -2 1) (angle 180) (layer "F.CrtYd"))"#,
        ] {
            let (f, report) = footprint_of(&slot(arcs));
            assert!(report.losses().is_empty(), "{:?}", report.losses());
            let half = (f.def.courtyard_half_w, f.def.courtyard_half_h);
            assert!((half.0 - 3_000_000).abs() < 20_000, "{half:?}");
            assert!((half.1 - 1_000_000).abs() < 20_000, "{half:?}");
            let area = f.def.courtyard_area();
            assert!(area.contains(Point::mm(2.8, 0.0)), "{arcs}");
            assert!(!area.contains(Point::mm(2.9, 0.9)), "{arcs}");
            assert_eq!(f.def.shape_problems(), Vec::<String>::new());
        }
    }

    #[test]
    fn lines_that_do_not_close_fall_back_to_their_box_and_say_so() {
        let (f, report) = footprint_of(
            r#"(fp_line (start -3 -2) (end 3 -2) (layer "F.CrtYd")) (fp_line (start 3 -2) (end 3 2) (layer "F.CrtYd"))"#,
        );
        assert!(f.def.courtyard.is_empty());
        assert_eq!(f.def.courtyard_half_w, 3_000_000);
        let notes = &report.items[0].notes;
        assert!(
            notes.iter().any(|n| n.contains("closed loops")),
            "{notes:?}"
        );
    }

    /// Regression: the pads on the far side of an edge connector came in on the near one.
    #[test]
    fn pads_keep_their_side() {
        let src = r#"(footprint "EDGE"
          (pad "1" smd rect (at 0 0) (size 1 3) (layers "F.Cu" "F.Mask"))
          (pad "2" smd rect (at -3 0) (size 1 3) (layers "F.Cu" "F.Mask"))
          (pad "3" smd rect (at -3 0) (size 1 3) (layers "B.Cu" "B.Mask")))"#;
        let def = import_footprint(src, Limits::default()).unwrap();
        let def = def.footprint.expect("imported").def;
        let sides: Vec<PadSide> = def.pads.iter().map(|p| p.side).collect();
        assert_eq!(sides, [PadSide::Front, PadSide::Front, PadSide::Back]);
        assert!(def.stacked_pads().is_empty());
    }

    #[test]
    fn keep_out_areas_come_in_and_copper_areas_are_reported() {
        let (f, report) = footprint_of(
            r#"(zone (net 0) (layers "F.Cu") (keepout (tracks not_allowed) (vias not_allowed) (pads allowed) (copperpour not_allowed) (footprints allowed))
                 (polygon (pts (xy 1 1) (xy 3 1) (xy 3 2) (xy 1 2))))
               (zone (net 1) (layers "F.Cu") (polygon (pts (xy 1 1) (xy 3 1) (xy 3 2))))"#,
        );
        let [k] = &f.def.keepouts[..] else {
            panic!("{:?}", f.def.keepouts);
        };
        assert_eq!(k.layers, [KeepoutLayer::Front]);
        assert_eq!(k.forbid.len(), 3);
        assert_eq!(k.outline[0], Point::mm(1.0, -1.0));
        let losses = report.losses();
        assert_eq!(losses.len(), 1, "{losses:?}");
    }

    #[test]
    fn a_stated_height_is_read_and_flagged_as_assumed() {
        for (body, want) in [
            (r#"(property "Height" "5.4mm")"#, Some(5.4)),
            (r#"(property "MAXIMUM_PACKAGE_HEIGHT" "1.2")"#, Some(1.2)),
            (r#"(model "${X}/Relay_10x20mm_H11.5mm.step")"#, Some(11.5)),
            (r#"(model "${X}/CP_Elec_6.3x5.8.wrl")"#, Some(5.8)),
            (
                r#"(descr "Coil, 4x4mm, height 2.1 mm, magnetic")"#,
                Some(2.1),
            ),
            (r#"(descr "Socket, stacking height 4 mm")"#, None),
            (r#"(descr "Coil 4x4mm") (model "${X}/L_4x4.step")"#, None),
        ] {
            let (f, report) = footprint_of(body);
            assert_eq!(f.def.body_height, want.map(crate::geom::mm), "{body}");
            assert_eq!(f.def.body_height_assumed, want.is_some());
            let notes = report.items[0].notes.join("; ");
            assert_eq!(notes.contains("assumed"), want.is_some(), "{notes}");
        }
    }

    #[test]
    fn a_derived_symbol_has_its_parents_pins_and_its_own_value() {
        let src = r#"(kicad_symbol_lib (version 20231120) (generator "x")
          (symbol "SMAJ5.0A" (property "Reference" "D" (at 0 0 0)) (property "Value" "SMAJ5.0A" (at 0 0 0))
            (property "Datasheet" "https://example.com/smaj.pdf" (at 0 0 0))
            (symbol "SMAJ5.0A_1_1"
              (rectangle (start -1 -1) (end 1 1))
              (pin passive line (at -3.81 0 0) (length 2.54) (name "K") (number "1"))
              (pin passive line (at 3.81 0 180) (length 2.54) (name "A") (number "2"))))
          (symbol "SMAJ12A" (extends "SMAJ5.0A") (property "Value" "SMAJ12A" (at 0 0 0)))
          (symbol "LOOP" (extends "LOOP")))"#;
        let r = import_symbol_lib(src, Limits::default()).unwrap();
        assert_eq!(r.symbols.len(), 2);
        let d = &r.symbols[1];
        assert_eq!((d.name.as_str(), d.def.pins.len()), ("SMAJ12A", 2));
        assert_eq!(d.def.pins[0].name, "K");
        assert_eq!(d.value.as_deref(), Some("SMAJ12A"));
        assert_eq!(d.refdes_prefix.as_deref(), Some("D"));
        assert_eq!(d.datasheet, r.symbols[0].datasheet);
        assert_eq!(r.report.rejected(), 1, "{:?}", r.report);
    }

    /// KiCad's `MountingHole:MountingHole_3.2mm_M3` with `Mechanical:MountingHole`: one
    /// unnumbered non-plated hole and a symbol without pins.
    #[test]
    fn a_non_plated_mounting_hole_imports() {
        let fp = r#"(footprint "MountingHole_3.2mm_M3" (layer "F.Cu")
          (fp_circle (center 0 0) (end 3.45 0) (layer "F.CrtYd"))
          (pad "" np_thru_hole circle (at 0 0) (size 3.2 3.2) (drill 3.2) (layers "*.Cu" "*.Mask")))"#;
        let fp = import_footprint(fp, Limits::default()).unwrap();
        let fp = fp.footprint.expect("imported").def;
        assert_eq!(
            (fp.courtyard_half_w, fp.courtyard_half_h),
            (3_450_000, 3_450_000)
        );
        assert_eq!(fp.pads.len(), 1);
        assert!(!fp.pads[0].plated && fp.pads[0].drill == Some(3_200_000));
        let sym = r#"(kicad_symbol_lib (symbol "MountingHole"
          (property "Reference" "H" (at 0 5.08 0))
          (symbol "MountingHole_0_1" (circle (center 0 0) (radius 1.27)
            (stroke (width 1.27) (type default)) (fill (type none))))))"#;
        let sym = import_symbol_lib(sym, Limits::default()).unwrap();
        assert_eq!(sym.report.rejected(), 0, "{:?}", sym.report);
        let mut part = crate::builtin::get("R_0603").unwrap();
        part.symbol = sym.symbols[0].def.clone();
        part.pin_map.clear();
        // Without pins, copper pads cannot be connected to anything.
        assert_eq!(part.validate().len(), 1, "{:?}", part.validate());
        part.footprint = fp;
        assert_eq!(part.validate(), Vec::<String>::new());
        assert!(!crate::pinmap::check_component(&part).blocking());
    }

    #[test]
    fn footprint_without_pads_or_with_wrong_root_is_rejected() {
        let r = import_footprint(r#"(footprint "X")"#, Limits::default()).unwrap();
        assert!(r.footprint.is_none());
        assert_eq!(r.report.rejected(), 1);
        let r = import_footprint("(nope)", Limits::default()).unwrap();
        assert!(r.footprint.is_none());
    }

    #[test]
    fn sanitize_item_id_is_safe() {
        assert_eq!(sanitize_item_id("R 0805:x"), "R_0805_x");
        assert_eq!(sanitize_item_id("../etc"), "._/etc");
        assert_eq!(sanitize_item_id(""), "_");
    }

    #[test]
    fn one_symbol_is_taken_from_a_library_with_its_parents() {
        let src = r#"(kicad_symbol_lib (version 1)
  (symbol "A ) \"1\"" (property "Reference" "U"))
  (symbol "BASE" (symbol "BASE_1_1" (pin input line (at 0 0 0) (length 2.54) (name "x") (number "1"))))
  (symbol "MID" (extends "BASE"))
  (symbol "TOP" (extends "MID") (property "Value" "TOP"))
  (symbol "LOST" (extends "GONE")))"#;
        let names: Vec<String> = symbol_index(src).into_iter().map(|(n, _)| n).collect();
        assert_eq!(names, ["A ) \"1\"", "BASE", "MID", "TOP", "LOST"]);
        let small = symbol_text(src, "TOP").unwrap();
        assert_eq!(symbol_index(&small).len(), 3);
        let r = import_symbol_lib(&small, Limits::default()).unwrap();
        let top = r.symbols.iter().find(|s| s.name == "TOP").unwrap();
        assert_eq!(top.def.pins.len(), 1);
        assert!(symbol_text(src, "NOPE").is_none());
        let r = import_symbol_lib(&symbol_text(src, "LOST").unwrap(), Limits::default()).unwrap();
        assert!(r.report.items[0].notes[0].contains("GONE"));
    }

    #[test]
    fn losses_name_zones_silkscreen_and_rounded_pads() {
        let src = r#"(footprint "X" (layer "F.Cu")
  (fp_line (start 0 0) (end 1 0) (layer "F.SilkS"))
  (zone (net 0)) (zone (net 0))
  (pad "1" smd roundrect (at 0 0) (size 1 1) (layers "F.Cu")))"#;
        let r = import_footprint(src, Limits::default()).unwrap();
        let losses = r.report.losses().join("; ");
        for want in ["2 copper or keep-out", "1 silkscreen", "1 rounded pad"] {
            assert!(losses.contains(want), "{want}: {losses}");
        }
        let plain = r#"(footprint "X" (pad "1" smd rect (at 0 0) (size 1 1) (layers "F.Cu")))"#;
        let r = import_footprint(plain, Limits::default()).unwrap();
        assert!(r.report.losses().is_empty(), "{:?}", r.report);
    }
}
