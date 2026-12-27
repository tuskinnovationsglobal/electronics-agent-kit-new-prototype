//! Boards modelled on senior design audits, which every check passed: bulk capacitors 25 mm from
//! their ground via (DRC-042), a plane slotted by a row of vias (DRC-043), a screw head on a
//! switching node (DRC-044), a regulator tab without thermal vias (DRC-045), mains terminals
//! without a warning (DRC-046) and buses without a test point (DFM-012).

use eak_core::geom::mm;
use eak_core::{
    builtin, CopperLayer, DrawLayer, FootprintInstance, LayerKind, PcbText, Point, Project, Rating,
    Rotation, Side, Stackup, Track, Via, Zone,
};
use eak_engineering::board::BoardGeometry;
use eak_validation::{dfm, drc, CheckState, Finding, Report, Severity};

const IN1: CopperLayer = CopperLayer::Inner(1);
const IN2: CopperLayer = CopperLayer::Inner(2);

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
        .map(|(x, y)| Point::mm(x, y))
        .to_vec()
}

/// Four layers, 60 x 40 mm, ground plane on the first inner layer.
fn board() -> Project {
    let mut p = Project::new("board checks");
    p.pcb.board.stackup = Stackup::template(4, mm(1.6), "FR-4", 4.5);
    for l in &mut p.pcb.board.stackup.layers {
        l.kind = if l.layer == IN1 {
            LayerKind::Plane
        } else {
            LayerKind::Signal
        };
    }
    p.pcb.board.outline = rect(0.0, 0.0, 60.0, 40.0);
    zone(&mut p, "plane", IN1, "GND", rect(0.0, 0.0, 60.0, 40.0));
    p
}

fn zone(p: &mut Project, id: &str, layer: CopperLayer, net: &str, outline: Vec<Point>) {
    let zone = Zone {
        id: id.into(),
        layer,
        net: net.into(),
        outline,
        clearance: 200_000,
    };
    p.pcb.zones.insert(id.into(), zone);
}

fn via(p: &mut Project, id: &str, net: &str, x: f64, y: f64) {
    let via = Via {
        id: id.into(),
        position: Point::mm(x, y),
        drill: 300_000,
        diameter: 600_000,
        net: net.into(),
        from: CopperLayer::Top,
        to: CopperLayer::Bottom,
    };
    p.pcb.vias.insert(id.into(), via);
}

fn track(p: &mut Project, id: &str, net: &str, a: (f64, f64), b: (f64, f64)) {
    let track = Track {
        id: id.into(),
        layer: CopperLayer::Top,
        width: 300_000,
        a: Point::mm(a.0, a.1),
        b: Point::mm(b.0, b.1),
        net: net.into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert(id.into(), track);
}

fn part(p: &mut Project, refdes: &str, component: &str, at: (f64, f64), nets: &[(&str, &str)]) {
    let def = builtin::get(component).unwrap_or_else(|| panic!("{component} is not built in"));
    p.library.insert(def.id.clone(), def);
    let fp = FootprintInstance {
        id: format!("fp_{refdes}"),
        symbol_id: format!("sym_{refdes}"),
        component_id: component.into(),
        refdes: refdes.into(),
        position: Point::mm(at.0, at.1),
        rotation: Rotation::R0,
        side: Side::Top,
        pad_nets: nets
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
        locked: false,
    };
    p.pcb.footprints.insert(fp.id.clone(), fp);
}

fn of<'a>(r: &'a Report, rule: &str) -> Vec<&'a Finding> {
    r.findings.iter().filter(|f| f.rule_id == rule).collect()
}

/// The findings of one rule on `p`.
fn found(p: &Project, rule: &str) -> Vec<Finding> {
    of(&drc::run(p), rule).into_iter().cloned().collect()
}

/// Audit p02, D14: C3 and C4, bulk capacitors of a 30 A bus, had no ground via within 17 mm.
#[test]
fn a_bulk_capacitor_far_from_its_ground_via_is_an_error() {
    let mut p = board();
    p.constraints.net_currents_a.insert("24V".into(), 30.0);
    let nets = [("1", "24V"), ("2", "GND")];
    part(&mut p, "C3", "CP_Elec_10x10.2", (15.0, 20.0), &nets);
    // The only way to the plane: the top pour, and a via 25 mm further on.
    zone(
        &mut p,
        "top",
        CopperLayer::Top,
        "GND",
        rect(16.0, 10.0, 55.0, 30.0),
    );
    via(&mut p, "mcu", "GND", 46.7, 20.0);
    let f = found(&p, "DRC-042");
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].severity, Severity::Error);
    assert!(f[0].message.starts_with("C3.2 (GND)"), "{}", f[0].message);
    assert!(
        f[0].message.contains("via mcu, 25.0 mm away"),
        "{}",
        f[0].message
    );
    // One via beside the pad is not enough for a case of this size, two are.
    via(&mut p, "a", "GND", 19.35, 21.6);
    let f = found(&p, "DRC-042");
    assert_eq!((f.len(), f[0].severity), (1, Severity::Warning), "{f:?}");
    assert!(f[0].message.contains("through one via"), "{}", f[0].message);
    via(&mut p, "b", "GND", 20.35, 21.6);
    assert!(found(&p, "DRC-042").is_empty());
}

/// Audit p05, D2: ground pads of 100 nF capacitors with 2 to 15 mm of copper to their via.
#[test]
fn the_way_from_a_small_capacitor_is_measured_along_the_copper() {
    let at = |down: f64| {
        let mut p = board();
        part(
            &mut p,
            "C1",
            "C_0603",
            (20.0, 20.0),
            &[("1", "3V3"), ("2", "GND")],
        );
        let pad = &p.library["C_0603"].footprint.pads[1];
        let x = 20.0 + pad.position.x as f64 / 1e6;
        track(&mut p, "t1", "GND", (x, 20.0), (x, 20.0 - down));
        via(&mut p, "v1", "GND", x, 20.0 - down);
        p
    };
    let severity = |p: &Project| found(p, "DRC-042").first().map(|f| f.severity);
    assert_eq!(severity(&at(1.5)), None);
    assert_eq!(severity(&at(2.8)), Some(Severity::Warning));
    assert_eq!(severity(&at(5.0)), Some(Severity::Error));
    // The same via beside the pad, reached by a track that first leads away from it.
    let mut p = at(1.5);
    let far = p.pcb.vias["v1"].position;
    let x = far.x as f64 / 1e6;
    p.pcb.tracks.clear();
    track(&mut p, "t1", "GND", (x, 20.0), (x, 23.0));
    track(&mut p, "t2", "GND", (x, 23.0), (x + 2.0, 23.0));
    track(&mut p, "t3", "GND", (x + 2.0, 23.0), (x + 2.0, 18.5));
    track(&mut p, "t4", "GND", (x + 2.0, 18.5), (x, 18.5));
    assert_eq!(severity(&p), Some(Severity::Error));
    // A project can set its own limit; one that is not a number leaves the rule open.
    let mut p = at(5.0);
    p.properties
        .insert("check.pin_via_max_mm".into(), "6".into());
    assert_eq!(severity(&p), Some(Severity::Warning));
    p.properties
        .insert("check.pin_via_max_mm".into(), "wide".into());
    let mut near = at(1.5);
    assert_eq!(drc::run(&near).state_of("DRC-042"), CheckState::Pass);
    near.properties = p.properties;
    assert_eq!(drc::run(&near).state_of("DRC-042"), CheckState::Unknown);
}

/// Audit p05, D1: a memory whose ground pins reached the plane through a cut-up top pour only.
#[test]
fn ic_ground_and_supply_pins_need_a_via_and_no_plane_is_unknown() {
    let mut p = board();
    let nets = [("4", "GND"), ("8", "3V3"), ("5", "SIG")];
    part(&mut p, "U1", "ATTINY85_SOIC-8", (30.0, 20.0), &nets);
    zone(
        &mut p,
        "top",
        CopperLayer::Top,
        "GND",
        rect(20.0, 10.0, 50.0, 30.0),
    );
    via(&mut p, "far", "GND", 45.0, 28.0);
    let f = found(&p, "DRC-042");
    // Pin 8 has no plane of its own net, pin 5 is a signal.
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].message.starts_with("U1.4 (GND)"), "{}", f[0].message);
    p.pcb.zones.clear();
    assert!(found(&p, "DRC-042").is_empty());
    assert_eq!(drc::run(&p).state_of("DRC-042"), CheckState::Unknown);
}

/// The suggested fix is two commands that can be run as they stand, and they clear the finding.
#[test]
fn the_suggested_commands_join_the_pad_to_its_plane() {
    use serde_json::{json, Value};
    fn run(e: &mut eak_runtime::Engine, command: Value) -> Vec<String> {
        let r = e.execute(eak_runtime::CommandRequest {
            expected_revision: e.project().revision,
            actor: eak_runtime::Actor::human(),
            command: serde_json::from_value(command.clone()).unwrap(),
            approval: None,
        });
        assert!(r.accepted, "{command}: {:?}", r.error);
        r.created
    }
    let mut e = eak_runtime::Engine::in_memory(Project::new("fix"));
    let outline = rect(0.0, 0.0, 40.0, 30.0);
    run(&mut e, json!({"type": "SetLayerCount", "count": 4}));
    run(
        &mut e,
        json!({"type": "SetBoardOutline", "points": outline}),
    );
    let place = json!({"type": "PlaceSymbol", "component_id": "ATTINY85_SOIC-8", "position": Point::mm(50.0, 50.0)});
    let symbol = run(&mut e, place)[0].clone();
    for (pin, name) in [("4", "GND"), ("8", "+3V3")] {
        run(
            &mut e,
            json!({"type": "LabelPin", "symbol_id": symbol, "pin": pin, "name": name, "kind": "power"}),
        );
    }
    run(&mut e, json!({"type": "SyncSchematicToPcb"}));
    run(&mut e, json!({"type": "AutoPlace"}));
    run(
        &mut e,
        json!({"type": "AddZone", "layer": IN1, "net": "GND", "outline": outline}),
    );
    let f = found(e.project(), "DRC-042");
    assert_eq!(f.len(), 1, "{f:?}");
    let fix = f[0].suggested_fix.clone().unwrap();
    let mut count = 0;
    for part in fix.split(" then ") {
        if let (Some(a), Some(b)) = (part.find('{'), part.rfind('}')) {
            run(&mut e, serde_json::from_str(&part[a..=b]).unwrap());
            count += 1;
        }
    }
    assert_eq!(count, 2, "{fix}");
    let r = drc::run(e.project());
    for rule in ["DRC-042", "DRC-002", "DRC-018", "DRC-019"] {
        assert!(of(&r, rule).is_empty(), "{:?}", of(&r, rule));
    }
}

/// Audit p03, D6: pours on inner layers ended 7 mm from the transistors they were to relieve.
#[test]
fn a_pour_no_via_joins_near_a_power_pad_is_a_dead_end() {
    let mut p = board();
    p.constraints.net_currents_a.insert("OUT".into(), 40.0);
    let nets = [("1", "G"), ("2", "OUT"), ("3", "IN")];
    part(&mut p, "Q1", "AO3400A_SOT-23", (30.0, 20.0), &nets);
    zone(
        &mut p,
        "top_out",
        CopperLayer::Top,
        "OUT",
        rect(10.0, 10.0, 50.0, 30.0),
    );
    zone(&mut p, "in2_out", IN2, "OUT", rect(10.0, 10.0, 50.0, 30.0));
    via(&mut p, "array", "OUT", 40.0, 20.0);
    let f = found(&p, "DRC-042");
    assert_eq!((f.len(), f[0].severity), (1, Severity::Warning), "{f:?}");
    assert!(
        f[0].message.contains("in2_out") && f[0].message.contains("Q1.2"),
        "{}",
        f[0].message
    );
    via(&mut p, "near", "OUT", 30.0, 17.0);
    assert!(found(&p, "DRC-042").is_empty());
}

/// Audit p02, D20: 18 vias at 1.24 mm pitch, 0.24 mm webs, made a 21 mm slot in the ground plane.
#[test]
fn a_row_of_vias_slots_the_plane_and_a_full_row_cuts_it() {
    let row = |n: i32, x0: f64, pitch: f64| {
        let mut p = board();
        for i in 0..n {
            via(
                &mut p,
                &format!("p{i:02}"),
                "24V",
                x0 + pitch * f64::from(i),
                20.0,
            );
        }
        via(&mut p, "g1", "GND", 30.0, 10.0);
        via(&mut p, "g2", "GND", 30.0, 30.0);
        found(&p, "DRC-043")
    };
    let f = row(18, 15.0, 1.24);
    assert_eq!((f.len(), f[0].severity), (1, Severity::Warning), "{f:?}");
    assert!(
        f[0].message.contains("18 vias or pads (24V)"),
        "{}",
        f[0].message
    );
    assert!(
        f[0].message.contains("over 22.1 mm with 17 webs"),
        "{}",
        f[0].message
    );
    // The same vias with 0.36 mm webs, and a short group.
    assert!(row(18, 15.0, 1.36).is_empty());
    assert!(row(3, 15.0, 1.24).is_empty());
    // From edge to edge without a web.
    let f = row(60, 0.5, 1.0);
    assert_eq!((f.len(), f[0].severity), (1, Severity::Error), "{f:?}");
    assert!(
        f[0].message.contains("2 separate pieces"),
        "{}",
        f[0].message
    );
}

/// An edit is judged by the plane it cuts at once, and only the rows it touched are looked at: what
/// changed near them is what two whole runs differ by.
#[test]
fn an_edit_that_perforates_a_plane_is_told_at_once() {
    use eak_validation::fast::{changes, Focus, State, RULES};
    use std::collections::BTreeSet;
    const RULE: &str = "DRC-043";
    let ids = |f: &[Finding]| -> BTreeSet<String> { f.iter().map(|x| x.id.clone()).collect() };
    let mut p = board();
    let row = |p: &mut Project, name: &str, range: std::ops::Range<i32>, y: f64| {
        for i in range {
            via(p, &format!("{name}{i:02}"), "24V", 1.0 + f64::from(i), y);
        }
    };
    // A finished row, and one that is too short to matter.
    row(&mut p, "old", 0..10, 5.0);
    row(&mut p, "new", 0..4, 20.0);
    via(&mut p, "g", "GND", 30.5, 21.0);
    let mut before = State::new(&p);
    let mut news = vec![];
    for step in 0..6 {
        match step {
            0 => row(&mut p, "new", 4..58, 20.0),
            // Far from both rows.
            1 => via(&mut p, "far", "24V", 50.0, 35.0),
            // One of the row goes, so the row is another one.
            2 => drop(p.pcb.vias.remove("new30")),
            3 => p.pcb.vias.get_mut("g").unwrap().position = Point::mm(30.5, 30.0),
            4 => p.pcb.zones.get_mut("plane").unwrap().clearance = 100_000,
            _ => p.pcb.vias.retain(|id, _| !id.starts_with("new")),
        }
        let after = State::new(&p);
        let whole = |s: &State| ids(&s.check(&Focus::all(), &[RULE]).findings);
        let (was, is) = (whole(&before), whole(&after));
        let c = changes(&before, &after, &RULES);
        let mine = |f: &[Finding]| -> BTreeSet<String> {
            let f: Vec<Finding> = f.iter().filter(|f| f.rule_id == RULE).cloned().collect();
            ids(&f)
        };
        assert_eq!(mine(&c.new), &is - &was, "new after step {step}");
        assert_eq!(mine(&c.fixed), &was - &is, "fixed after step {step}");
        news.push(mine(&c.new).len());
        let full = drc::run(&p);
        let full: Vec<Finding> = of(&full, RULE).into_iter().cloned().collect();
        assert_eq!(ids(&full), is, "step {step}");
        before = after;
    }
    assert_eq!((news[0], news[1]), (1, 0), "{news:?}");
}

/// Audit p07, D2: vias of a 5 V pour centred on its edge, one of them carrying 1.9 A.
#[test]
fn a_via_on_the_edge_of_its_pour_is_reported() {
    let at = |y: f64, amps: f64| {
        let mut p = board();
        p.constraints.net_currents_a.insert("5V".into(), amps);
        zone(
            &mut p,
            "in",
            CopperLayer::Bottom,
            "5V",
            rect(10.0, 8.0, 50.0, 15.0),
        );
        via(&mut p, "v", "5V", 30.0, y);
        found(&p, "DRC-047")
    };
    let f = at(8.0, 1.9);
    assert_eq!((f.len(), f[0].severity), (1, Severity::Error), "{f:?}");
    let share = f[0].measured.as_ref().unwrap().value;
    assert!((40.0..60.0).contains(&share), "{share}");
    assert_eq!(at(8.0, 0.1)[0].severity, Severity::Warning);
    assert!(at(9.0, 1.9).is_empty());
}

/// Audit p07, D1: a 5 V pour cut in two, its pieces joined by a 0.3 mm track that carries the load.
/// DRC-008 follows the current through the pieces of a pour and the tracks between them.
#[test]
fn a_cut_pour_joined_by_a_thin_track_is_too_weak() {
    let mut p = board();
    p.constraints.net_currents_a.insert("5V".into(), 6.0);
    part(
        &mut p,
        "J1",
        "TERM_1x02_P5.08",
        (12.0, 20.0),
        &[("1", "5V"), ("2", "GND")],
    );
    part(
        &mut p,
        "J2",
        "TERM_1x02_P5.08",
        (48.0, 20.0),
        &[("1", "5V"), ("2", "GND")],
    );
    zone(
        &mut p,
        "in",
        CopperLayer::Bottom,
        "5V",
        rect(2.0, 10.0, 58.0, 30.0),
    );
    let weak = |p: &Project| {
        found(p, "DRC-008")
            .iter()
            .any(|f| f.severity == Severity::Error)
    };
    // A via away from the way of the current: the rule looks at routed nets.
    via(&mut p, "v0", "5V", 5.0, 27.0);
    assert!(!weak(&p), "{:?}", found(&p, "DRC-008"));
    track(&mut p, "cut", "FB", (30.0, 1.0), (30.0, 39.0));
    p.pcb.tracks.get_mut("cut").unwrap().layer = CopperLayer::Bottom;
    via(&mut p, "v1", "5V", 28.0, 20.0);
    via(&mut p, "v2", "5V", 32.0, 20.0);
    track(&mut p, "bridge", "5V", (28.0, 20.0), (32.0, 20.0));
    let f = found(&p, "DRC-008");
    assert!(
        weak(&p) && f.iter().any(|x| x.objects == ["bridge"]),
        "{f:?}"
    );
}

/// Audit p01, D1: a gate track across the source pour left a sliver of copper to the shunt.
/// The neck is measured and its cutting track named; below the minimum track width it is no
/// connection at all.
#[test]
fn a_track_that_leaves_a_sliver_of_a_pour_is_named() {
    let at = |end: f64| {
        let mut p = board();
        p.constraints.min_track_width = 150_000;
        p.constraints.net_currents_a.insert("5V".into(), 6.0);
        part(
            &mut p,
            "J1",
            "TERM_1x02_P5.08",
            (12.0, 20.0),
            &[("1", "5V"), ("2", "GND")],
        );
        part(
            &mut p,
            "J2",
            "TERM_1x02_P5.08",
            (48.0, 20.0),
            &[("1", "5V"), ("2", "GND")],
        );
        zone(
            &mut p,
            "in",
            CopperLayer::Bottom,
            "5V",
            rect(2.0, 10.0, 58.0, 30.0),
        );
        via(&mut p, "v0", "5V", 5.0, 27.0);
        track(&mut p, "gate", "HO", (30.0, 1.0), (30.0, end));
        p.pcb.tracks.get_mut("gate").unwrap().layer = CopperLayer::Bottom;
        p
    };
    let open = |p: &Project| found(p, "DRC-004").iter().any(|f| f.message.contains("5V"));
    let p = at(29.15);
    assert!(!open(&p));
    let f = found(&p, "DRC-008");
    let neck = f
        .iter()
        .find(|f| f.objects == ["in"])
        .unwrap_or_else(|| panic!("{f:?}"));
    assert_eq!(neck.severity, Severity::Error);
    assert!(
        neck.message
            .contains("beside track gate (HO), which cuts it"),
        "{}",
        neck.message
    );
    // 30 mm less half the track (0.15 mm) and the clearance (0.2 mm).
    assert!(!open(&at(29.45)), "0.2 mm of copper is a connection");
    assert!(open(&at(29.55)), "0.1 mm of copper is no connection");
}

/// Audit p02, D23: a grounded M3 hole with a switching node one clearance from its pad.
#[test]
fn foreign_copper_under_a_screw_head_is_an_error() {
    let hole = |net: Option<&str>, component: &str| {
        let mut p = board();
        let nets: Vec<(&str, &str)> = net.map(|n| ("1", n)).into_iter().collect();
        part(&mut p, "H4", component, (30.0, 20.0), &nets);
        p
    };
    let mut p = hole(Some("GND"), "MountingHole_M3");
    track(&mut p, "phase", "PHASE_C", (33.55, 10.0), (33.55, 30.0));
    let f = found(&p, "DRC-044");
    assert_eq!((f.len(), f[0].severity), (1, Severity::Error), "{f:?}");
    assert!(
        f[0].message
            .contains("3.40 mm from the hole centre, 3.50 mm"),
        "{}",
        f[0].message
    );
    // Copper of its own net may lie there, and other copper outside the washer.
    p.pcb.tracks.get_mut("phase").unwrap().net = "GND".into();
    assert!(found(&p, "DRC-044").is_empty());
    p.pcb.tracks.clear();
    track(&mut p, "phase", "PHASE_C", (33.7, 10.0), (33.7, 30.0));
    assert!(found(&p, "DRC-044").is_empty());
    // A stated diameter replaces the default.
    let def = p.library.get_mut("MountingHole_M3").unwrap();
    def.ratings.push(Rating {
        name: "hardware_keepout_diameter".into(),
        value: 9.0,
        unit: "mm".into(),
        source: "M3 spacer".into(),
        verified: false,
    });
    assert_eq!(found(&p, "DRC-044").len(), 1);
    // A bare hole: a via of any net.
    let mut p = hole(None, "MountingHole_M3_NPTH");
    via(&mut p, "v", "GND", 32.5, 20.0);
    assert_eq!(found(&p, "DRC-044").len(), 1);
}

/// The pour of another net leaves the washer free, the pour of the hole's net still reaches it.
#[test]
fn pours_keep_out_of_the_washer_of_a_netted_hole() {
    let mut p = board();
    part(
        &mut p,
        "H1",
        "MountingHole_M3",
        (15.0, 20.0),
        &[("1", "GND")],
    );
    zone(
        &mut p,
        "phase",
        CopperLayer::Top,
        "PHASE",
        rect(5.0, 5.0, 55.0, 35.0),
    );
    track(&mut p, "t", "PHASE", (40.0, 20.0), (45.0, 20.0));
    zone(
        &mut p,
        "gnd",
        CopperLayer::Bottom,
        "GND",
        rect(5.0, 5.0, 55.0, 35.0),
    );
    assert!(found(&p, "DRC-044").is_empty());
    let geo = BoardGeometry::build(&p);
    let nearest = |id: &str| {
        let fill = geo.fill(id).unwrap();
        let filled = (0..fill.cells.len()).filter(|i| fill.cells[*i] != 0);
        let far = filled.map(|i| fill.cell_center(i % fill.cols, i / fill.cols));
        far.map(|c| c.dist(Point::mm(15.0, 20.0)) / 1e6)
            .fold(f64::INFINITY, f64::min)
    };
    assert!(
        (3.5..4.0).contains(&nearest("phase")),
        "{}",
        nearest("phase")
    );
    assert!(nearest("gnd") < 3.2, "{}", nearest("gnd"));
}

/// Audit p02, D25: regulator tabs without a single thermal via.
#[test]
fn a_hot_tab_needs_vias_and_an_undeclared_one_is_unknown() {
    let mut p = board();
    let nets = [("1", "GND"), ("2", "3V3"), ("3", "5V"), ("4", "3V3")];
    part(&mut p, "U2", "AMS1117-3.3_SOT-223", (30.0, 20.0), &nets);
    zone(
        &mut p,
        "back",
        CopperLayer::Bottom,
        "3V3",
        rect(20.0, 10.0, 40.0, 30.0),
    );
    assert!(found(&p, "DRC-045").is_empty());
    assert_eq!(drc::run(&p).state_of("DRC-045"), CheckState::Unknown);
    p.constraints.part_dissipation_w.insert("U2".into(), 1.7);
    let f = found(&p, "DRC-045");
    assert_eq!((f.len(), f[0].severity), (1, Severity::Error), "{f:?}");
    assert!(f[0].message.contains("0 thermal vias"), "{}", f[0].message);
    let mut cooled = p.clone();
    cooled
        .library
        .get_mut("AMS1117-3.3_SOT-223")
        .unwrap()
        .ratings
        .push(Rating {
            name: "heatsink_thermal_resistance".into(),
            value: 20.0,
            unit: "°C/W".into(),
            source: "heatsink data sheet".into(),
            verified: false,
        });
    assert_eq!(drc::run(&cooled).state_of("DRC-045"), CheckState::Pass);
    for (i, (x, y)) in [(29.0, 22.7), (31.0, 22.7), (29.0, 23.7), (31.0, 23.7)]
        .iter()
        .enumerate()
    {
        assert_eq!(found(&p, "DRC-045").len(), 1, "{i} vias");
        via(&mut p, &format!("t{i}"), "3V3", *x, *y);
    }
    assert_eq!(drc::run(&p).state_of("DRC-045"), CheckState::Pass);
    // Little heat needs no vias.
    p.pcb.vias.clear();
    p.constraints.part_dissipation_w.insert("U2".into(), 0.4);
    assert_eq!(drc::run(&p).state_of("DRC-045"), CheckState::Pass);
}

/// Audit p08, D11: 250 V relay terminals and not one word on the silkscreen.
#[test]
fn a_mains_connector_needs_a_warning_and_terminal_text() {
    let mut p = board();
    part(
        &mut p,
        "J1",
        "TERM_1x02_P5.08",
        (30.0, 20.0),
        &[("1", "L"), ("2", "N")],
    );
    p.constraints.net_voltages_v.insert("L".into(), 230.0);
    assert_eq!(drc::run(&p).state_of("DRC-046"), CheckState::Unknown);
    p.constraints.net_voltages_v.insert("N".into(), 0.0);
    let f = found(&p, "DRC-046");
    assert_eq!(f.len(), 2, "{f:?}");
    assert!(f.iter().all(|x| x.severity == Severity::Warning));
    let mut label = |id: &str, text: &str| {
        let text = PcbText {
            id: id.into(),
            layer: DrawLayer::TopSilk,
            position: Point::mm(30.0, 27.0),
            text: text.into(),
            size: 1_000_000,
            stroke_width: 0,
            rotation: Rotation::R0,
        };
        p.pcb.texts.insert(id.into(), text);
        found(&p, "DRC-046")
    };
    let f = label("a", "L  N");
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].message.contains("230 V"), "{}", f[0].message);
    assert!(label("b", "DANGER 230V").is_empty());
}

/// Audit p03, D15: a board of 95 parts without a test point on any net.
#[test]
fn buses_need_test_access_unless_waived() {
    let mut p = board();
    part(
        &mut p,
        "R1",
        "R_0603",
        (20.0, 20.0),
        &[("1", "I2C1_SDA"), ("2", "3V3")],
    );
    part(
        &mut p,
        "R2",
        "R_0603",
        (30.0, 20.0),
        &[("1", "I2C1_SCL"), ("2", "3V3")],
    );
    let found = |p: &Project| {
        let r = dfm::run(p, &dfm::default_profile(p));
        of(&r, "DFM-012").into_iter().cloned().collect::<Vec<_>>()
    };
    let f = found(&p);
    assert_eq!((f.len(), f[0].severity), (1, Severity::Warning), "{f:?}");
    assert!(
        f[0].message.contains("I2C1_SCL, I2C1_SDA"),
        "{}",
        f[0].message
    );
    part(
        &mut p,
        "TP1",
        "TP_SMD_D1.0",
        (40.0, 20.0),
        &[("1", "I2C1_SDA")],
    );
    let f = found(&p);
    assert!(f[0].message.ends_with(": I2C1_SCL"), "{}", f[0].message);
    p.properties
        .insert("check.test_access_waived".into(), "I2C1_SCL".into());
    assert!(found(&p).is_empty());
    let r = dfm::run(&p, &dfm::default_profile(&p));
    assert!(r
        .limitations
        .iter()
        .any(|l| l.contains("waived") && l.contains("I2C1_SCL")));
}
