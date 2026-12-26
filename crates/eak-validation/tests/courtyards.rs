//! Real courtyards, hollow bodies, footprint keep-outs and pads on two sides (ADR-0121), on
//! synthetic parts: a shield frame with parts inside and an edge connector.

use eak_core::geom::mm;
use eak_core::{
    BodyCavity, ComponentDef, CopperLayer, CourtyardLoop, CourtyardRegion, FootprintInstance,
    FootprintKeepout, KeepoutLayer, Nm, PadSide, Point, Project, Rect, RegionObject, Rotation,
    Side,
};
use eak_engineering::{copper, placement_intel, placer};
use eak_validation::{drc, mech, CheckState, Report};
use std::io::Write;

fn rect(w: f64, h: f64) -> CourtyardLoop {
    CourtyardLoop::rect(Rect::centered(Point::new(0, 0), mm(w), mm(h)))
}

/// A 24 x 20 mm frame, 6 mm high, with a land on its left wall.
fn frame() -> ComponentDef {
    let mut d = eak_core::builtin::get("R_0603").unwrap();
    d.id = "FRAME".into();
    let f = &mut d.footprint;
    (f.courtyard_half_w, f.courtyard_half_h) = (mm(12.0), mm(10.0));
    f.body_height = Some(mm(6.0));
    for (pad, x) in f.pads.iter_mut().zip([-11.5, 11.5]) {
        pad.position = Point::mm(x, 0.0);
        (pad.size_x, pad.size_y) = (mm(0.8), mm(10.0));
    }
    d
}

fn hollow(clear: Option<Nm>) -> ComponentDef {
    let mut d = frame();
    d.footprint.courtyard = vec![CourtyardRegion {
        outline: rect(24.0, 20.0),
        holes: vec![rect(21.0, 17.0)],
    }];
    d.footprint.body_cavity = Some(BodyCavity {
        clear_height: clear,
        ..Default::default()
    });
    d
}

fn add(p: &mut Project, refdes: &str, def: &ComponentDef, at: Point) {
    p.library.insert(def.id.clone(), def.clone());
    let fp = FootprintInstance {
        id: format!("fp_{refdes}"),
        symbol_id: format!("sym_{refdes}"),
        component_id: def.id.clone(),
        refdes: refdes.into(),
        position: at,
        rotation: Rotation::R0,
        side: Side::Top,
        locked: false,
        pad_nets: Default::default(),
    };
    p.pcb.footprints.insert(fp.id.clone(), fp);
}

/// The frame at (30, 30) mm with parts of `height` at `inside`, given from its middle.
fn board(frame: &ComponentDef, height: Option<Nm>, inside: &[(f64, f64)]) -> Project {
    let mut p = Project::new("shield");
    let at = Point::mm;
    p.pcb.board.outline = vec![at(0.0, 0.0), at(60.0, 0.0), at(60.0, 60.0), at(0.0, 60.0)];
    p.constraints.max_component_height = Some(mm(20.0));
    add(&mut p, "SH1", frame, at(30.0, 30.0));
    let mut part = eak_core::builtin::get("R_0603").unwrap();
    part.id = "INNER".into();
    part.footprint.body_height = height;
    for (i, (x, y)) in inside.iter().enumerate() {
        let refdes = format!("R{}", i + 1);
        add(&mut p, &refdes, &part, at(30.0 + x, 30.0 + y));
    }
    p
}

const INSIDE: [(f64, f64); 4] = [(-6.0, 0.0), (-2.0, 0.0), (2.0, 0.0), (6.0, 4.0)];

fn on(r: &Report, rule: &str) -> Vec<String> {
    let hits = r.findings.iter().filter(|f| f.rule_id == rule);
    hits.map(|f| {
        format!(
            "{} | {}",
            f.message,
            f.suggested_fix.clone().unwrap_or_default()
        )
    })
    .collect()
}

fn state(p: &Project) -> (CheckState, CheckState) {
    (
        drc::run(p).state_of("DRC-007"),
        mech::run(p).state_of("MECH-002"),
    )
}

/// Regression: every part inside a shield frame was a courtyard overlap and a body collision, and
/// the advice was to move the parts out.
#[test]
fn low_parts_inside_a_shield_frame_are_legal() {
    let p = board(&hollow(Some(mm(5.8))), Some(mm(5.4)), &INSIDE);
    assert_eq!(on(&drc::run(&p), "DRC-007"), Vec::<String>::new());
    assert_eq!(on(&mech::run(&p), "MECH-002"), Vec::<String>::new());
    assert_eq!(state(&p), (CheckState::Pass, CheckState::Pass));
    // Turned and on the bottom the frame is the same frame.
    let mut q = p.clone();
    for fp in q.pcb.footprints.values_mut() {
        fp.side = Side::Bottom;
    }
    let shield = q.pcb.footprints.get_mut("fp_SH1").unwrap();
    shield.rotation = Rotation::R180;
    assert_eq!(state(&q), (CheckState::Pass, CheckState::Pass));
}

#[test]
fn a_part_taller_than_the_room_is_an_error_with_both_heights() {
    let p = board(&hollow(Some(mm(5.8))), Some(mm(5.9)), &INSIDE[..1]);
    for (report, rule) in [(drc::run(&p), "DRC-007"), (mech::run(&p), "MECH-002")] {
        let hit = report.findings.iter().find(|f| f.rule_id == rule);
        let hit = hit.unwrap_or_else(|| panic!("no {rule}"));
        assert!(hit.message.contains("5.90 mm"), "{}", hit.message);
        assert!((hit.measured.as_ref().unwrap().value - 5.9).abs() < 1e-9);
        assert!((hit.required.as_ref().unwrap().value - 5.8).abs() < 1e-9);
        assert!(hit
            .suggested_fix
            .as_ref()
            .unwrap()
            .contains("Move R1 out of SH1"));
    }
    assert_eq!(state(&p), (CheckState::Fail, CheckState::Fail));
}

#[test]
fn a_missing_height_is_unknown_and_never_a_pass() {
    for (clear, height) in [(None, Some(mm(1.0))), (Some(mm(5.8)), None), (None, None)] {
        let p = board(&hollow(clear), height, &INSIDE);
        assert_eq!(on(&drc::run(&p), "DRC-007"), Vec::<String>::new());
        assert_eq!(state(&p), (CheckState::Unknown, CheckState::Unknown));
    }
    // A ring courtyard alone says nothing about the lid.
    let mut ring = hollow(None);
    ring.footprint.body_cavity = None;
    let p = board(&ring, Some(mm(1.0)), &INSIDE);
    assert_eq!(state(&p), (CheckState::Unknown, CheckState::Unknown));
    // A frame without a lid takes any height that is known or not.
    ring.footprint.body_cavity = Some(BodyCavity {
        open_top: true,
        ..Default::default()
    });
    let p = board(&ring, None, &INSIDE);
    assert_eq!(drc::run(&p).state_of("DRC-007"), CheckState::Pass);
}

/// Regression: a height read from a library name passed for a proven fit under the lid.
#[test]
fn an_assumed_height_never_proves_the_fit() {
    let mut p = board(&hollow(Some(mm(5.8))), Some(mm(5.4)), &INSIDE);
    let part = p.pcb.footprints["fp_R1"].component_id.clone();
    let assume = |p: &mut Project, assumed: bool| {
        let def = p.library.get_mut(&part).unwrap();
        def.footprint.body_height_assumed = assumed;
    };
    assume(&mut p, true);
    assert_eq!(state(&p), (CheckState::Unknown, CheckState::Unknown));
    let r = drc::run(&p);
    assert_eq!(on(&r, "DRC-007"), Vec::<String>::new());
    let why = r.rule_results.iter().find(|x| x.rule_id == "DRC-007");
    let why = &why.unwrap().reason;
    assert!(why.contains("R1") && why.contains("5.40 mm"), "{why}");
    // The height of the datasheet settles it.
    assume(&mut p, false);
    assert_eq!(state(&p), (CheckState::Pass, CheckState::Pass));
}

#[test]
fn a_part_across_the_wall_still_overlaps() {
    let p = board(&hollow(Some(mm(5.8))), Some(mm(1.0)), &[(-11.0, 0.0)]);
    let hits = on(&drc::run(&p), "DRC-007");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(
        hits[0].contains("courtyards of R1 and SH1 overlap"),
        "{hits:?}"
    );
    assert_eq!(on(&mech::run(&p), "MECH-002").len(), 1);
}

#[test]
fn a_filled_frame_is_named_instead_of_the_parts_inside() {
    let p = board(&frame(), Some(mm(1.0)), &INSIDE);
    let hits = on(&drc::run(&p), "DRC-007");
    assert_eq!(hits.len(), INSIDE.len());
    for h in &hits {
        assert!(h.contains("FRAME") && h.contains("drawn filled"), "{h}");
        assert!(!h.contains("Move or rotate"), "{h}");
    }
    // Two parts under a large one are an ordinary overlap.
    let p = board(&frame(), Some(mm(1.0)), &INSIDE[..2]);
    let hits = on(&drc::run(&p), "DRC-007");
    assert!(
        hits.iter().all(|h| h.contains("Move or rotate")),
        "{hits:?}"
    );
}

#[test]
fn round_courtyards_meet_as_circles() {
    let mut can = eak_core::builtin::get("R_0603").unwrap();
    can.id = "CAN".into();
    let f = &mut can.footprint;
    (f.courtyard_half_w, f.courtyard_half_h) = (mm(5.0), mm(5.0));
    f.courtyard = vec![CourtyardRegion {
        outline: CourtyardLoop::circle(Point::new(0, 0), mm(5.0)),
        holes: vec![],
    }];
    let mut p = board(&frame(), None, &[]);
    p.pcb.footprints.clear();
    add(&mut p, "C1", &can, Point::mm(20.0, 20.0));
    // The boxes overlap at the corner; the circles are 10.2 mm apart, 0.2 mm more than they need.
    add(&mut p, "C2", &can, Point::mm(27.22, 27.22));
    assert_eq!(on(&drc::run(&p), "DRC-007").len(), 0);
    p.pcb.footprints.get_mut("fp_C2").unwrap().position = Point::mm(27.0, 27.0);
    assert_eq!(on(&drc::run(&p), "DRC-007").len(), 1);
}

#[test]
fn the_placer_leaves_parts_in_a_frame_and_puts_none_across_its_wall() {
    let mut p = board(&hollow(Some(mm(5.8))), Some(mm(1.0)), &INSIDE[..3]);
    p.pcb.footprints.get_mut("fp_SH1").unwrap().locked = true;
    let result = placer::place(&p, &placer::Options::default());
    assert!(result.unplaced.is_empty(), "{:?}", result.unplaced);
    for m in &result.moves {
        let fp = p.pcb.footprints.get_mut(&m.footprint_id).unwrap();
        (fp.position, fp.rotation, fp.side) = (m.position, m.rotation, m.side);
    }
    assert_eq!(drc::run(&p).state_of("DRC-007"), CheckState::Pass);
}

/// Regression: the far-side pads of an edge connector were put on the near ones, and nothing said
/// so.
#[test]
fn an_edge_connector_has_pads_on_both_sides() {
    let mut edge = eak_core::builtin::get("R_0603").unwrap();
    edge.id = "EDGE".into();
    let pads = &mut edge.footprint.pads;
    pads[1] = pads[0].clone();
    pads[1].number = "2".into();
    let mut p = board(&frame(), None, &[]);
    p.pcb.footprints.clear();
    add(&mut p, "J1", &edge, Point::mm(20.0, 20.0));
    let hits = on(&drc::run(&p), "DRC-048");
    assert_eq!(hits.len(), 1, "{hits:?}");
    assert!(hits[0].contains("pads 1 and 2 of J1"), "{hits:?}");

    edge.footprint.pads[1].side = PadSide::Back;
    p.library.insert(edge.id.clone(), edge);
    let nets = [("1", "SIG"), ("2", "GND")].map(|(a, b)| (a.to_string(), b.to_string()));
    p.pcb.footprints.get_mut("fp_J1").unwrap().pad_nets = nets.into();
    let r = drc::run(&p);
    assert!(on(&r, "DRC-048").is_empty() && on(&r, "DRC-003").is_empty());
    let layers = |p: &Project| -> Vec<(String, CopperLayer)> {
        let items = copper::items(p).into_iter();
        items.map(|i| (i.sub, i.layer)).collect()
    };
    let want = |a, b| vec![("1".to_string(), a), ("2".to_string(), b)];
    assert_eq!(layers(&p), want(CopperLayer::Top, CopperLayer::Bottom));
    p.pcb.footprints.get_mut("fp_J1").unwrap().side = Side::Bottom;
    assert_eq!(layers(&p), want(CopperLayer::Bottom, CopperLayer::Top));
}

#[test]
fn the_keep_out_of_a_footprint_binds_others_and_not_its_own_pads() {
    let mut part = eak_core::builtin::get("R_0603").unwrap();
    part.id = "KEEP".into();
    part.footprint.keepouts = vec![FootprintKeepout {
        outline: rect(3.0, 3.0).points,
        layers: vec![KeepoutLayer::Front],
        forbid: [RegionObject::Components, RegionObject::Vias].into(),
    }];
    let mut p = board(&frame(), None, &[]);
    p.pcb.footprints.clear();
    add(&mut p, "U1", &part, Point::mm(20.0, 20.0));
    assert!(on(&drc::run(&p), "DRC-021").is_empty());
    let regions = placement_intel::part_keepouts(&p);
    assert_eq!(regions[0].layers, [CopperLayer::Top]);
    let other = eak_core::builtin::get("R_0603").unwrap();
    add(&mut p, "R9", &other, Point::mm(20.0, 21.5));
    let hits = on(&drc::run(&p), "DRC-021");
    assert!(
        !hits.is_empty() && hits.iter().all(|h| h.contains("R9")),
        "{hits:?}"
    );
    // On the other side of the board it does not apply.
    p.pcb.footprints.get_mut("fp_R9").unwrap().side = Side::Bottom;
    assert!(on(&drc::run(&p), "DRC-021").is_empty());
}

/// ~650 parts, 60 of them inside shield frames: the pair test must stay far below the rest of DRC.
#[test]
fn the_courtyard_test_is_fast_on_a_large_board() {
    let mut p = Project::new("large");
    let part = eak_core::builtin::get("R_0603").unwrap();
    for i in 0..644 {
        let at = Point::mm((i % 28) as f64 * 5.0, (i / 28) as f64 * 5.0);
        add(&mut p, &format!("R{i}"), &part, at);
    }
    for i in 0..6 {
        let at = Point::mm(15.0 + 25.0 * i as f64, 40.0);
        add(&mut p, &format!("SH{i}"), &hollow(Some(mm(5.0))), at);
    }
    let start = std::time::Instant::now();
    let found = eak_engineering::courtyards::courtyard_overlaps(&p);
    let ms = start.elapsed().as_millis();
    // Written past the test harness, so the CI log always shows the measured time.
    let n = found.len();
    let mut log = std::io::stderr();
    let _ = writeln!(log, "courtyard_overlaps: 650 parts, {n} conflicts, {ms} ms");
    assert!(ms < 3_000, "{ms} ms");
}
