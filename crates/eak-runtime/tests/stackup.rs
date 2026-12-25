//! ADR-0082: changing the layer count keeps copper and edits, and saving a net class keeps the
//! fields the caller does not send.

use eak_core::*;
use eak_runtime::command::Command as C;
use eak_runtime::engine::*;
use eak_runtime::{CommandError, OperationClass};

fn run(e: &mut Engine, cmd: C) -> CommandResponse {
    let rev = e.project().revision;
    e.execute(CommandRequest {
        expected_revision: rev,
        actor: Actor::human(),
        command: cmd,
        approval: None,
    })
}

fn ok(e: &mut Engine, cmd: C) -> CommandResponse {
    let name = cmd.name();
    let r = run(e, cmd);
    assert!(r.accepted, "{name}: {:?}", r.error);
    r
}

fn refused(e: &mut Engine, cmd: C) -> CommandError {
    let before = e.project().clone();
    let r = run(e, cmd);
    assert!(!r.accepted);
    assert_eq!(e.project(), &before, "a refusal changed the project");
    r.error.expect("refusal carries an error")
}

fn count(count: u8) -> C {
    C::SetLayerCount {
        count,
        board_thickness: None,
        force: false,
        reset: false,
    }
}

fn track(e: &mut Engine, layer: CopperLayer, y: f64) -> Id {
    let r = ok(
        e,
        C::AddTrack {
            layer,
            a: Point::mm(5.0, y),
            b: Point::mm(15.0, y),
            width: None,
            net: "N".into(),
            arc_deg: None,
        },
    );
    r.created[0].clone()
}

fn plane(e: &mut Engine, layer: CopperLayer, net: &str) {
    ok(
        e,
        C::AddZone {
            layer,
            net: net.into(),
            outline: vec![
                Point::mm(1.0, 1.0),
                Point::mm(39.0, 1.0),
                Point::mm(39.0, 29.0),
                Point::mm(1.0, 29.0),
            ],
            clearance: None,
        },
    );
}

fn board() -> Engine {
    let mut e = Engine::in_memory(Project::new("stackup"));
    ok(
        &mut e,
        C::SetBoardOutline {
            points: vec![
                Point::mm(0.0, 0.0),
                Point::mm(40.0, 0.0),
                Point::mm(40.0, 30.0),
                Point::mm(0.0, 30.0),
            ],
        },
    );
    e
}

fn stackup(e: &Engine) -> &Stackup {
    &e.project().pcb.board.stackup
}

#[test]
fn growing_a_routed_board_keeps_its_copper_and_edits() {
    let mut e = board();
    ok(&mut e, count(4));
    let template = Stackup::template(4, 1_600_000, "FR-4", FR4_ER);
    assert_eq!(stackup(&e), &template);

    // Edits on layers that stay: heavier top copper and a thinner top prepreg.
    let mut edited = template;
    edited.layers[0].copper_oz = 2.0;
    edited.layers[0].dielectric_after_um = 150;
    ok(&mut e, C::SetStackup { stackup: edited });
    let top = track(&mut e, CopperLayer::Top, 5.0);
    let bottom = track(&mut e, CopperLayer::Bottom, 10.0);
    let inner = track(&mut e, CopperLayer::Inner(2), 15.0);
    plane(&mut e, CopperLayer::Inner(1), "GND");
    plane(&mut e, CopperLayer::Inner(2), "+5V");
    let copper = |e: &Engine| {
        let pcb = &e.project().pcb;
        (pcb.tracks.clone(), pcb.zones.clone())
    };
    let before = copper(&e);

    for n in [8, 16] {
        ok(&mut e, count(n));
        assert_eq!(copper(&e), before, "{n} layers");
        let st = stackup(&e);
        assert_eq!(st.copper_layers(), usize::from(n));
        assert!(st.validate().is_empty(), "{:?}", st.validate());
        assert_eq!(st.layers[0].layer, CopperLayer::Top);
        assert_eq!(st.layers.last().unwrap().layer, CopperLayer::Bottom);
        assert_eq!(st.layers[0].copper_oz, 2.0);
        assert_eq!(st.layers[0].dielectric_after_um, 150);
        // In2 holds the +5V plane, so it stays a plane where the template has a signal layer.
        assert_eq!(st.kind_of(CopperLayer::Inner(2)), Some(LayerKind::Plane));
    }
    let layer = |id: &Id| e.project().pcb.tracks[id].layer;
    assert_eq!(layer(&top), CopperLayer::Top);
    assert_eq!(layer(&bottom), CopperLayer::Bottom);
    assert_eq!(layer(&inner), CopperLayer::Inner(2));
}

#[test]
fn shrinking_refuses_to_drop_copper_unless_forced() {
    let mut e = board();
    ok(&mut e, count(16));
    let top = track(&mut e, CopperLayer::Top, 5.0);
    let kept = track(&mut e, CopperLayer::Inner(3), 10.0);
    let dropped = track(&mut e, CopperLayer::Inner(9), 15.0);
    let span = |to| ViaSpanRule {
        from: CopperLayer::Top,
        to,
        drill: 200_000,
        diameter: 450_000,
    };
    ok(
        &mut e,
        C::SetViaSpans {
            spans: vec![span(CopperLayer::Inner(1)), span(CopperLayer::Inner(9))],
        },
    );

    let err = refused(&mut e, count(8));
    let CommandError::Precondition(m) = &err else {
        panic!("{err:?}");
    };
    assert!(m.contains(&dropped) && m.contains("In9.Cu"), "{m}");
    assert!(!m.contains(&kept), "{m}");

    let force = C::SetLayerCount {
        count: 8,
        board_thickness: None,
        force: true,
        reset: false,
    };
    assert_eq!(force.class(), OperationClass::Destructive);
    assert_eq!(count(8).class(), OperationClass::EngineeringImpacting);
    let r = ok(&mut e, force);
    assert!(r.warnings.iter().any(|w| w.contains(&dropped)), "{r:?}");
    let p = e.project();
    assert_eq!(p.pcb.board.stackup.copper_layers(), 8);
    assert!(p.pcb.tracks.contains_key(&top) && p.pcb.tracks.contains_key(&kept));
    assert!(!p.pcb.tracks.contains_key(&dropped));
    // The declared span to a layer that is gone goes with it.
    assert_eq!(p.constraints.via_spans, vec![span(CopperLayer::Inner(1))]);

    // One undo brings the layers, the track and the span back.
    let rev = e.project().revision;
    assert!(e.undo(rev, &Actor::human()).accepted);
    assert!(e.project().pcb.tracks.contains_key(&dropped));
    assert_eq!(stackup(&e).copper_layers(), 16);
}

#[test]
fn shrinking_without_copper_in_the_way_needs_no_force() {
    let mut e = board();
    ok(&mut e, count(16));
    let kept = track(&mut e, CopperLayer::Inner(2), 10.0);
    ok(&mut e, count(8));
    assert_eq!(e.project().pcb.tracks[&kept].layer, CopperLayer::Inner(2));
    let want = Stackup::template(8, 1_600_000, "FR-4", FR4_ER);
    assert_eq!(stackup(&e), &want);
}

#[test]
fn odd_and_unsupported_counts_are_refused_and_reset_takes_the_template() {
    let mut e = board();
    for n in [0, 1, 3, 17, 18] {
        let err = refused(&mut e, count(n));
        assert!(matches!(err, CommandError::Invalid(_)), "{n}: {err:?}");
    }
    let mut st = Stackup::template(6, 1_600_000, "FR-4", FR4_ER);
    st.layers[2].kind = LayerKind::Plane;
    ok(&mut e, C::SetStackup { stackup: st });
    ok(
        &mut e,
        C::SetLayerCount {
            count: 6,
            board_thickness: Some(2_000_000),
            force: false,
            reset: true,
        },
    );
    let want = Stackup::template(6, 2_000_000, "FR-4", FR4_ER);
    assert_eq!(stackup(&e), &want);
}

/// Regression: the desktop saved a net class without `target_z0_ohm`, and the engine replaced the
/// whole class, so the impedance target was silently lost.
#[test]
fn saving_a_net_class_without_a_target_keeps_the_stored_target() {
    let mut e = board();
    let class = |width, target_z0_ohm| NetClass {
        name: "RF".into(),
        track_width: width,
        clearance: 200_000,
        via_drill: 300_000,
        via_diameter: 600_000,
        nets: vec!["ANT".into()],
        target_z0_ohm,
    };
    let save = |class, clear_target_z0| C::UpsertNetClass {
        class,
        clear_target_z0,
    };
    ok(&mut e, save(class(300_000, Some(50.0)), false));
    ok(&mut e, save(class(350_000, None), false));
    let stored = |e: &Engine| e.project().constraints.net_classes.clone();
    assert_eq!(stored(&e), vec![class(350_000, Some(50.0))]);
    ok(&mut e, save(class(350_000, Some(75.0)), false));
    assert_eq!(stored(&e), vec![class(350_000, Some(75.0))]);
    ok(&mut e, save(class(350_000, None), true));
    assert_eq!(stored(&e), vec![class(350_000, None)]);

    // A command as older callers write it, without either field, keeps the target too.
    ok(&mut e, save(class(350_000, Some(50.0)), false));
    let old = r#"{"type":"UpsertNetClass","class":{"name":"RF","track_width":400000,
        "clearance":200000,"via_drill":300000,"via_diameter":600000,"nets":["ANT"]}}"#;
    ok(&mut e, serde_json::from_str(old).unwrap());
    assert_eq!(stored(&e), vec![class(400_000, Some(50.0))]);
}
