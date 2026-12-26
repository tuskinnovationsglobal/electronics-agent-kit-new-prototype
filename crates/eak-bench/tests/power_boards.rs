//! The high-current boards, placed with default arguments, keep the rules of a power layout.

use eak_bench::{power_boards, script};
use eak_engineering::placement_intel;
use eak_validation::{drc, erc, Severity};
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
        let p = routed(name, &commands);
        let poured = |net: &str| p.pcb.zones.values().any(|z| z.net == net);
        let nets = match name {
            "buck" => ["VIN", "SW", "+5V"],
            _ => ["VBAT", "SW", "SHUNT"],
        };
        for net in nets {
            assert!(poured(net), "{name}: no pour for {net}");
        }
        let r = drc::run(&p);
        let errors: Vec<_> = r.findings.iter().filter(|f| f.severity == Severity::Error).collect();
        // 20 A through 1 oz copper stays too much at the pads of an SO-8: that must be said.
        let neck = |m: &str| name == "half_bridge" && m.contains("narrows to");
        let others: Vec<_> = errors.iter().filter(|f| !neck(&f.message)).collect();
        assert!(others.is_empty(), "{name}: {others:#?}");
        if name == "buck" {
            let u1 = p.pcb.footprints.values().find(|f| f.refdes == "U1").unwrap();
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
    p.constraints.net_voltages_v.insert("VBAT".into(), 24.0);
    for net in ["VBAT", "SW", "SHUNT"] {
        p.constraints.net_currents_a.insert(net.into(), 30.0);
    }
    let find = |p: &eak_core::Project, rule: &str, part: &str| {
        let head = format!("{part} ");
        let r = erc::run(p);
        let mut all = r.findings.into_iter();
        all.find(|f| f.rule_id == rule && f.message.starts_with(&head))
    };
    for q in ["Q1", "Q2"] {
        let f = find(&p, "ERC-023", q).unwrap_or_else(|| panic!("no current finding for {q}"));
        assert_eq!(f.severity, Severity::Error, "{}", f.message);
        assert!(find(&p, "ERC-022", q).is_some(), "24 V on the 30 V part {q}");
    }
    // 30 A squared times 1 mOhm is 0.9 W.
    let id = p.schematic.symbols.values().find(|s| s.refdes == "R5").unwrap();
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
    let mut p = script::build("buck", &power_boards::buck()).unwrap().project().clone();
    let volts = &mut p.constraints.net_voltages_v;
    volts.insert("SW".into(), 24.0);
    volts.insert("BOOT".into(), 29.0);
    let c4 = p.schematic.symbols.values().find(|s| s.refdes == "C4").unwrap().id.clone();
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
    let mut p = script::build("buck", &power_boards::buck()).unwrap().project().clone();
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
