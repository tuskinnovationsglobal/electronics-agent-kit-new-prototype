//! DRC-039 (ADR-0112): the reference plane under controlled nets and the return path at their
//! layer changes, and the return vias AutoRoute and StitchZones add. Written without running
//! (no local builds): CI decides.

use eak_core::geom::mm;
use eak_core::{
    CopperLayer, DiffPairRule, NetClass, Point, Project, Stackup, Track, Via, Zone, FR4_ER,
};
use eak_engineering::reference;
use eak_validation::{drc, CheckState, Finding, Severity};

const IN1: CopperLayer = CopperLayer::Inner(1);
const IN2: CopperLayer = CopperLayer::Inner(2);

/// 40 x 20 mm, 4 layers; RF is a 50 ohm class with a track along y = 10 mm on Top.
fn board() -> Project {
    let mut p = Project::new("planes");
    p.pcb.board.stackup = Stackup::template(4, 1_600_000, "FR-4", FR4_ER);
    p.pcb.board.outline = rect(0.0, 0.0, 40.0, 20.0);
    p.constraints.net_classes.push(NetClass {
        name: "RF50".into(),
        nets: vec!["RF".into()],
        target_z0_ohm: Some(50.0),
        ..p.constraints.default_class.clone()
    });
    track(&mut p, "t1", CopperLayer::Top, (5.0, 10.0), (35.0, 10.0));
    p
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    vec![
        Point::mm(x0, y0),
        Point::mm(x1, y0),
        Point::mm(x1, y1),
        Point::mm(x0, y1),
    ]
}

fn track(p: &mut Project, id: &str, layer: CopperLayer, a: (f64, f64), b: (f64, f64)) {
    let t = Track {
        id: id.into(),
        layer,
        width: mm(0.345),
        a: Point::mm(a.0, a.1),
        b: Point::mm(b.0, b.1),
        net: "RF".into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert(id.into(), t);
}

fn via(p: &mut Project, id: &str, net: &str, at: (f64, f64)) {
    let v = Via {
        id: id.into(),
        position: Point::mm(at.0, at.1),
        drill: mm(0.3),
        diameter: mm(0.6),
        net: net.into(),
        from: CopperLayer::Top,
        to: CopperLayer::Bottom,
    };
    p.pcb.vias.insert(id.into(), v);
}

fn pour(p: &mut Project, id: &str, layer: CopperLayer, net: &str, outline: Vec<Point>) {
    let z = Zone {
        id: id.into(),
        layer,
        net: net.into(),
        outline,
        clearance: mm(0.2),
    };
    p.pcb.zones.insert(id.into(), z);
    // The fill keeps an island only where copper of its net is on it.
    let c = p.pcb.zones[id].outline.clone();
    let aside = if layer == IN2 { 2.0 } else { 0.0 };
    let mid = (
        (c[0].x + c[2].x) as f64 / 2e6 + aside,
        c[0].y as f64 / 1e6 + 1.0,
    );
    via(p, &format!("{id}_v"), net, mid);
}

fn found(p: &Project) -> Vec<Finding> {
    let all = drc::run(p).findings.into_iter();
    all.filter(|f| f.rule_id == "DRC-039").collect()
}

#[test]
fn a_track_over_one_solid_plane_passes() {
    let mut p = board();
    pour(&mut p, "g1", IN1, "GND", rect(1.0, 1.0, 39.0, 19.0));
    assert!(found(&p).is_empty(), "{:?}", found(&p));
    assert_eq!(drc::run(&p).state_of("DRC-039"), CheckState::Pass);
    // Vias of other nets beside the track leave antipads, not gaps.
    for k in 0..4 {
        via(
            &mut p,
            &format!("s{k}"),
            "SIG",
            (15.0 + 4.0 * k as f64, 10.48),
        );
    }
    assert!(found(&p).is_empty(), "{:?}", found(&p));
}

#[test]
fn a_split_a_gap_and_a_missing_plane_are_errors() {
    // Two plane nets side by side.
    let mut p = board();
    pour(&mut p, "g1", IN1, "GND", rect(1.0, 1.0, 20.0, 19.0));
    pour(&mut p, "v1", IN1, "+3V3", rect(20.3, 1.0, 39.0, 19.0));
    let f = found(&p);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].severity, Severity::Error);
    let at = f[0].location.unwrap();
    assert!((at.x - mm(20.2)).abs() < mm(0.8), "{at:?}");

    // A 3 mm wide slot in one plane.
    let mut p = board();
    pour(&mut p, "g1", IN1, "GND", rect(1.0, 1.0, 18.0, 19.0));
    pour(&mut p, "g2", IN1, "GND", rect(21.0, 1.0, 39.0, 19.0));
    let f = found(&p);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].message.contains("gap"), "{}", f[0].message);

    // Nothing next to the track.
    let f = found(&board());
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].message.contains("no layer next to it"));
}

/// RF changes from Top to Bottom at x = 20 mm, over GND on In1 and `net` on In2.
fn changing(net: &str) -> Project {
    let mut p = board();
    p.pcb.tracks.clear();
    track(&mut p, "t1", CopperLayer::Top, (5.0, 10.0), (20.0, 10.0));
    track(
        &mut p,
        "t2",
        CopperLayer::Bottom,
        (20.0, 10.0),
        (35.0, 10.0),
    );
    via(&mut p, "v", "RF", (20.0, 10.0));
    pour(&mut p, "g1", IN1, "GND", rect(1.0, 1.0, 39.0, 19.0));
    pour(&mut p, "g2", IN2, net, rect(1.0, 1.0, 39.0, 19.0));
    p
}

#[test]
fn a_layer_change_needs_a_return_via_and_gets_one() {
    let mut p = changing("GND");
    let f = found(&p);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].message.contains("via v"), "{}", f[0].message);
    let (vias, notes) = reference::return_vias(&p);
    assert_eq!(vias.len(), 1, "{notes:?}");
    assert_eq!(vias[0].net, "GND");
    assert!(vias[0].position.dist(Point::mm(20.0, 10.0)) <= 2e6);
    let at = vias[0].position;
    via(&mut p, "r", "GND", (at.x as f64 / 1e6, at.y as f64 / 1e6));
    let report = drc::run(&p);
    assert_eq!(report.state_of("DRC-039"), CheckState::Pass);
    let near = |f: &&eak_validation::Finding| f.rule_id == "DRC-002";
    assert_eq!(report.findings.iter().filter(near).count(), 0);
    assert!(reference::return_vias(&p).0.is_empty());

    // Planes of two nets: no via helps, and the note says so.
    let p = changing("+3V3");
    assert_eq!(found(&p).len(), 1);
    let (vias, notes) = reference::return_vias(&p);
    assert!(vias.is_empty() && notes.len() == 1, "{notes:?}");
}

#[test]
fn a_pair_without_a_target_is_a_warning_and_an_unrouted_one_unknown() {
    let mut p = board();
    p.constraints.net_classes.clear();
    p.constraints.diff_pairs.push(DiffPairRule {
        positive: "RF".into(),
        negative: "RF_N".into(),
        width: None,
        gap: Some(mm(0.2)),
        target_zdiff_ohm: None,
        zdiff_tolerance_pct: None,
        max_skew: None,
    });
    let f = found(&p);
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].severity, Severity::Warning);
    p.pcb.tracks.clear();
    assert_eq!(drc::run(&p).state_of("DRC-039"), CheckState::Unknown);
    p.constraints.diff_pairs.clear();
    assert_eq!(drc::run(&p).state_of("DRC-039"), CheckState::Pass);
}
