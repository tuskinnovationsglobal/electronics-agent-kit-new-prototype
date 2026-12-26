//! Schematic editing commands used by the select tool: `MoveWire`, `MoveNetLabel`, and a
//! drag-move submitted as one `Batch` that rubber-bands the attached wire (connectivity kept,
//! no stale-wire warning, one undo step).

use eak_core::{LabelKind, Point, Project, Rotation};
use eak_engineering::netlist;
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
    let r = run(e, cmd);
    assert!(r.accepted, "{:?}", r.error);
    r
}

fn place(e: &mut Engine, x: f64, y: f64) -> String {
    ok(
        e,
        C::PlaceSymbol {
            sheet_id: None,
            component_id: "R_0603".into(),
            position: Point::mm(x, y),
            rotation: Default::default(),
            refdes: None,
            value: None,
            mirror: false,
            no_connects: vec![],
        },
    )
    .created[0]
        .clone()
}

fn pin(e: &Engine, sym: &str, n: &str) -> Point {
    let p = e.project();
    p.pin_position(&p.schematic.symbols[sym], n).unwrap()
}

fn same_net(e: &Engine, a: (&str, &str), b: (&str, &str)) -> bool {
    let nl = netlist::build(e.project());
    let net = |s: &str, n: &str| nl.pin_net.get(&(s.to_string(), n.to_string())).cloned();
    net(a.0, a.1).is_some() && net(a.0, a.1) == net(b.0, b.1)
}

/// R1 and R2 side by side, R1 pin 2 wired to R2 pin 1.
fn wired() -> (Engine, String, String, String) {
    let mut e = Engine::in_memory(Project::new("x"));
    let r1 = place(&mut e, 0.0, 0.0);
    let r2 = place(&mut e, 20.0, 0.0);
    let (a, b) = (pin(&e, &r1, "2"), pin(&e, &r2, "1"));
    let w = ok(
        &mut e,
        C::AddWire {
            sheet_id: None,
            a,
            b,
        },
    )
    .created[0]
        .clone();
    assert!(same_net(&e, (&r1, "2"), (&r2, "1")));
    (e, r1, r2, w)
}

#[test]
fn move_wire_sets_both_ends_and_refuses_bad_input() {
    let (mut e, _, _, w) = wired();
    let (a, b) = (Point::mm(0.0, 10.0), Point::mm(10.0, 10.0));
    ok(
        &mut e,
        C::MoveWire {
            wire_id: w.clone(),
            a,
            b,
        },
    );
    let wire = &e.project().schematic.wires[&w];
    assert_eq!((wire.a, wire.b), (a, b));
    let r = run(
        &mut e,
        C::MoveWire {
            wire_id: w.clone(),
            a,
            b,
        },
    );
    assert!(matches!(r.error, Some(CommandError::NothingTo(_))));
    let r = run(
        &mut e,
        C::MoveWire {
            wire_id: w.clone(),
            a,
            b: a,
        },
    );
    assert!(matches!(r.error, Some(CommandError::Invalid(_))));
    let r = run(
        &mut e,
        C::MoveWire {
            wire_id: "nope".into(),
            a,
            b,
        },
    );
    assert!(matches!(r.error, Some(CommandError::NotFound(_))));
}

#[test]
fn move_net_label_moves_and_names_the_net_it_touches() {
    let (mut e, r1, r2, _) = wired();
    let l = ok(
        &mut e,
        C::AddNetLabel {
            sheet_id: None,
            name: "SIG".into(),
            position: Point::mm(50.0, 50.0),
            kind: LabelKind::Net,
            scope: Default::default(),
            power_style: None,
            orientation: None,
        },
    )
    .created[0]
        .clone();
    let net_of = |e: &Engine| {
        netlist::build(e.project())
            .pin_net
            .get(&(r1.clone(), "2".to_string()))
            .cloned()
    };
    assert_ne!(net_of(&e).as_deref(), Some("SIG"));
    let on_pin = pin(&e, &r2, "1");
    ok(
        &mut e,
        C::MoveNetLabel {
            label_id: l.clone(),
            position: on_pin,
        },
    );
    assert_eq!(net_of(&e).as_deref(), Some("SIG"));
    let r = run(
        &mut e,
        C::MoveNetLabel {
            label_id: l,
            position: on_pin,
        },
    );
    assert!(matches!(r.error, Some(CommandError::NothingTo(_))));
}

#[test]
fn drag_move_batch_keeps_connectivity_and_is_one_undo_step() {
    let (mut e, r1, r2, w) = wired();
    let before = e.project().clone();
    let d = Point::mm(0.0, 10.16);
    let new_end = pin(&e, &r2, "1").plus(d);
    let start = pin(&e, &r1, "2");
    let to = e.project().schematic.symbols[&r2].position.plus(d);
    let r = ok(
        &mut e,
        C::Batch {
            commands: vec![
                C::MoveWire {
                    wire_id: w.clone(),
                    a: start,
                    b: new_end,
                },
                C::MoveSymbol {
                    symbol_id: r2.clone(),
                    position: to,
                },
            ],
            label: Some("Move 1 object".into()),
            reject_if_new: vec![],
        },
    );
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert_eq!(pin(&e, &r2, "1"), new_end);
    assert!(same_net(&e, (&r1, "2"), (&r2, "1")));
    let u = e.undo(e.project().revision, &Actor::human());
    assert!(u.accepted);
    let mut expect = before;
    expect.revision = e.project().revision;
    assert_eq!(e.project(), &expect);
}

/// The pins and labels of each net, whatever the net is called.
fn together(p: &Project) -> std::collections::BTreeSet<Vec<String>> {
    let nl = netlist::build(p);
    let of = |n: &netlist::Net| {
        let pins = n.pins.iter().map(|q| format!("{}.{}", q.refdes, q.pin));
        let mut v: Vec<String> = pins.chain(n.label_ids.iter().cloned()).collect();
        v.sort();
        v
    };
    nl.nets.values().map(of).collect()
}

/// Every wire is horizontal or vertical and runs over no symbol.
fn neat(p: &Project) {
    use eak_engineering::schematic_draw as draw;
    for w in p.schematic.wires.values() {
        assert!(w.a != w.b && (w.a.x == w.b.x || w.a.y == w.b.y), "{w:?}");
        for s in p.schematic.symbols.values() {
            let body = draw::symbol_body(&p.library[&s.component_id].symbol, s);
            let inside = body
                .inflate(-0.05)
                .length_inside(draw::pos(w.a), draw::pos(w.b));
            assert!(inside < 0.1, "{w:?} runs over {}", s.refdes);
        }
    }
}

fn mv(id: &str, x: f64, y: f64) -> C {
    C::MoveSymbol {
        symbol_id: id.into(),
        position: Point::mm(x, y),
    }
}

fn turn(id: &str, rotation: Rotation) -> C {
    C::RotateSymbol {
        symbol_id: id.into(),
        rotation,
    }
}

fn label(e: &mut Engine, symbol: &str, pin: &str, name: &str, kind: LabelKind) {
    let c = C::LabelPin {
        symbol_id: symbol.into(),
        pin: pin.into(),
        name: name.into(),
        kind,
        scope: Default::default(),
        power_style: None,
    };
    ok(e, c);
}

#[test]
fn wires_follow_a_moved_symbol() {
    let (mut e, _, r2, w) = wired();
    label(&mut e, &r2, "2", "VCC", LabelKind::Power);
    let before = together(e.project());
    let project = e.project().clone();
    for to in [(20.0, 30.0), (40.0, 30.0), (0.0, 40.0), (60.0, 0.0)] {
        let r = ok(&mut e, mv(&r2, to.0, to.1));
        assert!(r.warnings.is_empty(), "{to:?} {:?}", r.warnings);
        assert_eq!(together(e.project()), before, "{to:?}");
        neat(e.project());
        if to == (20.0, 30.0) {
            assert!(e.project().schematic.wires.contains_key(&w), "keeps its id");
        }
    }
    for _ in 0..4 {
        assert!(e.undo(e.project().revision, &Actor::human()).accepted);
    }
    assert_eq!(e.project().schematic, project.schematic);
    // A symbol with nothing attached moves alone.
    let lone = place(&mut e, 100.0, 100.0);
    let n = e.project().schematic.wires.len();
    let r = ok(&mut e, mv(&lone, 110.0, 100.0));
    assert!(r.warnings.is_empty() && r.created.is_empty(), "{r:?}");
    assert_eq!(e.project().schematic.wires.len(), n);
}

/// A label on a stub goes along with its pin instead of being wired to the old place.
#[test]
fn a_port_moves_along_with_its_pin() {
    let mut e = Engine::in_memory(Project::new("x"));
    let r = place(&mut e, 50.8, 50.8);
    label(&mut e, &r, "1", "VIN", LabelKind::Net);
    label(&mut e, &r, "2", "GND", LabelKind::Power);
    let shape = |e: &Engine| {
        let sch = &e.project().schematic;
        let at = sch.symbols[&r].position;
        let mut v: Vec<Point> = sch.labels.values().map(|l| l.position.minus(at)).collect();
        v.sort();
        (v, sch.wires.len())
    };
    let (before, nets) = (shape(&e), together(e.project()));
    let moved = ok(&mut e, mv(&r, 101.6, 76.2));
    assert!(moved.created.is_empty(), "{:?}", moved.created);
    assert_eq!(shape(&e), before);
    for rotation in [Rotation::R90, Rotation::R180, Rotation::R270, Rotation::R0] {
        ok(&mut e, turn(&r, rotation));
        assert_eq!(together(e.project()), nets, "{rotation:?}");
        neat(e.project());
    }
}

/// Turning and mirroring keep the nets too; both used to leave the wires behind without a word.
#[test]
fn wires_follow_a_turned_and_a_mirrored_symbol() {
    let mut e = Engine::in_memory(Project::new("x"));
    let r1 = place(&mut e, 50.8, 50.8);
    let r2 = place(&mut e, 76.2, 50.8);
    let r3 = place(&mut e, 101.6, 50.8);
    for (a, b) in [(&r1, &r2), (&r2, &r3)] {
        let c = C::ConnectPins {
            a_symbol: a.clone(),
            a_pin: "2".into(),
            b_symbol: b.clone(),
            b_pin: "1".into(),
        };
        ok(&mut e, c);
    }
    let nets = together(e.project());
    let flip = C::FlipSymbol {
        symbol_id: r2.clone(),
        axis: eak_core::FlipAxis::Horizontal,
    };
    let turns = [Rotation::R90, Rotation::R180, Rotation::R270, Rotation::R0];
    let steps = turns.into_iter().map(|r| turn(&r2, r)).chain([flip]);
    for step in steps {
        let name = format!("{step:?}");
        ok(&mut e, step);
        assert_eq!(together(e.project()), nets, "{name}");
        neat(e.project());
    }
}

/// Pins that touch without a wire get one; two parts that move together keep theirs.
#[test]
fn a_batch_of_moves_is_followed_once() {
    let (mut e, r1, r2, w) = wired();
    let r3 = {
        let at = pin(&e, &r2, "2").plus(Point::mm(5.08, 0.0));
        place(&mut e, at.x as f64 / 1e6, at.y as f64 / 1e6)
    };
    assert!(same_net(&e, (&r2, "2"), (&r3, "1")));
    let nets = together(e.project());
    let old = e.project().schematic.wires[&w].clone();
    let c = C::Batch {
        commands: vec![mv(&r1, 0.0, 50.0), mv(&r2, 20.0, 50.0)],
        label: None,
        reject_if_new: vec![],
    };
    ok(&mut e, c);
    assert_eq!(together(e.project()), nets);
    let new = &e.project().schematic.wires[&w];
    let by = Point::mm(0.0, 50.0);
    assert_eq!((new.a, new.b), (old.a.plus(by), old.b.plus(by)));
    neat(e.project());
}

/// The wire goes around a wall of other pins and may cross their wires, but joins none of them.
#[test]
fn connect_pins_finds_a_way_through_a_full_sheet() {
    let mut e = Engine::in_memory(Project::new("x"));
    let a = place(&mut e, 50.8, 101.6);
    let b = place(&mut e, 127.0, 101.6);
    // Two staggered columns of wired pairs between them.
    for i in 0..9 {
        let y = 50.8 + 12.7 * i as f64;
        let l = place(&mut e, 76.2, y);
        let r = place(&mut e, 101.6, y + 6.35);
        let c = C::ConnectPins {
            a_symbol: l,
            a_pin: "2".into(),
            b_symbol: r,
            b_pin: "1".into(),
        };
        ok(&mut e, c);
    }
    let nets = netlist::build(e.project()).nets.len();
    let c = C::ConnectPins {
        a_symbol: a.clone(),
        a_pin: "1".into(),
        b_symbol: b.clone(),
        b_pin: "2".into(),
    };
    let r = ok(&mut e, c.clone());
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(same_net(&e, (&a, "1"), (&b, "2")));
    assert_eq!(netlist::build(e.project()).nets.len(), nets - 1);
    neat(e.project());
    // Once more: they are joined already.
    let again = run(&mut e, c.clone()).error;
    assert!(
        matches!(&again, Some(CommandError::NothingTo(m)) if m.contains("already")),
        "{again:?}"
    );
    // In a batch it does not stop the other steps.
    let name = C::SetProjectName { name: "y".into() };
    let batch = C::Batch {
        commands: vec![c, name],
        label: None,
        reject_if_new: vec![],
    };
    let r = ok(&mut e, batch);
    assert!(r.warnings[0].contains("already"), "{:?}", r.warnings);
}

/// A pin with pins of other nets on all sides: the refusal names the tools that help.
#[test]
fn connect_pins_refuses_only_a_pin_that_is_shut_in() {
    let mut e = Engine::in_memory(Project::new("x"));
    let a = place(&mut e, 50.8, 50.8);
    let b = place(&mut e, 101.6, 50.8);
    let at = pin(&e, &a, "2");
    // A wire of another net ends 1 mm from the pin on each side.
    for (x, y) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)] {
        let c = C::AddWire {
            sheet_id: None,
            a: at.plus(Point::mm(x, y)),
            b: at.plus(Point::mm(x + y, y - x)),
        };
        ok(&mut e, c);
    }
    let c = C::ConnectPins {
        a_symbol: a,
        a_pin: "2".into(),
        b_symbol: b,
        b_pin: "1".into(),
    };
    let r = run(&mut e, c);
    match r.error {
        Some(CommandError::Precondition(m)) => {
            assert!(m.contains("MoveSymbol") && m.contains("LabelPin"), "{m}")
        }
        other => panic!("{other:?} {:?}", r.warnings),
    }
}

/// Flip (ADR-0016): every pin mirrors about the sheet axis through the symbol origin, two
/// flips restore the original, a flip is one undo step, and unmirrored projects keep their
/// on-disk form (no `mirror` key).
#[test]
fn flip_symbol_mirrors_pins_about_the_origin_and_round_trips() {
    use eak_core::FlipAxis;
    let mut e = Engine::in_memory(Project::new("x"));
    let r = place(&mut e, 10.0, 20.0);
    let o = e.project().schematic.symbols[&r].position;
    let mirror_x = |p: Point| Point::new(2 * o.x - p.x, p.y);
    let mirror_y = |p: Point| Point::new(p.x, 2 * o.y - p.y);
    let json = serde_json::to_string(e.project()).unwrap();
    assert!(
        !json.contains("\"mirror\""),
        "unmirrored symbols must not gain a key"
    );
    for rot in ["R0", "R90", "R180", "R270"] {
        let rotation = serde_json::from_value(serde_json::json!(rot)).unwrap();
        if e.project().schematic.symbols[&r].rotation != rotation {
            ok(
                &mut e,
                C::RotateSymbol {
                    symbol_id: r.clone(),
                    rotation,
                },
            );
        }
        for (axis, f) in [
            (FlipAxis::Horizontal, &mirror_x as &dyn Fn(Point) -> Point),
            (FlipAxis::Vertical, &mirror_y),
        ] {
            let (p1, p2) = (pin(&e, &r, "1"), pin(&e, &r, "2"));
            ok(
                &mut e,
                C::FlipSymbol {
                    symbol_id: r.clone(),
                    axis,
                },
            );
            assert_eq!(
                (pin(&e, &r, "1"), pin(&e, &r, "2")),
                (f(p1), f(p2)),
                "{rot} {axis:?}"
            );
            assert!(e.project().schematic.symbols[&r].mirror);
            let back = serde_json::to_string(e.project()).unwrap();
            let loaded: Project = serde_json::from_str(&back).unwrap();
            assert_eq!(&loaded, e.project(), "mirror survives a save/load");
            ok(
                &mut e,
                C::FlipSymbol {
                    symbol_id: r.clone(),
                    axis,
                },
            );
            assert_eq!(
                (pin(&e, &r, "1"), pin(&e, &r, "2")),
                (p1, p2),
                "{rot} {axis:?} twice"
            );
            assert!(!e.project().schematic.symbols[&r].mirror);
        }
    }
    let before = e.project().clone();
    ok(
        &mut e,
        C::FlipSymbol {
            symbol_id: r.clone(),
            axis: FlipAxis::Horizontal,
        },
    );
    assert!(e.undo(e.project().revision, &Actor::human()).accepted);
    let mut expect = before;
    expect.revision = e.project().revision;
    assert_eq!(e.project(), &expect);
    let missing = run(
        &mut e,
        C::FlipSymbol {
            symbol_id: "nope".into(),
            axis: FlipAxis::Vertical,
        },
    );
    assert!(!missing.accepted);
}

/// Regression (inventory F7): `SetNoConnect` used to add a second marker on every click, and no
/// command removed one. A pin now carries at most one marker; `DeleteNoConnect` removes it as
/// one undo step (ADR-0038).
#[test]
fn no_connect_is_never_duplicated_and_can_be_deleted() {
    let mut e = Engine::in_memory(Project::new("x"));
    let r1 = place(&mut e, 0.0, 0.0);
    let mark = || C::SetNoConnect {
        symbol_id: r1.clone(),
        pin: "1".into(),
    };
    let nc = ok(&mut e, mark()).created[0].clone();
    let rev = e.project().revision;
    let again = run(&mut e, mark());
    assert!(!again.accepted);
    assert!(
        matches!(again.error, Some(CommandError::NothingTo(_))),
        "{:?}",
        again.error
    );
    assert_eq!(
        e.project().revision,
        rev,
        "a refused command leaves no revision"
    );
    assert_eq!(e.project().schematic.no_connects.len(), 1);

    ok(
        &mut e,
        C::DeleteNoConnect {
            no_connect_id: nc.clone(),
        },
    );
    assert!(e.project().schematic.no_connects.is_empty());
    let missing = run(&mut e, C::DeleteNoConnect { no_connect_id: nc });
    assert!(matches!(missing.error, Some(CommandError::NotFound(_))));
    // Undo restores the marker; after that the pin can be marked again only once.
    assert!(e.undo(e.project().revision, &Actor::human()).accepted);
    assert_eq!(e.project().schematic.no_connects.len(), 1);
}

/// Regression (inventory F3): an L-shaped wire is two `AddWire` legs. Sent as one `Batch` it is
/// one revision and one undo step, and a bad leg leaves the sheet untouched.
#[test]
fn l_shaped_wire_batch_is_one_revision_and_all_or_nothing() {
    let mut e = Engine::in_memory(Project::new("x"));
    let rev = e.project().revision;
    let (a, k, b) = (
        Point::mm(0.0, 0.0),
        Point::mm(10.0, 0.0),
        Point::mm(10.0, 10.0),
    );
    let leg = |a, b| C::AddWire {
        sheet_id: None,
        a,
        b,
    };
    ok(
        &mut e,
        C::Batch {
            commands: vec![leg(a, k), leg(k, b)],
            label: Some("Wire".into()),
            reject_if_new: vec![],
        },
    );
    assert_eq!(e.project().revision, rev + 1);
    assert_eq!(e.project().schematic.wires.len(), 2);
    assert!(e.undo(e.project().revision, &Actor::human()).accepted);
    assert!(e.project().schematic.wires.is_empty());

    let bad = run(
        &mut e,
        C::Batch {
            commands: vec![leg(a, k), leg(k, k)],
            label: None,
            reject_if_new: vec![],
        },
    );
    assert!(!bad.accepted);
    assert!(e.project().schematic.wires.is_empty(), "no partial wire");
}

fn place_part(e: &mut Engine, component: &str, value: &str, x: f64) -> String {
    let place = C::PlaceSymbol {
        sheet_id: None,
        component_id: component.into(),
        position: Point::mm(x, 60.0),
        rotation: Default::default(),
        refdes: None,
        value: Some(value.to_string()).filter(|v| !v.is_empty()),
        mirror: false,
        no_connects: vec![],
    };
    ok(e, place).created[0].clone()
}

/// ADR-0130: a tolerance in the value text becomes a field of its own.
#[test]
fn a_tolerance_is_stored_beside_the_value() {
    let mut e = Engine::in_memory(Project::new("x"));
    let r = place_part(&mut e, "R_0603", "49.9 1%", 60.0);
    let set = |value: &str, tolerance_pct| C::SetSymbolValue {
        symbol_id: r.clone(),
        value: value.into(),
        tolerance_pct,
    };
    let now = |e: &Engine| {
        let s = &e.project().schematic.symbols[&r];
        (s.value.clone(), s.tolerance_pct)
    };
    assert_eq!(now(&e), ("49.9".into(), Some(1.0)));
    ok(&mut e, set("10k 0.1%", None));
    assert_eq!(now(&e), ("10k".into(), Some(0.1)));
    ok(&mut e, set("22k", None));
    assert_eq!(now(&e), ("22k".into(), Some(0.1)), "not stated: kept");
    ok(&mut e, set("22k", Some(5.0)));
    assert_eq!(now(&e), ("22k".into(), Some(5.0)));
    ok(&mut e, set("22k", Some(0.0)));
    assert_eq!(now(&e), ("22k".into(), None));
    assert!(!run(&mut e, set("22k 1%", Some(5.0))).accepted);
    assert!(!run(&mut e, set("22k", Some(-1.0))).accepted);
    let rev = e.project().revision;
    assert!(e.undo(rev, &Actor::human()).accepted);
    assert_eq!(now(&e), ("22k".into(), Some(5.0)));
}

/// ADR-0130: a pin use is checked against what the library says the pin can do.
#[test]
fn a_pin_use_must_be_one_the_pin_can_have() {
    use eak_core::{PinType, PinUse};
    let mut e = Engine::in_memory(Project::new("x"));
    let chip = place_part(&mut e, "ATTINY85_SOIC-8", "", 60.0);
    let amp = place_part(&mut e, "MCP6001_SOT-23-5", "", 120.0);
    let set = |symbol: &str, pin: &str, pin_use| C::SetPinUse {
        symbol_id: symbol.into(),
        pin: pin.into(),
        pin_use,
    };
    let kind = |e: &Engine| {
        let p = e.project();
        let s = &p.schematic.symbols[&chip];
        s.pin_type(p.library[&s.component_id].pin("5").unwrap())
    };
    ok(&mut e, set(&chip, "5", Some(PinUse::Input)));
    assert_eq!(kind(&e), PinType::Input);
    let again = run(&mut e, set(&chip, "5", Some(PinUse::Input)));
    assert!(matches!(again.error, Some(CommandError::NothingTo(_))));
    ok(&mut e, set(&chip, "5", None));
    assert_eq!(kind(&e), PinType::Bidirectional);

    // Pin 3 of the amplifier is an input, pin 1 its output, pin 5 its supply.
    for (pin, used) in [
        ("3", PinUse::Output),
        ("1", PinUse::Input),
        ("5", PinUse::Input),
    ] {
        let r = run(&mut e, set(&amp, pin, Some(used)));
        let Some(CommandError::Invalid(why)) = r.error else {
            panic!("pin {pin} as {used:?} must be refused");
        };
        assert!(why.contains("in the library"), "{why}");
    }
    let missing = run(&mut e, set(&chip, "99", Some(PinUse::Input)));
    assert!(matches!(missing.error, Some(CommandError::NotFound(_))));
}

/// ADR-0130: only a person declares the output of a converter, and only a possible one.
#[test]
fn a_converter_output_is_a_persons_declaration() {
    let mut e = Engine::in_memory(Project::new("x"));
    let u = place_part(&mut e, "LMR33630_HSOIC-8", "", 60.0);
    let l = place_part(&mut e, "L_SRP1038A", "", 120.0);
    for (symbol, pin, net) in [
        (&u, "2", "VIN"),
        (&u, "8", "SW"),
        (&u, "1", "GND"),
        (&l, "1", "SW"),
        (&l, "2", "VOUT"),
    ] {
        ok(
            &mut e,
            C::LabelPin {
                symbol_id: symbol.clone(),
                pin: pin.into(),
                name: net.into(),
                kind: LabelKind::Net,
                scope: Default::default(),
                power_style: None,
            },
        );
    }
    let set = |net: &str| C::SetConverterOutput {
        symbol_id: u.clone(),
        net: Some(net.into()),
    };
    let by_agent = |e: &mut Engine, command: C| {
        e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::agent("a"),
            command,
            approval: Some(Approval {
                approved_by: "harness".into(),
                max_class: OperationClass::Destructive,
                note: String::new(),
            }),
        })
    };
    let batch = C::Batch {
        commands: vec![set("VOUT")],
        label: None,
        reject_if_new: vec![],
    };
    for command in [set("VOUT"), batch] {
        let r = by_agent(&mut e, command);
        let why = r.error.expect("refused").to_string();
        assert!(why.contains("eak converter-output U1 VOUT"), "{why}");
    }
    for (net, why) in [
        ("GND", "ground"),
        ("VIN", "input"),
        ("SW", "switch node"),
        ("NONE", "no such net"),
    ] {
        let r = run(&mut e, set(net));
        let said = r.error.expect("refused").to_string();
        assert!(said.contains(why), "{net}: {said}");
    }
    ok(&mut e, set("VOUT"));
    let s = &e.project().schematic.symbols[&u];
    assert_eq!(s.converter_output.as_deref(), Some("VOUT"));
}
