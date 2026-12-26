//! `StitchZones` with a region and as a dry run (ADR-0126).

use eak_core::{CopperLayer, Point, Project, Track, Via, Zone};
use eak_runtime::engine::*;
use eak_runtime::{Command, CommandError, OperationClass};
use serde_json::{json, Value};

/// 40 x 20 mm, GND poured on both sides. Two tracks cut the top pour into three pieces, and only
/// the left one has a via.
fn board() -> Engine {
    let mut p = Project::new("stitch");
    let rect = |x0: f64, y0: f64, x1: f64, y1: f64| {
        [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
            .map(|(x, y)| Point::mm(x, y))
            .to_vec()
    };
    p.pcb.board.outline = rect(0.0, 0.0, 40.0, 20.0);
    for (id, layer) in [("zt", CopperLayer::Top), ("zb", CopperLayer::Bottom)] {
        let zone = Zone {
            id: id.into(),
            layer,
            net: "GND".into(),
            outline: rect(1.0, 1.0, 39.0, 19.0),
            clearance: 300_000,
        };
        p.pcb.zones.insert(id.into(), zone);
    }
    for (id, x) in [("t1", 13.0), ("t2", 26.0)] {
        let track = Track {
            id: id.into(),
            layer: CopperLayer::Top,
            width: 250_000,
            a: Point::mm(x, 0.5),
            b: Point::mm(x, 19.5),
            net: "SIG".into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(id.into(), track);
    }
    let via = Via {
        id: "v1".into(),
        position: Point::mm(5.0, 10.0),
        drill: 300_000,
        diameter: 600_000,
        net: "GND".into(),
        from: CopperLayer::Top,
        to: CopperLayer::Bottom,
    };
    p.pcb.vias.insert("v1".into(), via);
    Engine::in_memory(p)
}

fn run(e: &mut Engine, command: Value) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command: serde_json::from_value(command).unwrap(),
        approval: None,
    })
}

fn region(x0: i64, x1: i64) -> Value {
    json!({"rect": {"min": {"x": x0 * 1_000_000, "y": 3_000_000},
                    "max": {"x": x1 * 1_000_000, "y": 17_000_000}}})
}

#[test]
fn a_region_limits_stitching_to_what_is_inside() {
    let mut e = board();
    let r = run(
        &mut e,
        json!({"type": "StitchZones", "region": region(28, 37)}),
    );
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(r.created.len(), 1, "{:?}", r.warnings);
    let v = &e.project().pcb.vias[&r.created[0]];
    let reach = v.diameter / 2;
    assert!(v.position.x - reach >= 28_000_000 && v.position.x + reach <= 37_000_000);
    assert!(v.position.y - reach >= 3_000_000 && v.position.y + reach <= 17_000_000);
    // Nothing is left to do there, and the middle piece still waits.
    let again = run(
        &mut e,
        json!({"type": "StitchZones", "region": region(28, 37)}),
    );
    assert!(
        matches!(&again.error, Some(CommandError::NothingTo(m)) if m.contains("in the region")),
        "{:?}",
        again.error
    );
    let rest = run(&mut e, json!({"type": "StitchZones"}));
    assert_eq!(rest.created.len(), 1, "{:?}", rest.error);
}

#[test]
fn a_dry_run_says_what_would_be_placed_and_writes_nothing() {
    let mut e = board();
    let before = e.project().clone();
    let dry = run(&mut e, json!({"type": "StitchZones", "dry_run": true}));
    assert!(dry.accepted, "{:?}", dry.error);
    assert_eq!(*e.project(), before);
    assert!(dry.created.is_empty() && dry.undo_ref.is_none());
    let said = dry.warnings.join("\n");
    assert!(said.contains("nothing was written: 2 via(s)"), "{said}");
    assert!(said.contains("vias in mm: GND ("), "{said}");
    let dry = json!({"type": "StitchZones", "dry_run": true, "region": region(28, 37)});
    let said = run(&mut e, dry.clone()).warnings.join("\n");
    assert!(said.contains("nothing was written: 1 via(s)"), "{said}");
    // The real run places as many.
    assert_eq!(run(&mut e, json!({"type": "StitchZones"})).created.len(), 2);
    let r = run(&mut e, json!({"type": "Batch", "commands": [dry]}));
    let Some(CommandError::Invalid(why)) = &r.error else {
        panic!("{:?}", r.error);
    };
    assert!(why.contains("send StitchZones with dry_run"), "{why}");
}

#[test]
fn a_region_that_is_none_is_refused() {
    let mut e = board();
    for bad in [
        json!({}),
        json!({"outline": [{"x": 0, "y": 0}, {"x": 1, "y": 0}]}),
        json!({"rect": region(28, 37)["rect"], "layers": []}),
        json!({"rect": region(28, 37)["rect"], "layers": [{"inner": 1}]}),
    ] {
        let r = run(&mut e, json!({"type": "StitchZones", "region": bad}));
        assert!(
            matches!(r.error, Some(CommandError::Invalid(_))),
            "{bad}: {:?}",
            r.error
        );
    }
    assert_eq!(e.project().pcb.vias.len(), 1);
}

/// Journals and files from before read as before, and a plain command is written as before.
#[test]
fn a_command_without_the_new_fields_is_unchanged() {
    let old = json!({"type": "StitchZones", "net": "GND"});
    let c: Command = serde_json::from_value(old.clone()).unwrap();
    assert_eq!(serde_json::to_value(&c).unwrap(), old);
    assert!(!c.is_dry_run());
    assert_ne!(c.class(), OperationClass::ReadOnly);
    let dry = json!({"type": "StitchZones", "dry_run": true});
    let dry: Command = serde_json::from_value(dry).unwrap();
    assert_eq!(dry.class(), OperationClass::ReadOnly);
}
