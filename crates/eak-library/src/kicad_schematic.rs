//! KiCad `.kicad_sch` export: one file per EAK sheet.
//!
//! EAK sheets are flat and joined by name. A project with one sheet becomes one file. A project
//! with more becomes a root file that holds only hierarchical sheet references, plus one file per
//! sheet, so objects of different sheets never share a page. A label that reaches other sheets is
//! written as a global label, which joins across files; a sheet-local label joins only in its file.
//!
//! Every file embeds the symbols it uses, so KiCad finds the pins, and with them the nets, without
//! a library. They carry the library nickname `EAK`.
//!
//! Coordinates are converted with `crate::kicad::xy_down`, as in `crate::kicad_project`.

use crate::kicad::{quote, symbols_text, xy_down, GENERATOR};
use crate::kicad_project::lose;
use eak_core::geom::{point_segment_distance, Point};
use eak_core::kicad_import::SymbolImport;
use eak_core::{ComponentDef, Project, SymbolInstance, ON_SEGMENT_TOL_NM};
use eak_engineering::netlist;
use eak_engineering::schematic_draw::junctions;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// One file of a schematic export.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchematicFile {
    pub file_name: String,
    /// The EAK sheet the file holds; `None` for the root of a project with several sheets.
    pub sheet_id: Option<String>,
    pub text: String,
    /// One plain sentence per lost or approximated value.
    pub losses: Vec<String>,
}

/// Write the schematic as `<stem>.kicad_sch`, which is the file to open, and one
/// `<stem>-sheet-N.kicad_sch` per sheet when there are several.
pub fn export_kicad_sch(project: &Project, stem: &str) -> Vec<SchematicFile> {
    let root = uuid("root", &project.id);
    let root_file = format!("{stem}.kicad_sch");
    let sheets = sheets(project);
    let global = global_labels(project);
    if let [(id, _)] = &sheets[..] {
        let path = format!("/{root}");
        let file = sheet_file(project, id, root_file, &root, &path, stem, &global);
        return vec![file];
    }

    let mut text = header(&root);
    let mut files = Vec::new();
    for (i, (id, name)) in sheets.iter().enumerate() {
        let file_name = format!("{stem}-sheet-{}.kicad_sch", i + 1);
        let reference = uuid("sheet", id);
        // Boxes of 60 x 20 mm, three in a row (millimetres, Y down).
        let (x, y) = (25 + i % 3 * 80, 30 + i / 3 * 40);
        writeln!(text, "  (sheet (at {x} {y}) (size 60 20)").unwrap();
        writeln!(text, "    (uuid \"{reference}\")").unwrap();
        for (key, value, at) in [
            ("Sheetname", name.as_str(), y - 1),
            ("Sheetfile", file_name.as_str(), y + 22),
        ] {
            let value = quote(value);
            writeln!(text, "    (property \"{key}\" {value} (at {x} {at} 0))").unwrap();
        }
        let page = i + 2;
        writeln!(
            text,
            "    (instances (project {} (path \"/{root}\" (page \"{page}\"))))",
            quote(stem)
        )
        .unwrap();
        writeln!(text, "  )").unwrap();
        let own = uuid("file", id);
        let path = format!("/{root}/{reference}");
        let file = sheet_file(project, id, file_name, &own, &path, stem, &global);
        files.push(file);
    }
    text.push_str(ROOT_PAGE);
    let root = SchematicFile {
        file_name: root_file,
        sheet_id: None,
        text,
        losses: Vec::new(),
    };
    files.insert(0, root);
    files
}

/// End of the root file: its own page number.
const ROOT_PAGE: &str = "  (sheet_instances (path \"/\" (page \"1\")))\n)\n";

fn header(own: &str) -> String {
    let version = "(kicad_sch (version 20231120)";
    format!("{version} (generator {GENERATOR})\n  (uuid \"{own}\")\n")
}

/// A UUID made from what it names, so that a repeated export gives the same files.
fn uuid(kind: &str, key: &str) -> String {
    let h = format!("{:x}", Sha256::digest(format!("eak:{kind}:{key}")));
    let (a, b, c, d, e) = (&h[..8], &h[8..12], &h[13..16], &h[17..20], &h[20..32]);
    // Version 8 (custom content), variant 1.
    format!("{a}-{b}-8{c}-8{d}-{e}")
}

/// Id and file-unique name of every sheet, in sheet order. Objects on a sheet that does not exist
/// get a page of their own instead of being dropped. Never empty.
fn sheets(project: &Project) -> Vec<(String, String)> {
    let sch = &project.schematic;
    let mut found: Vec<(&str, &str)> = project
        .sheets_in_order()
        .into_iter()
        .map(|s| (s.id.as_str(), s.name.trim()))
        .collect();
    let symbols = sch.symbols.values().map(|s| s.sheet_id.as_str());
    let wires = sch.wires.values().map(|w| w.sheet_id.as_str());
    let labels = sch.labels.values().map(|l| l.sheet_id.as_str());
    let used: BTreeSet<&str> = symbols.chain(wires).chain(labels).collect();
    for id in used {
        if !sch.sheets.contains_key(id) {
            found.push((id, id));
        }
    }
    if found.is_empty() {
        found.push(("", ""));
    }
    let mut taken = BTreeSet::new();
    let mut out = Vec::new();
    for (i, (id, name)) in found.into_iter().enumerate() {
        // A slash separates the levels of a sheet path.
        let base = match name {
            "" => format!("Sheet {}", i + 1),
            name => name.replace('/', "_"),
        };
        let mut unique = base.clone();
        let mut n = 2;
        while !taken.insert(unique.to_lowercase()) {
            unique = format!("{base} ({n})");
            n += 1;
        }
        out.push((id.to_string(), unique));
    }
    out
}

/// How EAK's netlist treats the labels, which decides how each is written.
struct Labels {
    /// (sheet, name) of every label that reaches other sheets. One global label makes its
    /// namesakes on the sheet global, and an exported bus does so for its members.
    global: BTreeSet<(String, String)>,
    /// Labels on a bus: ports of the bus, not names of a wire.
    bus_ports: BTreeSet<String>,
}

fn global_labels(project: &Project) -> Labels {
    let sch = &project.schematic;
    let buses = netlist::build(project).buses;
    let mut out = Labels {
        global: BTreeSet::new(),
        bus_ports: BTreeSet::new(),
    };
    for (id, bus) in &buses {
        out.bus_ports.extend(bus.port_label_ids.iter().cloned());
        let Some(sheet) = sch.buses.get(id).map(|b| &b.sheet_id) else {
            continue;
        };
        if bus.exported {
            for member in bus.members.iter().flatten() {
                out.global.insert((sheet.clone(), member.clone()));
            }
        }
    }
    for l in sch.labels.values() {
        if l.connects_globally() && !out.bus_ports.contains(&l.id) {
            out.global.insert((l.sheet_id.clone(), l.name.clone()));
        }
    }
    out
}

/// Angle and mirror clause of a placed symbol. EAK mirrors a symbol and then rotates it; the
/// file rotates first and mirrors last, so a mirrored symbol turns the other way.
fn symbol_orientation(sym: &SymbolInstance) -> (u32, &'static str) {
    let deg = sym.rotation.degrees();
    if sym.mirror {
        ((360 - deg) % 360, " (mirror y)")
    } else {
        (deg, "")
    }
}

/// Nickname of the library the embedded symbols and the footprints belong to.
const LIBRARY: &str = "EAK:";

/// A name that is legal inside a KiCad library identifier.
fn legal_name(name: &str) -> String {
    let legal = |c: char| match c {
        '.' | '_' | '+' | '-' => c,
        c if c.is_ascii_alphanumeric() => c,
        _ => '_',
    };
    let out: String = name.chars().map(legal).collect();
    if out.is_empty() {
        "part".into()
    } else {
        out
    }
}

/// Library name of every component the schematic uses, by component id. Two ids never share one.
fn symbol_names(project: &Project) -> BTreeMap<&str, String> {
    let symbols = project.schematic.symbols.values();
    let ids: BTreeSet<&str> = symbols.map(|s| s.component_id.as_str()).collect();
    let mut taken = BTreeSet::new();
    let mut out = BTreeMap::new();
    for id in ids {
        let base = legal_name(id);
        let mut name = base.clone();
        let mut n = 2;
        while !taken.insert(name.clone()) {
            name = format!("{base}_{n}");
            n += 1;
        }
        out.insert(id, name);
    }
    out
}

fn footprint_name(def: &ComponentDef) -> String {
    format!("{LIBRARY}{}", legal_name(&def.footprint.name))
}

fn library_symbol(name: &str, def: &ComponentDef) -> SymbolImport {
    let prefix = def.refdes_prefix.trim();
    SymbolImport {
        name: name.into(),
        item_id: name.into(),
        def: def.symbol.clone(),
        footprint: Some(footprint_name(def)),
        datasheet: def.datasheet.clone(),
        refdes_prefix: Some(prefix.to_string()).filter(|p| !p.is_empty()),
        value: Some(def.default_value.clone()),
    }
}

/// The number each pad gets in KiCad, which joins pins to pads by number: that of the pin it
/// belongs to, so a pin on several pads or balls gives them all one number. The second value lists
/// the pins that are left without a pad because they share one with an earlier pin.
pub(crate) fn kicad_pads(def: &ComponentDef) -> (BTreeMap<String, String>, Vec<String>) {
    let mut names: BTreeMap<String, String> = BTreeMap::new();
    let mut without = vec![];
    for pin in &def.symbol.pins {
        let pads = def.pin_map.get(&pin.number).map_or(&[][..], Vec::as_slice);
        let free: Vec<&String> = pads.iter().filter(|p| !names.contains_key(*p)).collect();
        if free.is_empty() && !pads.is_empty() {
            without.push(pin.number.clone());
        }
        names.extend(free.into_iter().map(|p| (p.clone(), pin.number.clone())));
    }
    for pad in &def.footprint.pads {
        let number = &pad.number;
        if !names.contains_key(number) {
            // An unused pad must not look like the pad of a pin with its number.
            let taken = def.symbol.pins.iter().any(|p| p.number == *number);
            let name = if taken {
                format!("{number}_NC")
            } else {
                number.clone()
            };
            names.insert(number.clone(), name);
        }
    }
    (names, without)
}

/// `a`-`b` cut at every point of `cuts` that lies on it. KiCad joins wires only where they end, so
/// a junction in the middle of an unbroken wire connects nothing. A label may sit anywhere on it.
fn pieces(a: Point, b: Point, cuts: &[Point]) -> Vec<(Point, Point)> {
    let on_wire = |p: &Point| point_segment_distance(*p, a, b) <= ON_SEGMENT_TOL_NM;
    let mut stops: Vec<Point> = cuts.iter().copied().filter(on_wire).collect();
    stops.extend([a, b]);
    stops.sort_by(|p, q| a.dist(*p).total_cmp(&a.dist(*q)));
    stops.dedup();
    stops.windows(2).map(|w| (w[0], w[1])).collect()
}

/// One sheet. `own` is the file's UUID and `path` the UUID path from the root to the sheet.
fn sheet_file(
    project: &Project,
    sheet: &str,
    file_name: String,
    own: &str,
    path: &str,
    stem: &str,
    labels: &Labels,
) -> SchematicFile {
    let sch = &project.schematic;
    let mut out = header(own);
    let mut losses = Vec::new();

    let names = symbol_names(project);
    let placed = sch.symbols.values().filter(|s| s.sheet_id == sheet);
    let used: BTreeSet<&str> = placed.map(|s| s.component_id.as_str()).collect();
    let mut embedded = Vec::new();
    for id in used {
        if let Some(def) = project.library.get(id) {
            embedded.push(library_symbol(&names[id], def));
            let without = kicad_pads(def).1;
            if !without.is_empty() {
                losses.push(format!(
                    "{id}: pin(s) {} share a pad with another pin; KiCad gives a pad one number, so they have none",
                    without.join(", ")
                ));
            }
        }
    }
    // What the symbol writer reports concerns reading the drawing back into EAK, not the nets.
    let symbols = symbols_text(LIBRARY, &embedded, &mut Vec::new());
    out.push_str("  (lib_symbols\n");
    out.push_str(&symbols);
    out.push_str("  )\n");

    let mut pins = Vec::new();
    for sym in sch.symbols.values().filter(|s| s.sheet_id == sheet) {
        let def = project.library.get(&sym.component_id);
        match def {
            Some(def) => {
                let placed = def.symbol.pins.iter().map(|p| sym.place(p.position));
                pins.extend(placed);
            }
            None => losses.push(format!(
                "{}: component {} is not in the project library; it has no pins, so nothing connects to it",
                sym.refdes, sym.component_id
            )),
        }
        let (rot, mirror) = symbol_orientation(sym);
        writeln!(
            out,
            "  (symbol (lib_id {}) (at {} {rot}){mirror}",
            quote(&format!("{LIBRARY}{}", names[sym.component_id.as_str()])),
            xy_down(sym.position)
        )
        .unwrap();
        let id = uuid("symbol", &sym.id);
        writeln!(out, "    (unit 1) (in_bom yes) (on_board yes)").unwrap();
        writeln!(out, "    (uuid \"{id}\")").unwrap();
        // Field positions are absolute on the sheet: the value sits 2 mm below the reference.
        let below = Point::new(sym.position.x, sym.position.y - 2_000_000);
        let value = sym.value_text();
        for (key, text, at) in [
            ("Reference", &sym.refdes, sym.position),
            ("Value", &value, below),
        ] {
            writeln!(
                out,
                "    (property \"{key}\" {} (at {} 0))",
                quote(text),
                xy_down(at)
            )
            .unwrap();
        }
        if let Some(def) = def {
            writeln!(
                out,
                "    (property \"Footprint\" {} (at {} 0) (effects (font (size 1.27 1.27)) (hide yes)))",
                quote(&footprint_name(def)),
                xy_down(sym.position)
            )
            .unwrap();
        }
        writeln!(
            out,
            "    (instances (project {} (path \"{path}\" (reference {}) (unit 1))))",
            quote(stem),
            quote(&sym.refdes)
        )
        .unwrap();
        writeln!(out, "  )").unwrap();
    }

    let wires = sch.wires.values().filter(|w| w.sheet_id == sheet);
    let lines: Vec<(Point, Point)> = wires.clone().map(|w| (w.a, w.b)).collect();
    let dots = junctions(&lines, &pins);
    for w in wires {
        for (i, (a, b)) in pieces(w.a, w.b, &dots).into_iter().enumerate() {
            let id = match i {
                0 => uuid("wire", &w.id),
                _ => uuid("wire", &format!("{} {i}", w.id)),
            };
            let (a, b) = (xy_down(a), xy_down(b));
            writeln!(out, "  (wire (pts (xy {a}) (xy {b})) (uuid \"{id}\"))").unwrap();
        }
    }
    for at in dots {
        let at = xy_down(at);
        let id = uuid("junction", &format!("{sheet} {at}"));
        writeln!(out, "  (junction (at {at}) (diameter 0) (uuid \"{id}\"))").unwrap();
    }

    let mut lost_marks = 0;
    for nc in sch.no_connects.values() {
        let sym = sch.symbols.get(&nc.symbol_id);
        let Some(sym) = sym.filter(|s| s.sheet_id == sheet) else {
            continue;
        };
        match project.pin_position(sym, &nc.pin) {
            Some(at) => {
                let (at, id) = (xy_down(at), uuid("no_connect", &nc.id));
                writeln!(out, "  (no_connect (at {at}) (uuid \"{id}\"))").unwrap();
            }
            None => lost_marks += 1,
        }
    }

    let mut ports = 0;
    for l in sch.labels.values().filter(|l| l.sheet_id == sheet) {
        if labels.bus_ports.contains(&l.id) {
            ports += 1;
            continue;
        }
        let key = (l.sheet_id.clone(), l.name.clone());
        let head = if labels.global.contains(&key) {
            "global_label"
        } else {
            "label"
        };
        writeln!(
            out,
            "  ({head} {} (at {} 0) (uuid \"{}\"))",
            quote(&l.name),
            xy_down(l.position),
            uuid("label", &l.id)
        )
        .unwrap();
    }

    let buses = sch.buses.values().filter(|b| b.sheet_id == sheet);
    let entries = sch.bus_entries.values().filter(|e| e.sheet_id == sheet);
    let graphics = sch.graphics.values().filter(|g| g.sheet_id == sheet);
    lose(&mut losses, lost_marks, "no-connect markers");
    lose(&mut losses, buses.count(), "buses");
    lose(&mut losses, ports, "bus ports");
    lose(&mut losses, entries.count(), "bus entries");
    lose(&mut losses, graphics.count(), "sheet drawings");

    if path.matches('/').count() == 1 {
        out.push_str(ROOT_PAGE);
    } else {
        out.push_str(")\n");
    }
    SchematicFile {
        file_name,
        sheet_id: Some(sheet.to_string()),
        text: out,
        losses,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_pad_of_a_pin_gets_the_number_of_that_pin() {
        // The tab, pad 4, belongs to pin 2.
        let mut d = eak_core::builtin::get("AMS1117-3.3_SOT-223").unwrap();
        let (names, without) = kicad_pads(&d);
        assert_eq!((&*names["2"], &*names["4"]), ("2", "2"));
        assert!(without.is_empty());
        // Pin 3 on pad 1 with pin 1: KiCad has no way to say it. Pad 3 is then nobody's.
        d.pin_map.insert("3".into(), vec!["1".into()]);
        let (names, without) = kicad_pads(&d);
        assert_eq!(without, ["3"]);
        assert_eq!(names["3"], "3_NC");
    }
}
