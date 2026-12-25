//! Slots and non-plated holes (ADR-0079): the routers keep out of them, and DRC-034 / DRC-035 /
//! DRC-005 report copper and board edges too close to them and slots too small to route.

use eak_core::{
    CopperLayer, FootprintInstance, Nm, Point, Project, Rotation, Side, Slot, SlotAxis, Track,
};
use eak_engineering::board::holes;
use eak_engineering::copper::{distance, Core, Shape};
use eak_engineering::interactive::{route_step, BendMode, ConflictMode, RouteStepRequest};
use eak_engineering::router::{route, RouterOptions};
use eak_validation::{drc, Finding, Severity};

/// A single pad of `size` with a hole `drill` wide, slotted to `length` along Y.
struct Hole {
    drill: Nm,
    length: Option<Nm>,
    plated: bool,
    size: (Nm, Nm),
}

const PIN: Hole = Hole {
    drill: 1_000_000,
    length: None,
    plated: true,
    size: (1_700_000, 1_700_000),
};

fn bare(drill: Nm, length: Option<Nm>) -> Hole {
    Hole {
        drill,
        length,
        plated: false,
        size: (drill, length.unwrap_or(drill)),
    }
}

/// Empty 20 x 20 mm two-layer board.
fn board() -> Project {
    let mut p = Project::new("slots");
    p.pcb.board.outline = vec![
        Point::mm(0.0, 0.0),
        Point::mm(20.0, 0.0),
        Point::mm(20.0, 20.0),
        Point::mm(0.0, 20.0),
    ];
    p
}

fn place(p: &mut Project, id: &str, at: Point, net: Option<&str>, hole: Hole) {
    let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
    def.id = format!("part_{id}");
    def.footprint.pads.truncate(1);
    let pad = &mut def.footprint.pads[0];
    pad.position = Point::default();
    pad.drill = Some(hole.drill);
    pad.slot = hole.length.map(|length| Slot {
        length,
        axis: SlotAxis::Y,
    });
    pad.plated = hole.plated;
    (pad.size_x, pad.size_y) = hole.size;
    let nets = net.map(|n| (pad.number.clone(), n.to_string()));
    p.pcb.footprints.insert(
        id.into(),
        FootprintInstance {
            id: id.into(),
            symbol_id: format!("sym_{id}"),
            component_id: def.id.clone(),
            refdes: id.into(),
            position: at,
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: nets.into_iter().collect(),
            locked: false,
        },
    );
    p.library.insert(def.id.clone(), def);
}

fn track(p: &mut Project, x: f64) {
    p.pcb.tracks.insert(
        "t".into(),
        Track {
            id: "t".into(),
            layer: CopperLayer::Bottom,
            width: 200_000,
            a: Point::mm(x, 8.0),
            b: Point::mm(x, 12.0),
            net: "SIG".into(),
            arc_deg: None,
        },
    );
}

fn findings(p: &Project, rule: &str) -> Vec<Finding> {
    let mut f = drc::run(p).findings;
    f.retain(|f| f.rule_id == rule);
    f
}

/// J1 and J2 on net N with a bare 1 x 10 mm slot standing between them.
fn slot_in_the_way() -> Project {
    let mut p = board();
    place(&mut p, "J1", Point::mm(5.0, 10.0), Some("N"), PIN);
    place(&mut p, "J2", Point::mm(15.0, 10.0), Some("N"), PIN);
    let slot = bare(1_000_000, Some(10_000_000));
    place(&mut p, "H1", Point::mm(10.0, 10.0), None, slot);
    p
}

fn slot_shape(p: &Project) -> Shape {
    let h = holes(p).into_iter().find(|h| !h.plated).unwrap();
    assert!(h.is_slot());
    assert_eq!(h.length(), 10_000_000);
    h.shape()
}

#[test]
fn the_autorouter_goes_around_a_bare_slot() {
    let p = slot_in_the_way();
    let slot = slot_shape(&p);
    let r = route(&p, &RouterOptions::default());
    assert!(
        r.failed_connections.is_empty(),
        "{:?}",
        r.failed_connections
    );
    assert_eq!(r.routed_connections, 1);
    let min = p.constraints.min_clearance as f64 - 1.0;
    for t in &r.tracks {
        let copper = Shape {
            core: Core::Segment(t.a, t.b),
            radius: t.width as f64 / 2.0,
        };
        assert!(distance(&copper, &slot) >= min, "{t:?} crosses the slot");
    }
    for v in &r.vias {
        let copper = Shape {
            core: Core::Segment(v.position, v.position),
            radius: v.diameter as f64 / 2.0,
        };
        assert!(distance(&copper, &slot) >= min, "{v:?} is in the slot");
    }
}

#[test]
fn the_route_tool_does_not_draw_through_a_bare_slot() {
    let p = slot_in_the_way();
    let slot = slot_shape(&p);
    let req = RouteStepRequest {
        net: "N".into(),
        layer: CopperLayer::Top,
        from: Point::mm(5.0, 10.0),
        to: Point::mm(15.0, 10.0),
        mode: BendMode::Diagonal45,
        width: None,
        via_at_start: false,
        conflict: ConflictMode::Push,
        via: None,
        pending: Default::default(),
    };
    let r = route_step(&p, &req);
    for s in &r.segments {
        let copper = Shape {
            core: Core::Segment(s.a, s.b),
            radius: r.width as f64 / 2.0,
        };
        let gap = distance(&copper, &slot);
        assert!(gap >= p.constraints.min_clearance as f64 - 1.0, "{r:?}");
    }
}

#[test]
fn copper_near_a_slot_or_bare_hole_is_drc_034() {
    let slot = bare(1_000_000, Some(4_000_000));
    let plated_slot = Hole {
        drill: 1_000_000,
        length: Some(4_000_000),
        plated: true,
        size: (1_100_000, 4_100_000),
    };
    // The track edge is 0.1 mm from the hole edge; 0.15 mm is required.
    for hole in [slot, bare(1_000_000, None), plated_slot] {
        let mut p = board();
        place(&mut p, "H1", Point::mm(10.0, 10.0), None, hole);
        track(&mut p, 10.7);
        let f = findings(&p, "DRC-034");
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].severity, Severity::Error);
        assert!(findings(&p, "DRC-018").is_empty());
        track(&mut p, 11.0);
        assert!(findings(&p, "DRC-034").is_empty());
    }
    // A round plated hole stays with DRC-018.
    let mut p = board();
    let round = Hole {
        size: (1_100_000, 1_100_000),
        ..PIN
    };
    place(&mut p, "H1", Point::mm(10.0, 10.0), None, round);
    track(&mut p, 10.7);
    assert!(findings(&p, "DRC-034").is_empty());
    assert_eq!(findings(&p, "DRC-018").len(), 1);
}

#[test]
fn a_pour_around_a_bare_slot_passes_drc_034() {
    let mut p = board();
    place(&mut p, "J1", Point::mm(5.0, 10.0), Some("N"), PIN);
    let slot = bare(1_000_000, Some(4_000_000));
    place(&mut p, "H1", Point::mm(10.0, 10.0), None, slot);
    p.pcb.zones.insert(
        "z".into(),
        eak_core::Zone {
            id: "z".into(),
            layer: CopperLayer::Bottom,
            net: "N".into(),
            outline: vec![
                Point::mm(1.0, 1.0),
                Point::mm(19.0, 1.0),
                Point::mm(19.0, 19.0),
                Point::mm(1.0, 19.0),
            ],
            clearance: 300_000,
        },
    );
    assert!(findings(&p, "DRC-034").is_empty());
    // The same fill over a slot it was not made for is reported.
    let mut geo = eak_engineering::board::BoardGeometry::build(&p);
    let h = geo.holes.iter_mut().find(|h| !h.plated).unwrap();
    h.ends.1 = Point::mm(10.0, 16.0);
    let mut f = drc::run_with(&p, &geo).findings;
    f.retain(|f| f.rule_id == "DRC-034");
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].message.contains("zone z"), "{}", f[0].message);
}

#[test]
fn slot_dimensions_are_drc_035() {
    let of = |hole: Hole| {
        let mut p = board();
        place(&mut p, "H1", Point::mm(10.0, 10.0), None, hole);
        let f = findings(&p, "DRC-035");
        f.into_iter().map(|f| f.severity).collect::<Vec<_>>()
    };
    let plated = |drill: Nm, length: Nm| Hole {
        drill,
        length: Some(length),
        plated: true,
        size: (drill + 600_000, length + 600_000),
    };
    assert_eq!(of(plated(600_000, 1_700_000)), vec![]);
    assert_eq!(of(plated(400_000, 1_700_000)), vec![Severity::Error]);
    assert_eq!(of(plated(1_000_000, 1_500_000)), vec![Severity::Warning]);
    assert_eq!(of(bare(1_000_000, Some(2_000_000))), vec![]);
    assert_eq!(of(bare(800_000, Some(2_000_000))), vec![Severity::Error]);
    // Round holes are not slots.
    assert_eq!(of(bare(650_000, None)), vec![]);
}

#[test]
fn a_bare_hole_keeps_the_board_edge_clearance() {
    let at = |x: f64| {
        let mut p = board();
        let hole = bare(1_000_000, None);
        place(&mut p, "H1", Point::mm(x, 10.0), None, hole);
        findings(&p, "DRC-005").len()
    };
    assert_eq!(at(0.6), 1);
    assert_eq!(at(10.0), 0);
}
