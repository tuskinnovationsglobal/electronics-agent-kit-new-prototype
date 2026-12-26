//! Currents by sink (ADR-0127): each track and via is held to what it carries, a declaration the
//! design contradicts holds the release, and an undeclared power net is unknown.

use eak_core::geom::mm;
use eak_core::{
    builtin, ComponentDef, CopperLayer, FootprintInstance, PinCurrent, PinFlow, PinType, Point,
    Project, Rotation, Side, Stackup, Track, Via, Zone,
};
use eak_engineering::board::BoardGeometry;
use eak_engineering::{current, power_path};
use eak_validation::{drc, CheckState, Finding, Severity};
use std::io::Write;

const RAIL: &str = "+1V0";
const TOP: CopperLayer = CopperLayer::Top;

fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Point> {
    [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
        .map(|(x, y)| Point::mm(x, y))
        .to_vec()
}

fn board(w: f64, h: f64) -> Project {
    let mut p = Project::new("sinks");
    p.pcb.board.outline = rect(0.0, 0.0, w, h);
    p.constraints.via_plating_um = Some(25.0);
    p
}

/// A part with one row of `n` surface pads 1 mm apart, pin `k` named `name(k)`.
fn row(id: &str, category: &str, n: usize, pin_type: PinType, name: &str) -> ComponentDef {
    let mut def = builtin::get("R_0603").unwrap();
    let (pin, pad) = (def.symbol.pins[0].clone(), def.footprint.pads[0].clone());
    def.id = id.into();
    def.name = id.into();
    def.category = category.into();
    def.default_value = id.into();
    def.ratings.clear();
    def.pin_map.clear();
    def.symbol.pins.clear();
    def.footprint.pads.clear();
    for k in 0..n {
        let number = format!("{}", k + 1);
        let mut pin = pin.clone();
        pin.number = number.clone();
        pin.name = name.into();
        pin.electrical_type = pin_type;
        def.symbol.pins.push(pin);
        let mut pad = pad.clone();
        pad.number = number.clone();
        pad.position = Point::mm(k as f64, 0.0);
        pad.size_x = mm(0.4);
        pad.size_y = mm(0.4);
        def.footprint.pads.push(pad);
        def.pin_map.insert(number.clone(), vec![number]);
    }
    def
}

fn place(p: &mut Project, refdes: &str, def: ComponentDef, at: (f64, f64), nets: &[(&str, &str)]) {
    let fp = FootprintInstance {
        id: format!("fp_{refdes}"),
        symbol_id: format!("sym_{refdes}"),
        component_id: def.id.clone(),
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
    p.library.insert(def.id.clone(), def);
    p.pcb.footprints.insert(fp.id.clone(), fp);
}

/// A two-pole terminal with its pad 2 on `net` at `at`.
fn terminal(p: &mut Project, refdes: &str, net: &str, at: (f64, f64)) {
    let def = builtin::get("TERM_1x02_P5.08").unwrap();
    let pad = def.footprint.pads.iter().find(|x| x.number == "2").unwrap();
    let (dx, dy) = (pad.position.x as f64 / 1e6, pad.position.y as f64 / 1e6);
    let nets = [("1", "GND"), ("2", net)];
    place(p, refdes, def, (at.0 - dx, at.1 - dy), &nets);
}

fn track(p: &mut Project, id: &str, net: &str, width: f64, a: (f64, f64), b: (f64, f64)) {
    track_on(p, id, net, TOP, width, a, b);
}

fn track_on(
    p: &mut Project,
    id: &str,
    net: &str,
    layer: CopperLayer,
    width: f64,
    a: (f64, f64),
    b: (f64, f64),
) {
    let track = Track {
        id: id.into(),
        layer,
        width: mm(width),
        a: Point::mm(a.0, a.1),
        b: Point::mm(b.0, b.1),
        net: net.into(),
        arc_deg: None,
    };
    p.pcb.tracks.insert(id.into(), track);
}

fn via(p: &mut Project, id: &str, net: &str, at: (f64, f64)) {
    let via = Via {
        id: id.into(),
        position: Point::mm(at.0, at.1),
        drill: mm(0.3),
        diameter: mm(0.6),
        net: net.into(),
        from: CopperLayer::Top,
        to: CopperLayer::Bottom,
    };
    p.pcb.vias.insert(id.into(), via);
}

fn declare(p: &mut Project, refdes: &str, pin: &str, amps: f64) {
    let pins = p.constraints.pin_currents.entry(format!("sym_{refdes}"));
    let flow = PinFlow::Sink;
    pins.or_default()
        .insert(pin.into(), PinCurrent { amps, flow });
}

fn found(p: &Project, rule: &str) -> Vec<Finding> {
    let mut f = drc::run(p).findings;
    f.retain(|f| f.rule_id == rule);
    f
}

/// A supply at the left, a trunk along y = 10 and 40 balls of one IC, each on a 0.2 mm stub.
fn many_balls(trunk: f64) -> Project {
    let mut p = board(70.0, 30.0);
    p.constraints.net_currents_a.insert(RAIL.into(), 2.0);
    terminal(&mut p, "J1", RAIL, (10.0, 10.0));
    let def = row("BGA", "IC", 40, PinType::PowerIn, "VDD");
    let nets: Vec<(String, &str)> = (1..=40).map(|k| (k.to_string(), RAIL)).collect();
    let nets: Vec<(&str, &str)> = nets.iter().map(|(a, b)| (a.as_str(), *b)).collect();
    place(&mut p, "U1", def, (20.0, 14.0), &nets);
    track(&mut p, "trunk", RAIL, trunk, (10.0, 10.0), (59.0, 10.0));
    for k in 0..40 {
        let x = 20.0 + k as f64;
        track(&mut p, &format!("stub{k}"), RAIL, 0.2, (x, 14.0), (x, 10.0));
    }
    p
}

/// Regression: every stub to a ball had to carry the current of the whole rail.
#[test]
fn thin_stubs_to_many_balls_pass_and_the_trunk_carries_the_total() {
    let p = many_balls(3.0);
    let r = drc::run(&p);
    let f = found(&p, "DRC-008");
    assert!(f.is_empty(), "{f:#?}");
    // That the balls share evenly is assumed, and said.
    let assumed = r.limitations.iter().find(|l| l.contains("evenly"));
    assert!(assumed.unwrap().contains("U1 (40 pins)"));

    let f = found(&many_balls(0.3), "DRC-008");
    assert_eq!(f.len(), 1, "{f:#?}");
    assert_eq!(f[0].objects, ["trunk"]);
    assert_eq!(f[0].severity, Severity::Error);
    assert!(f[0].message.contains("(trunk)"), "{}", f[0].message);
    assert!(
        f[0].message.contains("2.00 A passes it"),
        "{}",
        f[0].message
    );
}

#[test]
fn a_ball_declared_to_draw_most_of_the_rail_fails_its_stub() {
    let mut p = many_balls(3.0);
    declare(&mut p, "U1", "7", 1.8);
    let f = found(&p, "DRC-008");
    assert_eq!(f.len(), 1, "{f:#?}");
    assert_eq!(f[0].objects, ["stub6"]);
    assert!(f[0].message.contains("(stub)"), "{}", f[0].message);
}

/// Loads nobody declared, each on a thin stub: one finding for the net, not one for each stub.
#[test]
fn an_unknown_split_is_one_finding_and_pin_currents_settle_it() {
    let mut p = board(70.0, 30.0);
    p.constraints.net_currents_a.insert(RAIL.into(), 2.0);
    terminal(&mut p, "J1", RAIL, (10.0, 10.0));
    track(&mut p, "trunk", RAIL, 3.0, (10.0, 10.0), (59.0, 10.0));
    for k in 0..10 {
        let x = 20.0 + 3.0 * k as f64;
        let def = row("LOAD", "Module", 1, PinType::PowerIn, "VDD");
        let name = format!("U{k}");
        place(&mut p, &name, def, (x, 14.0), &[("1", RAIL)]);
        track(&mut p, &format!("stub{k}"), RAIL, 0.2, (x, 14.0), (x, 10.0));
    }
    let f = found(&p, "DRC-008");
    assert_eq!(f.len(), 1, "{f:#?}");
    assert_eq!((f[0].severity, f[0].objects.len()), (Severity::Error, 10));
    assert!(f[0].message.contains("10 stub"), "{}", f[0].message);
    let fix = f[0].suggested_fix.as_ref().unwrap();
    assert!(fix.contains("SetPinCurrent"), "{fix}");
    // The id stays when the copper changes: it names the net.
    let mut q = p.clone();
    q.pcb.tracks.get_mut("stub3").unwrap().width = mm(3.0);
    let again = found(&q, "DRC-008");
    assert_eq!(
        (again[0].id.clone(), again[0].objects.len()),
        (f[0].id.clone(), 9)
    );

    (0..10).for_each(|k| declare(&mut p, &format!("U{k}"), "1", 0.2));
    let f = found(&p, "DRC-008");
    assert!(f.is_empty(), "{f:#?}");
    assert_eq!(drc::run(&p).state_of("DRC-008"), CheckState::Unknown, "GND");
    p.constraints.net_currents_a.insert("GND".into(), 2.0);
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-008"), CheckState::Pass);
}

/// Regression: the via to a relay that draws 0.13 A had to carry the 3.7 A of the rail.
#[test]
fn a_relay_branch_via_carries_the_relay_only() {
    let mut p = board(70.0, 30.0);
    p.constraints.net_currents_a.insert("+5V".into(), 3.7);
    terminal(&mut p, "J1", "+5V", (10.0, 10.0));
    terminal(&mut p, "J2", "+5V", (50.0, 10.0));
    let coil = row("RELAY", "Relay", 1, PinType::Passive, "A1");
    place(&mut p, "K1", coil, (30.0, 20.0), &[("1", "+5V")]);
    track(&mut p, "main", "+5V", 5.0, (10.0, 10.0), (50.0, 10.0));
    via(&mut p, "v1", "+5V", (30.0, 10.0));
    via(&mut p, "v2", "+5V", (30.0, 18.0));
    let bottom = CopperLayer::Bottom;
    track_on(&mut p, "b", "+5V", bottom, 3.0, (30.0, 10.0), (30.0, 18.0));
    track(&mut p, "coil", "+5V", 3.0, (30.0, 18.0), (30.0, 20.0));
    // Nobody said what the relay draws: one finding for both vias.
    let f = found(&p, "DRC-027");
    assert_eq!((f.len(), f[0].objects.len()), (1, 2), "{f:#?}");
    declare(&mut p, "K1", "1", 0.13);
    let f = found(&p, "DRC-027");
    assert!(f.is_empty(), "{f:#?}");
    declare(&mut p, "K1", "1", 3.0);
    let f = found(&p, "DRC-027");
    assert_eq!(f.len(), 2, "{f:#?}");
    assert_eq!(f[0].measured.as_ref().unwrap().value, 3.0);
}

/// Regression: a sense line was held to the current of the net it measures.
#[test]
fn a_sense_tap_carries_no_load_current() {
    for (name, pin_type) in [
        ("VSENSE", PinType::PowerIn),
        ("FB", PinType::Passive),
        ("IN+", PinType::Input),
    ] {
        let mut p = board(70.0, 30.0);
        p.constraints.net_currents_a.insert("+5V".into(), 5.0);
        terminal(&mut p, "J1", "+5V", (10.0, 10.0));
        terminal(&mut p, "J2", "+5V", (50.0, 10.0));
        let def = row("AMP", "IC", 1, pin_type, name);
        place(&mut p, "U1", def, (30.0, 20.0), &[("1", "+5V")]);
        track(&mut p, "main", "+5V", 8.0, (10.0, 10.0), (50.0, 10.0));
        track(&mut p, "tap", "+5V", 0.15, (30.0, 10.0), (30.0, 20.0));
        let f = found(&p, "DRC-008");
        assert!(f.is_empty(), "{name}: {f:#?}");
        // Not a rule without exceptions: a declaration overrides the name.
        declare(&mut p, "U1", "1", 3.0);
        assert_eq!(found(&p, "DRC-008").len(), 1, "{name}");
    }
}

/// Copper that joins no supply to a load is not known to be good.
#[test]
fn copper_apart_from_the_supply_is_unknown() {
    let mut p = many_balls(3.0);
    p.pcb.tracks.remove("stub5");
    track(&mut p, "stub5", RAIL, 0.2, (25.0, 14.0), (25.0, 13.0));
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-008"), CheckState::Unknown);
    let rule = r.rule_results.iter().find(|x| x.rule_id == "DRC-008");
    let why = &rule.unwrap().reason;
    p.constraints.net_currents_a.insert("GND".into(), 0.01);
    let r = drc::run(&p);
    let rule = r.rule_results.iter().find(|x| x.rule_id == "DRC-008");
    let after = &rule.unwrap().reason;
    assert!(after.contains("U1.6"), "{why} / {after}");
}

/// Regression: a net without a declared current was judged by the rating of a converter on it.
#[test]
fn a_converter_rating_never_stands_for_an_undeclared_current() {
    let mut p = board(70.0, 30.0);
    terminal(&mut p, "J1", "VBAT", (10.0, 10.0));
    let u1 = builtin::get("LMR33630_HSOIC-8").unwrap();
    let nets = [("2", "VBAT"), ("1", "GND"), ("8", "LX")];
    place(&mut p, "U1", u1, (30.0, 15.0), &nets);
    let r = drc::run(&p);
    assert_eq!(r.state_of("DRC-008"), CheckState::Unknown);
    let taken = |l: &String| l.contains("output rating");
    assert!(!r.limitations.iter().any(taken), "{:#?}", r.limitations);
}

#[test]
fn no_fix_offers_a_higher_temperature_rise() {
    let mut p = many_balls(0.3);
    p.constraints.net_currents_a.insert(RAIL.into(), 9.0);
    for f in drc::run(&p).findings {
        let fix = f.suggested_fix.unwrap_or_default();
        assert!(!fix.contains("temperature rise ("), "{fix}");
        assert!(!fix.contains("temp_rise_c"), "{fix}");
    }
}

/// 650 parts, 6 layers, about 3 000 tracks and 100 pours. The time goes to the log of the test run.
#[test]
fn currents_of_a_large_board_are_solved_in_seconds() {
    let mut p = board(300.0, 220.0);
    p.pcb.board.stackup = Stackup::multilayer(6, 1_600_000, 1.0, 1.0, "FR-4", 4.5);
    let mut parts = 0;
    for rail in 0..20 {
        let net = format!("R{rail}");
        let y = 6.0 + 10.0 * rail as f64;
        p.constraints.net_currents_a.insert(net.clone(), 3.0);
        terminal(&mut p, &format!("J{rail}"), &net, (12.0, y));
        parts += 1;
        for s in 0..48 {
            let (x0, x1) = (12.0 + 5.7 * s as f64, 12.0 + 5.7 * (s + 1) as f64);
            let id = format!("t{rail}_{s}");
            track(&mut p, &id, &net, 0.6, (x0, y), (x1, y));
        }
        for k in 0..32 {
            let x = 20.0 + 8.3 * k as f64;
            let def = row("LOAD2", "Module", 2, PinType::PowerIn, "VDD");
            let name = format!("U{rail}_{k}");
            place(
                &mut p,
                &name,
                def,
                (x, y + 4.0),
                &[("1", &net), ("2", &net)],
            );
            parts += 1;
            let id = |s: &str| format!("{s}{rail}_{k}");
            track(&mut p, &id("a"), &net, 0.2, (x, y + 4.0), (x, y));
            track(
                &mut p,
                &id("b"),
                &net,
                0.2,
                (x + 1.0, y + 4.0),
                (x + 1.0, y),
            );
            track(
                &mut p,
                &id("c"),
                &net,
                0.2,
                (x, y + 4.0),
                (x + 1.0, y + 4.0),
            );
            via(&mut p, &id("v"), &net, (x + 0.5, y));
        }
        let layers = [1, 2, 3, 4].map(CopperLayer::Inner);
        for (z, layer) in layers.into_iter().chain([CopperLayer::Bottom]).enumerate() {
            let id = format!("z{rail}_{z}");
            let zone = Zone {
                id: id.clone(),
                layer,
                net: net.clone(),
                outline: rect(5.0, y - 4.0, 295.0, y + 5.0),
                clearance: 200_000,
            };
            p.pcb.zones.insert(id, zone);
        }
    }
    assert!(parts >= 650, "{parts}");
    let geo = BoardGeometry::build(&p);
    let start = std::time::Instant::now();
    let path = power_path::of_board(&p);
    let currents = current::net_currents(&p, &path);
    let carried = current::weak_copper(&p, &path, &currents, &geo.copper, &geo.fills);
    let took = start.elapsed();
    // Straight to the stream: the test harness keeps `eprintln!` of a passing test to itself.
    let mut log = std::io::stderr();
    let _ = writeln!(
        log,
        "current solver: {parts} parts, {} tracks, {} vias, {} pours in {} ms",
        p.pcb.tracks.len(),
        p.pcb.vias.len(),
        geo.fills.len(),
        took.as_millis()
    );
    assert_eq!(carried.checked.len(), 20);
    assert!(carried.unsettled.len() <= 20, "one for each net at most");
    // Generous, for a busy runner. A debug build took 21 s when this was written.
    let limit = if cfg!(debug_assertions) { 120 } else { 30 };
    assert!(took.as_secs() < limit, "{took:?}");
}
