//! Negotiated-congestion routing (ADR-0080): small boards built directly in the IR are routed, the
//! result is put on the board, and EAK's own DRC and copper analysis judge it.

use eak_core::pcb_objects::{Region, RegionObject};
use eak_core::{
    CopperLayer, DiffPairRule, FootprintInstance, LayerKind, PadDef, PadKind, PadShape, Point,
    Project, Rotation, Side, Stackup, Track, Via, Zone, FR4_ER,
};
use eak_engineering::copper;
use eak_engineering::router::{
    self, Direction, FailReason, LayerDirection, RouteResult, RouterOptions,
};
use eak_runtime::Command;
use eak_validation::drc;

/// Rules about copper the router places: clearance, widths, edge, holes and keep-outs.
const COPPER_RULES: [&str; 7] = [
    "DRC-002", "DRC-003", "DRC-005", "DRC-018", "DRC-019", "DRC-021", "DRC-022",
];

fn empty(name: &str, w: f64, h: f64, stackup: Stackup) -> Project {
    let mut p = Project::new(name);
    p.pcb.board.outline = vec![
        Point::mm(0.0, 0.0),
        Point::mm(w, 0.0),
        Point::mm(w, h),
        Point::mm(0.0, h),
    ];
    p.pcb.board.stackup = stackup;
    p
}

fn layers(n: usize, planes: &[usize]) -> Stackup {
    let mut s = match n {
        2 => Stackup::two_layer(1_600_000, 1.0, "FR-4", FR4_ER),
        _ => Stackup::multilayer(n, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER),
    };
    for (i, l) in s.layers.iter_mut().enumerate() {
        l.kind = match planes.contains(&i) {
            true => LayerKind::Plane,
            false => LayerKind::Signal,
        };
    }
    s
}

/// One footprint with an SMD pad of `size` (mm) for each `(x, y, net)`, given in board mm.
fn pads(p: &mut Project, id: &str, side: Side, size: (f64, f64), at: &[(f64, f64, &str)]) {
    let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
    def.id = format!("PADS_{id}");
    def.footprint.pads = at
        .iter()
        .enumerate()
        .map(|(i, (x, y, _))| PadDef {
            number: (i + 1).to_string(),
            kind: PadKind::Smd,
            shape: PadShape::Rect,
            position: Point::mm(*x, *y),
            size_x: (size.0 * 1e6) as i64,
            size_y: (size.1 * 1e6) as i64,
            drill: None,
            mask_expansion: None,
            paste_expansion: None,
            slot: None,
            plated: true,
            side: Default::default(),
        })
        .collect();
    p.pcb.footprints.insert(
        id.into(),
        FootprintInstance {
            id: id.into(),
            symbol_id: format!("sym_{id}"),
            component_id: def.id.clone(),
            refdes: id.into(),
            position: Point::mm(0.0, 0.0),
            rotation: Rotation::R0,
            side,
            pad_nets: at
                .iter()
                .enumerate()
                .map(|(i, (_, _, net))| ((i + 1).to_string(), net.to_string()))
                .collect(),
            locked: false,
        },
    );
    p.library.insert(def.id.clone(), def);
}

fn wall(p: &mut Project, id: &str, x: (f64, f64), y: (f64, f64), on: &[CopperLayer]) {
    let corners = [(x.0, y.0), (x.1, y.0), (x.1, y.1), (x.0, y.1)];
    p.pcb.regions.insert(
        id.into(),
        Region {
            id: id.into(),
            name: id.into(),
            outline: corners.map(|(x, y)| Point::mm(x, y)).to_vec(),
            layers: on.to_vec(),
            forbid: [RegionObject::Tracks, RegionObject::Vias].into(),
            min_track_width: None,
            max_track_width: None,
        },
    );
}

/// Put the route on the board; its copper must break no rule and short nothing.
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

/// Routed completely, and the copper analysis agrees.
fn assert_complete(p: &Project, res: &RouteResult) {
    let after = commit(p, res);
    let open = copper::analyse(&after).ratsnest;
    assert!(
        open.is_empty() && res.failed_connections.is_empty(),
        "open: {open:?}\nreported: {:#?}",
        res.failed_connections
    );
    assert!(res.outcomes.iter().all(|o| o.routed));
}

/// Track length over the straight distance of the connections routed.
fn detour(p: &Project, res: &RouteResult) -> f64 {
    let direct: f64 = copper::analyse(p)
        .ratsnest
        .iter()
        .map(|(_, a, b)| a.dist(*b))
        .sum();
    res.tracks.iter().map(|t| t.a.dist(t.b)).sum::<f64>() / direct
}

fn default_route(p: &Project) -> RouteResult {
    router::route(p, &RouterOptions::default())
}

/// Eight contacts at 0.5 mm pitch with 0.3 mm pads, off any 0.25 mm grid, fanned out to a 1.5 mm
/// column. The old router's inflated grid closed every one of these pads.
fn fine_pitch_board() -> Project {
    let mut p = empty("fine-pitch", 24.0, 16.0, layers(2, &[]));
    let nets: Vec<String> = (0..8).map(|i| format!("D{i}")).collect();
    let conn: Vec<_> = (0..8)
        .map(|i| (6.13, 6.07 + 0.5 * i as f64, nets[i].as_str()))
        .collect();
    let header: Vec<_> = (0..8)
        .map(|i| (18.0, 2.5 + 1.5 * i as f64, nets[i].as_str()))
        .collect();
    pads(&mut p, "J1", Side::Top, (1.2, 0.3), &conn);
    pads(&mut p, "J2", Side::Top, (0.8, 0.8), &header);
    p
}

#[test]
fn pads_at_half_a_millimetre_pitch_are_escaped() {
    let p = fine_pitch_board();
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert_eq!(res.outcomes.len(), 8);
    assert_eq!(res.routed_connections, 8);
    assert!(detour(&p, &res) < 1.2, "ratio {}", detour(&p, &res));
}

/// Six nets in reversed order through a 1.6 mm gap that holds three tracks a layer: the routes
/// that come first have to give way.
#[test]
fn a_full_channel_is_shared_by_ripping_up_routes_in_conflict() {
    let mut p = empty("channel", 30.0, 16.0, layers(2, &[]));
    let nets: Vec<String> = (0..6).map(|i| format!("S{i}")).collect();
    let column = |x: f64, order: &dyn Fn(usize) -> usize| -> Vec<(f64, f64, &str)> {
        (0..6)
            .map(|i| (x, 3.0 + 2.0 * i as f64, nets[order(i)].as_str()))
            .collect()
    };
    let (left, right) = (column(4.0, &|i| i), column(26.0, &|i| 5 - i));
    pads(&mut p, "J1", Side::Top, (1.0, 1.0), &left);
    pads(&mut p, "J2", Side::Top, (1.0, 1.0), &right);
    let both = [CopperLayer::Top, CopperLayer::Bottom];
    wall(&mut p, "low", (14.0, 16.0), (0.0, 7.2), &both);
    wall(&mut p, "high", (14.0, 16.0), (8.8, 16.0), &both);
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert!(res.ripups > 0, "the first routes cannot all stay");
}

#[test]
fn nets_with_nothing_in_the_way_take_no_detour() {
    let mut p = empty("free", 40.0, 30.0, layers(2, &[]));
    let nets: Vec<String> = (0..8).map(|i| format!("F{i}")).collect();
    let left: Vec<_> = (0..8)
        .map(|i| (5.03, 4.0 + 3.0 * i as f64, nets[i].as_str()))
        .collect();
    let right: Vec<_> = (0..8)
        .map(|i| (34.9, 3.11 + 3.2 * i as f64, nets[i].as_str()))
        .collect();
    pads(&mut p, "J1", Side::Top, (1.0, 1.0), &left);
    pads(&mut p, "J2", Side::Top, (1.0, 1.0), &right);
    let res = default_route(&p);
    assert_complete(&p, &res);
    let ratio = detour(&p, &res);
    assert!(ratio < 1.1, "ratio {ratio}");
    assert!(res.vias.is_empty(), "{:?}", res.vias);
}

/// Crossing buses, west to east and south to north.
fn crossing(name: &str, n: usize, planes: &[usize]) -> Project {
    let mut p = empty(name, 24.0, 24.0, layers(n, planes));
    let nets: Vec<(String, String)> = (0..8).map(|i| (format!("H{i}"), format!("V{i}"))).collect();
    let at = |i: usize| 6.5 + 1.5 * i as f64;
    let side = |vertical: bool, far: f64| -> Vec<(f64, f64, &str)> {
        (0..8)
            .map(|i| match vertical {
                true => (at(i), far, nets[i].1.as_str()),
                false => (far, at(i), nets[i].0.as_str()),
            })
            .collect()
    };
    let size = (0.8, 0.8);
    pads(&mut p, "W", Side::Top, size, &side(false, 2.0));
    pads(&mut p, "E", Side::Top, size, &side(false, 22.0));
    pads(&mut p, "S", Side::Top, size, &side(true, 2.0));
    pads(&mut p, "N", Side::Top, size, &side(true, 22.0));
    p
}

/// Length of the tracks on `layer` along x and along y.
fn run_lengths(res: &RouteResult, layer: CopperLayer) -> (f64, f64) {
    let on = res.tracks.iter().filter(|t| t.layer == layer);
    on.fold((0.0, 0.0), |(x, y), t| {
        let (dx, dy) = ((t.a.x - t.b.x).abs() as f64, (t.a.y - t.b.y).abs() as f64);
        (x + dx, y + dy)
    })
}

#[test]
fn four_layers_follow_the_preferred_directions_and_leave_planes_alone() {
    let p = crossing("four", 4, &[1]);
    let opts = |top, bottom| RouterOptions {
        directions: vec![
            LayerDirection {
                layer: CopperLayer::Top,
                direction: top,
            },
            LayerDirection {
                layer: CopperLayer::Bottom,
                direction: bottom,
            },
        ],
        layers: Some(vec![CopperLayer::Top, CopperLayer::Bottom]),
        ..Default::default()
    };
    let res = router::route(&p, &opts(Direction::Horizontal, Direction::Vertical));
    assert_complete(&p, &res);
    let used = |r: &RouteResult, l| r.tracks.iter().any(|t| t.layer == l);
    assert!(!used(&res, CopperLayer::Inner(1)) && !used(&res, CopperLayer::Inner(2)));
    let (x, y) = run_lengths(&res, CopperLayer::Top);
    assert!(x > 2.0 * y, "Top: {x} along x, {y} along y");
    let (x, y) = run_lengths(&res, CopperLayer::Bottom);
    assert!(y > 2.0 * x, "Bottom: {x} along x, {y} along y");

    let turned = router::route(&p, &opts(Direction::Vertical, Direction::Horizontal));
    assert_complete(&p, &turned);
    let (x, y) = run_lengths(&turned, CopperLayer::Top);
    assert!(y > 2.0 * x, "turned Top: {x} along x, {y} along y");
}

#[test]
fn eight_layers_route_complete_without_touching_the_planes() {
    let p = crossing("eight", 8, &[1, 3, 6]);
    let res = default_route(&p);
    assert_complete(&p, &res);
    for plane in [1, 3, 6] {
        let l = CopperLayer::Inner(plane);
        assert!(res.tracks.iter().all(|t| t.layer != l), "{}", l.name());
    }
}

#[test]
fn the_result_depends_on_the_board_only_not_on_object_ids() {
    let p = crossing("same", 2, &[]);
    let first = default_route(&p);
    assert_eq!(first.tracks, default_route(&p).tracks);
    let mut renamed = p.clone();
    renamed.pcb.footprints = p
        .pcb
        .footprints
        .into_values()
        .enumerate()
        .map(|(i, mut f)| {
            f.id = format!("other{}", 9 - i);
            (f.id.clone(), f)
        })
        .collect();
    let second = default_route(&renamed);
    assert_eq!(first.tracks, second.tracks);
    assert_eq!(first.vias, second.vias);
}

#[test]
fn every_open_connection_has_a_typed_reason() {
    // A pad on the bottom while only Top may be routed on.
    let mut p = empty("layer", 20.0, 10.0, layers(2, &[]));
    pads(&mut p, "A", Side::Top, (1.0, 1.0), &[(4.0, 5.0, "X")]);
    pads(&mut p, "B", Side::Bottom, (1.0, 1.0), &[(-14.0, 5.0, "X")]);
    let top_only = RouterOptions {
        layers: Some(vec![CopperLayer::Top]),
        ..Default::default()
    };
    let res = router::route(&p, &top_only);
    assert_eq!(res.outcomes.len(), 1);
    let f = &res.outcomes[0].failures[0];
    assert_eq!(f.reason, FailReason::LayerNotAllowed, "{f:?}");

    // Copper of another net 0.1 mm away on every side of a pad.
    let mut p = empty("boxed", 20.0, 10.0, layers(2, &[]));
    let size = (0.5, 0.5);
    let ring = [
        (4.0, 5.0, "X"),
        (3.4, 5.0, "G"),
        (4.6, 5.0, "G"),
        (4.0, 4.4, "G"),
        (4.0, 5.6, "G"),
    ];
    pads(&mut p, "A", Side::Top, size, &ring);
    pads(&mut p, "B", Side::Top, size, &[(14.0, 5.0, "X")]);
    let only_x = RouterOptions {
        nets: Some(vec!["X".into()]),
        ..Default::default()
    };
    let res = router::route(&p, &only_x);
    let f = &res.outcomes[0].failures[0];
    assert_eq!(f.reason, FailReason::PadNotEscapable, "{f:?}");
    assert!(f.at.is_some(), "{f:?}");
}

/// Two rows of 0.2 mm pads at 0.4 mm pitch, nets N0 to N5 straight across.
fn fine_rows(stackup: Stackup) -> Project {
    let mut p = empty("fine", 30.0, 16.0, stackup);
    let nets = ["N0", "N1", "N2", "N3", "N4", "N5"];
    let row = |x: f64| [0, 1, 2, 3, 4, 5].map(|k| (x, 6.0 + 0.4 * k as f64, nets[k]));
    pads(&mut p, "U1", Side::Top, (0.8, 0.2), &row(5.0));
    pads(&mut p, "U2", Side::Top, (0.8, 0.2), &row(25.0));
    p
}

/// Pads of 0.4 mm pitch that no grid line meets are left straight, all of them.
#[test]
fn off_grid_pads_at_0_4_mm_pitch_are_escaped() {
    let mut p = fine_rows(layers(2, &[]));
    for f in p.pcb.footprints.values_mut() {
        f.position = Point::new(f.position.x + 37_000, f.position.y + 53_000);
    }
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert_eq!(count(&commit(&p, &res), "DRC-002"), 0);
}

/// A track wider than the pads let out leaves them narrow and is wide everywhere else.
#[test]
fn a_wide_track_necks_down_at_fine_pitch_pads_only() {
    let mut p = fine_rows(layers(2, &[]));
    p.constraints.default_class.track_width = 300_000;
    let res = default_route(&p);
    assert_complete(&p, &res);
    let narrow: Vec<_> = res.tracks.iter().filter(|t| t.width < 300_000).collect();
    assert!(!narrow.is_empty());
    assert!(narrow.iter().all(|t| t.width == 150_000), "{narrow:?}");
    let length = |ts: &[&router::RoutedTrack]| ts.iter().map(|t| t.a.dist(t.b)).sum::<f64>();
    let all: Vec<_> = res.tracks.iter().collect();
    assert!(length(&narrow) < 0.25 * length(&all));
    assert_eq!(count(&commit(&p, &res), "DRC-001"), 0);

    // Also with a declared current that needs more than the pads let out: they are branches.
    for k in 0..6 {
        p.constraints.net_currents_a.insert(format!("N{k}"), 1.5);
    }
    let res = default_route(&p);
    assert!(res.tracks.iter().any(|t| t.width == 150_000));
    assert!(res.tracks.iter().any(|t| t.width > 300_000));
}

/// "50 ohm" on a net class is enough: the tracks get the width the stack-up asks for.
#[test]
fn a_class_with_a_target_impedance_is_routed_to_it() {
    let mut p = fine_rows(Stackup::template(4, 1_600_000, "FR-4", FR4_ER));
    let mut class = p.constraints.default_class.clone();
    class.name = "RF".into();
    class.nets = (0..6).map(|k| format!("N{k}")).collect();
    class.target_z0_ohm = Some(50.0);
    p.constraints.net_classes.push(class);
    let res = default_route(&p);
    assert_complete(&p, &res);
    let done = commit(&p, &res);
    assert_eq!(count(&done, "DRC-031"), 0, "{:?}", drc::run(&done).findings);
    assert_eq!(count(&done, "DRC-001"), 0);
    let wide = res.tracks.iter().map(|t| t.width).max().unwrap();
    assert!(wide > p.constraints.default_class.track_width, "{wide}");
}

#[test]
fn auto_route_commands_written_before_the_options_still_decode() {
    let old: Command = serde_json::from_str(r#"{"type":"AutoRoute","nets":["A"]}"#).unwrap();
    let Command::AutoRoute { nets, options } = &old else {
        panic!("{old:?}");
    };
    assert_eq!(nets.as_deref(), Some(&["A".to_string()][..]));
    assert_eq!(options, &Default::default());
    // Unset options are not written, so an older reader sees the command it knows.
    let json = serde_json::to_value(&old).unwrap();
    assert_eq!(
        json,
        serde_json::json!({"type": "AutoRoute", "nets": ["A"]})
    );
}

/// A net and its ball (column, row) in either grid.
type Balls<'a> = (&'a str, (usize, usize), (usize, usize));

/// Two 6 x 6 ball grids at 0.8 mm pitch; the balls named in `nets` (column, row) carry a net.
fn ball_grids(nets: &[Balls]) -> Project {
    let mut p = empty("balls", 40.0, 16.0, layers(4, &[1]));
    let grid = |x0: f64, pick: &dyn Fn(usize) -> (usize, usize)| -> Vec<(f64, f64, &str)> {
        let mut out = vec![];
        for r in 0..6 {
            for c in 0..6 {
                let net = (0..nets.len()).find(|&k| pick(k) == (c, r));
                let at = (x0 + 0.8 * c as f64, 6.0 + 0.8 * r as f64);
                out.push((at.0, at.1, net.map_or("GND", |k| nets[k].0)));
            }
        }
        out
    };
    let left = grid(5.0, &|k| nets[k].1);
    let right = grid(31.0, &|k| nets[k].2);
    pads(&mut p, "U1", Side::Top, (0.4, 0.4), &left);
    pads(&mut p, "U2", Side::Top, (0.4, 0.4), &right);
    p.constraints.default_class.track_width = 125_000;
    p.constraints.default_class.clearance = 100_000;
    p.constraints.default_class.via_drill = 200_000;
    p.constraints.default_class.via_diameter = 400_000;
    p.constraints.min_track_width = 100_000;
    p.constraints.min_clearance = 100_000;
    p.constraints.min_drill = 200_000;
    p.constraints.min_annular_ring = 100_000;
    p
}

fn declare(p: &mut Project, gap: Option<i64>) {
    p.constraints.diff_pairs.push(DiffPairRule {
        positive: "SER_P".into(),
        negative: "SER_N".into(),
        width: Some(125_000),
        gap,
        target_zdiff_ohm: None,
        zdiff_tolerance_pct: None,
        max_skew: Some(100_000),
    });
}

#[test]
fn a_declared_pair_couples_between_two_ball_grids() {
    let balls = [("SER_P", (4, 2), (1, 2)), ("SER_N", (4, 3), (1, 3))];
    let mut p = ball_grids(&balls);
    declare(&mut p, Some(150_000));
    let opts = RouterOptions {
        nets: Some(vec!["SER_P".into(), "SER_N".into()]),
        ..Default::default()
    };
    let res = router::route(&p, &opts);
    assert!(res.failed_connections.is_empty(), "{:?}", res.outcomes);
    commit(&p, &res);
    let pair = &res.pairs[0];
    assert!(pair.coupled && pair.not_coupled.is_none(), "{pair:?}");
    assert!(pair.coupled_fraction > 0.6, "{pair:?}");
    assert_eq!(pair.skew_within_tolerance, Some(true), "{pair:?}");
}

/// A pair that cannot be routed coupled (no gap known) still gets members of equal length.
#[test]
fn members_routed_alone_are_still_matched_in_length() {
    let mut p = empty("alone", 30.0, 20.0, layers(2, &[]));
    let size = (0.8, 0.8);
    let left = [(4.0, 6.0, "SER_P"), (4.0, 14.0, "SER_N")];
    let right = [(24.0, 6.0, "SER_P"), (20.0, 14.0, "SER_N")];
    pads(&mut p, "J1", Side::Top, size, &left);
    pads(&mut p, "J2", Side::Top, size, &right);
    declare(&mut p, None);
    let res = default_route(&p);
    assert_complete(&p, &res);
    let length = |net: &str| -> f64 {
        let own = res.tracks.iter().filter(|t| t.net == net);
        own.map(|t| t.a.dist(t.b)).sum()
    };
    let skew = (length("SER_P") - length("SER_N")).abs();
    assert!(skew <= 100_000.0, "skew {skew} nm: {:?}", res.notes);
}

/// A small board uses the finest grid only when the quick one leaves something open.
#[test]
fn the_finest_grid_is_used_only_where_the_quick_one_fails() {
    let mut p = empty("quick", 20.0, 10.0, layers(2, &[]));
    let ends = [(3.0, 5.0, "A"), (17.0, 5.0, "A")];
    pads(&mut p, "J1", Side::Top, (1.0, 1.0), &ends);
    let res = router::route(&p, &RouterOptions::default());
    assert_complete(&p, &res);
    assert_eq!(res.grid_pitch, 100_000);
    // Pads from edge to edge on both layers (x is mirrored on the bottom): no grid gets past.
    pads(&mut p, "W1", Side::Top, (1.0, 9.9), &[(10.0, 5.0, "W1")]);
    pads(
        &mut p,
        "W2",
        Side::Bottom,
        (1.0, 9.9),
        &[(-10.0, 5.0, "W2")],
    );
    let res = router::route(&p, &RouterOptions::default());
    assert_eq!(res.failed_connections.len(), 1);
    assert_eq!(res.grid_pitch, 50_000);
}

fn count(p: &Project, rule: &str) -> usize {
    let report = drc::run(p);
    report.findings.iter().filter(|f| f.rule_id == rule).count()
}

#[test]
fn vias_keep_off_smd_pads_and_one_placed_there_is_reported() {
    let p = crossing("dogbone", 2, &[]);
    let res = default_route(&p);
    assert_complete(&p, &res);
    let mut p = commit(&p, &res);
    assert!(!res.vias.is_empty());
    assert_eq!(count(&p, "DRC-036"), 0);
    let mut via = p.pcb.vias.values().next().unwrap().clone();
    via.id = "by_hand".into();
    via.position = Point::mm(2.0, 6.5);
    via.net = "H0".into();
    p.pcb.vias.insert(via.id.clone(), via);
    assert_eq!(count(&p, "DRC-036"), 1);
}

/// Walls on Top close in one pad, so a via on it is the only way out.
#[test]
fn a_via_goes_on_a_pad_only_when_vias_are_filled() {
    let mut p = empty("boxed", 20.0, 10.0, layers(2, &[]));
    let ends = [(5.0, 5.0, "SIG"), (15.0, 5.0, "SIG")];
    pads(&mut p, "J1", Side::Top, (1.2, 1.2), &ends);
    let top = [CopperLayer::Top];
    wall(&mut p, "west", (3.8, 4.2), (3.8, 6.2), &top);
    wall(&mut p, "east", (5.8, 6.2), (3.8, 6.2), &top);
    wall(&mut p, "south", (3.8, 6.2), (3.8, 4.2), &top);
    wall(&mut p, "north", (3.8, 6.2), (5.8, 6.2), &top);
    // Not without being told so.
    let res = default_route(&p);
    assert_eq!(res.failed_connections.len(), 1);
    assert!(res.vias.is_empty());
    let told = |n: &String| n.contains("vias_filled_capped");
    assert!(res.notes.iter().any(told), "{:?}", res.notes);
    p.manufacturing.vias_filled_capped = true;
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert!(res.notes.iter().any(|n| n.contains("DRC-036")));
    let mut done = commit(&p, &res);
    assert_eq!(count(&done, "DRC-036"), 0);
    done.manufacturing.vias_filled_capped = false;
    assert!(count(&done, "DRC-036") >= 1);
}

/// A pair on an otherwise empty board whose gap is below the clearance of its net class.
#[test]
fn a_simple_pair_runs_at_its_gap_below_the_class_clearance() {
    let mut p = empty("usb", 30.0, 14.0, layers(4, &[1, 2]));
    p.constraints.min_clearance = 150_000;
    p.constraints.default_class.clearance = 200_000;
    let ends = |x: f64| [(x, 6.0, "SER_P"), (x, 6.5, "SER_N")];
    pads(&mut p, "J1", Side::Top, (1.0, 0.3), &ends(5.0));
    pads(&mut p, "J2", Side::Top, (1.0, 0.3), &ends(24.0));
    declare(&mut p, Some(150_000));
    p.constraints.diff_pairs[0].width = Some(250_000);
    let res = default_route(&p);
    assert_complete(&p, &res);
    let pair = &res.pairs[0];
    assert!(pair.coupled && pair.coupled_fraction > 0.8, "{pair:?}");
    assert_eq!(count(&commit(&p, &res), "DRC-037"), 0);
}

#[test]
fn a_declared_pair_that_runs_apart_is_reported() {
    let mut p = empty("apart", 30.0, 20.0, layers(2, &[]));
    declare(&mut p, Some(150_000));
    for (net, y) in [("SER_P", 5.0), ("SER_N", 15.0)] {
        let track = Track {
            id: net.into(),
            layer: CopperLayer::Top,
            width: 125_000,
            a: Point::mm(5.0, y),
            b: Point::mm(25.0, y),
            net: net.into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(track.id.clone(), track);
    }
    assert_eq!(count(&p, "DRC-037"), 1);
}

/// GND is whole before the run: only its pour joins the pads, and the one route cuts it in two. The
/// pads are too close to the board edge for a way around them.
#[test]
fn a_pour_the_new_routes_cut_apart_is_a_failed_connection() {
    let mut p = empty("cut", 20.0, 10.0, layers(2, &[]));
    let gnd = [(0.8, 5.0, "GND"), (19.2, 5.0, "GND")];
    pads(&mut p, "J1", Side::Top, (1.0, 1.0), &gnd);
    let sig = [(10.0, 0.8, "SIG"), (10.0, 9.2, "SIG")];
    pads(&mut p, "J2", Side::Top, (1.0, 1.0), &sig);
    let zone = Zone {
        id: "pour".into(),
        layer: CopperLayer::Top,
        net: "GND".into(),
        outline: p.pcb.board.outline.clone(),
        clearance: 200_000,
    };
    p.pcb.zones.insert(zone.id.clone(), zone);
    let open = copper::analyse(&p).ratsnest;
    assert!(open.iter().all(|c| c.0 == "SIG"), "{open:?}");
    let top_only = RouterOptions {
        layers: Some(vec![CopperLayer::Top]),
        ..Default::default()
    };
    let res = router::route(&p, &top_only);
    let failed = &res.failed_connections;
    assert_eq!(failed.len(), 1, "{:?}", res.outcomes);
    assert_eq!(failed[0].0, "GND");
}

/// D+ and D- from a USB-C receptacle (two pads each, interleaved) through an ESD array to a
/// microcontroller, with the pads around them, as on a real board.
fn usb_c_board(name: &str, stackup: Stackup) -> Project {
    let mut p = empty(name, 50.0, 35.0, stackup);
    p.constraints.min_clearance = 150_000;
    p.constraints.default_class.clearance = 200_000;
    let row = |n: usize, x: f64, y: f64, dx: f64, dy: f64, tag: &str| -> Vec<(f64, f64, String)> {
        let at = |i: usize| (x + dx * i as f64, y + dy * i as f64, format!("{tag}{i}"));
        (0..n).map(at).collect()
    };
    let mut put = |id: &str, size: (f64, f64), row: &[(f64, f64, String)]| {
        let at: Vec<(f64, f64, &str)> = row.iter().map(|(x, y, n)| (*x, *y, n.as_str())).collect();
        pads(&mut p, id, Side::Top, size, &at);
    };
    let mut j1 = row(8, 17.25, 6.725, 0.5, 0.0, "J");
    for (i, net) in [(2, "SER_N"), (3, "SER_P"), (4, "SER_N"), (5, "SER_P")] {
        j1[i].2 = net.into();
    }
    put("J1", (0.3, 1.45), &j1);
    let mut u1 = row(3, 14.15, 8.7, 0.95, 0.0, "E");
    u1.extend(row(3, 14.15, 10.9, 0.95, 0.0, "F"));
    for (i, net) in [(0, "SER_P"), (2, "SER_N"), (3, "SER_P"), (5, "SER_N")] {
        u1[i].2 = net.into();
    }
    put("U1", (0.6, 1.1), &u1);
    let mut left = row(12, 16.25, 16.25, 0.0, 0.5, "L");
    left[3].2 = "SER_P".into();
    left[4].2 = "SER_N".into();
    put("U2L", (1.2, 0.3), &left);
    put("U2B", (0.3, 1.2), &row(12, 17.75, 14.75, 0.5, 0.0, "B"));
    let mut r20 = row(2, 13.7, 18.5, 1.0, 0.0, "R");
    r20[1].2 = "SER_P".into();
    put("R20", (0.6, 0.6), &r20);
    declare(&mut p, Some(150_000));
    let pair = &mut p.constraints.diff_pairs[0];
    pair.width = Some(250_000);
    pair.max_skew = Some(2_000_000);
    p
}

/// Share of the pair's length outside its breakouts (1.5 mm around its pads) that runs coupled.
fn coupled_outside_breakouts(p: &Project, res: &RouteResult) -> f64 {
    let own = |net: &str| net == "SER_P" || net == "SER_N";
    let copper = copper::obstacles(p);
    let pads: Vec<Point> = copper
        .iter()
        .filter(|it| own(&it.net))
        .map(|it| it.shape.bbox().center())
        .collect();
    let mut pieces = [vec![], vec![]];
    for t in res.tracks.iter().filter(|t| own(&t.net)) {
        let n = (t.a.dist(t.b) / 100_000.0).ceil().max(1.0) as i64;
        let at = |i: i64| {
            let (dx, dy) = (t.b.x - t.a.x, t.b.y - t.a.y);
            Point::new(t.a.x + dx * i / n, t.a.y + dy * i / n)
        };
        for i in 0..n {
            let (a, b) = (at(i), at(i + 1));
            if pads.iter().all(|q| q.dist(a) > 1_500_000.0) {
                pieces[usize::from(t.net == "SER_N")].push((t.layer, a, b, t.width));
            }
        }
    }
    router::coupled_share(&pieces[0], &pieces[1], 150_000).0
}

/// Coupled without a skew limit; with one, length matched, which takes the members apart again.
#[test]
fn a_usb_c_pair_stays_coupled_through_its_esd_array() {
    for (name, stackup) in [("usb2", layers(2, &[])), ("usb4", layers(4, &[1, 2]))] {
        for limit in [None, Some(2_000_000)] {
            let mut p = usb_c_board(name, stackup.clone());
            p.constraints.diff_pairs[0].max_skew = limit;
            let res = default_route(&p);
            assert_complete(&p, &res);
            let share = coupled_outside_breakouts(&p, &res);
            let vias = |net: &str| res.vias.iter().filter(|v| v.net == net).count();
            let vias = (vias("SER_P"), vias("SER_N"));
            let pair = &res.report().pairs[0];
            let seen = format!("{name} {limit:?}: {share:.3} {vias:?} {pair:?}");
            assert!(limit.is_some() || share >= 0.8, "{seen}");
            assert!(vias.0 <= 2 && vias.1 <= 2, "{seen}");
            assert!(pair.fully_routed && !pair.layers.is_empty(), "{seen}");
            // The report says of the coupled length what DRC-037 says, and nothing else is unmet.
            let done = commit(&p, &res);
            let found = drc::run(&done).findings.into_iter();
            let apart = found.filter(|f| f.rule_id == "DRC-037" && f.message.contains("coupled"));
            let apart = vec![router::PairUnmet::Coupling; apart.count()];
            assert_eq!(pair.unmet, apart, "{seen}");
            assert_eq!(count(&done, "DRC-024"), 0);
        }
    }
}

/// A wall keeps the members apart from end to end: routed, matched, and still not a pair.
#[test]
fn a_pair_that_could_not_run_coupled_says_so() {
    let mut p = empty("apart", 30.0, 20.0, layers(2, &[]));
    let ends = [
        (5.0, 5.0, "SER_P"),
        (5.0, 15.0, "SER_N"),
        (25.0, 5.0, "SER_P"),
        (25.0, 15.0, "SER_N"),
    ];
    pads(&mut p, "J1", Side::Top, (0.6, 0.6), &ends);
    declare(&mut p, Some(150_000));
    let both = [CopperLayer::Top, CopperLayer::Bottom];
    wall(&mut p, "middle", (0.05, 29.95), (9.0, 11.0), &both);
    let res = default_route(&p);
    assert_complete(&p, &res);
    let pair = &res.report().pairs[0];
    assert!(pair.fully_routed, "{pair:?}");
    assert_eq!(pair.unmet, [router::PairUnmet::Coupling]);
    // First of the notes, of which `AutoRoute` passes on ten.
    assert!(res.notes[0].contains("DRC-037"), "{:?}", res.notes);
    assert_eq!(count(&commit(&p, &res), "DRC-037"), 1);
}

/// A pair laid before the run is reported too, and a limit nobody can judge is not a met one.
#[test]
fn a_pair_the_run_did_not_touch_is_still_judged() {
    let laid = |y: f64, end: f64| {
        let mut p = empty("laid", 30.0, 20.0, layers(2, &[]));
        declare(&mut p, Some(150_000));
        for (net, y, end) in [("SER_P", 5.0, 25.0), ("SER_N", y, end)] {
            let track = Track {
                id: net.into(),
                layer: CopperLayer::Top,
                width: 125_000,
                a: Point::mm(5.0, y),
                b: Point::mm(end, y),
                net: net.into(),
                arc_deg: None,
            };
            p.pcb.tracks.insert(track.id.clone(), track);
        }
        let sig = [(5.0, 18.0, "SIG"), (12.0, 18.0, "SIG")];
        pads(&mut p, "J1", Side::Top, (0.6, 0.6), &sig);
        p
    };
    use router::PairUnmet::{Coupling, Impedance, Skew};
    let res = default_route(&laid(12.0, 15.0));
    let pair = &res.report().pairs[0];
    assert_eq!(pair.unmet, [Skew, Coupling], "{pair:?}");
    assert!(pair.not_evaluated.is_empty(), "{pair:?}");

    // No reference plane, so the impedance has no estimate.
    let mut p = laid(5.275, 25.0);
    p.constraints.diff_pairs[0].target_zdiff_ohm = Some(90.0);
    p.constraints.diff_pairs[0].zdiff_tolerance_pct = Some(10.0);
    let res = default_route(&p);
    let pair = &res.report().pairs[0];
    assert!(pair.unmet.is_empty(), "{pair:?}");
    assert_eq!(pair.not_evaluated, [Impedance], "{pair:?}");
}

/// Between two walls there is no room for a serpentine, so the skew is reported as not met.
#[test]
fn a_pair_that_misses_its_skew_limit_says_so() {
    let mut p = empty("skew", 30.0, 10.0, layers(2, &[]));
    let ends = [
        (5.0, 4.0, "SER_P"),
        (5.0, 4.6, "SER_N"),
        (25.0, 4.0, "SER_P"),
        (22.0, 4.6, "SER_N"),
    ];
    pads(&mut p, "J1", Side::Top, (0.3, 0.3), &ends);
    declare(&mut p, Some(150_000));
    let both = [CopperLayer::Top, CopperLayer::Bottom];
    wall(&mut p, "low", (0.5, 29.5), (3.0, 3.8), &both);
    wall(&mut p, "high", (0.5, 29.5), (4.8, 5.6), &both);
    let res = default_route(&p);
    assert_complete(&p, &res);
    let pair = &res.report().pairs[0];
    assert_eq!(pair.unmet, [router::PairUnmet::Skew]);
    assert_eq!(count(&commit(&p, &res), "DRC-024"), 1);
}

/// A hole inside a tab is a thermal via; one that cuts the tab's edge is a defect.
#[test]
fn a_hole_that_cuts_the_edge_of_a_tab_is_reported() {
    let mut p = empty("tab", 20.0, 10.0, layers(2, &[]));
    pads(&mut p, "U1", Side::Top, (3.0, 3.0), &[(10.0, 5.0, "GND")]);
    let mut via = |id: &str, x: f64| {
        let via = eak_core::Via {
            id: id.into(),
            position: Point::mm(x, 5.0),
            drill: 300_000,
            diameter: 600_000,
            net: "GND".into(),
            from: CopperLayer::Top,
            to: CopperLayer::Bottom,
        };
        p.pcb.vias.insert(id.into(), via);
    };
    via("inside", 10.0);
    via("cut", 11.5);
    let report = drc::run(&p);
    let mut found = report.findings.iter().filter(|f| f.rule_id == "DRC-036");
    assert_eq!(found.next().unwrap().objects[0], "cut");
    assert!(found.next().is_none());
}

/// Four nets of one bus, each 2 mm longer than the last: matched after AutoRoute, and an error
/// where there is no room for it.
#[test]
fn a_length_group_is_matched_or_reported() {
    let nets = ["D0", "D1", "D2", "D3"];
    let bus = |walls: bool| {
        let mut p = empty("bus", 40.0, 30.0, layers(2, &[]));
        let row = |x: f64, step: f64| {
            [0, 1, 2, 3].map(|k| (x + step * k as f64, 5.0 + 5.0 * k as f64, nets[k]))
        };
        pads(&mut p, "U1", Side::Top, (0.6, 0.6), &row(5.0, 0.0));
        pads(&mut p, "U2", Side::Top, (0.6, 0.6), &row(25.0, 2.0));
        p.constraints.length_groups.push(eak_core::LengthGroupRule {
            name: "DATA".into(),
            nets: nets.map(String::from).to_vec(),
            tolerance: Some(500_000),
            ..Default::default()
        });
        if walls {
            let both = [CopperLayer::Top, CopperLayer::Bottom];
            wall(&mut p, "below", (3.0, 27.0), (4.0, 4.6), &both);
            wall(&mut p, "above", (3.0, 27.0), (5.4, 6.0), &both);
        }
        p
    };
    let p = bus(false);
    let res = default_route(&p);
    assert_complete(&p, &res);
    let done = commit(&p, &res);
    assert_eq!(count(&done, "DRC-040"), 0, "{:?}", res.notes);
    let state = |p: &Project| drc::run(p).state_of("DRC-040");
    assert_eq!(state(&done), eak_validation::CheckState::Pass);
    assert!(res.notes.iter().any(|n| n.contains("serpentines added")));
    // Nothing routed: nobody can say.
    assert_eq!(state(&p), eak_validation::CheckState::Unknown);

    let p = bus(true);
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert_eq!(count(&commit(&p, &res), "DRC-040"), 1);
    let told = |n: &String| n.contains("D0 is") && n.contains("DRC-040");
    assert!(res.notes.iter().any(told), "{:?}", res.notes);
}

/// Nobody declared the USB pair: DRC and AutoRoute both ask for it, until it is declared.
#[test]
fn a_fast_pair_nobody_declared_is_named() {
    let mut p = empty("usb", 30.0, 20.0, layers(2, &[]));
    let row = |x: f64| [(x, 8.0, "USB_DP"), (x, 9.0, "USB_DN"), (x, 12.0, "LED_P")];
    pads(&mut p, "J1", Side::Top, (0.6, 0.4), &row(5.0));
    pads(&mut p, "U1", Side::Top, (0.6, 0.4), &row(25.0));
    let res = default_route(&p);
    assert!(res.notes[0].contains("SetDiffPair"), "{:?}", res.notes);
    let done = commit(&p, &res);
    let report = drc::run(&done);
    let found = report.findings.iter().find(|f| f.rule_id == "DRC-037");
    assert!(found.unwrap().message.contains("USB_DP and USB_DN"));
    p.constraints.diff_pairs.push(DiffPairRule {
        positive: "USB_DP".into(),
        negative: "USB_DN".into(),
        width: None,
        gap: Some(200_000),
        target_zdiff_ohm: None,
        zdiff_tolerance_pct: None,
        max_skew: None,
    });
    let res = default_route(&p);
    assert!(!res.notes.iter().any(|n| n.contains("not declared: routed")));
}

/// At 0.8 mm pitch a via fits between four balls: none touches a ball.
#[test]
fn balls_with_room_between_them_fan_out_beside_the_ball() {
    let balls: Vec<Balls> = vec![
        ("A", (2, 2), (3, 3)),
        ("B", (3, 2), (2, 3)),
        ("C", (2, 3), (3, 2)),
        ("D", (3, 3), (2, 2)),
    ];
    let mut p = ball_grids(&balls);
    for def in p.library.values_mut() {
        for pad in &mut def.footprint.pads {
            pad.shape = eak_core::library::PadShape::Circle;
        }
    }
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert!(!res.vias.is_empty());
    assert_eq!(count(&commit(&p, &res), "DRC-036"), 0);
}

/// 5 A along a strip too narrow for the 2.8 mm track it needs: the report asks for a copper area.
#[test]
fn a_current_no_track_can_carry_asks_for_a_pour() {
    let mut p = empty("bms", 60.0, 3.0, layers(2, &[]));
    let ends = [(10.0, 1.5, "BAT"), (50.0, 1.5, "BAT")];
    pads(&mut p, "J1", Side::Top, (1.5, 1.5), &ends);
    p.constraints.temp_rise_c = 10.0;
    p.constraints.net_currents_a.insert("BAT".into(), 5.0);
    let res = default_route(&p);
    let f = &res
        .outcomes
        .iter()
        .find(|o| o.net == "BAT")
        .unwrap()
        .failures[0];
    assert_eq!(f.reason, FailReason::PourNeeded, "{f:?}");
    let pour = f.pour.as_ref().unwrap();
    assert!(pour.width > 2_500_000 && pour.vias > 1, "{pour:?}");
    let area = eak_core::Rect::from_points(&pour.outline).unwrap();
    assert!(area.contains(Point::mm(10.0, 1.5)) && area.contains(Point::mm(50.0, 1.5)));
    // The zone it asks for joins the net.
    let zone = eak_core::Zone {
        id: "z".into(),
        layer: pour.layer,
        net: pour.net.clone(),
        outline: pour.outline.clone(),
        clearance: 200_000,
    };
    p.pcb.zones.insert("z".into(), zone);
    assert!(copper::analyse(&p).ratsnest.is_empty());
}

/// A 10 A pour from edge to edge between two signal pads: the signal goes under it, or stays open
/// when it may not. A track laid across it is an error.
#[test]
fn a_signal_does_not_cut_a_pour_that_carries_a_load() {
    let mut p = empty("bus", 40.0, 20.0, layers(2, &[]));
    let ends = [(5.0, 10.0, "SIG"), (35.0, 10.0, "SIG")];
    pads(&mut p, "J1", Side::Top, (1.0, 1.0), &ends);
    let load = [(20.0, 3.0, "24V"), (20.0, 17.0, "24V")];
    pads(&mut p, "J2", Side::Top, (2.0, 2.0), &load);
    p.constraints.net_currents_a.insert("24V".into(), 10.0);
    let zone = eak_core::Zone {
        id: "bus".into(),
        layer: CopperLayer::Top,
        net: "24V".into(),
        outline: [(15.0, 0.0), (25.0, 0.0), (25.0, 20.0), (15.0, 20.0)]
            .map(|(x, y)| Point::mm(x, y))
            .to_vec(),
        clearance: 200_000,
    };
    p.pcb.zones.insert("bus".into(), zone);
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert_eq!(count(&commit(&p, &res), "DRC-041"), 0);

    let top_only = RouterOptions {
        layers: Some(vec![CopperLayer::Top]),
        ..Default::default()
    };
    let res = router::route(&p, &top_only);
    assert_eq!(res.failed_connections.len(), 1);
    assert!(res.failed_connections[0].3.contains("24V pour"), "{res:?}");

    let track = Track {
        id: "cut".into(),
        layer: CopperLayer::Top,
        width: 200_000,
        a: Point::mm(5.0, 10.0),
        b: Point::mm(35.0, 10.0),
        net: "SIG".into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert("cut".into(), track);
    assert_eq!(count(&p, "DRC-041"), 1);
}

/// The straight way of a slow net leads between the pads of a coupling capacitor of a pair.
#[test]
fn a_slow_net_keeps_out_from_under_the_coupling_capacitors_of_a_pair() {
    let mut p = empty("caps", 30.0, 20.0, layers(2, &[]));
    declare(&mut p, Some(150_000));
    let cap = [(14.0, 10.0, "SER_P"), (16.0, 10.0, "OUT_P")];
    pads(&mut p, "C1", Side::Top, (0.6, 0.6), &cap);
    let slow = [(15.0, 3.0, "SLOW"), (15.0, 17.0, "SLOW")];
    pads(&mut p, "J1", Side::Top, (1.0, 1.0), &slow);
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert_eq!(count(&commit(&p, &res), "DRC-041"), 0);
    let track = Track {
        id: "under".into(),
        layer: CopperLayer::Top,
        width: 200_000,
        a: Point::mm(15.0, 3.0),
        b: Point::mm(15.0, 17.0),
        net: "SLOW".into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert("under".into(), track);
    assert_eq!(count(&p, "DRC-041"), 1);
}

/// A memory bus nobody declared is asked for, until it is a length group.
#[test]
fn a_bus_named_like_a_memory_interface_is_asked_for() {
    let mut p = empty("sdram", 40.0, 30.0, layers(2, &[]));
    let nets = ["SDRAM_D0", "SDRAM_D1", "SDRAM_D2", "SDRAM_D3"];
    let row = |x: f64| [0, 1, 2, 3].map(|k| (x, 5.0 + 5.0 * k as f64, nets[k]));
    pads(&mut p, "U1", Side::Top, (0.6, 0.6), &row(5.0));
    pads(&mut p, "U2", Side::Top, (0.6, 0.6), &row(25.0));
    let asked = |p: &Project| {
        let report = drc::run(p);
        let mut found = report.findings.iter().filter(|f| f.rule_id == "DRC-040");
        found.any(|f| f.message.contains("SDRAM_D*"))
    };
    assert!(asked(&p));
    p.constraints.length_groups.push(eak_core::LengthGroupRule {
        name: "DATA".into(),
        nets: nets.map(String::from).to_vec(),
        ..Default::default()
    });
    assert!(!asked(&p));
}

/// Without time to negotiate every net still gets its one try, and nothing breaks a rule.
#[test]
fn a_run_without_time_returns_what_it_has() {
    let p = fine_rows(layers(2, &[]));
    let hurried = RouterOptions {
        max_seconds: Some(0),
        ..Default::default()
    };
    let res = router::route(&p, &hurried);
    assert!(res.effort_exhausted);
    assert!(!res.tracks.is_empty());
    assert_eq!(count(&commit(&p, &res), "DRC-002"), 0);
}

/// A net of 18.8 mm wide tracks that has no way out, among a hundred tracks from an earlier run: every try to push
/// them aside went over the whole board for every cell, which took more than ten minutes.
#[test]
fn a_wide_net_among_old_tracks_does_not_hang() {
    let mut p = empty("buck", 100.0, 80.0, layers(4, &[]));
    let names: Vec<String> = (0..100).map(|k| format!("S{k}")).collect();
    for (k, net) in names.iter().enumerate() {
        let (x, y) = (5.0 + 45.0 * (k % 2) as f64, 5.0 + 0.7 * k as f64);
        let track = Track {
            id: format!("old{k}"),
            layer: if k % 3 == 0 {
                CopperLayer::Bottom
            } else {
                CopperLayer::Top
            },
            width: 250_000,
            a: Point::mm(x, y),
            b: Point::mm(x + 40.0, y),
            net: net.clone(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(track.id.clone(), track);
    }
    let load: Vec<(f64, f64, &str)> = (0..12)
        .map(|k| (8.0 + 7.5 * k as f64, 40.0, "VOUT"))
        .collect();
    pads(&mut p, "J1", Side::Top, (1.0, 0.3), &load);
    let mut wide = p.constraints.default_class.clone();
    (wide.name, wide.nets, wide.track_width) = ("load".into(), vec!["VOUT".into()], 18_800_000);
    p.constraints.net_classes.push(wide);
    let begun = std::time::Instant::now();
    let may_push = RouterOptions {
        keep_existing: false,
        ..Default::default()
    };
    let res = router::route(&p, &may_push);
    assert!(!res.failed_connections.is_empty());
    let took = begun.elapsed().as_secs();
    assert!(took < 60, "{took} s");
}

fn piece(id: &str, layer: CopperLayer, net: &str, y: f64, (x0, x1): (f64, f64)) -> Track {
    Track {
        id: id.into(),
        layer,
        width: 125_000,
        a: Point::mm(x0, y),
        b: Point::mm(x1, y),
        net: net.into(),
        arc_deg: None,
    }
}

/// One member goes down and up again and the other stays on Top: an error, although the tracks are
/// equally long, and the depth of the vias counts as skew. Together they may.
#[test]
fn a_pair_changes_layer_with_both_members_or_not_at_all() {
    let laid = |down: &[&str]| {
        let mut p = empty("legs", 30.0, 10.0, layers(2, &[]));
        declare(&mut p, Some(150_000));
        p.constraints.diff_pairs[0].target_zdiff_ohm = Some(90.0);
        for (part, x) in [("U1", 5.0), ("J1", 25.0)] {
            let ends = [(x, 5.0, "SER_P"), (x, 5.275, "SER_N")];
            pads(&mut p, part, Side::Top, (0.3, 0.12), &ends);
        }
        for (net, y) in [("SER_P", 5.0), ("SER_N", 5.275)] {
            let under = down.contains(&net);
            let ways = [(5.0, 12.0), (12.0, 18.0), (18.0, 25.0)];
            for (k, way) in ways.into_iter().enumerate() {
                let layer = if under && k == 1 {
                    CopperLayer::Bottom
                } else {
                    CopperLayer::Top
                };
                let track = piece(&format!("{net}{k}"), layer, net, y, way);
                p.pcb.tracks.insert(track.id.clone(), track);
            }
            for x in [12.0, 18.0].into_iter().filter(|_| under) {
                let via = Via {
                    id: format!("{net}{x}"),
                    position: Point::mm(x, y),
                    drill: 200_000,
                    diameter: 400_000,
                    net: net.into(),
                    from: CopperLayer::Top,
                    to: CopperLayer::Bottom,
                };
                p.pcb.vias.insert(via.id.clone(), via);
            }
        }
        p
    };
    let split = |p: &Project| {
        let found = drc::run(p).findings;
        let told = |f: &&eak_validation::Finding| {
            f.rule_id == "DRC-037" && f.message.contains("changes layer")
        };
        found.iter().filter(told).count()
    };
    let one = laid(&["SER_P"]);
    assert_eq!((split(&one), count(&one, "DRC-024")), (1, 1));
    let both = laid(&["SER_P", "SER_N"]);
    assert_eq!((split(&both), count(&both, "DRC-024")), (0, 0));
}

/// A group is judged by its timing budget: 10 mm more track is about 55 ps.
#[test]
fn a_length_group_is_judged_by_its_timing_budget() {
    let mut p = empty("timing", 50.0, 20.0, layers(2, &[]));
    for (net, y, end) in [("CLK", 5.0, 25.0), ("D0", 10.0, 35.0)] {
        pads(
            &mut p,
            &format!("U_{net}"),
            Side::Top,
            (0.6, 0.6),
            &[(5.0, y, net)],
        );
        pads(
            &mut p,
            &format!("J_{net}"),
            Side::Top,
            (0.6, 0.6),
            &[(end, y, net)],
        );
        let track = piece(net, CopperLayer::Top, net, y, (5.0, end));
        p.pcb.tracks.insert(net.into(), track);
    }
    let mut state = |max_skew_ps: Option<f64>| {
        p.constraints.length_groups = vec![eak_core::LengthGroupRule {
            name: "BUS".into(),
            nets: vec!["CLK".into(), "D0".into()],
            clock_net: Some("CLK".into()),
            max_skew_ps,
            ..Default::default()
        }];
        drc::run(&p).state_of("DRC-040")
    };
    use eak_validation::CheckState::{Fail, Pass, Unknown};
    assert_eq!(state(None), Unknown);
    assert_eq!(state(Some(70.0)), Pass);
    assert_eq!(state(Some(40.0)), Fail);
}

/// GND has a plane inside and a pour around its pads on Top: each pad still gets its own via.
#[test]
fn every_pad_of_a_plane_net_gets_a_via() {
    let mut p = empty("fanout", 40.0, 20.0, layers(4, &[1, 2]));
    let at = [(5.0, 5.0), (15.0, 5.0), (25.0, 15.0), (35.0, 15.0)].map(|(x, y)| (x, y, "GND"));
    pads(&mut p, "C1", Side::Top, (1.0, 1.0), &at);
    for (id, layer) in [("plane", CopperLayer::Inner(1)), ("top", CopperLayer::Top)] {
        let corners = [(0.5, 0.5), (39.5, 0.5), (39.5, 19.5), (0.5, 19.5)];
        let zone = Zone {
            id: id.into(),
            layer,
            net: "GND".into(),
            outline: corners.map(|(x, y)| Point::mm(x, y)).to_vec(),
            clearance: 200_000,
        };
        p.pcb.zones.insert(id.into(), zone);
    }
    let res = default_route(&p);
    assert_complete(&p, &res);
    assert_eq!(res.vias.len(), 4, "{:?}", res.vias);
    let done = commit(&p, &res);
    assert_eq!(count(&done, "DRC-036"), 0);
    // Nothing is left to do for a second run.
    assert!(default_route(&done).vias.is_empty());
}

/// Two pads of a plane net 1.5 mm apart: a track between them would be shorter than a second via.
#[test]
fn pads_side_by_side_do_not_share_one_via() {
    let mut p = empty("pins", 20.0, 10.0, layers(4, &[1, 2]));
    let at = [(8.0, 5.0, "GND"), (9.5, 5.0, "GND"), (8.75, 8.0, "GND")];
    pads(&mut p, "U1", Side::Top, (0.6, 1.0), &at);
    let corners = [(0.5, 0.5), (19.5, 0.5), (19.5, 9.5), (0.5, 9.5)];
    let zone = Zone {
        id: "plane".into(),
        layer: CopperLayer::Inner(1),
        net: "GND".into(),
        outline: corners.map(|(x, y)| Point::mm(x, y)).to_vec(),
        clearance: 200_000,
    };
    p.pcb.zones.insert("plane".into(), zone);
    let res = default_route(&p);
    assert_complete(&p, &res);
    for (x, y, _) in at {
        let near = |v: &&router::RoutedVia| v.position.dist(Point::mm(x, y)) <= 1.5e6;
        assert!(res.vias.iter().any(|v| near(&v)), "{x}: {:?}", res.vias);
    }
    assert_eq!(res.vias.len(), 3);
}

/// A via as wide as a 0.3 mm land does not fit on it, filled or not.
#[test]
fn a_filled_via_on_a_land_narrower_than_itself_is_an_error() {
    let mut p = empty("lands", 20.0, 10.0, layers(2, &[]));
    pads(&mut p, "J1", Side::Top, (0.3, 1.5), &[(5.0, 5.0, "A")]);
    pads(&mut p, "J2", Side::Top, (1.2, 1.2), &[(15.0, 5.0, "A")]);
    p.manufacturing.vias_filled_capped = true;
    for (id, x) in [("narrow", 5.0), ("wide", 15.0)] {
        let via = Via {
            id: id.into(),
            position: Point::mm(x, 5.0),
            drill: 300_000,
            diameter: 600_000,
            net: "A".into(),
            from: CopperLayer::Top,
            to: CopperLayer::Bottom,
        };
        p.pcb.vias.insert(id.into(), via);
    }
    let report = drc::run(&p);
    let found: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.rule_id == "DRC-036")
        .collect();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].objects[0], "narrow");
}
