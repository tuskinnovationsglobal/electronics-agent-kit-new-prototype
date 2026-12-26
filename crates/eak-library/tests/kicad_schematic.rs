//! The schematic export writes one KiCad file per sheet and a root that refers to them, so
//! objects of different sheets never touch, and nets that cross sheets still join by name.

use eak_core::geom::{Point, Rotation};
use eak_core::sexpr::{parse, Limits, Node};
use eak_core::{
    builtin, Bus, LabelKind, NetLabel, NetScope, NoConnect, Project, Sheet, SymbolInstance, Wire,
};
use eak_library::kicad_project::{import_kicad_sch, KicadSchImport};
use eak_library::kicad_schematic::{export_kicad_sch, SchematicFile};
use std::collections::{BTreeMap, BTreeSet};

const PART: &str = "CONN_1x02_P2.54";

fn sheet(p: &mut Project, id: &str, name: &str, order: u32) {
    let sheet = Sheet {
        id: id.into(),
        name: name.into(),
        width: 297_000_000,
        height: 210_000_000,
        format: None,
        order,
    };
    p.schematic.sheets.insert(id.into(), sheet);
}

fn symbol(p: &mut Project, sheet: &str, refdes: &str, at: Point) {
    let symbol = SymbolInstance {
        id: refdes.into(),
        sheet_id: sheet.into(),
        component_id: PART.into(),
        refdes: refdes.into(),
        value: "Header".into(),
        position: at,
        rotation: Rotation::R0,
        mirror: false,
        field_visibility: BTreeMap::new(),
        field_placement: Default::default(),
        tolerance_pct: None,
        pin_uses: Default::default(),
        converter_output: None,
    };
    p.schematic.symbols.insert(refdes.into(), symbol);
}

fn label(p: &mut Project, sheet: &str, name: &str, y: f64, scope: NetScope) {
    let id = format!("{sheet} {name} {y}");
    let label = NetLabel {
        id: id.clone(),
        sheet_id: sheet.into(),
        name: name.into(),
        position: Point::mm(50.0, y),
        kind: LabelKind::Net,
        scope,
        power_style: None,
        orientation: None,
    };
    p.schematic.labels.insert(id, label);
}

fn wire(p: &mut Project, sheet: &str, id: &str, a: Point, b: Point) {
    let wire = Wire {
        id: id.into(),
        sheet_id: sheet.into(),
        a,
        b,
    };
    p.schematic.wires.insert(id.into(), wire);
}

fn read(file: &SchematicFile) -> KicadSchImport {
    import_kicad_sch(&file.text).unwrap()
}

/// (name, global) of every label in a file.
fn labels(file: &SchematicFile) -> BTreeSet<(String, bool)> {
    let labels = read(file).labels.into_iter();
    labels.map(|l| (l.text, l.global)).collect()
}

/// The first value of the child `key`.
fn value(node: &Node, key: &str) -> String {
    let child = node.child(key).unwrap();
    child.as_list().unwrap()[1].text().unwrap().to_string()
}

fn property(node: &Node, key: &str) -> String {
    let mut found = node.children("property").filter_map(Node::as_list);
    let property = found.find(|p| p[1].text() == Some(key)).unwrap();
    property[2].text().unwrap().to_string()
}

/// Two sheets with a part and a wire at the same place, joined by name only.
fn two_sheets() -> Project {
    let mut p = Project::new("two sheets");
    // A new project starts with a sheet of its own.
    p.schematic.sheets.clear();
    let part = builtin::get(PART).unwrap();
    p.library.insert(part.id.clone(), part);
    sheet(&mut p, "z_first", "Main/IO", 0);
    sheet(&mut p, "a_second", "main_io", 1);
    let at = Point::mm(30.0, 40.0);
    symbol(&mut p, "z_first", "J1", at);
    symbol(&mut p, "a_second", "J2", at);
    for (sheet, id) in [("z_first", "w1"), ("a_second", "w2")] {
        let (a, b) = (Point::mm(50.0, 10.0), Point::mm(60.0, 10.0));
        wire(&mut p, sheet, id, a, b);
    }
    p
}

#[test]
fn every_sheet_gets_its_own_file_and_the_root_refers_to_each() {
    let p = two_sheets();
    let files = export_kicad_sch(&p, "demo");
    let names: Vec<_> = files.iter().map(|f| f.file_name.as_str()).collect();
    let want = [
        "demo.kicad_sch",
        "demo-sheet-1.kicad_sch",
        "demo-sheet-2.kicad_sch",
    ];
    assert_eq!(names, want);
    assert_eq!(files[0].sheet_id, None);
    assert_eq!(files[1].sheet_id.as_deref(), Some("z_first"));

    let root = parse(&files[0].text, Limits::default()).unwrap();
    assert!(root.child("symbol").is_none() && root.child("wire").is_none());
    let sheets: Vec<&Node> = root.children("sheet").collect();
    let refs: Vec<_> = sheets.iter().map(|s| property(s, "Sheetfile")).collect();
    assert_eq!(refs, want[1..]);
    // A slash cannot be in a sheet name, and two sheets cannot share one.
    let titles: Vec<_> = sheets.iter().map(|s| property(s, "Sheetname")).collect();
    assert_eq!(titles, ["Main_IO", "main_io (2)"]);

    // Every part names the path root / sheet reference, which is how KiCad finds its refdes.
    let root_id = value(&root, "uuid");
    for (file, (sheet, refdes)) in files[1..].iter().zip(sheets.iter().zip(["J1", "J2"])) {
        let path = format!("/{root_id}/{}", value(sheet, "uuid"));
        let want = format!("(path \"{path}\" (reference \"{refdes}\") (unit 1))");
        assert!(file.text.contains(&want), "{want} not in\n{}", file.text);
    }
}

#[test]
fn objects_of_different_sheets_never_share_a_file() {
    let p = two_sheets();
    let files = export_kicad_sch(&p, "demo");
    for (file, refdes) in files[1..].iter().zip(["J1", "J2"]) {
        let back = read(file);
        let found: Vec<_> = back.symbols.iter().map(|s| s.refdes.as_str()).collect();
        assert_eq!(found, [refdes]);
        assert_eq!(back.wires.len(), 1);
    }
    for file in &files {
        let mut places = BTreeSet::new();
        for s in read(file).symbols {
            assert!(places.insert(s.position), "two symbols at one place");
        }
    }
    let mut ids = BTreeSet::new();
    for line in files.iter().flat_map(|f| f.text.lines()) {
        if let Some((_, id)) = line.split_once("(uuid \"") {
            assert!(ids.insert(id.to_string()), "{id} is used twice");
        }
    }
    assert_eq!(files, export_kicad_sch(&p, "demo"), "not repeatable");
}

#[test]
fn nets_that_cross_sheets_are_global_and_local_ones_are_not() {
    let mut p = two_sheets();
    let (one, two) = ("z_first", "a_second");
    label(&mut p, one, "VBUS", 10.0, NetScope::Global);
    label(&mut p, two, "VBUS", 10.0, NetScope::Global);
    // An off-page connector joins like a global label.
    label(&mut p, one, "SDA", 20.0, NetScope::OffPage);
    label(&mut p, two, "SDA", 20.0, NetScope::OffPage);
    // Its local namesake on the same sheet is on that net too.
    label(&mut p, one, "SDA", 21.0, NetScope::Local);
    // The same local name on two sheets is two nets.
    label(&mut p, one, "FB", 30.0, NetScope::Local);
    label(&mut p, two, "FB", 30.0, NetScope::Local);
    // A bus with a global port takes its members to the other sheet; the port is no net name.
    let bus = Bus {
        id: "b1".into(),
        sheet_id: one.into(),
        name: "D[0..1]".into(),
        points: vec![Point::mm(50.0, 60.0), Point::mm(50.0, 70.0)],
    };
    p.schematic.buses.insert("b1".into(), bus);
    label(&mut p, one, "D[0..1]", 65.0, NetScope::Global);
    label(&mut p, one, "D0", 80.0, NetScope::Local);
    label(&mut p, two, "D0", 80.0, NetScope::Global);

    let files = export_kicad_sch(&p, "demo");
    let want = [("D0", true), ("FB", false), ("SDA", true), ("VBUS", true)];
    let want: BTreeSet<_> = want.map(|(n, g)| (n.to_string(), g)).into();
    assert_eq!(labels(&files[1]), want);
    assert_eq!(labels(&files[2]), want);
    assert!(files[1].losses.contains(&"1 bus ports not written".into()));
}

#[test]
fn junctions_and_no_connect_markers_are_written() {
    let mut p = two_sheets();
    let (a, b) = (Point::mm(55.0, 10.0), Point::mm(55.0, 20.0));
    wire(&mut p, "z_first", "w3", a, b);
    let mark = NoConnect {
        id: "nc1".into(),
        symbol_id: "J2".into(),
        pin: "2".into(),
    };
    p.schematic.no_connects.insert("nc1".into(), mark);
    let pin = p.pin_position(&p.schematic.symbols["J2"], "2").unwrap();

    let files = export_kicad_sch(&p, "demo");
    let count = |i: usize, what: &str| files[i].text.matches(what).count();
    assert!(files[1].text.contains("(junction (at 55 -10) "));
    assert_eq!([1, 2].map(|i| count(i, "(junction ")), [1, 0]);
    assert_eq!([1, 2].map(|i| count(i, "(no_connect ")), [0, 1]);
    let sheet = parse(&files[2].text, Limits::default()).unwrap();
    let at = sheet.child("no_connect").unwrap().child("at").unwrap();
    let y: f64 = at.as_list().unwrap()[2].text().unwrap().parse().unwrap();
    assert_eq!(Point::mm(0.0, -y).y, pin.y);
}
