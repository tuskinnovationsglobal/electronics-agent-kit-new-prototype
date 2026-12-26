//! Where the schematic-to-PCB synchronisation leaves parts that have no place yet (ADR-0132).

use eak_core::{Id, Point, Project, Rect, Rotation};
use eak_runtime::fixtures::parts_on_sheets;
use eak_runtime::{Actor, Command as C, CommandRequest, CommandResponse, Engine};
use std::collections::BTreeMap;

fn run(e: &mut Engine, command: C) -> CommandResponse {
    let r = e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    });
    assert!(r.accepted, "{:?}", r.error);
    r
}

fn boxes(p: &Project) -> BTreeMap<Id, Rect> {
    let all = p.pcb.footprints.values();
    all.map(|f| (f.id.clone(), p.footprint_box(f))).collect()
}

fn assert_apart(p: &Project) {
    let all: Vec<(Id, Rect)> = boxes(p).into_iter().collect();
    for (i, (a, x)) in all.iter().enumerate() {
        for (b, y) in &all[i + 1..] {
            assert!(!x.intersects(y), "{a} and {b} overlap");
        }
    }
}

fn around(p: &Project) -> Rect {
    let all = boxes(p).into_values();
    all.reduce(|a, b| a.union(&b)).unwrap()
}

fn outline(w: f64, h: f64) -> C {
    C::SetBoardOutline {
        points: vec![
            Point::mm(0.0, 0.0),
            Point::mm(w, 0.0),
            Point::mm(w, h),
            Point::mm(0.0, h),
        ],
    }
}

/// Regression: 650 new parts stood in one column about two metres tall.
#[test]
fn new_parts_wait_in_a_compact_block_sheet_by_sheet() {
    let mut e = Engine::in_memory(parts_on_sheets(650, 5, 100.0, 75.0));
    let begun = std::time::Instant::now();
    let r = run(&mut e, C::SyncSchematicToPcb);
    let took = begun.elapsed();
    println!("SyncSchematicToPcb of 650 parts: {} ms", took.as_millis());
    assert!(took.as_secs() < 30, "{took:?}");
    let p = e.project();
    assert_eq!(p.pcb.footprints.len(), 650);
    assert_eq!(p.unplaced().len(), 650, "none of them has a place yet");
    assert!(r.warnings.iter().any(|w| w.contains("not placed yet")));
    assert_apart(p);

    let block = around(p);
    let (w, h) = (block.width() as f64 / 1e6, block.height() as f64 / 1e6);
    println!("parked in {w:.0} x {h:.0} mm");
    let used: f64 = boxes(p)
        .values()
        .map(|r| r.width() as f64 / 1e6 * (r.height() as f64 / 1e6))
        .sum();
    assert!(w * h < 2.5 * used, "{w} x {h} for {used} mm2");
    assert!(h < 2.0 * w && w < 2.0 * h, "{w} x {h}");
    assert!(block.min.x > 100_000_000, "beside the board");

    // One band for each sheet, in the order of the sheets.
    let mut bands: BTreeMap<u32, Rect> = BTreeMap::new();
    for f in p.pcb.footprints.values() {
        let r = p.footprint_box(f);
        let sheet = p.sheet_of(f).unwrap().order;
        let band = bands.entry(sheet).or_insert(r);
        *band = band.union(&r);
    }
    let bands: Vec<Rect> = bands.into_values().collect();
    assert_eq!(bands.len(), 5);
    assert!(bands.windows(2).all(|b| b[0].max.y < b[1].min.y));
}

#[test]
fn a_later_synchronisation_parks_beside_the_first_and_moves_nothing() {
    let mut p = parts_on_sheets(60, 2, 50.0, 40.0);
    let later: Vec<_> = (40..60).map(|i| format!("sym{i:04}")).collect();
    let mut held = vec![];
    for id in &later {
        held.push(p.schematic.symbols.remove(id).unwrap());
    }
    let mut e = Engine::in_memory(p);
    run(&mut e, C::SyncSchematicToPcb);
    let first = e.project().pcb.footprints.keys().next().unwrap().clone();
    run(
        &mut e,
        C::MoveFootprint {
            footprint_id: first,
            position: Point::mm(20.0, 20.0),
            rotation: Some(Rotation::R0),
            side: None,
        },
    );
    let before = boxes(e.project());
    let mut p = e.project().clone();
    for s in held {
        p.schematic.symbols.insert(s.id.clone(), s);
    }
    let mut e = Engine::in_memory(p);
    let r = run(&mut e, C::SyncSchematicToPcb);
    assert_eq!(r.created.len(), 20);
    let p = e.project();
    let now = boxes(p);
    assert!(before.iter().all(|(id, r)| now[id] == *r));
    assert_eq!(p.unplaced().len(), 59);
    assert_apart(p);
}

/// A larger outline must not turn parked parts into badly placed ones.
#[test]
fn parked_parts_step_aside_when_the_board_grows_over_them() {
    let mut e = Engine::in_memory(parts_on_sheets(60, 2, 50.0, 40.0));
    run(&mut e, C::SyncSchematicToPcb);
    let placed = e.project().pcb.footprints.keys().next().unwrap().clone();
    run(
        &mut e,
        C::MoveFootprint {
            footprint_id: placed.clone(),
            position: Point::mm(20.0, 20.0),
            rotation: None,
            side: None,
        },
    );
    let r = run(&mut e, outline(80.0, 60.0));
    assert!(r.warnings.iter().any(|w| w.contains("beside it again")));
    let p = e.project();
    assert_eq!(p.unplaced().len(), 59);
    assert!(!p.unplaced().contains(&placed), "a placed part stays");
    assert_apart(p);
    let actor = Actor::human();
    let rev = e.project().revision;
    assert!(e.undo(rev, &actor).accepted);
    assert_eq!(e.project().unplaced().len(), 59);
}
