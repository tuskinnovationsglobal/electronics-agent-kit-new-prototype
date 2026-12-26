//! How long the board tools take right after a synchronisation, when no part is placed yet
//! (ADR-0132). The times are printed: `cargo test -p eak-harness board_scale -- --nocapture`.

use crate::flow::{Facts, Watch};
use eak_core::{Project, Side};
use eak_engineering::board::BoardGeometry;
use eak_engineering::silk;
use eak_runtime::fixtures::parts_on_sheets;
use eak_runtime::{Actor, Command, CommandRequest, Engine};
use std::time::{Duration, Instant};

const PARTS: usize = 650;
/// Generous for an unoptimised build on a shared machine.
const LIMIT: Duration = Duration::from_secs(120);

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> (T, Duration) {
    let begun = Instant::now();
    let out = f();
    let took = begun.elapsed();
    println!("  {what}: {} ms", took.as_millis());
    (out, took)
}

fn sync(p: Project) -> Engine {
    let mut e = Engine::in_memory(p);
    let r = e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command: Command::SyncSchematicToPcb,
        approval: None,
    });
    assert!(r.accepted, "{:?}", r.error);
    e
}

fn phases(parts: usize) {
    println!("{parts} parts, synchronised, none placed");
    let p = parts_on_sheets(parts, 5, 100.0, 75.0);
    let (e, _) = timed("SyncSchematicToPcb, the command alone", || sync(p));
    let p = e.project();
    timed("pin-1 dots of one side", || silk::pin1_dots(p, Side::Top));
    timed("legend of one side", || silk::legend(p, Side::Top));
    let (geo, _) = timed("board geometry", || BoardGeometry::build(p));
    timed("connectivity", || geo.connectivity());
    timed("ERC", || eak_validation::erc::run(p));
    timed("readability", || eak_validation::readability::run(p, None));
    timed("DRC on that geometry", || {
        eak_validation::drc::run_with(p, &geo)
    });
    timed("mechanical", || eak_validation::mech::run(p));
    timed("DFM", || {
        eak_validation::dfm::run(p, &crate::flow::profile(p))
    });
}

#[test]
fn board_scale_phases() {
    let begun = Instant::now();
    phases(PARTS);
    assert!(begun.elapsed() < LIMIT, "{:?}", begun.elapsed());
}

/// What an agent waits for: the synchronisation with the comparison of the checks before and after
/// it, then `design_stage`.
#[test]
fn board_scale_sync_and_stage() {
    let p = parts_on_sheets(PARTS, 5, 100.0, 75.0);
    let watch = Watch::new(&p);
    let ((e, delta), whole) = timed("SyncSchematicToPcb with its delta", || {
        let e = sync(p);
        let delta = watch.delta(&e);
        (e, delta)
    });
    // 650 parts are no small board, routed or not.
    assert_eq!(delta["coverage"]["tier"], "fast", "{delta}");
    let (_, stage) = timed("design_stage", || crate::stage::status(&e, false));
    // The facts are kept for the same project, as they are between two calls of one session.
    timed("facts again", || Facts::of(e.project()));
    println!("  together {} ms", (whole + stage).as_millis());
    assert!(whole < LIMIT, "synchronisation: {whole:?}");
    assert!(stage < LIMIT, "design_stage: {stage:?}");
}

/// Every parked part is named once, under its own sheet.
#[test]
fn parked_parts_are_listed_by_sheet() {
    let e = sync(parts_on_sheets(20, 5, 100.0, 75.0));
    let listed = crate::board_eyes::unplaced_json(e.project());
    assert_eq!(listed["count"], 20, "{listed}");
    let rows = listed["by_sheet"].as_array().unwrap();
    assert_eq!(rows.len(), 5, "{listed}");
    let named: usize = rows
        .iter()
        .map(|r| r["parts"].as_array().unwrap().len())
        .sum();
    assert_eq!(named, 20, "{listed}");
}
