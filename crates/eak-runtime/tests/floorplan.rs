//! The floorplan as project data (ADR-0132): zones, their sheets, and the fill limit.

use eak_core::{DrawLayer, Id, Point, Rotation};
use eak_engineering::area_budget::{budget, Fit};
use eak_engineering::placement_intel::analyze;
use eak_runtime::fixtures::parts_on_sheets;
use eak_runtime::{Actor, Command as C, CommandError, CommandRequest, CommandResponse, Engine};

fn exec(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

fn run(e: &mut Engine, command: C) -> CommandResponse {
    let r = exec(e, command);
    assert!(r.accepted, "{:?}", r.error);
    r
}

fn zone(name: &str, x: f64, w: f64, sheets: &[&str]) -> C {
    C::UpsertFloorZone {
        name: name.into(),
        outline: vec![
            Point::mm(x, 0.0),
            Point::mm(x + w, 0.0),
            Point::mm(x + w, 75.0),
            Point::mm(x, 75.0),
        ],
        owner: Some("person A".into()),
        sheets: sheets.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn a_zone_is_replaced_by_name_undone_and_deleted() {
    let mut e = Engine::in_memory(parts_on_sheets(20, 2, 100.0, 75.0));
    let second = e.project().sheets_in_order()[1].clone();
    let r = run(&mut e, zone("Power", 0.0, 50.0, &[]));
    let id = r.created[0].clone();
    // By name or by id; the zone keeps its id.
    for (sheet, w) in [(&second.name, 40.0), (&second.id, 30.0)] {
        run(&mut e, zone("Power", 0.0, w, &[sheet.as_str()]));
        let z = &e.project().pcb.floor_zones[&id];
        assert_eq!(z.sheets, std::slice::from_ref(&second.id));
        assert_eq!(z.outline[1], Point::mm(w, 0.0));
    }
    for _ in 0..2 {
        let revision = e.project().revision;
        assert!(e.undo(revision, &Actor::human()).accepted);
    }
    assert!(e.project().pcb.floor_zones[&id].sheets.is_empty());

    let r = exec(&mut e, zone("Power", 0.0, 50.0, &["no such sheet"]));
    assert!(matches!(r.error, Some(CommandError::NotFound(_))));
    let r = exec(&mut e, zone(" ", 0.0, 50.0, &[]));
    assert!(matches!(r.error, Some(CommandError::Invalid(_))));
    run(
        &mut e,
        C::DeleteFloorZone {
            zone: "Power".into(),
        },
    );
    assert!(e.project().pcb.floor_zones.is_empty());
}

#[test]
fn a_deleted_sheet_leaves_its_zones() {
    let mut e = Engine::in_memory(parts_on_sheets(20, 2, 100.0, 75.0));
    let name = "Spare".to_string();
    let r = run(&mut e, C::AddSheet { name });
    let sheet: Id = r.created[0].clone();
    run(&mut e, zone("Spare", 0.0, 50.0, &[sheet.as_str()]));
    run(&mut e, C::DeleteSheet { sheet_id: sheet });
    let zones = &e.project().pcb.floor_zones;
    assert!(zones.values().all(|z| z.sheets.is_empty()));
}

#[test]
fn the_budget_and_the_placement_analysis_follow_the_floorplan() {
    let mut e = Engine::in_memory(parts_on_sheets(40, 2, 100.0, 75.0));
    let sheets = e.project().sheets_in_order();
    let names: Vec<String> = sheets.iter().map(|s| s.name.clone()).collect();
    run(&mut e, zone("Narrow", 0.0, 1.0, &[&names[0]]));
    run(&mut e, zone("Wide", 1.0, 99.0, &[&names[1]]));
    let b = budget(e.project());
    assert_eq!((b.zones[0].fit, b.zones[1].fit), (Fit::TooSmall, Fit::Fits));

    let r = exec(&mut e, C::SetCourtyardFillLimit { percent: Some(0.0) });
    assert!(matches!(r.error, Some(CommandError::Invalid(_))));
    run(
        &mut e,
        C::SetCourtyardFillLimit {
            percent: Some(60.0),
        },
    );
    assert_eq!(budget(e.project()).fill_limit_pct, 60.0);

    // Parked parts are in no zone yet and are not accused of it.
    run(&mut e, C::SyncSchematicToPcb);
    let accused = |e: &Engine| {
        let all = analyze(e.project()).findings;
        let zone = all.into_iter().filter(|f| f.rule == "PLACE-FLOOR-ZONE");
        zone.map(|f| f.refdes).collect::<Vec<_>>()
    };
    assert!(accused(&e).is_empty());
    let p = e.project();
    let mut fps = p.pcb.footprints.values();
    let of_first = |f: &&eak_core::FootprintInstance| p.sheet_of(f).unwrap().name == names[0];
    let fp = fps.find(of_first).unwrap().clone();
    run(
        &mut e,
        C::MoveFootprint {
            footprint_id: fp.id,
            position: Point::mm(60.0, 40.0),
            rotation: None,
            side: None,
        },
    );
    assert_eq!(accused(&e), [fp.refdes]);
}

#[test]
fn parts_move_and_turn_as_one_or_not_at_all() {
    let mut e = Engine::in_memory(parts_on_sheets(6, 1, 100.0, 75.0));
    run(&mut e, C::SyncSchematicToPcb);
    let ids: Vec<Id> = e.project().pcb.footprints.keys().take(3).cloned().collect();
    let at = |e: &Engine, i: usize| e.project().pcb.footprints[&ids[i]].clone();
    let before = [at(&e, 0), at(&e, 1)];
    let shift = |by: Point, rotate: Option<Rotation>| C::MoveFootprints {
        footprint_ids: ids.clone(),
        by,
        rotate,
    };
    run(&mut e, shift(Point::mm(-3.0, 2.0), Some(Rotation::R90)));
    let after = [at(&e, 0), at(&e, 1)];
    let apart = |x: &[eak_core::FootprintInstance; 2]| x[1].position.minus(x[0].position);
    assert_eq!(apart(&after), Rotation::R90.apply(apart(&before)));
    let turned = before[0].rotation.degrees() + 90;
    assert_eq!(after[0].rotation.degrees(), turned % 360);

    run(
        &mut e,
        C::SetFootprintLocked {
            footprint_id: ids[2].clone(),
            locked: true,
        },
    );
    let r = exec(&mut e, shift(Point::mm(1.0, 0.0), None));
    assert!(matches!(r.error, Some(CommandError::Precondition(_))));
    assert_eq!(at(&e, 0), after[0], "none of them moved");
}

#[test]
fn a_board_text_can_be_resized() {
    let mut e = Engine::in_memory(parts_on_sheets(2, 1, 100.0, 75.0));
    let text = C::AddPcbText {
        layer: DrawLayer::TopSilk,
        position: Point::mm(10.0, 10.0),
        text: "REV A".into(),
        size: None,
        stroke_width: None,
        rotation: None,
    };
    let id = run(&mut e, text).created[0].clone();
    let edit = |size: i64| C::EditPcbText {
        text_id: id.clone(),
        text: None,
        size: Some(size),
        stroke_width: None,
        layer: None,
    };
    run(&mut e, edit(2_000_000));
    let t = &e.project().pcb.texts[&id];
    assert_eq!((t.size, t.text.as_str()), (2_000_000, "REV A"));
    let r = exec(&mut e, edit(0));
    assert!(matches!(r.error, Some(CommandError::Invalid(_))));
}

/// A mechanical part such as a heatsink has a pin that goes nowhere; the layout must not refuse
/// the sheet for it.
#[test]
fn the_layout_accepts_a_mechanical_part() {
    let mut p = parts_on_sheets(8, 1, 100.0, 75.0);
    let mut def = p.library.values().next().unwrap().clone();
    (def.id, def.name) = ("HEATSINK".into(), "Heatsink".into());
    def.symbol.pins.truncate(1);
    def.footprint.pads.truncate(1);
    let pin = def.symbol.pins[0].number.clone();
    def.pin_map.retain(|k, _| *k == pin);
    let mut part = p.schematic.symbols.values().next().unwrap().clone();
    (part.id, part.refdes) = ("sym_hs".into(), "HS1".into());
    part.component_id = def.id.clone();
    part.position = Point::mm(200.0, 100.0);
    let sheet_id = part.sheet_id.clone();
    p.library.insert(def.id.clone(), def);
    p.schematic.symbols.insert(part.id.clone(), part);
    let mut e = Engine::in_memory(p);
    let sheet_id = Some(sheet_id);
    run(
        &mut e,
        C::LayoutSchematic {
            sheet_id,
            keep: vec![],
            only: None,
        },
    );
    assert!(e.project().schematic.symbols.contains_key("sym_hs"));
}
