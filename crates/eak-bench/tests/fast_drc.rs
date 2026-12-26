//! The fast DRC tier on the measured board (ADR-0123): it finds what the full DRC finds, what an
//! edit changed is what two whole runs differ by, and neither takes minutes.

use eak_bench::big_board::build;
use eak_core::budget::{self, Budget, Stopped};
use eak_core::geom::mm;
use eak_core::{CopperLayer, Point, Project};
use eak_engineering::board::not_placed;
use eak_validation::fast::{changes, changes_in_time, Focus, State, RULES};
use eak_validation::partial::{self, Scope};
use eak_validation::{drc, CheckState, Finding, Outcome};
use std::collections::BTreeSet;
use std::io::Write;
use std::time::{Duration, Instant};

/// A time for the log of the run, which shows no print of a test that passes.
fn note(what: &str) {
    writeln!(std::io::stderr(), "fast_drc: {what}").ok();
}

fn ids<'a>(f: impl IntoIterator<Item = &'a Finding>) -> BTreeSet<String> {
    f.into_iter().map(|x| x.id.clone()).collect()
}

/// Something wrong for most of the fast rules.
fn spoil(p: &mut Project) {
    let mut t = p.pcb.tracks.values().next().cloned().unwrap();
    t.id = "trk_short".into();
    t.layer = CopperLayer::Bottom;
    t.b = Point::new(t.a.x + mm(9.0), t.a.y);
    p.pcb.tracks.insert(t.id.clone(), t.clone());
    t.id = "trk_edge".into();
    (t.a, t.b) = (Point::mm(10.0, 0.1), Point::mm(20.0, -1.0));
    p.pcb.tracks.insert(t.id.clone(), t.clone());
    t.id = "trk_layer".into();
    t.layer = CopperLayer::Inner(9);
    p.pcb.tracks.insert(t.id.clone(), t);
    let mut v = p.pcb.vias.values().next().cloned().unwrap();
    v.id = "via_near".into();
    v.net = "OTHER".into();
    v.position.x += mm(0.3);
    v.drill = mm(0.05);
    p.pcb.vias.insert(v.id.clone(), v);
}

#[test]
fn the_fast_tier_finds_what_the_full_drc_finds() {
    let mut p = build(150);
    spoil(&mut p);
    let start = Instant::now();
    let fast = State::new(&p).check(&Focus::all(), &RULES);
    note(&format!("fast tier: {:?}", start.elapsed()));
    assert_eq!(fast.ran.len(), RULES.len());
    let start = Instant::now();
    let full = drc::run(&p);
    note(&format!("full DRC: {:?}", start.elapsed()));
    let same = full.findings.iter();
    let same = same.filter(|f| RULES.contains(&f.rule_id.as_str()));
    // A report tells findings with one id apart by a suffix; the ids themselves are compared.
    let plain = |id: String| id.split('-').take(3).collect::<Vec<_>>().join("-");
    let full: BTreeSet<String> = ids(same).into_iter().map(plain).collect();
    assert_eq!(ids(&fast.findings), full);
    let hit: BTreeSet<&str> = fast.findings.iter().map(|f| f.rule_id.as_str()).collect();
    for rule in [
        "DRC-002", "DRC-003", "DRC-004", "DRC-005", "DRC-006", "DRC-016", "DRC-018",
    ] {
        assert!(hit.contains(rule), "{rule} in {hit:?}");
    }
}

#[test]
fn what_an_edit_changed_is_what_two_whole_runs_differ_by() {
    let mut p = build(20);
    let mut before = State::new(&p);
    let mut old = before.check(&Focus::all(), &RULES).findings;
    for step in 0..7 {
        match step {
            0 => spoil(&mut p),
            1 => {
                let fp = p.pcb.footprints.values_mut().nth(40).unwrap();
                fp.position.x += mm(1.2);
            }
            2 => {
                let id = p.pcb.vias.keys().nth(300).cloned().unwrap();
                p.pcb.vias.remove(&id);
                p.pcb.tracks.remove("trk_short");
            }
            3 => {
                let id = not_placed(&p).into_iter().next().unwrap();
                p.pcb.footprints.get_mut(&id).unwrap().position = Point::mm(30.0, 30.0);
            }
            4 => {
                let id = p.pcb.zones.keys().next().cloned().unwrap();
                p.pcb.zones.remove(&id);
            }
            5 => {
                let z = p.pcb.zones.values_mut().nth(20).unwrap();
                z.outline.iter_mut().for_each(|q| q.x += mm(1.0));
                z.net = "+5V".into();
            }
            _ => p.constraints.min_clearance = mm(0.16),
        }
        let after = State::new(&p);
        let new = after.check(&Focus::all(), &RULES).findings;
        let start = Instant::now();
        let c = changes(&before, &after, &RULES);
        note(&format!(
            "step {step}: {:?}, {:?} objects",
            start.elapsed(),
            c.objects
        ));
        let (was, is) = (ids(&old), ids(&new));
        assert_eq!(ids(&c.new), &is - &was, "new after step {step}");
        assert_eq!(ids(&c.fixed), &was - &is, "fixed after step {step}");
        assert_eq!(c.objects.is_none(), step == 6, "step {step}");
        (before, old) = (after, new);
    }
}

/// Regression: the time of a check grew with parts parked far off the board, and an edit was not
/// checked at all. The bounds are for an unoptimised build on a busy runner; `eak-bench drc`
/// prints the real figures.
#[test]
fn an_edit_on_a_large_board_is_checked_in_bounded_time() {
    let mut p = build(150);
    let before = State::new(&p);
    let t = p.pcb.tracks.values_mut().nth(700).unwrap();
    t.b.x += mm(0.4);
    let start = Instant::now();
    let c = changes(&before, &State::new(&p), &RULES);
    let spent = start.elapsed();
    note(&format!("edit: {spent:?}"));
    assert_eq!(c.ran.len(), RULES.len());
    assert!(spent.as_secs() < 40, "{spent:?}");
    // With no time left it says what it left out instead of nothing at all.
    let after = State::new(&p);
    let none = Budget::new(Some(Duration::ZERO));
    let c = budget::run(&none, || changes_in_time(&before, &after, &RULES)).unwrap();
    assert!(c.ran.is_empty());
    assert_eq!(c.skipped.len(), RULES.len());
    // Who asks for all of it gets nothing rather than a part.
    let none = Budget::new(Some(Duration::ZERO));
    let r = budget::run(&none, || changes(&before, &after, &RULES).ran.len());
    assert_eq!(r, Err(Stopped::TimeLimit));
}

#[test]
fn parked_parts_are_one_finding_and_stay_unrouted() {
    let p = build(150);
    let off = not_placed(&p);
    assert_eq!(off.len(), 150);
    let r = drc::run(&p);
    let named: Vec<&Finding> = r
        .findings
        .iter()
        .filter(|f| f.objects.iter().any(|id| off.contains(id)))
        .filter(|f| !["DRC-010", "DRC-042"].contains(&f.rule_id.as_str()))
        .collect();
    assert_eq!(
        named.len(),
        1,
        "{:?}",
        named.iter().map(|f| &f.message).collect::<Vec<_>>()
    );
    assert_eq!(named[0].rule_id, "DRC-005");
    assert!(named[0].message.starts_with("150 part(s) not placed"));
    assert_eq!(r.state_of("DRC-005"), CheckState::Fail);
    // Their nets are still open.
    let open = |p: &Project| State::new(p).unrouted();
    assert!(open(&p) > open(&build(0)));
}

#[test]
fn a_partial_run_never_passes_for_a_drc() {
    let mut p = build(0);
    let run = |p: &Project, s: Scope| partial::run(p, &s, None);
    let fast = Scope {
        fast: true,
        ..Scope::default()
    };
    let r = run(&p, fast.clone()).unwrap();
    assert_eq!(r.check, "DRC-PARTIAL");
    assert!(matches!(r.overall, CheckState::Unknown | CheckState::Fail));
    assert_ne!(r.outcome, Outcome::NoErrorsInImplementedChecks);
    let c = r.coverage.as_ref().unwrap();
    assert_eq!(c.rules_run.len(), RULES.len());
    assert_eq!(c.rules_run.len() + c.rules_not_run.len(), 48);
    for rule in &c.rules_not_run {
        assert_eq!(r.state_of(rule), CheckState::Unknown, "{rule}");
    }
    // Narrowed to a net without a fault, a rule that ran is still not a pass.
    spoil(&mut p);
    let nets = vec!["OTHER".to_string()];
    let r = run(
        &p,
        Scope {
            nets,
            ..fast.clone()
        },
    )
    .unwrap();
    assert!(r
        .findings
        .iter()
        .any(|f| f.objects.contains(&"via_near".to_string())));
    assert!(!r
        .findings
        .iter()
        .any(|f| f.objects.contains(&"trk_edge".to_string())));
    assert!(r.rule_results.iter().all(|x| x.state != CheckState::Pass));
    let region = Some(eak_core::Rect {
        min: Point::mm(9.0, -2.0),
        max: Point::mm(21.0, 1.0),
    });
    let r = run(
        &p,
        Scope {
            region,
            ..fast.clone()
        },
    )
    .unwrap();
    assert!(r
        .findings
        .iter()
        .any(|f| f.objects.contains(&"trk_edge".to_string())));
    assert!(!r
        .findings
        .iter()
        .any(|f| f.objects.contains(&"via_near".to_string())));

    let e = |s: Scope| run(&p, s).unwrap_err();
    let rules = |r: &str| vec![r.to_string()];
    assert!(e(Scope {
        rules: rules("DRC-999"),
        ..Scope::default()
    })
    .contains("no rule DRC-999"));
    assert!(e(Scope {
        rules: rules("DRC-007"),
        ..fast
    })
    .contains("not in the fast tier"));
    assert!(e(Scope {
        nets: rules("NOPE"),
        ..Scope::default()
    })
    .contains("no net NOPE"));

    // Only what the board before did not have.
    let before = build(0);
    let s = Scope {
        rules: rules("DRC-016"),
        ..Scope::default()
    };
    let r = partial::run(&p, &s, Some((&before, 3))).unwrap();
    assert_eq!(r.findings.len(), 1);
    assert!(r.coverage.unwrap().statement.contains("revision 3"));
}
