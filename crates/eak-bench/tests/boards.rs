//! The boards themselves: every script builds through the engine and is a fair starting point.
//! Routing is not run here (it takes minutes); `benchmark.yml` does that.

use eak_bench::boards::{self, Set};
use eak_bench::script;
use eak_engineering::copper;
use eak_validation::{drc, Severity};
use std::collections::BTreeSet;

/// Placement rules a given placement must keep; what is left for the router is DRC-004.
const PLACEMENT_RULES: [&str; 8] = [
    "DRC-002", "DRC-003", "DRC-005", "DRC-006", "DRC-007", "DRC-009", "DRC-018", "DRC-021",
];

#[test]
fn every_board_builds_and_its_given_placement_is_legal() {
    let mut problems = vec![];
    for board in boards::all() {
        let e = match script::build(board.name, &board.script()) {
            Ok(e) => e,
            Err(why) => {
                problems.push(why);
                continue;
            }
        };
        let p = e.project();
        if copper::analyse(p).ratsnest.len() < 30 {
            problems.push(format!("{}: too few connections", board.name));
        }
        if !p.pcb.tracks.is_empty() || !p.pcb.vias.is_empty() {
            problems.push(format!("{}: starts with routing", board.name));
        }
        for f in drc::run(p).findings {
            if f.severity == Severity::Error && PLACEMENT_RULES.contains(&f.rule_id.as_str()) {
                problems.push(format!("{}: {} {}", board.name, f.rule_id, f.message));
            }
        }
        for net in board.groups.iter().flat_map(|g| g.nets) {
            let mut parts = p.pcb.footprints.values();
            if !parts.any(|f| f.pad_nets.values().any(|n| n == net)) {
                problems.push(format!("{}: group net {net} is on no pad", board.name));
            }
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

#[test]
fn a_generated_board_is_the_same_every_time() {
    for board in boards::all() {
        assert_eq!(board.script(), board.script(), "{}", board.name);
    }
}

#[test]
fn names_are_unique_and_a_third_of_the_boards_is_held_out() {
    let all = boards::all();
    let names: BTreeSet<&str> = all.iter().map(|b| b.name).collect();
    assert_eq!(names.len(), all.len());
    let held_out = all.iter().filter(|b| b.set == Set::HeldOut).count();
    assert_eq!(3 * held_out, all.len());
}
