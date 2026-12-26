//! The emitted text of the whole-board and schematic KiCad export: an asymmetric board is not
//! mirrored, a via keeps its layers and overlapping zones carry EAK's priority rule.

use eak_core::builtin;
use eak_core::geom::{Point, Rotation};
use eak_core::{
    CopperLayer, Cutout, FootprintInstance, LabelKind, NetLabel, NetScope, PadKind, PadShape,
    Project, Side, Slot, SlotAxis, SymbolInstance, Track, Via, Wire, Zone,
};
use eak_engineering::silk;
use eak_library::kicad_project::{export_kicad_pcb, import_kicad_pcb, import_kicad_sch};
use eak_library::kicad_schematic::export_kicad_sch;
use std::collections::BTreeMap;

const PART: &str = "CONN_1x02_P2.54";

fn footprint(id: &str, at: Point, rotation: Rotation, side: Side) -> FootprintInstance {
    FootprintInstance {
        id: id.into(),
        symbol_id: id.into(),
        component_id: PART.into(),
        refdes: id.into(),
        position: at,
        rotation,
        side,
        pad_nets: BTreeMap::from([("1".to_string(), "VCC".to_string())]),
        locked: false,
    }
}

fn track(id: &str, a: Point, b: Point, arc_deg: Option<f64>) -> Track {
    Track {
        id: id.into(),
        layer: CopperLayer::Top,
        width: 250_000,
        a,
        b,
        net: "VCC".into(),
        arc_deg,
    }
}

fn via(id: &str, x: f64, from: CopperLayer, to: CopperLayer) -> Via {
    Via {
        id: id.into(),
        position: Point::mm(x, 3.0),
        drill: 300_000,
        diameter: 600_000,
        net: "GND".into(),
        from,
        to,
    }
}

fn zone(id: &str, layer: CopperLayer, net: &str, size: f64) -> Zone {
    Zone {
        id: id.into(),
        layer,
        net: net.into(),
        outline: vec![
            Point::mm(1.0, 2.0),
            Point::mm(1.0 + size, 2.0),
            Point::mm(1.0 + size, 2.0 + size),
        ],
        clearance: 200_000,
    }
}

/// An L-shaped outline: no mirror image of it equals it.
fn board() -> Project {
    let mut p = Project::new("asymmetric");
    p.pcb.board.outline = vec![
        Point::mm(0.0, 0.0),
        Point::mm(40.0, 0.0),
        Point::mm(40.0, 10.0),
        Point::mm(15.0, 10.0),
        Point::mm(15.0, 30.0),
        Point::mm(0.0, 30.0),
    ];
    // Pads of a shape, position and hole that show every mirror and rotation mistake.
    let mut part = builtin::get(PART).unwrap();
    let pads = &mut part.footprint.pads;
    pads[0].kind = PadKind::Smd;
    pads[0].shape = PadShape::Oval;
    pads[0].drill = None;
    pads[0].position = Point::mm(1.0, 2.0);
    (pads[0].size_x, pads[0].size_y) = (1_500_000, 600_000);
    pads[1].kind = PadKind::Tht;
    pads[1].shape = PadShape::Oval;
    pads[1].drill = Some(600_000);
    pads[1].slot = Some(Slot {
        length: 1_700_000,
        axis: SlotAxis::Y,
    });
    pads[1].position = Point::mm(-3.0, 0.5);
    (pads[1].size_x, pads[1].size_y) = (1_000_000, 2_100_000);
    let mut hole = pads[1].clone();
    hole.number = String::new();
    hole.shape = PadShape::Circle;
    hole.slot = None;
    hole.plated = false;
    hole.position = Point::mm(4.0, -1.0);
    (hole.size_x, hole.size_y) = (600_000, 600_000);
    pads.push(hole);
    p.library.insert(part.id.clone(), part);
    p
}

#[test]
fn an_asymmetric_board_is_written_with_y_down_and_read_back_unchanged() {
    let mut p = board();
    let t1 = track("t1", Point::mm(2.0, 3.0), Point::mm(9.0, 4.0), None);
    let t2 = track("t2", Point::mm(9.0, 4.0), Point::mm(11.0, 6.0), Some(90.0));
    p.pcb.tracks.insert("t1".into(), t1);
    p.pcb.tracks.insert("t2".into(), t2);
    let cutout = vec![
        Point::mm(3.0, 20.0),
        Point::mm(6.0, 20.0),
        Point::mm(3.0, 25.0),
    ];
    p.pcb.cutouts.insert(
        "c1".into(),
        Cutout {
            id: "c1".into(),
            outline: cutout.clone(),
        },
    );
    let z = zone("z1", CopperLayer::Top, "GND", 5.0);
    p.pcb.zones.insert("z1".into(), z.clone());

    let text = export_kicad_pcb(&p).text;
    for expected in [
        "(gr_line (start 40 0) (end 40 -10) (layer \"Edge.Cuts\")",
        "(gr_line (start 15 -10) (end 15 -30) (layer \"Edge.Cuts\")",
        "(gr_poly (pts (xy 3 -20) (xy 6 -20) (xy 3 -25)) (layer \"Edge.Cuts\")",
        "(segment (start 2 -3) (end 9 -4) (width 0.25) (layer \"F.Cu\")",
        "(polygon (pts (xy 1 -2) (xy 6 -2) (xy 6 -7)))",
    ] {
        assert!(text.contains(expected), "{expected} not in\n{text}");
    }

    let back = import_kicad_pcb(&text).unwrap();
    assert_eq!(back.outline, p.pcb.board.outline);
    assert_eq!(back.cutouts, vec![cutout]);
    assert_eq!(back.zones[0].outline, z.outline);
    let (straight, arc) = (&back.tracks[0], &back.tracks[1]);
    assert_eq!((straight.a, straight.mid), (Point::mm(2.0, 3.0), None));
    assert_eq!((arc.a, arc.b), (Point::mm(9.0, 4.0), Point::mm(11.0, 6.0)));
    // A quarter turn counter-clockwise about (9, 6): the arc bulges down and to the right.
    let mid = arc.mid.unwrap();
    let want = Point::mm(9.0 + 2.0_f64.sqrt(), 6.0 - 2.0_f64.sqrt());
    assert!(mid.dist(want) < 10.0, "{mid:?} is not {want:?}");
}

#[test]
fn placed_pads_keep_their_position_shape_hole_and_angle_on_both_sides() {
    let mut p = board();
    let at = Point::mm(12.0, 5.0);
    let top = footprint("J1", at, Rotation::R90, Side::Top);
    let bottom = footprint("J2", at, Rotation::R270, Side::Bottom);
    p.pcb.footprints.insert("J1".into(), top);
    p.pcb.footprints.insert("J2".into(), bottom);

    let text = export_kicad_pcb(&p).text;
    for expected in [
        "(at 12 -5 90)",
        "(fp_rect (start -",
        "(pad \"1\" smd oval (at 1 -2 90) (size 1.5 0.6) (layers \"F.Cu\" \"F.Paste\" \"F.Mask\") (net 1 \"VCC\"))",
        "(pad \"2\" thru_hole oval (at -3 -0.5 90) (size 1 2.1) (drill oval 0.6 1.7) (layers \"*.Cu\" \"*.Mask\"))",
        "(pad \"\" np_thru_hole circle (at 4 1 90) (size 0.6 0.6) (drill 0.6) (layers \"*.Cu\" \"*.Mask\"))",
        // The bottom side is stored mirrored.
        "(at 12 -5 270)",
        "(pad \"1\" smd oval (at -1 -2 270) (size 1.5 0.6) (layers \"B.Cu\" \"B.Paste\" \"B.Mask\") (net 1 \"VCC\"))",
    ] {
        assert!(text.contains(expected), "{expected} not in\n{text}");
    }

    // The designator is written where the legend prints it, turned back like a pad.
    let label = &silk::labels(&p, Side::Bottom).placed[0];
    let off = label.center().minus(at);
    let off = Rotation::R270.inverse().apply(off);
    let text_at = format!(
        "(property \"Reference\" \"J2\" (at {} {} {})",
        eak_core::geom::to_mm(off.x),
        eak_core::geom::to_mm(-off.y),
        label.rotation.degrees()
    );
    assert!(text.contains(&text_at), "{text_at} not in\n{text}");

    // So is the pin-1 dot, on the silk of the part's own side.
    let turned = [
        (Side::Top, Rotation::R90, "F"),
        (Side::Bottom, Rotation::R270, "B"),
    ];
    for (side, rotation, layer) in turned {
        let dot = silk::pin1_dots(&p, side)[0].1;
        let c = rotation.inverse().apply(dot.a.minus(at));
        let (x, y) = (eak_core::geom::to_mm(c.x), eak_core::geom::to_mm(-c.y));
        let head = format!("(fp_circle (center {x} {y}) ");
        let line = text.lines().find(|l| l.contains(&head));
        let line = line.unwrap_or_else(|| panic!("{head} not in\n{text}"));
        assert!(line.contains(&format!("\"{layer}.SilkS\"")), "{line}");
    }

    // The rule a reader of the file applies: turn the stored offset counter-clockwise on screen
    // (Y down) and add the footprint position. It must land on EAK's own pad position.
    let pad = &p.library[PART].footprint.pads[0];
    for (id, (x, y), rotation) in [
        ("J1", (1.0, -2.0), Rotation::R90),
        ("J2", (-1.0, -2.0), Rotation::R270),
    ] {
        let (dx, dy) = match rotation {
            Rotation::R90 => (y, -x),
            _ => (-y, x),
        };
        let on_board = Point::mm(12.0 + dx, -(-5.0 + dy));
        assert_eq!(p.pad_position(&p.pcb.footprints[id], pad), on_board);
    }

    let back = import_kicad_pcb(&text).unwrap();
    for (got, want) in back.footprints.iter().zip(p.pcb.footprints.values()) {
        assert_eq!(got.position, want.position);
        assert_eq!((got.rotation, got.side), (want.rotation, want.side));
    }
}

#[test]
fn blind_and_buried_vias_keep_their_layers() {
    let mut p = board();
    let (top, bottom) = (CopperLayer::Top, CopperLayer::Bottom);
    let (in1, in2) = (CopperLayer::Inner(1), CopperLayer::Inner(2));
    for (id, x, from, to) in [
        ("v1", 1.0, top, bottom),
        ("v2", 2.0, top, in1),
        ("v3", 3.0, in2, in1),
        ("v4", 4.0, bottom, in2),
    ] {
        p.pcb.vias.insert(id.into(), via(id, x, from, to));
    }
    let text = export_kicad_pcb(&p).text;
    for expected in [
        "(via (at 1 -3) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"B.Cu\")",
        "(via blind (at 2 -3) (size 0.6) (drill 0.3) (layers \"F.Cu\" \"In1.Cu\")",
        "(via blind (at 3 -3) (size 0.6) (drill 0.3) (layers \"In1.Cu\" \"In2.Cu\")",
        "(via blind (at 4 -3) (size 0.6) (drill 0.3) (layers \"In2.Cu\" \"B.Cu\")",
    ] {
        assert!(text.contains(expected), "{expected} not in\n{text}");
    }
    let back = import_kicad_pcb(&text).unwrap();
    let spans: Vec<_> = back.vias.iter().map(|v| (v.from, v.to)).collect();
    let want = vec![(top, bottom), (top, in1), (in1, in2), (in2, bottom)];
    assert_eq!(spans, want);
}

#[test]
fn zone_priority_follows_the_fill_rule() {
    let mut p = board();
    let (top, bottom) = (CopperLayer::Top, CopperLayer::Bottom);
    for z in [
        zone("plane", top, "GND", 9.0),
        zone("island", top, "VCC", 3.0),
        // Equal areas: the lower net name keeps its copper.
        zone("tie_a", top, "A", 5.0),
        zone("tie_b", top, "B", 5.0),
        // Alone on its layer.
        zone("other", bottom, "GND", 9.0),
    ] {
        p.pcb.zones.insert(z.id.clone(), z);
    }
    let text = export_kicad_pcb(&p).text;
    let back = import_kicad_pcb(&text).unwrap();
    let mut got: Vec<_> = back
        .zones
        .iter()
        .map(|z| (z.layer == top, z.priority, z.net.as_str()))
        .collect();
    got.sort_unstable();
    let want = vec![
        (false, 0, "GND"),
        (true, 0, "GND"),
        (true, 1, "B"),
        (true, 2, "A"),
        (true, 3, "VCC"),
    ];
    assert_eq!(got, want);
    assert!(text.contains("    (priority 3)\n"), "{text}");
}

#[test]
fn a_schematic_is_written_with_y_down_and_read_back_unchanged() {
    let mut p = Project::new("sheet");
    p.schematic.sheets.clear();
    let wire = Wire {
        id: "w1".into(),
        sheet_id: "s".into(),
        a: Point::mm(10.0, 20.0),
        b: Point::mm(10.0, 35.0),
    };
    p.schematic.wires.insert("w1".into(), wire);
    let label = NetLabel {
        id: "l1".into(),
        sheet_id: "s".into(),
        name: "VCC".into(),
        position: Point::mm(10.0, 35.0),
        kind: LabelKind::Power,
        scope: NetScope::Global,
        power_style: None,
        orientation: None,
    };
    p.schematic.labels.insert("l1".into(), label);
    for (id, mirror) in [("J1", false), ("J2", true)] {
        let symbol = SymbolInstance {
            id: id.into(),
            sheet_id: "s".into(),
            component_id: PART.into(),
            refdes: id.into(),
            value: "Header".into(),
            position: Point::mm(10.0, 20.0),
            rotation: Rotation::R90,
            mirror,
            field_visibility: BTreeMap::new(),
            field_placement: Default::default(),
            tolerance_pct: None,
            pin_uses: Default::default(),
            converter_output: None,
        };
        p.schematic.symbols.insert(id.into(), symbol);
    }
    let files = export_kicad_sch(&p, "sheet");
    assert_eq!(files.len(), 1);
    let text = &files[0].text;
    for expected in [
        "(wire (pts (xy 10 -20) (xy 10 -35)) ",
        "(global_label \"VCC\" (at 10 -35 0) ",
        "(symbol (lib_id \"EAK:CONN_1x02_P2.54\") (at 10 -20 90)\n",
        "(symbol (lib_id \"EAK:CONN_1x02_P2.54\") (at 10 -20 270) (mirror y)\n",
        "(property \"Reference\" \"J1\" (at 10 -20 0))",
        "(property \"Value\" \"Header\" (at 10 -18 0))",
    ] {
        assert!(text.contains(expected), "{expected} not in\n{text}");
    }
    let back = import_kicad_sch(text).unwrap();
    assert_eq!(back.symbols[0].position, Point::mm(10.0, 20.0));
    assert_eq!(back.wires[0].b, Point::mm(10.0, 35.0));
    assert_eq!(back.labels[0].position, Point::mm(10.0, 35.0));
}
