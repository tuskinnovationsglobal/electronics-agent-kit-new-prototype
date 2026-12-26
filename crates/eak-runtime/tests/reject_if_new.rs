//! `Batch.reject_if_new` (ADR-0123): a batch that would bring a new finding of a listed rule is
//! refused whole. And `Engine::project_at`, which `since_revision` stands on.

use eak_core::{CopperLayer, Point, Project};
use eak_runtime::command::Command as C;
use eak_runtime::{Actor, CommandError, CommandRequest, CommandResponse, Engine};

fn board() -> Project {
    let mut p = Project::new("guard");
    let corners = [(0.0, 0.0), (30.0, 0.0), (30.0, 20.0), (0.0, 20.0)];
    p.pcb.board.outline = corners.map(|(x, y)| Point::mm(x, y)).to_vec();
    p
}

fn run(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

fn track(net: &str, a: (f64, f64), b: (f64, f64)) -> C {
    C::AddTrack {
        layer: CopperLayer::Top,
        a: Point::mm(a.0, a.1),
        b: Point::mm(b.0, b.1),
        width: Some(250_000),
        net: net.into(),
        arc_deg: None,
    }
}

fn batch(commands: Vec<C>, rules: &[&str]) -> C {
    C::Batch {
        commands,
        label: None,
        reject_if_new: rules.iter().map(|r| r.to_string()).collect(),
    }
}

#[test]
fn a_batch_that_makes_a_short_is_refused_whole() {
    let mut e = Engine::in_memory(board());
    assert!(run(&mut e, track("A", (5.0, 10.0), (20.0, 10.0))).accepted);
    let before = e.project().clone();
    let steps = || {
        vec![
            track("B", (5.0, 15.0), (10.0, 15.0)),
            track("B", (10.0, 15.0), (10.0, 5.0)),
        ]
    };
    let r = run(&mut e, batch(steps(), &["DRC-002", "DRC-003"]));
    assert!(!r.accepted);
    assert_eq!(e.project(), &before, "nothing is written");
    let Some(CommandError::NewFindings { message, findings }) = r.error else {
        panic!("{:?}", r.error)
    };
    assert!(message.contains("DRC-003"), "{message}");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].nets, ["A", "B"]);
    assert_eq!(findings[0].finding.objects.len(), 2);
    assert!(findings[0].finding.location.is_some());

    // Rules it does not break, and no rules at all, let it through.
    assert!(run(&mut e, batch(steps(), &["DRC-006"])).accepted);
    // A short that is there already does not hold the next batch.
    let clear = vec![track("C", (25.0, 3.0), (25.0, 6.0))];
    assert!(run(&mut e, batch(clear, &["DRC-002", "DRC-003"])).accepted);
}

#[test]
fn a_rule_a_batch_cannot_be_held_to_is_refused() {
    let mut e = Engine::in_memory(board());
    for rule in ["DRC-999", "DRC-007"] {
        let r = run(
            &mut e,
            batch(vec![track("A", (5.0, 5.0), (9.0, 5.0))], &[rule]),
        );
        let Some(CommandError::Invalid(m)) = r.error else {
            panic!("{:?}", r.error)
        };
        assert!(m.contains(rule) && m.contains("DRC-003"), "{m}");
    }
}

#[test]
fn an_earlier_revision_is_rebuilt_through_undo_and_redo() {
    let root = std::env::temp_dir().join(format!("eak-at-{}", std::process::id()));
    std::fs::remove_dir_all(&root).ok();
    let mut e = Engine::create(&root.join("p.eak"), "At").unwrap();
    let mut seen = vec![e.project().clone()];
    let first = seen[0].revision;
    for k in 0..3 {
        let y = 5.0 + k as f64;
        assert!(run(&mut e, track("A", (5.0, y), (9.0, y))).accepted);
        seen.push(e.project().clone());
    }
    let human = Actor::human();
    for undo in [true, true, false] {
        let at = e.project().revision;
        let r = match undo {
            true => e.undo(at, &human),
            false => e.redo(at, &human),
        };
        assert!(r.accepted, "{:?}", r.error);
        seen.push(e.project().clone());
    }
    assert!(run(&mut e, track("B", (5.0, 15.0), (9.0, 15.0))).accepted);
    for p in &seen {
        assert_eq!(
            &e.project_at(p.revision).unwrap(),
            p,
            "revision {}",
            p.revision
        );
    }
    assert!(e.project_at(e.project().revision + 1).is_err());
    assert!(first == 0 || e.project_at(first - 1).is_err());
    drop(e);
    std::fs::remove_dir_all(&root).ok();
}
