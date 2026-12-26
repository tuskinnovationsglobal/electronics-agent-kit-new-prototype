//! Fabrication findings of the release-candidate validation: thermal spokes at fine pitch,
//! non-plated mounting holes, the multilayer fabrication profile, and the routing-rule warnings
//! of hand-placed copper.

use eak_core::{
    CopperLayer, FootprintInstance, Point, Project, Region, RegionObject, Rotation, Side, Stackup,
    Track, Via, Zone,
};
use eak_engineering::board::BoardGeometry;
use eak_engineering::{copper, stitch};
use eak_runtime::{Actor, Command as C, CommandRequest, CommandResponse, Engine};
use eak_validation::{dfm, drc, erc, Severity};

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    vec![
        Point::mm(x0, y0),
        Point::mm(x1, y0),
        Point::mm(x1, y1),
        Point::mm(x0, y1),
    ]
}

/// A 0.5 mm pitch LQFP-48 with its VSS pins on GND and every other pin on a net of its own,
/// under a GND pour on both layers. `shift` (mm) moves the pads against the fill raster.
fn qfp_under_a_pour(shift: f64) -> Project {
    let mut p = Project::new("qfp");
    p.pcb.board.outline = rect(0.0, 0.0, 20.0, 20.0);
    let def = eak_core::builtin::get("STM32F103CB_LQFP-48").unwrap();
    let mut pad_nets = std::collections::BTreeMap::new();
    for pin in &def.symbol.pins {
        let ground = pin.name.starts_with("VSS");
        for pad in &def.pin_map[&pin.number] {
            let net = if ground {
                "GND".to_string()
            } else {
                format!("N{pad}")
            };
            pad_nets.insert(pad.clone(), net);
        }
    }
    assert!(pad_nets.values().filter(|n| *n == "GND").count() >= 3);
    p.pcb.footprints.insert(
        "u1".into(),
        FootprintInstance {
            id: "u1".into(),
            symbol_id: "s1".into(),
            component_id: def.id.clone(),
            refdes: "U1".into(),
            position: Point::mm(10.0 + shift, 10.0 + shift),
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets,
            locked: false,
        },
    );
    p.library.insert(def.id.clone(), def);
    for (id, layer) in [("zt", CopperLayer::Top), ("zb", CopperLayer::Bottom)] {
        let zone = Zone {
            id: id.into(),
            layer,
            net: "GND".into(),
            outline: rect(1.0, 1.0, 19.0, 19.0),
            clearance: 200_000,
        };
        p.pcb.zones.insert(id.into(), zone);
    }
    p
}

/// Regression: the spokes of fine-pitch GND pins were squeezed to one 0.1 mm raster cell.
#[test]
fn no_spoke_is_narrower_than_the_minimum_track_and_stitching_joins_the_pins() {
    for shift in [0.0, 0.03, 0.05, 0.08] {
        let mut p = qfp_under_a_pour(shift);
        let check = |p: &Project| {
            for fill in &BoardGeometry::build(p).fills {
                for s in fill.reliefs.iter().flat_map(|r| &r.spokes) {
                    let legal = !s.connected || s.width >= p.constraints.min_track_width;
                    assert!(legal, "shift {shift}: {s:?}");
                }
            }
            let mut bad = drc::run(p).findings;
            bad.retain(|f| f.rule_id == "DRC-014" && f.severity == Severity::Error);
            assert!(bad.is_empty(), "shift {shift}: {bad:?}");
        };
        check(&p);
        let plan = stitch::plan(&p, Some("GND"));
        for (k, v) in plan.vias.iter().enumerate() {
            let id = format!("v{k}");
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
        for (k, t) in plan.tracks.iter().enumerate() {
            let id = format!("t{k}");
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
        check(&p);
        let groups = copper::analyse(&p).net_groups["GND"];
        assert_eq!(groups, 1, "shift {shift}: {:?}", plan.notes);
    }
}

#[test]
fn the_default_profile_follows_the_layer_count() {
    let generic = dfm::eak_multilayer();
    assert_eq!(generic.problems(), Vec::<String>::new());
    assert!(!generic.verified && generic.note.contains("not any fabricator's figures"));
    let mut p = Project::new("layers");
    assert_eq!(dfm::default_profile(&p), dfm::fabricator_standard());
    for (layers, fits) in [(4, true), (6, true), (8, true), (16, true)] {
        p.pcb.board.stackup = Stackup::template(layers, 1_600_000, "FR-4", 4.5);
        let r = dfm::run(&p, &dfm::default_profile(&p));
        let refused = r.findings.iter().any(|f| f.rule_id == "DFM-008");
        assert_eq!(refused, !fits, "{layers} layers");
    }
}

fn run(e: &mut Engine, command: C) -> CommandResponse {
    let name = command.name();
    let r = e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    });
    assert!(r.accepted, "{name}: {:?}", r.error);
    r
}

/// 40 x 30 mm board with a non-plated M3 hole at (10, 10), a GND track down x = 20 mm and a
/// keep-out from x = 28 to 32 mm.
fn obstacle_board() -> Engine {
    let mut p = Project::new("warnings");
    p.pcb.board.outline = rect(0.0, 0.0, 40.0, 30.0);
    let region = Region {
        id: "r".into(),
        name: "antenna".into(),
        outline: rect(28.0, 5.0, 32.0, 25.0),
        layers: vec![],
        forbid: [RegionObject::Tracks, RegionObject::Vias].into(),
        min_track_width: None,
        max_track_width: None,
    };
    p.pcb.regions.insert("r".into(), region);
    let gnd = Track {
        id: "gnd".into(),
        layer: CopperLayer::Top,
        width: 250_000,
        a: Point::mm(20.0, 5.0),
        b: Point::mm(20.0, 25.0),
        net: "GND".into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert("gnd".into(), gnd);
    let mut e = Engine::in_memory(p);
    run(
        &mut e,
        C::PlaceSymbol {
            sheet_id: None,
            component_id: "MountingHole_M3_NPTH".into(),
            position: Point::mm(50.8, 50.8),
            rotation: Rotation::R0,
            refdes: None,
            value: None,
            mirror: false,
            no_connects: vec![],
        },
    );
    run(&mut e, C::SyncSchematicToPcb);
    let id = e.project().pcb.footprints.keys().next().unwrap().clone();
    run(
        &mut e,
        C::MoveFootprint {
            footprint_id: id,
            position: Point::mm(10.0, 10.0),
            rotation: None,
            side: None,
        },
    );
    e
}

#[test]
fn a_non_plated_mounting_hole_goes_from_schematic_to_board() {
    let e = obstacle_board();
    let holes = eak_engineering::board::holes(e.project());
    assert_eq!(holes.len(), 1);
    assert!(!holes[0].plated && holes[0].drill == 3_400_000);
    assert_eq!(holes[0].center, Point::mm(10.0, 10.0));
    let r = erc::run(e.project());
    assert_eq!(r.errors, 0, "{:?}", r.findings);
}

fn add_track(a: (f64, f64), b: (f64, f64)) -> C {
    C::AddTrack {
        layer: CopperLayer::Top,
        a: Point::mm(a.0, a.1),
        b: Point::mm(b.0, b.1),
        width: None,
        net: "SIG".into(),
        arc_deg: None,
    }
}

#[test]
fn hand_placed_copper_is_accepted_and_names_the_rules_it_breaks() {
    for (command, rule, object) in [
        (add_track((30.0, 2.0), (30.0, 28.0)), "DRC-021", "antenna"),
        (add_track((5.0, 10.0), (15.0, 10.0)), "DRC-018", "hole"),
        (add_track((36.0, 10.0), (45.0, 10.0)), "DRC-005", "edge"),
        (add_track((18.0, 15.0), (22.0, 15.0)), "DRC-002", "gnd"),
    ] {
        let r = run(&mut obstacle_board(), command);
        assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
        let w = &r.warnings[0];
        assert!(w.starts_with(rule) && w.contains(object), "{w}");
    }
    let via = C::AddVia {
        position: Point::mm(30.0, 10.0),
        net: "SIG".into(),
        drill: None,
        diameter: None,
        from: None,
        to: None,
    };
    let r = run(&mut obstacle_board(), via);
    assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
    assert!(r.warnings[0].starts_with("DRC-021"), "{:?}", r.warnings);
    // Clear copper warns of nothing, and a batch is judged by the board it leaves.
    let clear = run(&mut obstacle_board(), add_track((14.0, 5.0), (14.0, 25.0)));
    assert!(clear.warnings.is_empty(), "{:?}", clear.warnings);
    let swap = C::Batch {
        commands: vec![
            add_track((18.0, 15.0), (22.0, 15.0)),
            C::DeleteTrack {
                track_id: "gnd".into(),
            },
        ],
        label: None,
        reject_if_new: vec![],
    };
    let r = run(&mut obstacle_board(), swap);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
}

/// Regression: a board with 0.4 mm pitch parts, a HASL finish and no fiducials passed.
#[test]
fn fine_pitch_parts_need_a_flat_finish_and_fiducials() {
    let mut p = Project::new("fine");
    let find = |id: &str| eak_core::builtin::get(id).unwrap();
    let mut def = find("ATTINY85_SOIC-8");
    // The same part at 0.4 mm pitch.
    for (i, pad) in def.footprint.pads.iter_mut().enumerate() {
        pad.position = Point::new(i as i64 * 400_000, 0);
        (pad.size_x, pad.size_y) = (200_000, 800_000);
    }
    let fp = eak_core::FootprintInstance {
        id: "u1".into(),
        symbol_id: "s1".into(),
        component_id: def.id.clone(),
        refdes: "U1".into(),
        position: Point::mm(10.0, 10.0),
        rotation: Default::default(),
        side: eak_core::Side::Top,
        pad_nets: Default::default(),
        locked: false,
    };
    p.library.insert(def.id.clone(), def);
    p.pcb.footprints.insert("u1".into(), fp);
    p.manufacturing.surface_finish = "HASL".into();
    let count = |p: &Project| {
        let r = dfm::run(p, &dfm::default_profile(p));
        let text =
            |x: &&eak_validation::Finding| x.rule_id == "DFM-011" && !x.message.contains("mask");
        r.findings.iter().filter(text).count()
    };
    assert_eq!(count(&p), 2);
    p.manufacturing.surface_finish = "ENIG".into();
    assert_eq!(count(&p), 1);
}
