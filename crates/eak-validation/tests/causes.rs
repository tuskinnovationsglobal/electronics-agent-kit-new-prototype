//! Causes, filters and size of a report (ADR-0128), on made-up boards that reproduce each family.

use eak_core::geom::mm;
use eak_core::{
    CopperLayer, FootprintInstance, PinCurrent, PinFlow, Point, Project, Rotation, Side, Track,
    Zone,
};
use eak_validation::digest::{self, Query};
use eak_validation::report::finding_id;
use eak_validation::{drc, gates, Cause, Finding, FixKind, Report, Severity, Trace};
use serde_json::json;
use std::collections::BTreeSet;
use std::io::Write;

fn board(w: f64, h: f64) -> Project {
    let mut p = Project::new("causes");
    p.pcb.board.outline = vec![
        Point::mm(0.0, 0.0),
        Point::mm(w, 0.0),
        Point::mm(w, h),
        Point::mm(0.0, h),
    ];
    p
}

fn part(p: &mut Project, id: &str, component: &str, x: f64, y: f64, nets: [&str; 2]) {
    if !p.library.contains_key(component) {
        let def = eak_core::builtin::get(component).unwrap();
        p.library.insert(component.into(), def);
    }
    let pad_nets = [("1", nets[0]), ("2", nets[1])];
    p.pcb.footprints.insert(
        id.into(),
        FootprintInstance {
            id: id.into(),
            symbol_id: format!("sym_{id}"),
            component_id: component.into(),
            refdes: id.to_uppercase(),
            position: Point::mm(x, y),
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: pad_nets.map(|(a, b)| (a.into(), b.into())).into(),
            locked: false,
        },
    );
}

fn track(p: &mut Project, id: &str, net: &str, width: f64, a: (f64, f64), b: (f64, f64)) {
    p.pcb.tracks.insert(
        id.into(),
        Track {
            id: id.into(),
            layer: CopperLayer::Top,
            width: mm(width),
            a: Point::mm(a.0, a.1),
            b: Point::mm(b.0, b.1),
            net: net.into(),
            arc_deg: None,
        },
    );
}

fn finding(rule: &str, severity: Severity, objects: &[&str], key: &str) -> Finding {
    let objects: Vec<String> = objects.iter().map(|o| o.to_string()).collect();
    Finding {
        id: finding_id(rule, &objects, key),
        rule_id: rule.into(),
        severity,
        message: format!("{rule} {key} on {objects:?}"),
        objects,
        location: None,
        measured: None,
        required: None,
        suggested_fix: Some("fix".into()),
        trace: Trace::default(),
    }
}

fn report(p: &Project, findings: Vec<Finding>) -> Report {
    Report::new("DRC", p, drc::run(p).rules, findings, vec![], vec![])
}

fn cause_of<'a>(r: &'a Report, f: &Finding) -> &'a Cause {
    let id = f.trace.cause.as_ref().expect("a cause");
    r.causes
        .iter()
        .find(|c| c.id == *id)
        .expect("a known cause")
}

/// Every finding is in one cause, and the causes add up to the report.
fn assert_complete(r: &Report) {
    for f in &r.findings {
        cause_of(r, f);
    }
    let sum = |of: fn(&Cause) -> usize| r.causes.iter().map(of).sum::<usize>();
    assert_eq!(sum(|c| c.findings), r.findings.len());
    assert_eq!(sum(|c| c.errors), r.errors);
    assert_eq!(sum(|c| c.warnings), r.warnings);
    let ids: BTreeSet<&str> = r.causes.iter().map(|c| c.id.as_str()).collect();
    assert_eq!(ids.len(), r.causes.len(), "cause ids repeat");
}

#[test]
fn a_hollow_frame_around_many_parts_is_one_library_cause() {
    let mut p = board(60.0, 60.0);
    for i in 0..16 {
        let (x, y) = (15.0 + 8.0 * f64::from(i % 4), 15.0 + 8.0 * f64::from(i / 4));
        part(&mut p, &format!("r{i}"), "R_0603", x, y, ["A", "B"]);
    }
    let mut frame = eak_core::builtin::get("R_0603").unwrap();
    frame.id = "FRAME".into();
    frame.footprint.courtyard_half_w = mm(20.0);
    frame.footprint.courtyard_half_h = mm(20.0);
    p.library.insert("FRAME".into(), frame);
    part(&mut p, "f1", "FRAME", 31.0, 31.0, ["C", "D"]);
    let r = drc::run(&p);
    assert_complete(&r);
    let overlaps: Vec<&Finding> = r
        .findings
        .iter()
        .filter(|f| f.rule_id == "DRC-007")
        .collect();
    assert_eq!(overlaps.len(), 16);
    let c = cause_of(&r, overlaps[0]);
    assert!(overlaps
        .iter()
        .all(|f| f.trace.cause.as_ref() == Some(&c.id)));
    assert_eq!((c.fix_kind, c.findings), (FixKind::Library, 16), "{c:?}");
    assert_eq!(c.objects, ["f1"]);
    assert!(c.title.contains("F1"), "{}", c.title);
    assert!(c.fix.contains("body_cavity"), "{}", c.fix);
    assert!(c.blocks.contains(&"routing".to_string()), "{:?}", c.blocks);
}

#[test]
fn one_net_with_thin_copper_is_one_cause_and_a_rules_own_key_wins() {
    let mut p = board(60.0, 40.0);
    for i in 0..5 {
        let y = 5.0 + 4.0 * f64::from(i);
        track(&mut p, &format!("t{i}"), "VBUS", 0.1, (5.0, y), (20.0, y));
    }
    let r = drc::run(&p);
    assert_complete(&r);
    let thin: Vec<&Finding> = r
        .findings
        .iter()
        .filter(|f| f.rule_id == "DRC-001")
        .collect();
    assert_eq!(thin.len(), 5);
    let c = cause_of(&r, thin[0]);
    assert_eq!((c.findings, c.net.as_deref()), (5, Some("VBUS")), "{c:?}");

    let mut keyed: Vec<Finding> = (0..4)
        .map(|i| finding("DRC-008", Severity::Error, &[&format!("t{i}")], ""))
        .collect();
    for (i, f) in keyed.iter_mut().enumerate() {
        f.trace.cause_key = Some(if i < 2 { "VBUS|track" } else { "VBUS|via" }.into());
    }
    let r = report(&p, keyed);
    assert_eq!(r.causes.len(), 2, "{:?}", r.causes);
    assert_complete(&r);
}

#[test]
fn copper_of_one_edit_is_one_cause_with_its_revision() {
    let mut p = board(60.0, 40.0);
    p.revision = 9;
    for i in 0..4 {
        track(
            &mut p,
            &format!("t{i}"),
            &format!("N{i}"),
            0.2,
            (5.0, 5.0),
            (9.0, 5.0),
        );
    }
    let mut found: Vec<Finding> = (0..4)
        .map(|i| finding("DRC-003", Severity::Error, &[&format!("t{i}")], ""))
        .collect();
    for f in &mut found {
        f.trace.introduced_at_revision = Some(7);
        f.trace.introduced_by = Some("agent:router@s1".into());
    }
    let r = report(&p, found.clone());
    let c = &r.causes[0];
    assert_eq!((c.fix_kind, c.findings), (FixKind::Edit, 4), "{c:?}");
    assert_eq!(c.introduced_at_revision, Some(7));
    assert!(c.title.contains("agent:router@s1"), "{}", c.title);
    assert!(!c.fix.contains("Undo"), "revision 7 is no longer the last");
    // Only its author can take the last edit back: the report says who, and offers no call that
    // would undo the work of another reader.
    p.revision = 7;
    let r = report(&p, found);
    let c = &r.causes[0];
    assert!(c.run.is_none(), "{c:?}");
    let who = "agent:router@s1 can take it back with Undo";
    assert!(c.fix.contains(who), "{}", c.fix);
}

#[test]
fn a_silkscreen_is_one_cause_per_side_with_the_pin_1_marks_apart() {
    let mut p = board(60.0, 40.0);
    let mut found = vec![];
    for i in 0..6 {
        let id = format!("r{i}");
        part(
            &mut p,
            &id,
            "R_0603",
            5.0 + 8.0 * f64::from(i),
            10.0,
            ["A", "B"],
        );
        if i % 2 == 1 {
            p.pcb.footprints.get_mut(&id).unwrap().side = Side::Bottom;
        }
        found.push(finding("DRC-038", Severity::Warning, &[&id], "designator"));
        if i < 2 {
            found.push(finding("DRC-038", Severity::Warning, &[&id], "pin1"));
        }
    }
    let r = report(&p, found);
    assert_complete(&r);
    let mut sizes: Vec<(usize, bool)> = r
        .causes
        .iter()
        .map(|c| (c.findings, c.title.contains("pin-1")))
        .collect();
    sizes.sort_unstable();
    assert_eq!(sizes, [(1, true), (1, true), (3, false), (3, false)]);
}

/// Summarising is not hiding: the same findings, severities, states and gates.
#[test]
fn pending_stitching_is_one_cause_and_the_gates_count_every_finding() {
    let mut p = board(60.0, 40.0);
    for i in 0..5 {
        part(
            &mut p,
            &format!("r{i}"),
            "R_0603",
            5.0 + 8.0 * f64::from(i),
            10.0,
            ["A", "B"],
        );
    }
    let found: Vec<Finding> = (0..5)
        .map(|i| finding("DRC-042", Severity::Error, &[&format!("r{i}")], ""))
        .collect();
    let before = report(&p, found);
    let mut after = before.clone();
    after.group(&p, true);
    assert_complete(&after);
    assert_eq!(after.causes.len(), 1);
    let c = &after.causes[0];
    assert_eq!((c.fix_kind, c.errors), (FixKind::StitchingPending, 5));
    assert_eq!(c.run.as_ref().unwrap()["tool"], "StitchZones");
    assert!(c.blocks.contains(&"release".to_string()));
    assert_eq!(
        (after.errors, after.warnings),
        (before.errors, before.warnings)
    );
    assert_eq!(after.rule_results, before.rule_results);
    assert_eq!(
        (after.overall, after.outcome),
        (before.overall, before.outcome)
    );
    let severities = |r: &Report| -> Vec<(String, Severity)> {
        r.findings
            .iter()
            .map(|f| (f.id.clone(), f.severity))
            .collect()
    };
    assert_eq!(severities(&after), severities(&before));
}

/// A finding a gate fails on is always listed as blocking that gate, and never the other way.
#[test]
fn causes_name_the_gates_that_really_fail() {
    let mut p = board(60.0, 40.0);
    part(&mut p, "r1", "R_0603", 10.0, 10.0, ["A", "B"]);
    part(&mut p, "r2", "R_0603", 30.0, 10.0, ["A", "B"]);
    track(&mut p, "t1", "A", 0.05, (20.0, 20.0), (25.0, 20.0));
    let r = drc::run(&p);
    let blocked: BTreeSet<&str> = r
        .causes
        .iter()
        .flat_map(|c| &c.blocks)
        .map(|b| b.as_str())
        .collect();
    let named = ["routing", "pcb_sync", "release"];
    let listed: BTreeSet<&str> = blocked.into_iter().filter(|b| !named.contains(b)).collect();
    let g = gates::evaluate(&p, None);
    let failing = g.gates.iter().filter(|g| g.state == gates::GateState::Fail);
    let failing: BTreeSet<&str> = failing.map(|g| g.id.as_str()).collect();
    assert!(failing.contains("required_pads_connected"), "{failing:?}");
    for gate in &listed {
        assert!(
            failing.contains(gate),
            "{gate} is listed and does not fail: {failing:?}"
        );
    }
    assert!(listed.contains("required_pads_connected"), "{listed:?}");
}

/// Regression: no DRC-014 finding said what to do.
#[test]
fn every_thermal_relief_finding_says_what_to_do() {
    let mut p = board(40.0, 30.0);
    part(&mut p, "r1", "R_0603", 10.0, 10.0, ["GND", "SIG"]);
    part(&mut p, "r2", "R_0603", 25.0, 10.0, ["PWR", "SIG"]);
    let pad = |p: &Project, id: &str| {
        let fp = &p.pcb.footprints[id];
        let def = &p.library[&fp.component_id];
        p.pad_position(fp, def.pad("1").unwrap())
    };
    let (weak, hot) = (pad(&p, "r1"), pad(&p, "r2"));
    let mut pour = |id: &str, net: &str, min: Point, max: Point| {
        let outline = vec![
            min,
            Point { x: max.x, y: min.y },
            max,
            Point { x: min.x, y: max.y },
        ];
        let zone = Zone {
            id: id.into(),
            layer: CopperLayer::Top,
            net: net.into(),
            outline,
            clearance: mm(0.3),
        };
        p.pcb.zones.insert(id.into(), zone);
    };
    // The pour of GND reaches the pad from one side only.
    let at = |q: Point, dx: f64, dy: f64| Point {
        x: q.x + mm(dx),
        y: q.y + mm(dy),
    };
    pour("z1", "GND", at(weak, -6.0, -0.3), at(weak, 0.05, 0.3));
    pour("z2", "PWR", at(hot, -4.0, -4.0), at(hot, 0.4, 4.0));
    // Below 2 A a pad keeps its relief. Foil this thin heats, and foil of no weight cannot be judged.
    let amps = PinCurrent {
        amps: 1.9,
        flow: PinFlow::Sink,
    };
    let pins = p.constraints.pin_currents.entry("sym_r2".into());
    pins.or_default().insert("1".into(), amps);
    let mut said = String::new();
    for oz in [1.0, 0.005, 0.0] {
        p.pcb.board.stackup.layers[0].copper_oz = oz;
        let r = drc::run(&p);
        let reliefs = r.findings.iter().filter(|f| f.rule_id == "DRC-014");
        for f in reliefs {
            let fix = f.suggested_fix.as_deref().unwrap_or("");
            assert!(fix.len() > 20, "{f:?}");
            said.push_str(&f.message);
            said.push('\n');
        }
    }
    for case in ["spokes in the fill", "heats their necks", "is not known"] {
        assert!(said.contains(case), "{case}: {said}");
    }
}

/// 650 parts, 6 layers and an open net on every second part: what an agent gets, against what
/// it got before the causes. Printed for the record; the bound is what is tested.
#[test]
fn the_report_of_a_large_board_stays_small() {
    let mut p = board(170.0, 140.0);
    for n in 1..5 {
        let mut layer = p.pcb.board.stackup.layers[0].clone();
        layer.layer = CopperLayer::Inner(n);
        p.pcb.board.stackup.layers.insert(usize::from(n), layer);
    }
    for i in 0..650_u32 {
        let (x, y) = (5.0 + 6.0 * f64::from(i % 26), 5.0 + 5.0 * f64::from(i / 26));
        let (a, b) = (format!("NET_{}", i / 2), format!("SIG_{}", i / 3));
        part(&mut p, &format!("r{i}"), "R_0603", x, y, [&a, &b]);
        if i % 2 == 0 {
            track(
                &mut p,
                &format!("t{i}"),
                &a,
                0.1,
                (x - 0.8, y + 1.2),
                (x + 0.8, y + 1.2),
            );
        }
    }
    let start = std::time::Instant::now();
    let mut r = drc::run(&p);
    let checked = start.elapsed();
    let start = std::time::Instant::now();
    r.group(&p, false);
    let grouped = start.elapsed();
    assert_complete(&r);
    assert!(r.findings.len() > 500, "{}", r.findings.len());
    let size = |q: &Query| digest::report(&r, q).to_string().len();
    let slim = size(&Query::default());
    // What run_check returned before: every finding without the new fields, and the texts whole.
    let mut old = json!(r);
    for key in ["causes", "not_evaluated", "rules"] {
        old.as_object_mut().unwrap().remove(key);
    }
    for f in old["findings"].as_array_mut().unwrap() {
        for key in ["cause", "net", "other_net", "zone"] {
            f.as_object_mut().unwrap().remove(key);
        }
    }
    // Written to stderr itself: the test harness hides what a passing test prints.
    let line = format!(
        "R8 size: {} findings in {} causes; before {} bytes, now {slim} bytes; drc {checked:?}, grouping {grouped:?}",
        r.findings.len(),
        r.causes.len(),
        old.to_string().len(),
    );
    writeln!(std::io::stderr(), "{line}").unwrap();
    assert!(slim < 60_000, "{slim} bytes");
    let full = Query {
        full: true,
        ..Query::default()
    };
    let all = digest::report(&r, &full);
    assert_eq!(all["findings"].as_array().unwrap().len(), r.findings.len());

    // One cause on request is complete, a filter keeps the totals of the report.
    let c = &r.causes[0];
    let one = Query::from_args(&json!({"cause": c.id})).unwrap();
    let one = digest::report(&r, &one);
    assert_eq!(one["findings"].as_array().unwrap().len(), c.findings);
    assert_eq!(one["errors"], r.errors);
    let net = Query::from_args(&json!({"net": "net_3", "rules": ["drc-004"]})).unwrap();
    let net = digest::report(&r, &net);
    assert_eq!(net["matching"]["findings"], 1, "{net}");
    assert_eq!(net["errors"], r.errors);
    // The lists that were cut can be had whole.
    let row = r
        .not_evaluated
        .iter()
        .find(|n| n.count > 0)
        .expect("a long list");
    let q = Query::from_args(&json!({"not_evaluated": row.rule_id})).unwrap();
    let whole = digest::report(&r, &q)["not_evaluated_full"].to_string();
    assert!(
        whole.contains("NET_299") && !row.reason.contains("NET_299"),
        "{row:?}"
    );
}
