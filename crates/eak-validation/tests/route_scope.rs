//! What a routing run may touch and how long it takes (ADR-0126): regions, all or nothing, the
//! diagnosis without routing, the time budget, and nets kept from a run that was killed.

use eak_core::pcb_objects::{Region, RegionObject};
use eak_core::{
    CopperLayer, FootprintInstance, PadDef, PadKind, PadShape, Point, Project, Rect, Rotation,
    Side, Stackup, Track, Via, FR4_ER,
};
use eak_engineering::copper;
use eak_engineering::router::{
    self, Checkpoint, FailReason, Hooks, RouteRegion, RouteResult, RouterOptions,
};
use eak_runtime::command::apply;
use eak_runtime::Command;
use eak_validation::drc;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::Instant;

const COPPER_RULES: [&str; 7] = [
    "DRC-002", "DRC-003", "DRC-005", "DRC-018", "DRC-019", "DRC-021", "DRC-022",
];

fn board(w: f64, h: f64, copper_layers: usize) -> Project {
    let mut p = Project::new("scope");
    p.pcb.board.outline = rect(0.0, 0.0, w, h);
    p.pcb.board.stackup = match copper_layers {
        2 => Stackup::two_layer(1_600_000, 1.0, "FR-4", FR4_ER),
        n => Stackup::multilayer(n, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER),
    };
    p
}

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
        .map(|(x, y)| Point::mm(x, y))
        .to_vec()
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

/// The board with the result on it; the new copper must break no rule.
fn commit(p: &Project, res: &RouteResult) -> Project {
    let mut p = p.clone();
    for (k, t) in res.tracks.iter().enumerate() {
        let id = format!("trk{k}");
        let track = Track {
            id: id.clone(),
            layer: t.layer,
            width: t.width,
            a: t.a,
            b: t.b,
            net: t.net.clone(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(id, track);
    }
    for (k, v) in res.vias.iter().enumerate() {
        let id = format!("via{k}");
        let via = Via {
            id: id.clone(),
            position: v.position,
            drill: v.drill,
            diameter: v.diameter,
            net: v.net.clone(),
            from: v.from,
            to: v.to,
        };
        p.pcb.vias.insert(id, via);
    }
    let broken: Vec<String> = drc::run(&p)
        .findings
        .iter()
        .filter(|f| COPPER_RULES.contains(&f.rule_id.as_str()))
        .map(|f| format!("{} {}", f.rule_id, f.message))
        .collect();
    assert!(broken.is_empty(), "{broken:#?}");
    assert!(copper::analyse(&p).shorts.is_empty());
    p
}

fn wall(p: &mut Project, x: (f64, f64), y: (f64, f64)) {
    let region = Region {
        id: "wall".into(),
        name: "wall".into(),
        outline: rect(x.0, y.0, x.1, y.1),
        layers: vec![],
        forbid: [RegionObject::Tracks, RegionObject::Vias].into(),
        min_track_width: None,
        max_track_width: None,
    };
    p.pcb.regions.insert("wall".into(), region);
}

/// Net IN lies in the left half, OUT in the right one, X has two pads left and one right.
fn halves() -> Project {
    let mut p = board(40.0, 20.0, 2);
    part(
        &mut p,
        "A",
        &[(4.0, 4.0, "IN"), (4.0, 10.0, "X"), (24.0, 4.0, "OUT")],
    );
    part(
        &mut p,
        "B",
        &[
            (12.0, 6.0, "IN"),
            (12.0, 12.0, "X"),
            (34.0, 12.0, "X"),
            (34.0, 6.0, "OUT"),
        ],
    );
    p
}

#[test]
fn a_region_bounds_the_connections_and_the_copper() {
    let p = halves();
    let left = RouterOptions {
        region: Some(rect(0.0, 0.0, 20.0, 20.0)),
        ..Default::default()
    };
    let res = router::route(&p, &left);
    let nets: Vec<&str> = res.outcomes.iter().map(|o| o.net.as_str()).collect();
    assert_eq!(nets, ["IN", "X"]);
    assert!(res.outcomes.iter().all(|o| o.routed), "{:?}", res.outcomes);
    assert_eq!(res.crossing_region, ["X"]);
    let edge = |t: &router::RoutedTrack| t.a.x.max(t.b.x) + t.width / 2;
    assert!(res.tracks.iter().all(|t| edge(t) <= 20_000_000));
    let after = commit(&p, &res);
    // The rest of X and all of OUT are still open.
    assert_eq!(copper::analyse(&after).ratsnest.len(), 2);
}

#[test]
fn no_copper_leaves_the_region_to_get_round_an_obstacle() {
    let mut p = halves();
    wall(&mut p, (7.0, 9.0), (0.0, 16.0));
    // Above the wall there is room, but outside the region.
    let low = RouterOptions {
        nets: Some(vec!["IN".into()]),
        region: Some(rect(0.0, 0.0, 20.0, 15.0)),
        ..Default::default()
    };
    let res = router::route(&p, &low);
    assert!(res.tracks.is_empty());
    assert_eq!(res.outcomes[0].failures.len(), 1);
    let whole = RouterOptions {
        region: None,
        ..low
    };
    let res = router::route(&p, &whole);
    assert!(res.outcomes[0].routed);
    commit(&p, &res);
}

fn autoroute(extra: serde_json::Value) -> Command {
    let mut v = serde_json::json!({"type": "AutoRoute"});
    for (key, value) in extra.as_object().unwrap() {
        v[key] = value.clone();
    }
    serde_json::from_value(v).unwrap()
}

#[test]
fn all_or_nothing_is_a_choice() {
    let mut p = halves();
    // OUT is cut in two.
    wall(&mut p, (28.0, 30.0), (0.0, 20.0));
    let strict = autoroute(serde_json::json!({"allow_partial": false}));
    let why = apply(&mut p.clone(), &strict).err().unwrap().to_string();
    assert!(why.contains("OUT"), "{why}");
    assert!(why.contains("nothing was written"), "{why}");
    let mut kept = p.clone();
    let done = apply(&mut kept, &autoroute(serde_json::json!({}))).unwrap();
    let report = done.route.unwrap();
    assert!(report.routed_connections > 0);
    assert!(report.failed_connections > 0);
    assert!(!kept.pcb.tracks.is_empty());
}

#[test]
fn a_wrong_region_is_refused_with_the_reason() {
    let p = halves();
    for (region, says) in [
        (serde_json::json!({}), "either rect or outline"),
        (
            serde_json::json!({"outline": [{"x": 0, "y": 0}]}),
            "at least 3 points",
        ),
        (
            serde_json::json!({"rect": {"min": {"x": 0, "y": 0}, "max": {"x": 1000000, "y": 0}}}),
            "no area",
        ),
    ] {
        let c = autoroute(serde_json::json!({ "region": region }));
        let why = apply(&mut p.clone(), &c).err().unwrap().to_string();
        assert!(why.contains(says), "{why}");
    }
    let region = RouteRegion {
        rect: Rect::from_points(&rect(0.0, 0.0, 1.0, 1.0)),
        layers: Some(vec![CopperLayer::Top]),
        ..Default::default()
    };
    let region = serde_json::to_value(region).unwrap();
    let c = autoroute(serde_json::json!({"region": region, "layers": ["bottom"]}));
    let why = apply(&mut p.clone(), &c).err().unwrap().to_string();
    assert!(why.contains("no layer"), "{why}");
}

/// Tracks of `OLD` on both layers cut the board: they are named, not "fixed copper".
#[test]
fn the_diagnosis_names_the_tracks_in_the_way() {
    let mut p = halves();
    for (id, layer) in [("top", CopperLayer::Top), ("bot", CopperLayer::Bottom)] {
        let track = Track {
            id: id.into(),
            layer,
            width: 250_000,
            a: Point::mm(8.0, 0.6),
            b: Point::mm(8.0, 19.4),
            net: "OLD".into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(id.into(), track);
    }
    let found = router::diagnose(&p, &RouterOptions::default());
    let of = |net: &str| found.nets.iter().find(|o| o.net == net).unwrap();
    assert!(of("OUT").routed && of("OUT").length_mm > 9.0, "{found:?}");
    let blocked = &of("IN").failures[0];
    assert_eq!(blocked.reason, FailReason::BlockedByRoutes, "{blocked:?}");
    assert_eq!(blocked.blocked_by, ["OLD"]);
    assert!(blocked.at.is_some());
    assert_eq!(found.open_connections, 4);
    assert_eq!(found.routable_connections, 2);
    assert_eq!(found.blocked_by_reason["blocked_by_routes"], 2);
    assert!(found.not_evaluated.is_empty());
}

/// Two-pin parts in rows, each pin wired to one of a far part.
fn busy(parts: usize, w: f64, h: f64) -> Project {
    let mut p = board(w, h, 6);
    let cols = (parts as f64 * w / h).sqrt().ceil() as usize;
    let (dx, dy) = (w / (cols + 1) as f64, h / (parts / cols + 2) as f64);
    for i in 0..parts {
        let x = dx * (1 + i % cols) as f64;
        let y = dy * (1 + i / cols) as f64;
        let to = (i * 37 + 11) % parts;
        let (a, b) = (format!("N{i}"), format!("N{to}"));
        part(&mut p, &format!("R{i}"), &[(x, y, &a), (x + 1.6, y, &b)]);
    }
    p
}

/// Regression: a run given 20 s took 39.5 s. The searches of the pair router and the last try of
/// every net did not look at the clock, and nothing was set aside for the analysis afterwards.
#[test]
fn the_time_limit_is_kept_on_a_large_board() {
    let p = busy(650, 160.0, 120.0);
    let limit = 20;
    let options = RouterOptions {
        max_seconds: Some(limit),
        ..Default::default()
    };
    // The whole command, with its proof of connectivity at the end.
    let command = autoroute(serde_json::json!({ "max_seconds": limit }));
    let begun = Instant::now();
    let res = apply(&mut p.clone(), &command).unwrap().route.unwrap();
    let took = begun.elapsed().as_secs_f64();
    let t = res.timing;
    let _ = writeln!(
        std::io::stderr(),
        "TIMING AutoRoute 650 parts, limit {limit} s: {took:.1} s, {} routed, {} open, {t:?}",
        res.routed_connections,
        res.failed_connections
    );
    assert!(took < limit as f64, "{took:.1} s");
    assert!(res.routed_connections > 0);
    // Regression: it stopped at 12 s of 20, because six analyses were kept back for two.
    assert!(t.reserved_ms <= 4 * t.closing_ms.max(250), "{t:?}");
    if res.failed_connections > 0 {
        let search = (t.limit_ms - t.reserved_ms.min(t.limit_ms / 2)) * 4 / 5;
        assert!(t.search_ms >= search, "{t:?}");
    }
    let begun = Instant::now();
    let found = router::diagnose(&p, &options);
    let took = begun.elapsed().as_secs_f64();
    let _ = writeln!(
        std::io::stderr(),
        "diagnose 650 parts, limit {limit} s: {took:.1} s, {} of {} nets not reached",
        found.not_evaluated.len(),
        found.nets.len() + found.not_evaluated.len()
    );
    assert!(took < limit as f64 * 1.5, "{took:.1} s");
}

/// A killed run leaves its finished nets in the checkpoint, and the next one takes them over
/// where they still break no rule.
#[test]
fn finished_nets_outlive_a_run_that_was_stopped() {
    let p = busy(24, 40.0, 30.0);
    let saved: Arc<Mutex<Checkpoint>> = Arc::default();
    let to = saved.clone();
    let hooks = Hooks {
        save: Some(Arc::new(move |c: &Checkpoint| {
            *to.lock().unwrap() = c.clone();
        })),
        ..Default::default()
    };
    router::with_hooks(hooks, || router::route(&p, &RouterOptions::default()));
    let saved = saved.lock().unwrap().clone();
    assert!(!saved.nets.is_empty() && !saved.tracks.is_empty());

    let seeded = |p: &Project| {
        let hooks = Hooks {
            seed: Some(Arc::new(saved.clone())),
            ..Default::default()
        };
        router::with_hooks(hooks, || router::route(p, &RouterOptions::default()))
    };
    let res = seeded(&p);
    assert_eq!(res.resumed, saved.nets);
    assert!(res.failed_connections.is_empty());
    commit(&p, &res);

    // One saved track now runs through a keep-out: that net is routed again.
    let mut changed = p.clone();
    let hit = &saved.tracks[0];
    let (x, y) = (
        (hit.a.x + hit.b.x) as f64 / 2e6,
        (hit.a.y + hit.b.y) as f64 / 2e6,
    );
    wall(&mut changed, (x - 0.1, x + 0.1), (y - 0.1, y + 0.1));
    let res = seeded(&changed);
    assert!(!res.resumed.contains(&hit.net), "{:?}", res.resumed);
    commit(&changed, &res);
}
