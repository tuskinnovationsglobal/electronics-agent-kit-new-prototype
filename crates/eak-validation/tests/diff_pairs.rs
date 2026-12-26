//! Declared differential pairs (ADR-0055): DRC-024 skew, DRC-025 gap and DRC-026 impedance,
//! PASS, FAIL and UNKNOWN.

use eak_core::geom::mm;
use eak_core::{
    CopperLayer, DiffPairRule, LayerKind, Point, Project, Stackup, Track, Zone, FR4_ER,
};
use eak_engineering::impedance;
use eak_validation::{drc, CheckState, Report};

fn track(id: &str, net: &str, y: f64, len: f64) -> Track {
    Track {
        id: id.into(),
        layer: CopperLayer::Top,
        width: mm(0.15),
        a: Point::mm(0.0, y),
        b: Point::mm(len, y),
        net: net.into(),
        arc_deg: None,
    }
}

/// A 4-layer board with P and N side by side on Top, 0.15 mm wide and 0.15 mm apart.
fn board(n_len: f64, rule: DiffPairRule) -> Project {
    let mut p = Project::new("pairs");
    p.pcb.board.stackup = Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
    p.pcb
        .tracks
        .insert("tp".into(), track("tp", "P", 0.0, 20.0));
    p.pcb
        .tracks
        .insert("tn".into(), track("tn", "N", 0.3, n_len));
    p.constraints.diff_pairs = vec![rule];
    let corners = [(-5.0, -5.0), (30.0, -5.0), (30.0, 10.0), (-5.0, 10.0)];
    let zone = Zone {
        id: "gnd".into(),
        layer: CopperLayer::Inner(1),
        net: "GND".into(),
        outline: corners.map(|(x, y)| Point::mm(x, y)).to_vec(),
        clearance: mm(0.2),
    };
    p.pcb.zones.insert("gnd".into(), zone);
    p
}

fn pair() -> DiffPairRule {
    DiffPairRule {
        positive: "P".into(),
        negative: "N".into(),
        width: None,
        gap: None,
        target_zdiff_ohm: None,
        zdiff_tolerance_pct: None,
        max_skew: None,
    }
}

fn states(r: &Report) -> [CheckState; 3] {
    ["DRC-024", "DRC-025", "DRC-026"].map(|id| r.state_of(id))
}

fn reason(r: &Report, rule: &str) -> String {
    let rr = r.rule_results.iter().find(|x| x.rule_id == rule).unwrap();
    rr.reason.clone()
}

/// The estimate DRC-026 should find for the board's 0.15 / 0.15 mm pair on Top.
fn estimate(p: &Project) -> f64 {
    let st = &p.pcb.board.stackup;
    let g = impedance::geometry(st, CopperLayer::Top).unwrap();
    impedance::zdiff(g, mm(0.15), mm(0.15)).ohm().unwrap()
}

#[test]
fn undeclared_figures_are_unknown_and_no_pair_is_nothing_to_check() {
    let mut p = board(20.0, pair());
    let r = drc::run(&p);
    assert_eq!(states(&r), [CheckState::Unknown; 3]);
    let skew = reason(&r, "DRC-024");
    assert!(skew.contains("P/N: no max skew declared"), "{skew}");
    let z = reason(&r, "DRC-026");
    assert!(z.contains("no target impedance declared"), "{z}");
    p.constraints.diff_pairs.clear();
    assert_eq!(states(&drc::run(&p)), [CheckState::Pass; 3]);
    // A declared member without copper cannot be checked.
    let mut p = board(20.0, pair());
    p.pcb.tracks.remove("tn");
    let r = drc::run(&p);
    assert!(reason(&r, "DRC-025").contains("a member has no tracks"));
}

#[test]
fn skew_gap_and_impedance_pass_and_fail() {
    let mut rule = pair();
    rule.max_skew = Some(mm(0.1));
    rule.gap = Some(mm(0.15));
    rule.zdiff_tolerance_pct = Some(10.0);
    let mut p = board(20.0, rule.clone());
    let z = estimate(&p);
    p.constraints.diff_pairs[0].target_zdiff_ohm = Some(z);
    assert_eq!(states(&drc::run(&p)), [CheckState::Pass; 3]);
    // N 0.5 mm longer, a 0.2 mm gap declared and a target 50 % above the estimate: all fail.
    rule.gap = Some(mm(0.2));
    rule.target_zdiff_ohm = Some(z * 1.5);
    let r = drc::run(&board(20.5, rule));
    assert_eq!(states(&r), [CheckState::Fail; 3]);
    let skew = r.findings.iter().find(|f| f.rule_id == "DRC-024").unwrap();
    assert!((skew.measured.as_ref().unwrap().value - 0.5).abs() < 1e-6);
    let zf = r.findings.iter().find(|f| f.rule_id == "DRC-026").unwrap();
    assert!((zf.measured.as_ref().unwrap().value - z).abs() < 1e-6);
}

/// The pair on In2 of a six-layer board whose dielectrics alternate between `er` (prepreg) and 4.5
/// (core), with ground on the planes around it.
fn inner_board(er: f64) -> Project {
    let mut rule = pair();
    rule.gap = Some(mm(0.15));
    let mut p = board(20.0, rule);
    let mut st = Stackup::multilayer(6, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
    st.layers[3].kind = LayerKind::Plane;
    for i in [0, 2, 4] {
        st.layers[i].er = er;
    }
    p.pcb.board.stackup = st;
    for t in p.pcb.tracks.values_mut() {
        t.layer = CopperLayer::Inner(2);
    }
    let mut below = p.pcb.zones["gnd"].clone();
    below.id = "gnd3".into();
    below.layer = CopperLayer::Inner(3);
    p.pcb.zones.insert("gnd3".into(), below);
    p
}

/// Regression: an inner layer with a core on one side and a prepreg on the other left DRC-026
/// UNKNOWN, "mixed dielectric is not modelled".
#[test]
fn a_pair_between_core_and_prepreg_is_judged() {
    let mut p = inner_board(4.3);
    let st = &p.pcb.board.stackup;
    let g = impedance::geometry(st, CopperLayer::Inner(2)).unwrap();
    let z = impedance::zdiff(g, mm(0.15), mm(0.15)).ohm().unwrap();
    p.constraints.diff_pairs[0].target_zdiff_ohm = Some(z);
    let r = drc::run(&p);
    assert_eq!(states(&r)[2], CheckState::Pass, "{}", reason(&r, "DRC-026"));
    p.constraints.diff_pairs[0].target_zdiff_ohm = Some(z * 1.3);
    assert_eq!(states(&drc::run(&p))[2], CheckState::Fail);
}

/// Two dielectrics too far apart stay UNKNOWN, and the layer is named before a track is laid.
#[test]
fn a_layer_that_cannot_be_modelled_is_named_before_routing() {
    let mut p = inner_board(2.2);
    p.constraints.diff_pairs[0].target_zdiff_ohm = Some(100.0);
    p.pcb.tracks.clear();
    let r = drc::run(&p);
    assert_eq!(states(&r)[2], CheckState::Unknown);
    let why = reason(&r, "DRC-026");
    assert!(why.contains("a member has no tracks"), "{why}");
    assert!(why.contains("In2.Cu") && why.contains("mixed"), "{why}");
}

/// A target impedance without tolerance or skew limit is judged with EAK's defaults.
#[test]
fn a_target_alone_is_judged_with_the_defaults() {
    let mut rule = pair();
    rule.gap = Some(mm(0.15));
    let mut p = board(20.2, rule);
    let z = estimate(&p);
    p.constraints.diff_pairs[0].target_zdiff_ohm = Some(z * 1.05);
    assert_eq!(states(&drc::run(&p)), [CheckState::Pass; 3]);
    p.constraints.diff_pairs[0].target_zdiff_ohm = Some(z * 1.2);
    p.pcb
        .tracks
        .insert("tn".into(), track("tn", "N", 0.3, 20.3));
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-024"), CheckState::Fail);
    assert_eq!(r.state_of("DRC-026"), CheckState::Fail);
}

/// A declared size that misses the target on every layer is an error also when the tracks give
/// DRC-026 nothing to measure, and the fix names a size that meets it.
#[test]
fn a_declared_size_that_cannot_meet_the_target_is_an_error() {
    let mut rule = pair();
    (rule.width, rule.gap) = (Some(mm(0.15)), Some(mm(0.15)));
    rule.target_zdiff_ohm = Some(90.0);
    let mut p = board(20.0, rule);
    p.pcb.tracks.clear();
    let r = drc::run(&p);
    let found: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.rule_id == "DRC-026")
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    let fix = found[0].suggested_fix.as_deref().unwrap();
    assert!(fix.contains("width") && fix.contains("AutoRoute"), "{fix}");
}

#[test]
fn impedance_without_a_reference_plane_is_unknown() {
    let mut rule = pair();
    rule.target_zdiff_ohm = Some(90.0);
    rule.zdiff_tolerance_pct = Some(10.0);
    let mut p = board(20.0, rule);
    p.pcb.board.stackup = Stackup::two_layer(1_600_000, 1.0, "FR-4", FR4_ER);
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-026"), CheckState::Unknown);
    let why = reason(&r, "DRC-026");
    assert!(why.contains("track tp needs"), "{why}");
}

/// The estimate assumes a plane: without copper on the layer below there is none.
#[test]
fn impedance_over_an_empty_plane_layer_is_unknown() {
    let mut rule = pair();
    rule.target_zdiff_ohm = Some(90.0);
    let mut p = board(20.0, rule);
    p.pcb.zones.clear();
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-026"), CheckState::Unknown);
    assert!(reason(&r, "DRC-026").contains("no reference plane"));
}

/// The plane is about 0.5 mm away: a signal 1 mm beside the pair for 20 mm couples into it, one
/// 4 mm away does not.
#[test]
fn a_signal_along_a_pair_is_reported() {
    let near = |y: f64, net: &str| {
        let mut rule = pair();
        (rule.gap, rule.target_zdiff_ohm) = (Some(mm(0.15)), Some(90.0));
        let mut p = board(20.0, rule);
        p.pcb.tracks.insert("x".into(), track("x", net, y, 20.0));
        let found = drc::run(&p).findings;
        let told = found.iter().filter(|f| f.message.contains("crosstalk"));
        told.count()
    };
    assert_eq!(near(1.3, "SIG"), 1);
    assert_eq!(near(4.3, "SIG"), 0);
    assert_eq!(near(1.3, "GND"), 0);
}

/// A pair that is parallel for only a small part of its way is two single tracks.
#[test]
fn a_mostly_uncoupled_pair_with_a_target_is_an_error() {
    let mut rule = pair();
    (rule.gap, rule.target_zdiff_ohm) = (Some(mm(0.15)), Some(90.0));
    let mut p = board(20.0, rule);
    p.pcb
        .tracks
        .insert("tn".into(), track("tn", "N", 3.0, 20.0));
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-037"), CheckState::Fail);
}
