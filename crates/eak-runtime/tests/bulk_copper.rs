//! `AddTracks` and `AddVias` (ADR-0133): many tracks or vias as one edit, by the rules of the
//! single commands.

use eak_core::{CopperLayer, Point, Project};
use eak_runtime::command::{
    Command as C, TrackPath, ViaSpot, MAX_PATH_POINTS, MAX_TRACKS, MAX_VIAS,
};
use eak_runtime::{Actor, CommandError, CommandRequest, CommandResponse, Engine, OperationClass};
use std::time::Instant;

fn board() -> Project {
    let mut p = Project::new("bulk");
    let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 80.0), (0.0, 80.0)];
    p.pcb.board.outline = corners.map(|(x, y)| Point::mm(x, y)).to_vec();
    p
}

fn run(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

fn path(net: &str, points: &[(f64, f64)]) -> TrackPath {
    TrackPath {
        net: net.into(),
        layer: CopperLayer::Top,
        width: Some(250_000),
        points: points.iter().map(|(x, y)| Point::mm(*x, *y)).collect(),
    }
}

fn spot(x: f64, y: f64) -> ViaSpot {
    ViaSpot {
        position: Point::mm(x, y),
        net: None,
        drill: None,
        diameter: None,
        from: None,
        to: None,
    }
}

fn vias(vias: Vec<ViaSpot>, net: Option<&str>) -> C {
    C::AddVias {
        vias,
        net: net.map(String::from),
        drill: Some(300_000),
        diameter: Some(600_000),
        from: None,
        to: None,
    }
}

fn batch(commands: Vec<C>, rules: &[&str]) -> C {
    C::Batch {
        commands,
        label: None,
        reject_if_new: rules.iter().map(|r| r.to_string()).collect(),
    }
}

fn message(r: &CommandResponse) -> String {
    r.error.as_ref().expect("refused").to_string()
}

#[test]
fn bulk_tracks_are_the_single_tracks_in_one_edit_and_one_undo() {
    let paths = vec![
        path("A", &[(5.0, 5.0), (20.0, 5.0), (25.0, 10.0)]),
        path("B", &[(5.0, 20.0), (20.0, 20.0)]),
    ];
    let mut one_by_one = Engine::in_memory(board());
    for p in &paths {
        for ends in p.points.windows(2) {
            let single = C::AddTrack {
                layer: p.layer,
                a: ends[0],
                b: ends[1],
                width: p.width,
                net: p.net.clone(),
                arc_deg: None,
            };
            assert!(run(&mut one_by_one, single).accepted);
        }
    }
    let mut e = Engine::in_memory(board());
    let before = e.project().pcb.clone();
    let r = run(&mut e, C::AddTracks { tracks: paths });
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(r.class, OperationClass::EngineeringImpacting);
    assert_eq!((r.created.len(), r.warnings.len()), (3, 0));
    assert_eq!(r.revision_after, r.revision_before + 1);
    let laid = |e: &Engine| {
        let tracks = e.project().pcb.tracks.values();
        let mut all: Vec<_> = tracks
            .map(|t| (t.net.clone(), t.layer, t.width, t.a, t.b))
            .collect();
        all.sort();
        all
    };
    assert_eq!(laid(&e), laid(&one_by_one));
    // The ids come back in the order of the paths.
    let nets = r.created.iter().map(|id| &e.project().pcb.tracks[id].net);
    assert_eq!(nets.collect::<Vec<_>>(), ["A", "A", "B"]);
    assert!(e.undo(e.project().revision, &Actor::human()).accepted);
    assert_eq!(e.project().pcb, before);
}

#[test]
fn one_bad_entry_refuses_all_and_is_named() {
    let mut e = Engine::in_memory(board());
    let good = path("A", &[(5.0, 5.0), (20.0, 5.0)]);
    let folded = path("A", &[(5.0, 9.0), (9.0, 9.0), (9.0, 9.0)]);
    let tracks = vec![good.clone(), folded];
    let r = run(&mut e, C::AddTracks { tracks });
    let m = message(&r);
    assert!(m.contains("tracks[1], points[1] to points[2]"), "{m}");
    assert!(m.contains("zero length"), "{m}");
    let mut inner = good.clone();
    inner.layer = CopperLayer::Inner(4);
    let tracks = vec![good.clone(), inner];
    assert!(message(&run(&mut e, C::AddTracks { tracks })).contains("tracks[1]"));
    let tracks = vec![good, path("A", &[(5.0, 5.0)])];
    assert!(message(&run(&mut e, C::AddTracks { tracks })).contains("tracks[1].points has 1"));

    // A blind via needs its span declared, as for `AddVia`.
    let mut four = board();
    four.pcb.board.stackup = eak_core::Stackup::template(4, 1_600_000, "FR-4", 4.5);
    let mut e4 = Engine::in_memory(four);
    let mut blind = spot(9.0, 9.0);
    blind.to = Some(CopperLayer::Inner(1));
    let r = run(&mut e4, vias(vec![spot(5.0, 5.0), blind], Some("A")));
    assert!(
        matches!(&r.error, Some(CommandError::Precondition(m)) if m.contains("vias[1]")),
        "{:?}",
        r.error
    );
    assert!(message(&run(&mut e, vias(vec![spot(5.0, 5.0)], None))).contains("vias[0] has no net"));
    assert!(e.project().pcb.tracks.is_empty() && e.project().pcb.vias.is_empty());
    assert!(e4.project().pcb.vias.is_empty());
}

#[test]
fn a_via_takes_its_own_values_before_the_common_ones() {
    let mut e = Engine::in_memory(board());
    let mut own = spot(10.0, 5.0);
    own.net = Some("B".into());
    own.diameter = Some(800_000);
    let r = run(&mut e, vias(vec![spot(5.0, 5.0), own], Some("A")));
    assert!(r.accepted, "{:?}", r.error);
    let of = |k: usize| &e.project().pcb.vias[&r.created[k]];
    assert_eq!((of(0).net.as_str(), of(0).diameter), ("A", 600_000));
    assert_eq!((of(1).net.as_str(), of(1).diameter), ("B", 800_000));
    assert_eq!((of(0).drill, of(1).drill), (300_000, 300_000));
    assert_eq!(of(1).to, CopperLayer::Bottom);
}

#[test]
fn a_batch_that_rejects_new_findings_judges_bulk_copper() {
    let mut e = Engine::in_memory(board());
    let first = path("A", &[(5.0, 10.0), (20.0, 10.0)]);
    let tracks = vec![first];
    assert!(run(&mut e, C::AddTracks { tracks }).accepted);
    let before = e.project().clone();
    let crossing = || C::AddTracks {
        tracks: vec![path("B", &[(5.0, 15.0), (10.0, 15.0), (10.0, 5.0)])],
    };
    let rules = ["DRC-002", "DRC-003"];
    for command in [crossing(), vias(vec![spot(12.0, 10.0)], Some("B"))] {
        let r = run(&mut e, batch(vec![command], &rules));
        let Some(CommandError::NewFindings { findings, .. }) = r.error else {
            panic!("{:?}", r.error)
        };
        assert_eq!(findings[0].nets, ["A", "B"]);
        assert_eq!(e.project(), &before, "nothing is written");
    }
    // On its own it is accepted like `AddTrack`, and says what it ran into.
    let r = run(&mut e, crossing());
    assert!(r.accepted);
    let told = r.warnings.iter().any(|w| w.starts_with("DRC-002"));
    assert!(told, "{:?}", r.warnings);
}

#[test]
fn the_limits_are_those_published() {
    let mut e = Engine::in_memory(board());
    let zigzag = |n: usize| {
        let points = (0..n).map(|k| Point::new(k as i64 * 10_000, (k % 2) as i64 * 10_000));
        TrackPath {
            net: "A".into(),
            layer: CopperLayer::Top,
            width: None,
            points: points.collect(),
        }
    };
    let long = vec![zigzag(MAX_PATH_POINTS + 1)];
    assert!(message(&run(&mut e, C::AddTracks { tracks: long })).contains("2 to 1000"));
    let tracks = vec![zigzag(MAX_PATH_POINTS); MAX_TRACKS / (MAX_PATH_POINTS - 1) + 1];
    assert!(message(&run(&mut e, C::AddTracks { tracks })).contains("1 to 5000"));
    assert!(message(&run(&mut e, C::AddTracks { tracks: vec![] })).contains("1 to 2000"));
    let many = vec![spot(5.0, 5.0); MAX_VIAS + 1];
    assert!(message(&run(&mut e, vias(many, Some("A")))).contains("1 to 5000"));
}

#[test]
fn thousands_of_tracks_are_laid_in_one_call() {
    let mut e = Engine::in_memory(board());
    // 400 nets of ten tracks each, 0.18 mm apart: more than a `Batch` holds.
    let tracks = (0..400).map(|n| {
        let y = 2_000_000 + n * 180_000;
        let points = (0..=10).map(|k| Point::new(5_000_000 + k * 8_000_000, y));
        TrackPath {
            net: format!("N{n}"),
            layer: CopperLayer::Top,
            width: Some(90_000),
            points: points.collect(),
        }
    });
    let tracks: Vec<TrackPath> = tracks.collect();
    let start = Instant::now();
    let r = run(&mut e, C::AddTracks { tracks });
    let took = start.elapsed();
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(r.created.len(), 4_000);
    println!("AddTracks, 4000 tracks: {} ms", took.as_millis());
    // The narrow width is told once, not 4000 times.
    let narrow = r.warnings.iter().filter(|w| w.contains("minimum track"));
    assert_eq!(narrow.count(), 1, "{:?}", r.warnings);
    assert!(took.as_secs() < 60, "{took:?}");
}
