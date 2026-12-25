//! Schematic placement and annotation (ADR-0084): pin label stubs and their orientation, moved
//! symbol fields, sheet size and default format, on-sheet placement, and the pasted extras of
//! `PlaceSymbol`, `AddNetLabel` and `AddBus`.

use eak_core::*;
use eak_engineering::netlist;
use eak_runtime::command::Command as C;
use eak_runtime::engine::*;
use eak_runtime::CommandError;

fn run(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

fn ok(e: &mut Engine, command: C) -> CommandResponse {
    let name = command.name();
    let r = run(e, command);
    assert!(r.accepted, "{name}: {:?}", r.error);
    r
}

fn engine() -> Engine {
    Engine::in_memory(Project::new("layout"))
}

fn place(component: &str, x: f64, y: f64, rotation: Rotation) -> C {
    C::PlaceSymbol {
        sheet_id: None,
        component_id: component.into(),
        position: Point::mm(x, y),
        rotation,
        refdes: None,
        value: None,
        mirror: false,
        no_connects: vec![],
    }
}

fn resistor(e: &mut Engine, x: f64, y: f64, rotation: Rotation) -> Id {
    ok(e, place("R_0603", x, y, rotation)).created.remove(0)
}

fn label_pin(e: &mut Engine, symbol: &Id, pin: &str, name: &str) -> Vec<Id> {
    let command = C::LabelPin {
        symbol_id: symbol.clone(),
        pin: pin.into(),
        name: name.into(),
        kind: LabelKind::Net,
        scope: Default::default(),
        power_style: None,
    };
    ok(e, command).created
}

fn pin(e: &Engine, symbol: &Id, number: &str) -> Point {
    let p = e.project();
    p.pin_position(&p.schematic.symbols[symbol], number)
        .expect("pin")
}

/// The label stands two grid units out from the pin, joined by one wire, and its name grows away
/// from the body, whichever way the symbol is turned.
#[test]
fn label_pin_draws_a_stub_away_from_the_body() {
    for (rotation, orientation) in [
        (Rotation::R0, LabelOrientation::Left),
        (Rotation::R90, LabelOrientation::Down),
        (Rotation::R180, LabelOrientation::Right),
        (Rotation::R270, LabelOrientation::Up),
    ] {
        let mut e = engine();
        let r = resistor(&mut e, 100.0, 100.0, rotation);
        let at = pin(&e, &r, "1");
        let created = label_pin(&mut e, &r, "1", "SDA");
        let [label, wire] = &created[..] else {
            panic!("expected a label and a stub: {created:?}");
        };
        let sch = &e.project().schematic;
        let (label, wire) = (&sch.labels[label], &sch.wires[wire]);
        assert_eq!((wire.a, wire.b), (at, label.position));
        assert_eq!(at.dist(label.position), 2_540_000.0);
        assert!(
            label.position.dist(Point::mm(100.0, 100.0)) > at.dist(Point::mm(100.0, 100.0)),
            "{rotation:?}: towards the body"
        );
        assert_eq!(label.orientation, Some(orientation), "{rotation:?}");
        let nl = netlist::build(e.project());
        assert_eq!(nl.pin_net[&(r.clone(), "1".to_string())], "SDA");
        assert!(nl.dangling_wire_ends.is_empty());
    }
}

/// A stub never joins two nets: it is shortened, and left out where one grid unit is too long.
#[test]
fn label_pin_stub_keeps_clear_of_other_connections() {
    // Pins of neighbours face each other: R1.2 at 55.08.
    for (gap, stub) in [(5.08, 2_540_000.0), (2.54, 1_270_000.0), (1.27, 0.0)] {
        let mut e = engine();
        let a = resistor(&mut e, 50.0, 50.0, Rotation::R0);
        let b = resistor(&mut e, 60.16 + gap, 50.0, Rotation::R0);
        let at = pin(&e, &a, "2");
        let label = label_pin(&mut e, &a, "2", "LEFT").remove(0);
        label_pin(&mut e, &b, "1", "RIGHT");
        let position = e.project().schematic.labels[&label].position;
        assert_eq!(at.dist(position), stub, "gap {gap}");
        let nl = netlist::build(e.project());
        assert_eq!(nl.pin_net[&(a, "2".to_string())], "LEFT");
        assert_eq!(nl.pin_net[&(b, "1".to_string())], "RIGHT");
    }

    // A pin that is already wired gets its label on the pin.
    let mut e = engine();
    let r = resistor(&mut e, 50.0, 50.0, Rotation::R0);
    let at = pin(&e, &r, "2");
    let wire = C::AddWire {
        sheet_id: None,
        a: at,
        b: Point::mm(55.08, 60.0),
    };
    ok(&mut e, wire);
    let created = label_pin(&mut e, &r, "2", "OUT");
    assert_eq!(created.len(), 1);
    assert_eq!(e.project().schematic.labels[&created[0]].position, at);
}

#[test]
fn place_symbol_refuses_a_position_off_the_sheet() {
    let mut e = engine();
    for (x, y) in [(-1.0, 50.0), (50.0, -1.0), (298.0, 50.0), (50.0, 211.0)] {
        let r = run(&mut e, place("R_0603", x, y, Rotation::R0));
        match r.error {
            Some(CommandError::Invalid(m)) => assert!(m.contains("outside sheet Sheet 1"), "{m}"),
            other => panic!("({x}, {y}): {other:?}"),
        }
    }
    assert!(e.project().library.is_empty(), "a refusal changes nothing");
    for (x, y) in [(0.0, 0.0), (297.0, 210.0)] {
        ok(&mut e, place("R_0603", x, y, Rotation::R0));
    }
    // A symbol can still be moved off the page, with a warning.
    let id = resistor(&mut e, 50.0, 50.0, Rotation::R0);
    let away = C::MoveSymbol {
        symbol_id: id,
        position: Point::mm(400.0, 50.0),
    };
    let r = ok(&mut e, away);
    assert!(r.warnings.iter().any(|w| w.contains("outside sheet")));
}

#[test]
fn new_sheets_are_a4_landscape_with_a_title_block_and_can_be_resized() {
    let mut e = engine();
    let add = C::AddSheet {
        name: "Power".into(),
    };
    let sheet = ok(&mut e, add).created.remove(0);
    for s in e.project().schematic.sheets.values() {
        assert_eq!((s.width, s.height), (mm(297.0), mm(210.0)));
        assert_eq!(s.format, Some(DrawingFormat::standard()));
    }
    let size = |width: f64, height: f64| C::SetSheetSize {
        sheet_id: sheet.clone(),
        width: mm(width),
        height: mm(height),
    };
    ok(&mut e, size(420.0, 297.0));
    let part = C::PlaceSymbol {
        sheet_id: Some(sheet.clone()),
        component_id: "R_0603".into(),
        position: Point::mm(400.0, 100.0),
        rotation: Rotation::R0,
        refdes: Some("R9".into()),
        value: None,
        mirror: false,
        no_connects: vec![],
    };
    ok(&mut e, part);
    let again = run(&mut e, size(420.0, 297.0)).error;
    assert!(matches!(again, Some(CommandError::NothingTo(_))));
    let tiny = run(&mut e, size(10.0, 297.0)).error;
    assert!(matches!(tiny, Some(CommandError::Invalid(_))));
    let r = ok(&mut e, size(210.0, 297.0));
    assert!(r.warnings.iter().any(|w| w.contains("R9")), "{r:?}");
}

fn mm(v: f64) -> Nm {
    geom::mm(v)
}

/// A moved field keeps its place on the symbol when the symbol is turned or mirrored.
#[test]
fn a_moved_field_follows_its_symbol() {
    let mut e = engine();
    let r = resistor(&mut e, 50.0, 50.0, Rotation::R0);
    let set = |placement| C::SetFieldPlacement {
        symbol_id: r.clone(),
        field: SymbolField::Refdes,
        placement,
    };
    let at = |x: f64, y: f64| FieldPlacement {
        offset: Point::mm(x, y),
        rotation: Rotation::R0,
    };
    let offset = |e: &Engine| {
        let s = &e.project().schematic.symbols[&r];
        let placed = s.field_placement.get(&SymbolField::Refdes);
        placed.map(|f| f.offset)
    };
    ok(&mut e, set(Some(at(3.0, 5.0))));
    let same = run(&mut e, set(Some(at(3.0, 5.0)))).error;
    assert!(matches!(same, Some(CommandError::NothingTo(_))));
    let turn = C::RotateSymbol {
        symbol_id: r.clone(),
        rotation: Rotation::R90,
    };
    ok(&mut e, turn);
    assert_eq!(offset(&e), Some(Point::mm(-5.0, 3.0)));
    let flip = C::FlipSymbol {
        symbol_id: r.clone(),
        axis: FlipAxis::Horizontal,
    };
    ok(&mut e, flip);
    assert_eq!(offset(&e), Some(Point::mm(5.0, 3.0)));
    let upside_down = FieldPlacement {
        rotation: Rotation::R180,
        ..at(0.0, 0.0)
    };
    let refused = run(&mut e, set(Some(upside_down))).error;
    assert!(matches!(refused, Some(CommandError::Invalid(_))));
    ok(&mut e, set(None));
    assert_eq!(offset(&e), None);
}

/// Everything a pasted copy needs in one step: mirroring, no-connect flags, label orientation and
/// a bus with its entries.
#[test]
fn copies_keep_mirror_no_connects_orientation_and_bus_entries() {
    let mut e = engine();
    let copy = |no_connects: &[&str]| C::PlaceSymbol {
        sheet_id: None,
        component_id: "R_0603".into(),
        position: Point::mm(50.0, 50.0),
        rotation: Rotation::R0,
        refdes: None,
        value: None,
        mirror: true,
        no_connects: no_connects.iter().map(|n| n.to_string()).collect(),
    };
    let created = ok(&mut e, copy(&["2", "2"])).created;
    assert_eq!(created.len(), 2, "the symbol and one flag");
    let sch = &e.project().schematic;
    assert!(sch.symbols[&created[0]].mirror);
    assert_eq!(sch.no_connects[&created[1]].pin, "2");
    // Mirrored: pin 1 is on the right.
    assert_eq!(pin(&e, &created[0], "1"), Point::mm(55.08, 50.0));
    let unknown = run(&mut e, copy(&["99"])).error;
    assert!(matches!(unknown, Some(CommandError::NotFound(_))));

    let label = C::AddNetLabel {
        sheet_id: None,
        name: "D0".into(),
        position: Point::mm(20.0, 100.0),
        kind: LabelKind::Net,
        scope: Default::default(),
        power_style: None,
        orientation: Some(LabelOrientation::Up),
    };
    let label = ok(&mut e, label).created.remove(0);
    let orient = |orientation| C::SetNetLabelOrientation {
        label_id: label.clone(),
        orientation,
    };
    let up = Some(LabelOrientation::Up);
    assert_eq!(e.project().schematic.labels[&label].orientation, up);
    let same = run(&mut e, orient(up)).error;
    assert!(matches!(same, Some(CommandError::NothingTo(_))));
    ok(&mut e, orient(None));
    assert_eq!(e.project().schematic.labels[&label].orientation, None);

    let bus = |wire_point: Point| C::AddBus {
        sheet_id: None,
        name: "D[0..1]".into(),
        points: vec![Point::mm(10.0, 150.0), Point::mm(60.0, 150.0)],
        entries: vec![(Point::mm(20.0, 150.0), wire_point)],
    };
    let zero_length = run(&mut e, bus(Point::mm(20.0, 150.0))).error;
    assert!(matches!(zero_length, Some(CommandError::Invalid(_))));
    assert!(e.project().schematic.buses.is_empty());
    let created = ok(&mut e, bus(Point::mm(22.54, 147.46))).created;
    let sch = &e.project().schematic;
    assert_eq!(sch.bus_entries[&created[1]].bus_id, created[0]);
    let undone = e.undo(e.project().revision, &Actor::human());
    assert!(undone.accepted);
    assert!(e.project().schematic.bus_entries.is_empty());
}
