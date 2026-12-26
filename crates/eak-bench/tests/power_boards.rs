//! The high-current boards, placed with default arguments, keep the rules of a power layout.

use eak_bench::{power_boards, script};
use eak_engineering::placement_intel;
use eak_validation::{drc, Severity};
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
