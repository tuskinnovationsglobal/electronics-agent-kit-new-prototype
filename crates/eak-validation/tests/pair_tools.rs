//! One pair or one net at a time (ADR-0126): a declared pair routed coupled where the caller wants
//! it, tracks brought to a length, and what the placement says about both beforehand.

use eak_core::{
    CopperLayer, DiffPairRule, FootprintInstance, LayerKind, LengthGroupRule, PadDef, PadKind,
    PadShape, Point, Project, Rotation, Side, Stackup, FR4_ER,
};
use eak_engineering::length_plan::{self, Feasibility};
use eak_engineering::{copper, netlen};
use eak_runtime::command::apply;
use eak_runtime::Command;
use eak_validation::drc;
use serde_json::{json, Value};

const COPPER_RULES: [&str; 5] = ["DRC-002", "DRC-003", "DRC-005", "DRC-018", "DRC-019"];

fn board() -> Project {
    let mut p = Project::new("pairs");
    p.pcb.board.outline = [(0.0, 0.0), (60.0, 0.0), (60.0, 30.0), (0.0, 30.0)]
        .map(|(x, y)| Point::mm(x, y))
        .to_vec();
    let mut stack = Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
    for l in &mut stack.layers {
        l.kind = LayerKind::Signal;
    }
    p.pcb.board.stackup = stack;
    p
}

/// A part on the top side with a 0.6 mm square pad for each `(x, y, net)`, in board mm.
fn part(p: &mut Project, id: &str, at: &[(f64, f64, &str)]) {
    let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
    def.id = format!("PADS_{id}");
    let pad = |(i, (x, y, _)): (usize, &(f64, f64, &str))| PadDef {
        number: (i + 1).to_string(),
        kind: PadKind::Smd,
        shape: PadShape::Rect,
        position: Point::mm(*x, *y),
        size_x: 600_000,
        size_y: 600_000,
        drill: None,
        mask_expansion: None,
        paste_expansion: None,
        slot: None,
        plated: true,
        side: Default::default(),
    };
    def.footprint.pads = at.iter().enumerate().map(pad).collect();
    let nets = at.iter().enumerate();
    let nets = nets.map(|(i, (_, _, net))| ((i + 1).to_string(), net.to_string()));
    p.pcb.footprints.insert(
        id.into(),
        FootprintInstance {
            id: id.into(),
            symbol_id: format!("sym_{id}"),
            component_id: def.id.clone(),
            refdes: id.into(),
            position: Point::mm(0.0, 0.0),
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: nets.collect(),
            locked: false,
        },
    );
    p.library.insert(def.id.clone(), def);
}

/// A pair over 50 mm and a slightly longer clock below it.
fn pair_board() -> Project {
    let mut p = board();
    let left = [(5.0, 15.5, "D_P"), (5.0, 14.5, "D_N"), (3.0, 3.0, "CLK")];
    let right = [(55.0, 15.5, "D_P"), (55.0, 14.5, "D_N"), (57.0, 3.0, "CLK")];
    part(&mut p, "J1", &left);
    part(&mut p, "J2", &right);
    p.constraints.diff_pairs = vec![DiffPairRule {
        positive: "D_P".into(),
        negative: "D_N".into(),
        width: Some(150_000),
        gap: Some(150_000),
        target_zdiff_ohm: None,
        zdiff_tolerance_pct: None,
        max_skew: Some(100_000),
    }];
    p
}

fn run(p: &mut Project, c: Value) -> Result<Vec<String>, String> {
    let c: Command = serde_json::from_value(c).unwrap();
    let done = apply(p, &c).map_err(|e| e.to_string())?;
    let broken: Vec<String> = drc::run(p)
        .findings
        .iter()
        .filter(|f| COPPER_RULES.contains(&f.rule_id.as_str()))
        .map(|f| format!("{} {}", f.rule_id, f.message))
        .collect();
    assert!(broken.is_empty(), "{broken:#?}");
    Ok(done.warnings)
}

/// Length of each net in mm.
fn lengths(p: &Project, nets: &[&str]) -> Vec<f64> {
    let copper = copper::items(p);
    let of = |net: &&str| netlen::NetPaths::of(p, &copper, net);
    let paths: Vec<_> = nets.iter().map(of).collect();
    let found = netlen::lengths(&paths).into_iter();
    found.map(|l| l.unwrap().nm / 1e6).collect()
}

fn open(p: &Project, net: &str) -> bool {
    copper::analyse(p).ratsnest.iter().any(|x| x.0 == net)
}

#[test]
fn a_pair_is_routed_coupled_on_its_own() {
    let mut p = pair_board();
    let told = run(&mut p, json!({"type": "RouteDiffPair", "pair": "D_N"})).unwrap();
    assert!(!open(&p, "D_P") && !open(&p, "D_N"));
    assert!(open(&p, "CLK"), "only the pair");
    let both = lengths(&p, &["D_P", "D_N"]);
    assert!((both[0] - both[1]).abs() <= 0.1, "{both:?} {told:?}");
    // Laid once, it is not laid again.
    let again = run(&mut p, json!({"type": "RouteDiffPair", "pair": "D_P"}));
    assert!(again.unwrap_err().contains("ClearRouting"));
}

#[test]
fn the_pair_changes_layer_where_it_is_told_to() {
    let mut p = pair_board();
    let at = [Point::mm(15.0, 15.0), Point::mm(45.0, 15.0)];
    let c =
        json!({"type": "RouteDiffPair", "pair": "D_P", "layer": {"inner": 1}, "via_points": at});
    run(&mut p, c).unwrap();
    assert!(!open(&p, "D_P") && !open(&p, "D_N"));
    assert!(p.pcb.vias.len() >= 4);
    for t in p.pcb.tracks.values() {
        let middle = (t.a.x + t.b.x) / 2;
        let inside = (16_000_000..44_000_000).contains(&middle);
        if inside {
            assert_eq!(t.layer, CopperLayer::Inner(1), "{t:?}");
        }
    }
    // One change leaves it on the wrong layer for the pads at the far end.
    let mut p = pair_board();
    let c = json!({"type": "RouteDiffPair", "pair": "D_P", "layer": {"inner": 1}, "via_points": [at[0]]});
    let why = run(&mut p, c).unwrap_err();
    assert!(why.contains("one more or one less"), "{why}");
    assert!(p.pcb.tracks.is_empty());
}

#[test]
fn a_pair_takes_the_length_of_another_net() {
    let mut p = pair_board();
    let c = json!({"type": "RouteDiffPair", "pair": "D_P", "match_to": "CLK"});
    let why = run(&mut p, c.clone()).unwrap_err();
    assert!(why.contains("route it first"), "{why}");
    run(&mut p, json!({"type": "AutoRoute", "nets": ["CLK"]})).unwrap();
    let told = run(&mut p, c).unwrap();
    let all = lengths(&p, &["CLK", "D_P", "D_N"]);
    assert!(all[0] > 53.0, "{all:?}");
    assert!((all[1] - all[0]).abs() < 0.25, "{all:?} {told:?}");
    assert!((all[1] - all[2]).abs() <= 0.1, "{all:?}");
}

#[test]
fn a_pair_that_cannot_run_coupled_is_refused_and_nothing_is_written() {
    let mut p = pair_board();
    let why = run(&mut p, json!({"type": "RouteDiffPair", "pair": "CLK"}));
    assert!(why.unwrap_err().contains("SetDiffPair"));
    // The board is cut in two.
    let region = json!({"type": "AddRegion", "outline": [
        Point::mm(30.0, 0.0), Point::mm(31.0, 0.0), Point::mm(31.0, 30.0), Point::mm(30.0, 30.0)
    ], "layers": [], "forbid": ["tracks", "vias"], "name": "wall"});
    run(&mut p, region).unwrap();
    let before = p.clone();
    let why = run(&mut p, json!({"type": "RouteDiffPair", "pair": "D_P"})).unwrap_err();
    assert!(why.contains("nothing was written"), "{why}");
    assert_eq!(p.pcb.tracks.len(), before.pcb.tracks.len());
}

#[test]
fn a_track_is_brought_to_a_length() {
    let mut p = pair_board();
    let tune = |target: i64| json!({"type": "TuneLength", "net": "CLK", "target": target, "tolerance": 100_000});
    let why = run(&mut p, tune(60_000_000)).unwrap_err();
    assert!(why.contains("not completely routed"), "{why}");
    run(&mut p, json!({"type": "AutoRoute", "nets": ["CLK"]})).unwrap();
    let before = lengths(&p, &["CLK"])[0];
    run(&mut p, tune(60_000_000)).unwrap();
    let after = lengths(&p, &["CLK"])[0];
    assert!(before < 55.0, "{before}");
    assert!((after - 60.0).abs() <= 0.1, "{after}");
    assert!(!open(&p, "CLK"));
    // Already there, too long, and more than there is room for.
    let same = run(&mut p, tune(60_000_000)).unwrap_err();
    assert!(same.contains("within the tolerance"), "{same}");
    let long = run(&mut p, tune(50_000_000)).unwrap_err();
    assert!(long.contains("too long"), "{long}");
    let far = run(&mut p, tune(5_000_000_000)).unwrap_err();
    assert!(far.contains("there is room for about"), "{far}");
}

/// ADR-0122: no bump is laid in an area that an open placement finding holds.
#[test]
fn a_track_does_not_grow_into_a_held_area() {
    let mut p = pair_board();
    run(&mut p, json!({"type": "AutoRoute", "nets": ["CLK"]})).unwrap();
    let board = [(0.0, 0.0), (60.0, 0.0), (60.0, 30.0), (0.0, 30.0)];
    let area = json!({"finding": "DRC-007-x", "layers": [], "outline": board.map(|(x, y)| Point::mm(x, y))});
    let mut tune =
        json!({"type": "TuneLength", "net": "CLK", "target": 60_000_000, "tolerance": 100_000});
    tune["hold"] = json!({"nets": [], "areas": [area]});
    let why = run(&mut p, tune.clone()).unwrap_err();
    assert!(why.contains("there is room for about 0.000 mm"), "{why}");
    tune["hold"] = json!(null);
    run(&mut p, tune).unwrap();
}

fn group(tolerance: Option<i64>) -> LengthGroupRule {
    LengthGroupRule {
        name: "BUS".into(),
        nets: vec!["B0".into(), "B1".into()],
        tolerance,
        max_skew_ps: None,
        clock_net: None,
    }
}

/// Nets of `a` and `b` mm between the same two parts.
fn bus(a: f64, b: f64, tolerance: Option<i64>) -> Project {
    let mut p = board();
    part(&mut p, "U1", &[(5.0, 8.0, "B0"), (5.0, 20.0, "B1")]);
    let ends = [(5.0 + a, 8.0, "B0"), (5.0 + b, 20.0, "B1")];
    part(&mut p, "U2", &ends);
    p.constraints.length_groups = vec![group(tolerance)];
    p
}

#[test]
fn a_length_group_is_judged_from_the_placement_and_then_tuned() {
    let verdict = |p: &Project| length_plan::analyze(p).groups[0].clone();
    let mut p = bus(40.0, 34.0, Some(200_000));
    let g = verdict(&p);
    assert_eq!(g.feasibility, Feasibility::Likely, "{g:?}");
    assert_eq!(g.target_mm, 40.0);
    assert_eq!(g.nets[1].to_add_mm, 5.8);
    assert!(!g.nets[1].routed && g.free_mm2 > g.needs_mm2);
    // 2 mm cannot be stretched to 50.
    let g = verdict(&bus(50.0, 2.0, Some(200_000)));
    assert_eq!(g.feasibility, Feasibility::Unlikely, "{g:?}");
    // Without a tolerance there is nothing to judge.
    let g = verdict(&bus(40.0, 34.0, None));
    assert_eq!(g.feasibility, Feasibility::Unknown, "{g:?}");

    // Routed without the group, then tuned by it.
    let rule = p.constraints.length_groups.pop().unwrap();
    run(&mut p, json!({"type": "AutoRoute"})).unwrap();
    p.constraints.length_groups.push(rule);
    run(&mut p, json!({"type": "TuneLength", "group": "BUS"})).unwrap();
    let both = lengths(&p, &["B0", "B1"]);
    assert!((both[0] - both[1]).abs() <= 0.21, "{both:?}");
    assert!(verdict(&p).nets.iter().all(|n| n.routed));
}

#[test]
fn a_swapped_pair_is_found_at_placement_time() {
    let straight = pair_board();
    assert_eq!(length_plan::pairs(&straight)[0].swapped, Some(false));
    let mut p = pair_board();
    let turned = [(55.0, 14.5, "D_P"), (55.0, 15.5, "D_N"), (57.0, 3.0, "CLK")];
    part(&mut p, "J2", &turned);
    assert_eq!(length_plan::pairs(&p)[0].swapped, Some(true));
    let found = |p: &Project| {
        let all = eak_engineering::placement_intel::analyze(p).findings;
        all.iter().any(|f| f.rule == "PLACE-PAIR-SWAPPED")
    };
    assert!(found(&p) && !found(&straight));
}
