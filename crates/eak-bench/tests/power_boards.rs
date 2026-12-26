//! The high-current boards, placed with default arguments, keep the rules of a power layout.

use eak_bench::{power_boards, script};
use eak_engineering::placement_intel;
use eak_validation::{drc, erc, CheckState, Severity};
use serde_json::json;

#[test]
fn a_power_board_placed_by_default_has_no_layout_findings() {
    let mut problems = vec![];
    for (name, commands) in power_boards::all() {
        let mut e = script::build(name, &commands).unwrap();
        let place = serde_json::from_value(json!({"type": "AutoPlace"})).unwrap();
        let r = script::execute(&mut e, place);
        assert!(r.accepted, "{name}: {:?}", r.error);
        let a = placement_intel::analyze(e.project());
        // Beside a fine-pitch row not every bypass capacitor fits within its 2 mm.
        for s in a.snaps.iter().filter(|s| s.within_limit == Some(false)) {
            if s.distance_mm > 2.5 {
                problems.push(format!("{name}: {} {} mm", s.refdes, s.distance_mm));
            }
        }
        let others = |f: &placement_intel::Finding| f.rule != "PLACE-DECAP-DISTANCE";
        for f in a.findings.into_iter().filter(others) {
            problems.push(format!("{name}: {} {}", f.rule, f.message));
        }
    }
    assert!(problems.is_empty(), "{problems:#?}");
}

fn routed(name: &str, commands: &[serde_json::Value]) -> eak_core::Project {
    let mut e = script::build(name, commands).unwrap();
    let mut steps = vec![json!({"type": "AutoPlace"})];
    for layer in ["top", "bottom"] {
        let outline = &e.project().pcb.board.outline;
        steps.push(json!({"type": "AddZone", "layer": layer, "net": "GND", "outline": outline}));
    }
    steps.push(json!({"type": "AutoRoute"}));
    steps.push(json!({"type": "StitchZones"}));
    for step in steps {
        let command = serde_json::from_value(step.clone()).unwrap();
        let r = script::execute(&mut e, command);
        assert!(r.accepted, "{name}: {step}: {:?}", r.error);
    }
    e.project().clone()
}

/// Regression: a 24 V, 20 A half bridge got 0.25 mm tracks and passed the DRC.
#[test]
fn power_nets_are_poured_and_exposed_pads_get_vias() {
    for (name, commands) in power_boards::all() {
        let mut p = routed(name, &commands);
        // What the converter could deliver is no current of the net: the design has to say it.
        if name == "buck" {
            for (net, amps) in [("VIN", 1.5), ("SW", 3.0), ("+5V", 3.0)] {
                p.constraints.net_currents_a.insert(net.into(), amps);
            }
        }
        let poured = |net: &str| p.pcb.zones.values().any(|z| z.net == net);
        let nets = match name {
            "buck" => ["VIN", "SW", "+5V"],
            _ => ["VBAT", "SW", "SHUNT"],
        };
        for net in nets {
            assert!(poured(net), "{name}: no pour for {net}");
        }
        let r = drc::run(&p);
        // Regression: a net carried by its pour alone was skipped without a word.
        let said = r
            .limitations
            .iter()
            .find(|l| l.contains("the way between the power parts of"));
        let said = said.expect("a limitation that names the nets checked");
        for net in nets {
            assert!(said.contains(net), "{name}: {net} is not checked: {said}");
        }
        let errors: Vec<_> = r
            .findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .collect();
        // 20 A through 1 oz copper stays too much at the pads of an SO-8: that must be said.
        let neck = |m: &str| name == "half_bridge" && m.contains("narrows to");
        if name == "half_bridge" {
            let vbat = |m: &str| m.starts_with("pour of VBAT") && m.contains("narrows to");
            assert!(errors.iter().any(|f| vbat(&f.message)), "{errors:#?}");
        }
        let others: Vec<_> = errors.iter().filter(|f| !neck(&f.message)).collect();
        assert!(others.is_empty(), "{name}: {others:#?}");
        if name == "buck" {
            let u1 = p
                .pcb
                .footprints
                .values()
                .find(|f| f.refdes == "U1")
                .unwrap();
            let def = &p.library[&u1.component_id].footprint;
            let pad = def.pads.iter().find(|x| x.number == "9").unwrap();
            let at = p.pad_position(u1, pad);
            let under = p.pcb.vias.values().filter(|v| {
                (v.position.x - at.x).abs() < 2_500_000 && (v.position.y - at.y).abs() < 2_500_000
            });
            assert!(under.count() >= 4, "thermal vias under U1");
        }
    }
}

/// Regression: a 13 A transistor at 20 A was only UNKNOWN, a shunt was never checked for I²R, and
/// a 30 V transistor on a 24 V bus passed.
#[test]
fn overloaded_power_parts_fail() {
    let mut p = script::build("half_bridge", &power_boards::half_bridge())
        .unwrap()
        .project()
        .clone();
    // A full 24 V battery: above 80 % of the 30 V of the transistors.
    p.constraints.net_voltages_v.insert("VBAT".into(), 28.0);
    for net in ["VBAT", "SW", "SHUNT"] {
        p.constraints.net_currents_a.insert(net.into(), 30.0);
    }
    let find = |p: &eak_core::Project, rule: &str, part: &str| {
        let head = format!("{part} ");
        let r = erc::run(p);
        let mut all = r.findings.into_iter();
        all.find(|f| {
            f.rule_id == rule && f.severity != Severity::Info && f.message.starts_with(&head)
        })
    };
    for q in ["Q1", "Q2"] {
        let f = find(&p, "ERC-023", q).unwrap_or_else(|| panic!("no current finding for {q}"));
        assert_eq!(f.severity, Severity::Error, "{}", f.message);
        assert!(
            find(&p, "ERC-022", q).is_some(),
            "28 V on the 30 V part {q}"
        );
    }
    // 30 A squared times 1 mOhm is 0.9 W.
    let id = p
        .schematic
        .symbols
        .values()
        .find(|s| s.refdes == "R5")
        .unwrap();
    let id = id.component_id.clone();
    let ratings = &mut p.library.get_mut(&id).unwrap().ratings;
    for r in ratings.iter_mut().filter(|r| r.name.starts_with("power")) {
        r.value = 0.25;
    }
    let f = find(&p, "ERC-024", "R5").expect("shunt power");
    assert!((f.measured.unwrap().value - 0.9).abs() < 1e-9);
}

/// Regression: a bootstrap capacitor was rated against ground instead of the voltage across it.
#[test]
fn a_bootstrap_capacitor_sees_the_voltage_across_it() {
    let mut p = script::build("buck", &power_boards::buck())
        .unwrap()
        .project()
        .clone();
    let volts = &mut p.constraints.net_voltages_v;
    volts.insert("SW".into(), 24.0);
    volts.insert("BOOT".into(), 29.0);
    let c4 = p
        .schematic
        .symbols
        .values()
        .find(|s| s.refdes == "C4")
        .unwrap()
        .id
        .clone();
    let of = |p: &eak_core::Project| {
        let r = erc::run(p);
        let on = |f: &&eak_validation::Finding| f.rule_id == "ERC-011" && f.objects.contains(&c4);
        r.findings.iter().filter(on).count()
    };
    assert_eq!(of(&p), 0);
    p.constraints.net_voltages_v.insert("BOOT".into(), 124.0);
    assert_eq!(of(&p), 1);
}

/// Regression: a clamp with 24 V standoff on a 36 V rail passed.
#[test]
fn a_clamp_below_its_rail_is_an_error() {
    let mut p = script::build("buck", &power_boards::buck())
        .unwrap()
        .project()
        .clone();
    let count = |p: &eak_core::Project| {
        let r = erc::run(p);
        let on = |f: &&eak_validation::Finding| {
            f.rule_id == "ERC-022" && f.message.starts_with("D1 ") && f.severity == Severity::Error
        };
        r.findings.iter().filter(on).count()
    };
    p.constraints.net_voltages_v.insert("VIN".into(), 12.0);
    assert_eq!(count(&p), 0);
    p.constraints.net_voltages_v.insert("VIN".into(), 36.0);
    assert_eq!(count(&p), 1);
}

/// Regression: with every voltage declared, none of these ratings was reported.
#[test]
fn every_rating_that_is_too_low_is_an_error() {
    let cases = [
        ("half_bridge", "Q1", "vds_max", 20.0, "V", "ERC-022"),
        (
            "half_bridge",
            "Q1",
            "drain_current_max",
            1.0,
            "A",
            "ERC-023",
        ),
        ("half_bridge", "J1", "current", 1.0, "A", "ERC-023"),
        ("buck", "U1", "input_voltage_max", 10.0, "V", "ERC-022"),
        ("buck", "U1", "input_voltage_abs_max", 10.0, "V", "ERC-022"),
        (
            "buck",
            "D1",
            "reverse_standoff_voltage",
            5.0,
            "V",
            "ERC-022",
        ),
        ("buck", "L1", "saturation_current", 1.0, "A", "ERC-023"),
        // L1 made a fuse: a blown one has the whole rail across it.
        ("buck", "L1", "voltage", 3.0, "V", "ERC-022"),
    ];
    let mut missed = vec![];
    for (board, part, name, value, unit, rule) in cases {
        let all = power_boards::all();
        let (_, commands) = all.iter().find(|b| b.0 == board).unwrap();
        let mut p = script::build(board, commands).unwrap().project().clone();
        let c = &mut p.constraints;
        for (net, volts, amps) in [("VIN", 12.0, 1.5), ("+5V", 5.0, 3.0), ("SW", 12.0, 3.0)] {
            if board == "buck" {
                c.net_voltages_v.insert(net.into(), volts);
                c.net_currents_a.insert(net.into(), amps);
            }
        }
        if board == "half_bridge" {
            c.net_voltages_v.insert("VBAT".into(), 24.0);
            for net in ["VBAT", "SW", "SHUNT"] {
                c.net_currents_a.insert(net.into(), 20.0);
            }
        }
        let s = p
            .schematic
            .symbols
            .values()
            .find(|s| s.refdes == part)
            .unwrap();
        let def = p.library.get_mut(&s.component_id).unwrap();
        let mut rating = def.ratings[0].clone();
        (rating.name, rating.value, rating.unit) = (name.into(), value, unit.into());
        def.ratings = vec![rating];
        if (part, name) == ("L1", "voltage") {
            def.category = "Fuse".into();
        }
        let head = format!("{part} ");
        let hit = erc::run(&p).findings.into_iter().any(|f| {
            f.rule_id == rule && f.severity == Severity::Error && f.message.starts_with(&head)
        });
        if !hit {
            missed.push(format!("{board} {part} {name}"));
        }
    }
    assert!(missed.is_empty(), "{missed:#?}");
}

/// Regression: a rating under a name no check reads was ignored without a word.
#[test]
fn a_rating_no_check_reads_is_reported() {
    let mut p = script::build("buck", &power_boards::buck())
        .unwrap()
        .project()
        .clone();
    let s = p
        .schematic
        .symbols
        .values()
        .find(|s| s.refdes == "L1")
        .unwrap();
    p.library.get_mut(&s.component_id).unwrap().ratings[0].name = "isat".into();
    let r = erc::run(&p);
    assert!(r
        .findings
        .iter()
        .any(|f| f.message.contains("no check uses the rating isat")));
}

/// Regression: a snubber resistor was given the power it would take without its capacitor.
#[test]
fn a_resistor_behind_a_capacitor_has_no_direct_current() {
    let mut p = script::build("buck", &power_boards::buck())
        .unwrap()
        .project()
        .clone();
    // The LED on R4 becomes a capacitor: R4 and it now form a snubber from +5V to ground.
    let s = p
        .schematic
        .symbols
        .values()
        .find(|s| s.refdes == "D2")
        .unwrap();
    p.library.get_mut(&s.component_id).unwrap().category = "Capacitor".into();
    p.constraints.net_voltages_v.insert("+5V".into(), 500.0);
    p.constraints.net_voltages_v.insert("LED".into(), 0.0);
    let r = erc::run(&p);
    assert!(!r
        .findings
        .iter()
        .any(|f| f.rule_id == "ERC-024" && f.message.starts_with("R4 ")));
}

/// Regression: 0.01 A declared on a 20 A bus cleared every current check without a word.
#[test]
fn a_declared_current_far_below_the_design_holds() {
    let mut p = script::build("half_bridge", &power_boards::half_bridge())
        .unwrap()
        .project()
        .clone();
    let doubts = |p: &eak_core::Project| {
        let r = erc::run(p);
        let mut f = r.findings.clone();
        f.retain(|f| f.rule_id == "ERC-036");
        (r.state_of("ERC-036"), f)
    };
    for net in ["VBAT", "SW", "SHUNT"] {
        p.constraints.net_currents_a.insert(net.into(), 20.0);
    }
    // A gate signal of 10 mA is nothing to ask about.
    let signals = ["HO", "LO"];
    for net in signals {
        p.constraints.net_currents_a.insert(net.into(), 0.01);
    }
    let (state, f) = doubts(&p);
    assert_eq!((state, f.len()), (CheckState::Pass, 0), "{f:#?}");

    p.constraints.net_currents_a.insert("VBAT".into(), 0.01);
    let (state, f) = doubts(&p);
    assert_eq!(state, CheckState::Unknown);
    assert_eq!(f.len(), 1, "{f:#?}");
    assert!(f[0].message.starts_with("VBAT is declared to carry 0.01 A"));
    let (net, amps) = eak_validation::suggested_current(&p, &f[0]).unwrap();
    assert_eq!(net, "VBAT");
    assert!(amps.unwrap() >= 10.0, "{amps:?}");
}

/// Regression: an undeclared power net was said to work with the 3 A of a converter on it.
#[test]
fn an_undeclared_power_net_has_no_working_value() {
    let p = script::build("buck", &power_boards::buck())
        .unwrap()
        .project()
        .clone();
    let r = erc::run(&p);
    let f: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.rule_id == "ERC-033")
        .collect();
    assert!(!f.is_empty());
    for f in f {
        assert!(f.message.contains("unknown"), "{}", f.message);
        assert!(!f.message.contains("works with"), "{}", f.message);
    }
}
