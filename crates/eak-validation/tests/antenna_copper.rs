//! Copper under the antenna of a radio module: pours stay out, tracks are DRC errors.

use eak_core::geom::mm;
use eak_core::{
    builtin, CopperLayer, FootprintInstance, Point, Project, Rotation, Side, Track, Zone,
};
use eak_engineering::{copper, placement_intel};
use eak_validation::drc;

fn board() -> Project {
    let mut p = Project::new("antenna");
    let corners = [(0.0, 0.0), (50.0, 0.0), (50.0, 50.0), (0.0, 50.0)];
    p.pcb.board.outline = corners.map(|(x, y)| Point::mm(x, y)).to_vec();
    p.library = builtin::components()
        .into_iter()
        .map(|d| (d.id.clone(), d))
        .collect();
    let u1 = FootprintInstance {
        id: "u1".into(),
        symbol_id: "s1".into(),
        refdes: "U1".into(),
        component_id: "ESP32-C3-MINI-1".into(),
        position: Point::mm(25.0, 25.0),
        rotation: Rotation::R0,
        side: Side::Top,
        locked: false,
        pad_nets: Default::default(),
    };
    p.pcb.footprints.insert("u1".into(), u1);
    p
}

/// Regression: ground was poured under the antenna on every layer and every check passed.
#[test]
fn pours_stay_out_of_the_antenna_area_and_tracks_there_are_errors() {
    let mut p = board();
    let def = &p.library["ESP32-C3-MINI-1"];
    let at = Point::mm(25.0, 25.0);
    let margin = mm(placement_intel::ANTENNA_MARGIN_MM);
    let wide = placement_intel::antenna_keepout(def, at, Rotation::R0, Side::Top, margin).unwrap();
    let own = placement_intel::antenna_keepout(def, at, Rotation::R0, Side::Top, 0).unwrap();
    for (id, layer) in [("top", CopperLayer::Top), ("bottom", CopperLayer::Bottom)] {
        let zone = Zone {
            id: id.into(),
            layer,
            net: "GND".into(),
            outline: p.pcb.board.outline.clone(),
            clearance: 200_000,
        };
        p.pcb.zones.insert(id.into(), zone);
        // Ground copper away from the module: a pour that touches none is dropped as dead copper.
        let ground = Track {
            id: format!("gnd_{id}"),
            layer,
            width: 200_000,
            a: Point::mm(3.0, 3.0),
            b: Point::mm(6.0, 3.0),
            net: "GND".into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(ground.id.clone(), ground);
        let fill = copper::fill_zone(&p, id, &copper::items(&p)).unwrap();
        for i in (0..fill.cells.len()).filter(|i| fill.cells[*i] != 0) {
            let at = fill.cell_center(i % fill.cols, i / fill.cols);
            assert!(
                !wide.inflate(-fill.pitch).contains(at),
                "{id}: copper at {at:?}"
            );
        }
        assert!(fill.filled_area_mm2() > 1000.0);
    }
    let count = |p: &Project| {
        let r = drc::run(p);
        r.findings.iter().filter(|f| f.rule_id == "DRC-021").count()
    };
    assert_eq!(count(&p), 0);
    let c = own.center();
    let track = Track {
        id: "t".into(),
        layer: CopperLayer::Bottom,
        width: 200_000,
        a: Point::new(c.x - mm(2.0), c.y),
        b: Point::new(c.x + mm(2.0), c.y),
        net: "SIG".into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert("t".into(), track);
    assert_eq!(count(&p), 1);
}

/// Regression: battery copper was poured up to 0.3 mm from an M3 hole, under the screw head.
#[test]
fn pours_stay_off_the_screw_head() {
    let mut p = board();
    p.pcb.footprints.clear();
    let hole = FootprintInstance {
        id: "h1".into(),
        symbol_id: "s1".into(),
        refdes: "H1".into(),
        component_id: "MountingHole_M3".into(),
        position: Point::mm(25.0, 25.0),
        rotation: Rotation::R0,
        side: Side::Top,
        locked: false,
        pad_nets: Default::default(),
    };
    p.pcb.footprints.insert("h1".into(), hole);
    let zone = Zone {
        id: "z".into(),
        layer: CopperLayer::Bottom,
        net: "BAT".into(),
        outline: p.pcb.board.outline.clone(),
        clearance: 300_000,
    };
    p.pcb.zones.insert("z".into(), zone);
    let fill = copper::fill_zone(&p, "z", &copper::items(&p)).unwrap();
    for i in (0..fill.cells.len()).filter(|i| fill.cells[*i] != 0) {
        let at = fill.cell_center(i % fill.cols, i / fill.cols);
        assert!(
            at.dist(Point::mm(25.0, 25.0)) >= mm(3.1) as f64,
            "copper at {at:?}"
        );
    }
}
