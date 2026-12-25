//! The route tool keeps every rule the autorouter and DRC keep: keep-outs, cut-outs, slots,
//! non-plated holes, arc board edges, region track widths, hole spacing and the clearance matrix.
//! A refused step names the rule, the walkaround finds its way around, and DRC agrees.

use eak_core::{
    ClearanceCell, CopperLayer, Cutout, FootprintInstance, NetClass, Nm, ObjectClass, OutlineArc,
    Point, Project, Region, RegionObject, Rotation, Side, Slot, SlotAxis, Track, Via, ViaSize,
};
use eak_engineering::interactive::{
    route_step, BendMode, ConflictMode, RouteRule, RouteStepRequest, RouteStepResult,
};
use eak_validation::drc;

/// Empty 20 x 20 mm two-layer board.
fn board() -> Project {
    let mut p = Project::new("route-obstacles");
    p.pcb.board.outline = rect((0.0, 0.0), (20.0, 20.0));
    p
}

fn rect((x0, y0): (f64, f64), (x1, y1): (f64, f64)) -> Vec<Point> {
    vec![
        Point::mm(x0, y0),
        Point::mm(x1, y0),
        Point::mm(x1, y1),
        Point::mm(x0, y1),
    ]
}

fn region(p: &mut Project, layers: Vec<CopperLayer>, forbid: &[RegionObject], min: Option<Nm>) {
    let r = Region {
        id: "r".into(),
        name: "antenna".into(),
        outline: rect((9.0, 7.0), (11.0, 13.0)),
        layers,
        forbid: forbid.iter().copied().collect(),
        min_track_width: min,
        max_track_width: None,
    };
    p.pcb.regions.insert(r.id.clone(), r);
}

/// A bare hole `drill` wide at (10, 10) mm, slotted to `length` along Y.
fn bare_hole(p: &mut Project, drill: Nm, length: Option<Nm>) {
    let mut def = eak_core::builtin::get("CONN_1x02_P2.54").unwrap();
    def.id = "peg".into();
    def.footprint.pads.truncate(1);
    let pad = &mut def.footprint.pads[0];
    pad.position = Point::default();
    pad.drill = Some(drill);
    pad.slot = length.map(|length| Slot {
        length,
        axis: SlotAxis::Y,
    });
    pad.plated = false;
    (pad.size_x, pad.size_y) = (drill, length.unwrap_or(drill));
    p.pcb.footprints.insert(
        "H1".into(),
        FootprintInstance {
            id: "H1".into(),
            symbol_id: "sym".into(),
            component_id: def.id.clone(),
            refdes: "H1".into(),
            position: Point::mm(10.0, 10.0),
            rotation: Rotation::R0,
            side: Side::Top,
            pad_nets: Default::default(),
            locked: false,
        },
    );
    p.library.insert(def.id.clone(), def);
}

fn track(id: &str, net: &str, layer: CopperLayer, a: Point, b: Point, width: Nm) -> Track {
    Track {
        id: id.into(),
        layer,
        width,
        a,
        b,
        net: net.into(),
        arc_deg: None,
    }
}

fn step(from: (f64, f64), to: (f64, f64), conflict: ConflictMode) -> RouteStepRequest {
    RouteStepRequest {
        net: "SIG".into(),
        layer: CopperLayer::Top,
        from: Point::mm(from.0, from.1),
        to: Point::mm(to.0, to.1),
        mode: BendMode::Diagonal45,
        width: None,
        via_at_start: false,
        conflict,
        via: None,
        pending: Default::default(),
    }
}

/// A layer switch at `at`, going on to the right on the bottom layer.
fn switch(at: (f64, f64)) -> RouteStepRequest {
    RouteStepRequest {
        layer: CopperLayer::Bottom,
        via_at_start: true,
        via: Some(ViaSize {
            drill: 300_000,
            diameter: 600_000,
        }),
        ..step(at, (18.0, at.1), ConflictMode::Block)
    }
}

fn rules(r: &RouteStepResult) -> Vec<RouteRule> {
    r.blocking.iter().map(|b| b.rule).collect()
}

/// The copper findings DRC reports once the step is committed as the route tool commits it.
fn copper_findings(p: &Project, r: &RouteStepResult) -> Vec<String> {
    let mut q = p.clone();
    let mut add = |t: Track| q.pcb.tracks.insert(t.id.clone(), t);
    for (k, s) in r.segments.iter().enumerate() {
        add(track(&format!("r{k}"), "SIG", r.layer, s.a, s.b, r.width));
    }
    for s in &r.shoved {
        for (k, w) in s.points.windows(2).enumerate() {
            let id = format!("{}_{k}", s.id);
            add(track(&id, &s.net, s.layer, w[0], w[1], s.width));
        }
    }
    for s in &r.shoved {
        q.pcb.tracks.remove(&s.id);
    }
    let checked = [
        "DRC-002", "DRC-003", "DRC-005", "DRC-018", "DRC-021", "DRC-022", "DRC-034",
    ];
    let mut findings = drc::run(&q).findings;
    findings.retain(|f| checked.contains(&f.rule_id.as_str()));
    findings.into_iter().map(|f| f.message).collect()
}

/// A straight step from left to right is refused by `rule` before x = 10 mm, and the walkaround
/// reaches the cursor on a path DRC accepts.
fn refused_then_walked_around(p: &Project, y: f64, rule: RouteRule) {
    let (from, to) = ((2.0, y), (18.0, y));
    let r = route_step(p, &step(from, to, ConflictMode::Block));
    assert!(!r.reached && r.message.is_some(), "{rule:?}: {r:?}");
    assert!(r.end.x < Point::mm(10.0, 0.0).x, "{rule:?}: {r:?}");
    assert_eq!(rules(&r), [rule], "{r:?}");
    assert_eq!(copper_findings(p, &r), Vec::<String>::new(), "{rule:?}");
    for conflict in [ConflictMode::Walkaround, ConflictMode::Push] {
        let r = route_step(p, &step(from, to, conflict));
        assert!(r.reached && r.walkaround, "{rule:?}: {r:?}");
        assert_eq!(copper_findings(p, &r), Vec::<String>::new(), "{rule:?}");
    }
}

#[test]
fn a_track_does_not_enter_a_keep_out() {
    let mut p = board();
    region(&mut p, vec![], &[RegionObject::Tracks], None);
    refused_then_walked_around(&p, 10.0, RouteRule::KeepOut);
    let r = route_step(&p, &step((2.0, 10.0), (18.0, 10.0), ConflictMode::Block));
    assert_eq!(r.blocking[0].object, "antenna");
}

#[test]
fn a_keep_out_holds_only_on_its_layers_and_for_its_objects() {
    let mut p = board();
    let across = step((2.0, 10.0), (18.0, 10.0), ConflictMode::Block);
    region(
        &mut p,
        vec![CopperLayer::Bottom],
        &[RegionObject::Tracks],
        None,
    );
    assert!(route_step(&p, &across).reached);
    // A via is not a track, but the track that leaves it is.
    let r = route_step(&p, &switch((10.0, 10.0)));
    assert!(r.via.is_some() && r.segments.is_empty(), "{r:?}");

    region(
        &mut p,
        vec![CopperLayer::Bottom],
        &[RegionObject::Vias],
        None,
    );
    assert!(route_step(&p, &across).reached);
    let r = route_step(&p, &switch((10.0, 10.0)));
    assert!(r.via.is_none() && r.message.is_some(), "{r:?}");
    assert_eq!(rules(&r), [RouteRule::KeepOut]);
}

#[test]
fn a_track_does_not_cross_a_cut_out() {
    let mut p = board();
    let cut = Cutout {
        id: "c".into(),
        outline: rect((9.0, 7.0), (11.0, 13.0)),
    };
    p.pcb.cutouts.insert("c".into(), cut);
    refused_then_walked_around(&p, 10.0, RouteRule::Cutout);
}

#[test]
fn a_track_does_not_cross_a_slot_or_a_bare_hole() {
    for length in [Some(6_000_000), None] {
        let mut p = board();
        bare_hole(&mut p, 2_000_000, length);
        refused_then_walked_around(&p, 10.0, RouteRule::Hole);
    }
}

#[test]
fn a_track_keeps_its_distance_from_a_bare_hole() {
    let mut p = board();
    bare_hole(&mut p, 2_000_000, None);
    // The hole's edge is at y = 11 mm; a 0.25 mm track at 11.2 mm leaves 0.075 mm.
    refused_then_walked_around(&p, 11.2, RouteRule::Hole);
    let clear = step((2.0, 11.4), (18.0, 11.4), ConflictMode::Block);
    assert!(route_step(&p, &clear).reached);
}

#[test]
fn a_track_keeps_its_distance_from_an_arc_board_edge() {
    let mut p = board();
    // The lower edge bulges 4.1 mm into the board.
    p.pcb.board.outline_arcs = vec![OutlineArc {
        edge: 0,
        sweep_deg: -90.0,
    }];
    let path = p.pcb.board.outline_path();
    let top = Point::mm(0.0, 4.0).y..Point::mm(0.0, 4.3).y;
    assert!(path.iter().any(|q| top.contains(&q.y)), "{path:?}");
    refused_then_walked_around(&p, 3.5, RouteRule::BoardEdge);
}

#[test]
fn a_region_refuses_a_track_of_the_wrong_width() {
    let mut p = board();
    region(&mut p, vec![], &[], Some(500_000));
    refused_then_walked_around(&p, 10.0, RouteRule::TrackWidth);
    let wide = RouteStepRequest {
        width: Some(600_000),
        ..step((2.0, 10.0), (18.0, 10.0), ConflictMode::Block)
    };
    assert!(route_step(&p, &wide).reached);
}

#[test]
fn a_via_keeps_its_distance_from_holes() {
    let mut p = board();
    bare_hole(&mut p, 2_000_000, None);
    // 0.1 mm between the via pad and the hole.
    let r = route_step(&p, &switch((11.4, 10.0)));
    assert!(r.via.is_none(), "{r:?}");
    assert_eq!(rules(&r), [RouteRule::Hole]);

    // A via of the route's own net: only the drills must keep their spacing.
    let mut p = board();
    p.pcb.vias.insert(
        "v".into(),
        Via {
            id: "v".into(),
            position: Point::mm(10.0, 10.0),
            drill: 300_000,
            diameter: 600_000,
            net: "SIG".into(),
            from: CopperLayer::Top,
            to: CopperLayer::Bottom,
        },
    );
    let r = route_step(&p, &switch((10.7, 10.0)));
    assert!(r.via.is_none(), "{r:?}");
    assert_eq!(rules(&r), [RouteRule::HoleSpacing]);
    assert!(route_step(&p, &switch((10.9, 10.0))).via.is_some());
    // The same point is the same hole, so a route can change layers at its own via or pin.
    assert!(route_step(&p, &switch((10.0, 10.0))).via.is_some());
}

/// A GND track 1 mm beside the step, which leaves a 0.75 mm gap.
fn beside_ground() -> Project {
    let mut p = board();
    let (a, b) = (Point::mm(1.0, 11.0), Point::mm(19.0, 11.0));
    let gnd = track("gnd", "GND", CopperLayer::Top, a, b, 250_000);
    p.pcb.tracks.insert("gnd".into(), gnd);
    p
}

#[test]
fn class_to_class_clearance_holds_while_routing_and_pushing() {
    let block = step((5.0, 10.0), (15.0, 10.0), ConflictMode::Block);
    assert!(route_step(&beside_ground(), &block).reached);

    let mut matrix = beside_ground();
    matrix.constraints.clearance_matrix.push(ClearanceCell {
        a: ObjectClass::Track,
        b: ObjectClass::Track,
        clearance: 1_000_000,
    });
    let mut classes = beside_ground();
    classes.constraints.net_classes.push(NetClass {
        name: "GROUND".into(),
        track_width: 250_000,
        clearance: 1_000_000,
        via_drill: 300_000,
        via_diameter: 600_000,
        nets: vec!["GND".into()],
        target_z0_ohm: None,
    });
    for p in [matrix, classes] {
        let r = route_step(&p, &block);
        assert!(!r.reached, "{r:?}");
        assert_eq!(rules(&r), [RouteRule::Clearance]);
        assert_eq!(r.blocking[0].required, 1_000_000);
        let push = step((5.0, 10.0), (15.0, 10.0), ConflictMode::Push);
        let r = route_step(&p, &push);
        assert!(r.reached && r.shoved.len() == 1, "{r:?}");
        assert!(r.min_gap.as_ref().unwrap().measured >= 999_999.0, "{r:?}");
        assert_eq!(copper_findings(&p, &r), Vec::<String>::new());
    }
}

/// Pushing the GND track aside would move it into a keep-out, so nothing is pushed.
#[test]
fn a_pushed_track_does_not_enter_a_keep_out() {
    let mut p = beside_ground();
    p.pcb.tracks.get_mut("gnd").unwrap().a.y = Point::mm(0.0, 10.3).y;
    p.pcb.tracks.get_mut("gnd").unwrap().b.y = Point::mm(0.0, 10.3).y;
    let push = step((5.0, 10.0), (15.0, 10.0), ConflictMode::Push);
    assert_eq!(route_step(&p, &push).shoved.len(), 1);
    let keep_out = Region {
        id: "k".into(),
        name: String::new(),
        outline: rect((8.0, 10.45), (12.0, 13.0)),
        layers: vec![],
        forbid: [RegionObject::Tracks].into(),
        min_track_width: None,
        max_track_width: None,
    };
    p.pcb.regions.insert("k".into(), keep_out);
    let r = route_step(&p, &push);
    assert!(r.shoved.is_empty(), "{r:?}");
    assert_eq!(copper_findings(&p, &r), Vec::<String>::new());
}
