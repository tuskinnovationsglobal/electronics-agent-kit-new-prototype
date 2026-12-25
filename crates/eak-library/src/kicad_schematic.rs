//! KiCad `.kicad_sch` export: one file per EAK sheet.
//!
//! EAK sheets are flat and joined by name. A project with one sheet becomes one file. A project
//! with more becomes a root file that holds only hierarchical sheet references, plus one file per
//! sheet, so objects of different sheets never share a page. A label that reaches other sheets is
//! written as a global label, which joins across files; a sheet-local label joins only in its file.
//!
//! Coordinates are converted with `crate::kicad::xy_down`, as in `crate::kicad_project`.

use crate::kicad::{quote, xy_down, GENERATOR};
use crate::kicad_project::lose;
use eak_core::geom::Point;
use eak_core::{Project, SymbolInstance};
use eak_engineering::netlist;
use eak_engineering::schematic_draw::junctions;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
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

    let mut pins = Vec::new();
    let mut symbols = 0;
    for sym in sch.symbols.values().filter(|s| s.sheet_id == sheet) {
        symbols += 1;
        match project.library.get(&sym.component_id) {
            Some(def) => {
                let placed = def.symbol.pins.iter().map(|p| sym.place(p.position));
                pins.extend(placed);
            }
            None => losses.push(format!(
                "{}: component {} is not in the project library",
                sym.refdes, sym.component_id
            )),
        }
        let (rot, mirror) = symbol_orientation(sym);
        writeln!(
            out,
            "  (symbol (lib_id {}) (at {} {rot}){mirror}",
            quote(&sym.component_id),
            xy_down(sym.position)
        )
        .unwrap();
        let id = uuid("symbol", &sym.id);
        writeln!(out, "    (unit 1) (in_bom yes) (on_board yes)").unwrap();
        writeln!(out, "    (uuid \"{id}\")").unwrap();
        // Field positions are absolute on the sheet: the value sits 2 mm below the reference.
        let below = Point::new(sym.position.x, sym.position.y - 2_000_000);
        for (key, text, at) in [
            ("Reference", &sym.refdes, sym.position),
            ("Value", &sym.value, below),
        ] {
            writeln!(
                out,
                "    (property \"{key}\" {} (at {} 0))",
                quote(text),
                xy_down(at)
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

    let mut wires = Vec::new();
    for w in sch.wires.values().filter(|w| w.sheet_id == sheet) {
        wires.push((w.a, w.b));
        writeln!(
            out,
            "  (wire (pts (xy {}) (xy {})) (uuid \"{}\"))",
            xy_down(w.a),
            xy_down(w.b),
            uuid("wire", &w.id)
        )
        .unwrap();
    }
    for at in junctions(&wires, &pins) {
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

    if symbols > 0 {
        losses.push("symbol drawings are not embedded; KiCad needs the part library".into());
    }
    let buses = sch.buses.values().filter(|b| b.sheet_id == sheet);
    let entries = sch.bus_entries.values().filter(|e| e.sheet_id == sheet);
    let graphics = sch.graphics.values().filter(|g| g.sheet_id == sheet);
    lose(&mut losses, lost_marks, "no-connect markers on unknown pins");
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
