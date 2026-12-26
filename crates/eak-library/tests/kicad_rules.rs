//! The rule files of the KiCad export carry the numbers EAK's own DRC uses.

use eak_core::builtin;
use eak_core::geom::{Nm, Point, Rotation};
use eak_core::{
    Constraints, CopperLayer, DiffPairRule, FootprintInstance, NetClass, NetPairRule, ObjectClass,
    Project, Side, Track,
};
use eak_engineering::clearance::{between, required};
use eak_engineering::silk;
use eak_library::kicad_project::export_kicad_pcb;
use eak_library::kicad_rules::{export_kicad_dru, export_kicad_pro};
use serde_json::{json, Value};
use std::collections::BTreeMap;

fn class(name: &str, clearance: Nm, nets: &[&str]) -> NetClass {
    NetClass {
        name: name.into(),
        track_width: 300_000,
        clearance,
        via_drill: 300_000,
        via_diameter: 700_000,
        nets: nets.iter().map(|n| n.to_string()).collect(),
        target_z0_ohm: None,
    }
}

fn usb_pair() -> DiffPairRule {
    DiffPairRule {
        positive: "USB_DP".into(),
        negative: "USB_DM".into(),
        width: Some(250_000),
        gap: Some(150_000),
        target_zdiff_ohm: None,
        zdiff_tolerance_pct: None,
        max_skew: None,
    }
}

fn project(constraints: Constraints) -> Project {
    let mut p = Project::new("rules");
    p.constraints = constraints;
    p
}

/// (name, layer, condition, constraint, minimum in mm) of every rule in the file.
fn rules(text: &str) -> Vec<[String; 5]> {
    let mut lines = text.lines();
    assert_eq!(lines.next(), Some("(version 1)"));
    let rest: String = lines.map(|l| format!("{l}\n")).collect();
    let part = |r: &str, head: &str, end: &str| {
        let after = r.split_once(head).map(|(_, x)| x);
        let value = after.and_then(|x| x.split_once(end));
        value.map_or(String::new(), |(x, _)| x.to_string())
    };
    let mut out = vec![];
    for r in rest.split("(rule ").skip(1) {
        let (name, layer) = (part(r, "\"", "\""), part(r, "(layer ", ")"));
        let condition = part(r, "(condition \"", "\")");
        let (what, min) = (part(r, "(constraint ", " "), part(r, "(min ", "mm)"));
        out.push([name, layer, condition, what, min]);
    }
    out
}

#[test]
fn the_project_file_has_the_board_minimums_and_net_classes() {
    let mut c = Constraints::default();
    c.net_classes.extend([
        class("USB", 200_000, &["USB_DP", "USB_DM"]),
        class("Power", 300_000, &["+5V", "USB_DP"]),
        class("Default", 900_000, &["X"]),
    ]);
    c.diff_pairs.push(usb_pair());
    let e = export_kicad_pro(&project(c), "node");
    let v: Value = serde_json::from_str(&e.text).unwrap();
    assert_eq!(v["meta"]["filename"], "node.kicad_pro");
    let want = json!({
        "min_clearance": 0.15,
        "min_copper_edge_clearance": 0.3,
        "min_hole_clearance": 0.15,
        "min_hole_to_hole": 0.5,
        "min_text_height": 0.8,
        "min_through_hole_diameter": 0.3,
        "min_track_width": 0.15,
        "min_via_annular_width": 0.13,
        "min_via_diameter": 0.56,
    });
    assert_eq!(v["board"]["design_settings"]["rules"], want);
    let classes = v["net_settings"]["classes"].as_array().unwrap();
    let names: Vec<&Value> = classes.iter().map(|c| &c["name"]).collect();
    assert_eq!(names, ["Default", "USB", "Power"]);
    assert_eq!(classes[0]["clearance"], 0.2);
    let usb = json!({
        "name": "USB",
        "clearance": 0.2,
        "track_width": 0.3,
        "via_diameter": 0.7,
        "via_drill": 0.3,
        "diff_pair_gap": 0.15,
        "diff_pair_width": 0.25,
    });
    assert_eq!(classes[1], usb);
    // A net listed twice belongs to the first class, as in EAK.
    let patterns = json!([
        {"netclass": "USB", "pattern": "USB_DP"},
        {"netclass": "USB", "pattern": "USB_DM"},
        {"netclass": "Power", "pattern": "+5V"},
    ]);
    assert_eq!(v["net_settings"]["netclass_patterns"], patterns);
    assert_eq!(e.losses.len(), 1, "{:?}", e.losses);
}

/// Regression (rc.9): KiCad judged the USB pair by 0.2 mm, EAK by its gap of 0.15 mm.
#[test]
fn a_declared_pair_may_run_at_its_gap() {
    let mut c = Constraints::default();
    c.diff_pairs.push(usb_pair());
    let e = export_kicad_dru(&project(c));
    let got = rules(&e.text);
    let pair = [
        "differential pair USB_DP and USB_DM",
        "",
        "A.NetName == 'USB_DP' && B.NetName == 'USB_DM'",
        "clearance",
        "0.15",
    ];
    assert_eq!(got[0], pair);
    // The class clearance stays with the net classes: nothing else is about copper.
    assert_eq!(got.len(), 2, "{}", e.text);
    assert_eq!(got[1][3], "silk_clearance");
    assert!(e.losses.is_empty(), "{:?}", e.losses);
}

/// The last matching rule counts, so it must be the largest that applies, except for the pair.
#[test]
fn the_last_matching_rule_is_the_one_eak_applies() {
    let mut c = Constraints::default();
    c.net_classes.push(class("HV", 400_000, &["HV"]));
    c.diff_pairs.push(usb_pair());
    c.clearance_matrix.push(eak_core::ClearanceCell {
        a: ObjectClass::Track,
        b: ObjectClass::Via,
        clearance: 250_000,
    });
    c.net_pair_rules.push(NetPairRule {
        net_a: "A".into(),
        net_b: "B".into(),
        clearance: 350_000,
    });
    let got = rules(&export_kicad_dru(&project(c.clone())).text);
    // Evaluates the few conditions the file uses, in both orders of the objects.
    let one = |cond: &str, a: (&str, &str), b: (&str, &str)| {
        cond.split(" && ").filter(|t| !t.is_empty()).all(|t| {
            let value = t.split('\'').nth(1).unwrap();
            let (net, kind) = if t.contains("A.") { a } else { b };
            if t.contains("hasNetclass") {
                (net == "HV" && value == "HV") != t.starts_with('!')
            } else if t.contains("NetName") {
                net == value
            } else {
                kind == value
            }
        })
    };
    let kicad = |a: (&str, &str), b: (&str, &str)| {
        let mut hits = got.iter().filter(|r| r[3] == "clearance");
        let hit = hits.rfind(|r| one(&r[2], a, b) || one(&r[2], b, a));
        (hit.unwrap()[4].parse::<f64>().unwrap() * 1e6).round()
    };
    let nets = ["A", "B", "HV", "USB_DP", "USB_DM", "OTHER"];
    let kinds = [("Track", ObjectClass::Track), ("Via", ObjectClass::Via)];
    for a in nets {
        for b in nets.into_iter().filter(|b| *b != a) {
            for (ka, ca) in kinds {
                for (kb, cb) in kinds {
                    let want = between(&c, (a, ca), (b, cb), CopperLayer::Top);
                    assert_eq!(kicad((a, ka), (b, kb)), want, "{a} {ka} to {b} {kb}");
                }
            }
        }
    }
}

#[test]
fn a_voltage_rule_holds_per_layer_kind() {
    let mut c = Constraints::default();
    c.net_voltages_v.insert("HV".into(), 300.0);
    let mut p = project(c);
    for (id, net) in [("t1", "HV"), ("t2", "GND"), ("t3", "SIG")] {
        let track = Track {
            id: id.into(),
            layer: CopperLayer::Top,
            width: 250_000,
            a: Point::mm(0.0, 0.0),
            b: Point::mm(1.0, 0.0),
            net: net.into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(id.into(), track);
    }
    let got = rules(&export_kicad_dru(&p).text);
    for (kind, layer) in [
        ("outer", CopperLayer::Top),
        ("inner", CopperLayer::Inner(1)),
    ] {
        let hit = got.iter().find(|r| r[1] == kind).unwrap();
        assert_eq!(hit[2], "A.NetName == 'GND' && B.NetName == 'HV'");
        let min = hit[4].parse::<f64>().unwrap() * 1e6;
        let want = required(&p.constraints, "GND", "HV", layer).ceil();
        assert_eq!(min.round(), want);
    }
    assert!(got.iter().all(|r| !r[2].contains("SIG")));
}

#[test]
fn a_name_that_would_break_the_rule_file_is_a_loss() {
    let mut c = Constraints::default();
    let mut pair = usb_pair();
    pair.positive = "D'P".into();
    c.diff_pairs.push(pair);
    let e = export_kicad_dru(&project(c));
    assert!(!e.text.contains("D'P"), "{}", e.text);
    assert_eq!(e.losses, ["1 rules of nets KiCad cannot name not written"]);
}

/// The outline of a part is on the silk of its own side, in the footprint's frame, and cut where
/// the legend is cut.
#[test]
fn part_outlines_are_written_as_the_legend_prints_them() {
    let mut p = Project::new("silk");
    let part = builtin::get("CONN_1x02_P2.54").unwrap();
    let id = part.id.clone();
    p.library.insert(id.clone(), part);
    for (refdes, x, side) in [("J1", 0.0, Side::Top), ("J2", 20.0, Side::Bottom)] {
        let fp = FootprintInstance {
            id: refdes.into(),
            symbol_id: refdes.into(),
            component_id: id.clone(),
            refdes: refdes.into(),
            position: Point::mm(x, 0.0),
            rotation: Rotation::R90,
            side,
            pad_nets: BTreeMap::new(),
            locked: false,
        };
        p.pcb.footprints.insert(refdes.into(), fp);
    }
    let e = export_kicad_pcb(&p);
    let half = &p.library[&id].footprint;
    let (w, h) = (half.courtyard_half_w, half.courtyard_half_h);
    for (side, layer) in [(Side::Top, "F.SilkS"), (Side::Bottom, "B.SilkS")] {
        let tag = format!("(layer \"{layer}\")");
        let drawn = e.text.lines().filter(|l| l.contains("(fp_line "));
        let drawn: Vec<&str> = drawn.filter(|l| l.contains(&tag)).collect();
        let printed = silk::printed_outlines(&p, side);
        assert!(!printed.is_empty());
        assert_eq!(drawn.len(), printed.len());
        for line in drawn {
            let start = line.split("(start ").nth(1).unwrap();
            let start = start.split(')').next().unwrap();
            let mut xy = start.split(' ').map(|v| v.parse::<f64>().unwrap() * 1e6);
            let (x, y) = (xy.next().unwrap(), xy.next().unwrap());
            // On an edge of the unturned courtyard, whatever the part's rotation.
            let on_side = (x.abs() - w as f64).abs() < 1.0 && y.abs() < h as f64 + 1.0;
            let on_end = (y.abs() - h as f64).abs() < 1.0 && x.abs() < w as f64 + 1.0;
            assert!(on_side || on_end, "{line}");
        }
    }
    assert!(!e.losses.iter().any(|l| l.contains("silkscreen")));
}
