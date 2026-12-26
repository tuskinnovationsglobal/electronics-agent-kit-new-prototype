//! Fan-out plans of ball grids (ADR-0126) on synthetic boards, judged by EAK's own DRC.

use eak_core::{
    CopperLayer, FootprintInstance, LayerKind, PadDef, PadKind, PadShape, Point, Project, Rotation,
    Side, Stackup, Zone, FR4_ER,
};
use eak_engineering::fanout::{self, Escape, FanoutReason, FanoutRequest};
use eak_runtime::command::apply;
use eak_runtime::Command;
use eak_validation::drc;
use std::io::Write;

const RULES: [&str; 6] = [
    "DRC-002", "DRC-003", "DRC-005", "DRC-018", "DRC-019", "DRC-036",
];

/// Pads given as (number, x, y, net) in mm from the middle of the part.
struct Part<'a> {
    id: &'a str,
    at: (f64, f64),
    side: Side,
    shape: PadShape,
    size: (f64, f64),
    pads: Vec<(String, f64, f64, String)>,
}

fn add(p: &mut Project, part: Part) {
    let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
    def.id = format!("DEF_{}", part.id);
    let nm = |v: f64| (v * 1e6).round() as i64;
    let pad = |(number, x, y, _): &(String, f64, f64, String)| PadDef {
        number: number.clone(),
        kind: PadKind::Smd,
        shape: part.shape,
        position: Point::mm(*x, *y),
        size_x: nm(part.size.0),
        size_y: nm(part.size.1),
        drill: None,
        mask_expansion: None,
        paste_expansion: None,
        slot: None,
        plated: true,
        side: Default::default(),
    };
    def.footprint.pads = part.pads.iter().map(pad).collect();
    let nets = part.pads.iter().filter(|x| !x.3.is_empty());
    p.pcb.footprints.insert(
        part.id.into(),
        FootprintInstance {
            id: part.id.into(),
            symbol_id: format!("sym_{}", part.id),
            component_id: def.id.clone(),
            refdes: part.id.into(),
            position: Point::mm(part.at.0, part.at.1),
            rotation: Rotation::R0,
            side: part.side,
            pad_nets: nets.map(|x| (x.0.clone(), x.3.clone())).collect(),
            locked: false,
        },
    );
    p.library.insert(def.id.clone(), def);
}

/// A 16 x 16 ball grid in the middle of a 6-layer board: power and ground in the middle 8 x 8
/// balls, signals outside, each to a pad at the board edge. `caps` 0402 capacitors under it, on the
/// bottom, on the middles between the balls, where the plain vias go.
fn bga(pitch: f64, ball: f64, via: (f64, f64), clearance: f64, caps: usize) -> Project {
    const N: usize = 16;
    let mut p = Project::new("fanout");
    let corners = [(0.0, 0.0), (60.0, 0.0), (60.0, 60.0), (0.0, 60.0)];
    p.pcb.board.outline = corners.map(|(x, y)| Point::mm(x, y)).to_vec();
    let mut stack = Stackup::multilayer(6, 1_600_000, 1.0, 0.5, "FR-4", FR4_ER);
    for (i, l) in stack.layers.iter_mut().enumerate() {
        l.kind = match i {
            1 | 4 => LayerKind::Plane,
            _ => LayerKind::Signal,
        };
    }
    p.pcb.board.stackup = stack;
    let nm = |v: f64| (v * 1e6).round() as i64;
    let c = &mut p.constraints;
    c.min_clearance = nm(clearance);
    c.min_track_width = 90_000;
    c.min_drill = nm(via.0);
    c.min_annular_ring = nm((via.1 - via.0) / 2.0);
    c.default_class.clearance = nm(clearance);
    c.default_class.track_width = 100_000;
    c.default_class.via_drill = nm(via.0);
    c.default_class.via_diameter = nm(via.1);

    let mid = (N - 1) as f64 / 2.0;
    let mut balls = vec![];
    let mut far = vec![];
    for r in 0..N {
        for col in 0..N {
            let core = (4..12).contains(&r) && (4..12).contains(&col);
            let net = match (core, (r + col) % 2) {
                (true, 0) => "GND".to_string(),
                (true, _) => "VCC".to_string(),
                _ => format!("S{r}_{col}"),
            };
            if !core {
                let k = far.len();
                let (x, y) = ((k % 96) as f64 * 0.6 - 28.5, (k / 96) as f64 * 1.0);
                far.push((format!("{}", k + 1), x, y, net.clone()));
            }
            let (x, y) = ((col as f64 - mid) * pitch, (r as f64 - mid) * pitch);
            balls.push((format!("R{r}C{col}"), x, y, net));
        }
    }
    add(
        &mut p,
        Part {
            id: "U1",
            at: (30.0, 32.0),
            side: Side::Top,
            shape: PadShape::Circle,
            size: (ball, ball),
            pads: balls,
        },
    );
    add(
        &mut p,
        Part {
            id: "J1",
            at: (30.0, 3.0),
            side: Side::Top,
            shape: PadShape::Rect,
            size: (0.3, 0.6),
            pads: far,
        },
    );
    let across = (caps as f64).sqrt().ceil() as usize;
    for k in 0..caps {
        // On the middles between four balls, two pitches apart.
        let (i, j) = ((k % across) as f64, (k / across) as f64);
        let half = (across - 1) as f64;
        let id = format!("C{}", k + 1);
        let pads = [(-0.48, "VCC"), (0.48, "GND")].iter().enumerate();
        let pads = pads.map(|(n, (x, net))| ((n + 1).to_string(), *x, 0.0, net.to_string()));
        add(
            &mut p,
            Part {
                id: &id,
                at: (
                    30.0 + (2.0 * i - half) * pitch,
                    32.0 + (2.0 * j - half) * pitch,
                ),
                side: Side::Bottom,
                shape: PadShape::Rect,
                size: (0.56, 0.62),
                pads: pads.collect(),
            },
        );
    }
    for (id, layer, net) in [("g", 1, "GND"), ("v", 4, "VCC")] {
        let zone = Zone {
            id: id.into(),
            layer: CopperLayer::Inner(layer),
            net: net.into(),
            outline: corners.map(|(x, y)| Point::mm(x, y)).to_vec(),
            clearance: 200_000,
        };
        p.pcb.zones.insert(id.into(), zone);
    }
    p
}

fn broken(p: &Project) -> Vec<String> {
    drc::run(p)
        .findings
        .iter()
        .filter(|f| RULES.contains(&f.rule_id.as_str()))
        .map(|f| format!("{} {}", f.rule_id, f.message))
        .collect()
}

fn request() -> FanoutRequest {
    FanoutRequest {
        footprint: "U1".into(),
        ..Default::default()
    }
}

fn lay(p: &mut Project) -> Vec<String> {
    let c = serde_json::json!({"type": "ApplyFanout", "footprint_id": "U1"});
    let c: Command = serde_json::from_value(c).unwrap();
    apply(p, &c).unwrap().warnings
}

#[test]
fn capacitors_on_the_via_grid_block_balls_and_a_better_pattern_frees_them() {
    let p = bga(1.0, 0.5, (0.2, 0.45), 0.1, 16);
    assert!(broken(&p).is_empty(), "{:?}", broken(&p));
    let begun = std::time::Instant::now();
    let plan = fanout::plan(&p, &request()).unwrap();
    let _ = writeln!(
        std::io::stderr(),
        "fanout 256 balls, 1.0 mm: {:.1} s, {} connected, {} on the plain grid, {} blocked",
        begun.elapsed().as_secs_f64(),
        plan.connected,
        plan.fit_plain_grid,
        plan.blocked.len()
    );
    assert_eq!((plan.balls, plan.connected), (256, 256));
    assert_eq!(plan.pitch, 1_000_000);
    assert!(plan.fit_plain_grid < plan.connected);
    assert!(!plan.blocked.is_empty());
    for b in &plan.blocked {
        assert_ne!(b.reason, FanoutReason::NoChannel, "{b:?}");
        assert!(!b.detail.is_empty(), "{b:?}");
    }
    let named = plan.blocked.iter().flat_map(|b| &b.by);
    assert!(named.into_iter().any(|n| n.starts_with("pad C")));

    let better = plan.suggestion.expect("a pattern that helps");
    assert_eq!(better.moves.len(), 16);
    assert!(better.blocked_after < better.blocked_before, "{better:?}");
    assert!(better.via_shift > 0);
    let mut moved = p.clone();
    for m in &better.moves {
        let f = moved.pcb.footprints.get_mut(&m.footprint_id).unwrap();
        (f.position, f.rotation) = (m.position, m.rotation);
    }
    assert!(broken(&moved).is_empty(), "{:?}", broken(&moved));
    let then = fanout::plan(&moved, &request()).unwrap();
    assert_eq!(then.blocked.len(), better.blocked_after);
    lay(&mut moved);
    assert!(broken(&moved).is_empty(), "{:?}", broken(&moved));
}

#[test]
fn an_open_grid_at_0_8_mm_fans_out_completely_and_cleanly() {
    let mut p = bga(0.8, 0.4, (0.2, 0.4), 0.1, 0);
    let plan = fanout::plan(&p, &request()).unwrap();
    assert!(plan.blocked.is_empty(), "{:?}", plan.blocked);
    assert_eq!(plan.plan.len(), 256);
    assert!(plan.suggestion.is_none());
    // Outermost first, and the outer rings without a via.
    assert!(plan.plan.is_sorted_by_key(|b| b.ring));
    let ring0 = plan.plan.iter().filter(|b| b.ring == 0);
    assert!(ring0.into_iter().all(|b| b.escape == Escape::Surface));
    let inner = plan.plan.iter().filter(|b| b.ring > 3);
    assert!(inner.into_iter().all(|b| b.escape == Escape::DogBone));
    // Signals leave on signal layers only, no more than fit.
    assert!(plan.layers.iter().all(|l| l.used <= l.capacity));
    let vias = plan.plan.iter().filter(|b| b.via.is_some()).count();
    lay(&mut p);
    assert_eq!(p.pcb.vias.len(), vias);
    assert!(broken(&p).is_empty(), "{:?}", broken(&p));
    // Laid once, every ball with a via is done.
    let again = fanout::plan(&p, &request()).unwrap();
    let done = again.plan.iter().filter(|b| b.escape == Escape::Done);
    assert_eq!(done.count(), vias);
}

/// ADR-0124: a plan that is stopped is no plan.
#[test]
fn a_fan_out_plan_ends_with_its_time_limit() {
    use eak_core::budget::{self, Budget, Stopped};
    let p = bga(0.8, 0.4, (0.2, 0.4), 0.1, 0);
    let limit = Budget::new(Some(std::time::Duration::from_millis(1)));
    let r = budget::run(&limit, || fanout::plan(&p, &request()).is_ok());
    assert_eq!(r, Err(Stopped::TimeLimit));
}

/// ADR-0122: the balls of a held net and the held area get no copper; the others are laid.
#[test]
fn a_held_net_and_a_held_area_are_left_out_of_the_fan_out() {
    let mut p = bga(0.8, 0.4, (0.2, 0.4), 0.1, 0);
    let area = [(24.0, 26.0), (30.0, 26.0), (30.0, 32.0), (24.0, 32.0)];
    let hold = serde_json::json!({"nets": ["GND"], "areas": [
        {"finding": "DRC-007-x", "layers": [], "outline": area.map(|(x, y)| Point::mm(x, y))}]});
    let c = serde_json::json!({"type": "ApplyFanout", "footprint_id": "U1", "hold": hold});
    let c: Command = serde_json::from_value(c).unwrap();
    let told = apply(&mut p, &c).unwrap().warnings;
    assert!(told.iter().any(|w| w.contains("left alone")), "{told:?}");
    assert!(p.pcb.vias.values().any(|v| v.net == "VCC"));
    for v in p.pcb.vias.values() {
        assert_ne!(v.net, "GND");
        let inside = v.position.x < 30_000_000 && v.position.y < 32_000_000;
        assert!(!inside, "{v:?}");
    }
    assert!(p.pcb.tracks.values().all(|t| t.net != "GND"));
}

#[test]
fn a_via_goes_into_the_ball_only_when_the_fabricator_fills_it() {
    // 0.5 mm pitch: no via fits between the balls.
    let mut p = bga(0.5, 0.3, (0.1, 0.3), 0.1, 0);
    let plan = fanout::plan(&p, &request()).unwrap();
    assert!(!plan.blocked.is_empty());
    assert!(plan.plan.iter().all(|b| b.escape != Escape::ViaInPad));
    p.manufacturing.vias_filled_capped = true;
    let plan = fanout::plan(&p, &request()).unwrap();
    assert!(plan.plan.iter().any(|b| b.escape == Escape::ViaInPad));
}

#[test]
fn a_part_without_balls_is_refused() {
    let p = bga(1.0, 0.5, (0.2, 0.45), 0.1, 0);
    let ask = FanoutRequest {
        footprint: "J1".into(),
        ..Default::default()
    };
    let why = fanout::plan(&p, &ask).unwrap_err();
    assert!(why.contains("no ball grid"), "{why}");
}
