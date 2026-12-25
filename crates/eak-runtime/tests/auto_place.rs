//! AutoPlace (ADR-0081) on whole boards: a mirror of the live-test board (30 x 40 mm USB-C sensor
//! node) and the reference design, both measured against the placer AutoPlace replaced.

use eak_core::*;
use eak_engineering::placement_intel::{self as intel, Role};
use eak_engineering::placer::{place, Options, Placement};
use eak_runtime::command::Command as C;
use eak_runtime::{fixtures, Actor, CommandRequest, CommandResponse, Engine};

/// A bypass capacitor stands at most this far (pad to pad) from the supply pin it serves.
const DECAP_LIMIT_MM: f64 = 3.5;

/// 16-pin USB-C receptacle: contacts in one row at the back, shell tabs, mating face at +Y.
fn usb_c() -> ComponentDef {
    let mut d = builtin::get("CONN_1x02_P2.54").unwrap();
    let smd = d_pad(&builtin::get("R_0603").unwrap(), 0.3, 1.45);
    let tab = d.footprint.pads[0].clone();
    d.id = "USB_C_Receptacle_16P".into();
    d.name = "USB-C receptacle, 16 pins".into();
    d.footprint.name = d.id.clone();
    let row = [
        "A1", "A4", "A5", "B8", "A6", "B7", "A7", "B6", "A8", "B5", "B4", "B1",
    ];
    let mut pads: Vec<PadDef> = row
        .iter()
        .enumerate()
        .map(|(i, n)| PadDef {
            number: (*n).into(),
            position: Point::mm(-3.3 + 0.6 * i as f64, -4.05),
            ..smd.clone()
        })
        .collect();
    let tabs = [(-4.32, -3.1), (4.32, -3.1), (-4.32, 1.05), (4.32, 1.05)];
    for (i, (x, y)) in tabs.into_iter().enumerate() {
        pads.push(PadDef {
            number: format!("S{}", i + 1),
            position: Point::mm(x, y),
            size_x: geom::mm(1.0),
            size_y: geom::mm(1.6),
            drill: Some(geom::mm(0.6)),
            ..tab.clone()
        });
    }
    d.footprint.pads = pads;
    d.footprint.courtyard_half_w = geom::mm(5.32);
    d.footprint.courtyard_half_h = geom::mm(5.27);
    d
}

fn d_pad(d: &ComponentDef, w: f64, h: f64) -> PadDef {
    PadDef {
        size_x: geom::mm(w),
        size_y: geom::mm(h),
        ..d.footprint.pads[0].clone()
    }
}

fn add(p: &mut Project, salt: &str, refdes: &str, def: ComponentDef, nets: &[(&str, &str)]) {
    // Ids differ from build to build, as they do in real projects.
    let id = format!("fp_{salt}{}", refdes.chars().rev().collect::<String>());
    let y = -5.0 * p.pcb.footprints.len() as f64;
    p.pcb.footprints.insert(
        id.clone(),
        FootprintInstance {
            id,
            symbol_id: format!("sym_{refdes}"),
            component_id: def.id.clone(),
            refdes: refdes.into(),
            position: Point::mm(-30.0, y),
            rotation: Rotation::R0,
            side: Side::Top,
            locked: false,
            pad_nets: nets
                .iter()
                .map(|(pad, net)| (pad.to_string(), net.to_string()))
                .collect(),
        },
    );
    p.library.insert(def.id.clone(), def);
}

fn sensor_node(salt: &str) -> Project {
    let mut p = Project::new("sensor-node");
    p.pcb.board.outline = vec![
        Point::mm(0.0, 0.0),
        Point::mm(30.0, 0.0),
        Point::mm(30.0, 40.0),
        Point::mm(0.0, 40.0),
    ];
    let lib = |id: &str| builtin::get(id).unwrap();
    let usb = [
        ("A1", "GND"),
        ("B1", "GND"),
        ("A4", "VBUS"),
        ("B4", "VBUS"),
        ("A5", "CC1"),
        ("B5", "CC2"),
        ("A6", "USB_DP"),
        ("B6", "USB_DP"),
        ("A7", "USB_DM"),
        ("B7", "USB_DM"),
        ("S1", "GND"),
        ("S2", "GND"),
        ("S3", "GND"),
        ("S4", "GND"),
    ];
    add(&mut p, salt, "J1", usb_c(), &usb);
    let esp = lib("ESP32-C3-MINI-1");
    let mut nets = vec![
        ("3", "+3V3"),
        ("8", "EN"),
        ("18", "SDA"),
        ("19", "SCL"),
        ("20", "LED"),
        ("23", "BOOT"),
        ("26", "USB_DM"),
        ("27", "USB_DP"),
    ];
    let grounds = esp.pin_map["1"].clone();
    nets.extend(grounds.iter().map(|g| (g.as_str(), "GND")));
    add(&mut p, salt, "U1", esp, &nets);
    let ldo = [("1", "VBUS"), ("2", "GND"), ("3", "VBUS"), ("5", "+3V3")];
    add(&mut p, salt, "U2", lib("LDO_SOT-23-5"), &ldo);
    let sht = [("1", "SDA"), ("2", "SCL"), ("3", "+3V3"), ("4", "GND")];
    add(&mut p, salt, "U3", lib("SHT40_DFN-4"), &sht);
    for (refdes, part, a, b) in [
        ("C1", "C_0805", "VBUS", "GND"),
        ("C2", "C_0805", "+3V3", "GND"),
        ("C3", "C_0603", "+3V3", "GND"),
        ("C4", "C_0603", "+3V3", "GND"),
        ("C5", "C_0805", "+3V3", "GND"),
        ("C6", "C_0603", "EN", "GND"),
        ("R1", "R_0603", "CC1", "GND"),
        ("R2", "R_0603", "CC2", "GND"),
        ("R3", "R_0603", "+3V3", "SDA"),
        ("R4", "R_0603", "+3V3", "SCL"),
        ("R5", "R_0603", "+3V3", "EN"),
        ("R6", "R_0603", "+3V3", "BOOT"),
        ("R7", "R_0603", "LED", "LED_A"),
        ("D1", "LED_0603", "GND", "LED_A"),
    ] {
        add(&mut p, salt, refdes, lib(part), &[("1", a), ("2", b)]);
    }
    for (refdes, net) in [("SW1", "EN"), ("SW2", "BOOT")] {
        let nets = [("1", net), ("2", net), ("3", "GND"), ("4", "GND")];
        add(&mut p, salt, refdes, lib("SW_Tactile_6x6_THT"), &nets);
    }
    p
}

fn apply(p: &mut Project, r: &Placement) {
    for m in &r.moves {
        let fp = p.pcb.footprints.get_mut(&m.footprint_id).unwrap();
        fp.position = m.position;
        fp.rotation = m.rotation;
        fp.side = m.side;
    }
}

fn by_ref<'a>(p: &'a Project, refdes: &str) -> &'a FootprintInstance {
    let mut all = p.pcb.footprints.values();
    all.find(|f| f.refdes == refdes).unwrap()
}

fn courtyard(p: &Project, f: &FootprintInstance) -> Rect {
    let d = &p.library[&f.component_id].footprint;
    let (w, h) = f
        .rotation
        .apply_size(d.courtyard_half_w * 2, d.courtyard_half_h * 2);
    Rect::centered(f.position, w, h)
}

/// Half-perimeter length (mm) of every net but ground, which joins through the pour.
fn signal_length_mm(p: &Project) -> f64 {
    let mut nets: std::collections::BTreeMap<&str, Vec<Point>> = Default::default();
    for f in p.pcb.footprints.values() {
        for pad in &p.library[&f.component_id].footprint.pads {
            if let Some(n) = f.pad_nets.get(&pad.number) {
                if !intel::is_ground(n) {
                    nets.entry(n).or_default().push(p.pad_position(f, pad));
                }
            }
        }
    }
    let half = |pts: &Vec<Point>| {
        let r = Rect::from_points(pts).unwrap();
        geom::to_mm(r.width() + r.height())
    };
    nets.values().map(half).sum()
}

/// Prints the board and its findings straight to stderr, so the CI log shows it on a pass too.
fn report(name: &str, p: &Project) {
    use std::fmt::Write as _;
    use std::io::Write as _;
    let a = intel::analyze(p);
    let mut out = format!("== {name}: signal length {:.1} mm\n", signal_length_mm(p));
    for r in &a.rationale {
        let f = by_ref(p, &r.refdes);
        let (x, y) = (geom::to_mm(f.position.x), geom::to_mm(f.position.y));
        let turn = f.rotation.degrees();
        let _ = writeln!(out, "  ({x:6.2}, {y:6.2}) {turn:3}  {}", r.text);
    }
    for f in &a.findings {
        let _ = writeln!(out, "  {}: {}", f.rule, f.message);
    }
    let _ = std::io::stderr().write_all(out.as_bytes());
}

/// Hard rules on the finished board: no courtyard overlap, everything inside the outline (an edge
/// connector may overhang, its pads may not).
fn assert_legal(p: &Project) {
    let bb = Rect::from_points(&p.pcb.board.outline).unwrap();
    let inner = bb.inflate(-p.constraints.board_edge_clearance);
    let within = |r: &Rect| inner.contains(r.min) && inner.contains(r.max);
    let fps: Vec<_> = p.pcb.footprints.values().collect();
    for (i, f) in fps.iter().enumerate() {
        let r = courtyard(p, f);
        let def = &p.library[&f.component_id];
        if intel::facing(intel::classify(&f.refdes, Some(def)), def, 0).is_none() {
            assert!(within(&r), "{} leaves the board: {r:?}", f.refdes);
        }
        for pad in &def.footprint.pads {
            let (w, h) = f.rotation.apply_size(pad.size_x, pad.size_y);
            let pr = Rect::centered(p.pad_position(f, pad), w, h);
            assert!(within(&pr), "{}.{}", f.refdes, pad.number);
        }
        for g in &fps[i + 1..] {
            let hit = r.intersects(&courtyard(p, g)) && f.side == g.side;
            assert!(!hit, "{} overlaps {}", f.refdes, g.refdes);
        }
    }
}

fn placed(p: &Project, opt: &Options) -> Project {
    let r = place(p, opt);
    let mut out = p.clone();
    apply(&mut out, &r);
    report("AutoPlace", &out);
    assert!(r.unplaced.is_empty(), "{:?}", r.unplaced);
    out
}

#[test]
fn sensor_node_follows_the_layout_rules() {
    let start = sensor_node("a");
    let mut old = start.clone();
    previous::place(&mut old, 500_000);
    report("previous placer", &old);
    let p = placed(&start, &Options::default());
    assert_legal(&p);

    // The receptacle overhangs a board edge by its rule, contacts towards the board.
    let bb = Rect::from_points(&p.pcb.board.outline).unwrap();
    let to_edge = |q: Point| {
        [
            q.x - bb.min.x,
            bb.max.x - q.x,
            q.y - bb.min.y,
            bb.max.y - q.y,
        ]
        .into_iter()
        .min()
        .unwrap()
    };
    let j1 = by_ref(&p, "J1");
    assert_eq!(to_edge(j1.position), geom::mm(5.27 - 1.5));
    let contact = p.library[&j1.component_id].pad("A6").unwrap();
    assert!(to_edge(p.pad_position(j1, contact)) > geom::mm(7.0));

    // The antenna end of the module is on an edge and nothing stands in its keep-out.
    let u1 = by_ref(&p, "U1");
    let esp = &p.library[&u1.component_id];
    let margin = geom::mm(intel::ANTENNA_MARGIN_MM);
    let keep = intel::antenna_keepout(esp, u1.position, u1.rotation, u1.side, margin).unwrap();
    let f = intel::antenna(esp).unwrap();
    let dir = intel::turned(f.dir, u1.rotation, u1.side);
    let end = intel::along(u1.position, dir, f.edge_offset);
    assert_eq!(to_edge(end), 0, "antenna end at {end:?}");
    for f in p.pcb.footprints.values().filter(|f| f.refdes != "U1") {
        assert!(!courtyard(&p, f).intersects(&keep), "{}", f.refdes);
    }

    // Every bypass capacitor is at the supply pin of its own IC, one per IC before a second.
    let a = intel::analyze(&p);
    let serves = |c: &str| {
        let r = a.rationale.iter().find(|r| r.refdes == c).unwrap();
        assert_eq!(r.role, Role::DecouplingCapacitor, "{c}");
        assert!(r.distance_mm.unwrap() <= DECAP_LIMIT_MM, "{}", r.text);
        r.serves.clone().unwrap()
    };
    assert_eq!(serves("C1"), "U2");
    assert_eq!(serves("C2"), "U2");
    assert_eq!(serves("C3"), "U1");
    assert_eq!(serves("C4"), "U3");
    assert_eq!(serves("C5"), "U1");
    for rule in [
        "PLACE-DECAP-IC",
        "PLACE-CONNECTOR-FACING",
        "PLACE-ANTENNA-EDGE",
        "PLACE-ANTENNA-KEEPOUT",
    ] {
        assert!(a.findings.iter().all(|f| f.rule != rule), "{rule}");
    }

    // Buttons are at an edge, and no quarter of the board is left empty.
    for sw in ["SW1", "SW2"] {
        let r = courtyard(&p, by_ref(&p, sw));
        assert!(to_edge(r.min).min(to_edge(r.max)) <= geom::mm(2.0), "{sw}");
    }
    for k in 0..4 {
        let y = geom::mm(10.0) * k;
        let strip = Rect {
            min: Point::new(0, y),
            max: Point::new(geom::mm(30.0), y + geom::mm(10.0)),
        };
        let mut all = p.pcb.footprints.values();
        let used = all.any(|f| courtyard(&p, f).intersects(&strip));
        assert!(used, "nothing between y = {y} nm and 10 mm above");
    }
}

#[test]
fn placement_is_deterministic_whatever_the_ids() {
    let seats = |salt: &str| {
        let mut p = sensor_node(salt);
        let r = place(&p, &Options::default());
        apply(&mut p, &r);
        let mut v: Vec<_> = p
            .pcb
            .footprints
            .values()
            .map(|f| (f.refdes.clone(), f.position, f.rotation.degrees()))
            .collect();
        v.sort();
        v
    };
    assert_eq!(seats("a"), seats("zz"));
}

#[test]
fn locked_and_already_placed_parts_stay() {
    let mut p = sensor_node("a");
    let id = by_ref(&p, "U3").id.clone();
    let u3 = p.pcb.footprints.get_mut(&id).unwrap();
    (u3.position, u3.rotation, u3.locked) = (Point::mm(15.3, 17.1), Rotation::R90, true);
    let locked = u3.clone();
    let p = placed(&p, &Options::default());
    assert_eq!(p.pcb.footprints[&id], locked);
    assert_legal(&p);

    // Only the parts that are off the board move.
    let mut next = p.clone();
    for refdes in ["R7", "D1"] {
        let id = by_ref(&next, refdes).id.clone();
        next.pcb.footprints.get_mut(&id).unwrap().position = Point::mm(-20.0, 0.0);
    }
    let opt = Options {
        only_unplaced: true,
        ..Options::default()
    };
    let r = place(&next, &opt);
    assert_eq!(r.moves.len(), 2, "{:?}", r.unplaced);
    apply(&mut next, &r);
    assert_legal(&next);
    for f in p.pcb.footprints.values() {
        if f.refdes != "R7" && f.refdes != "D1" {
            assert_eq!(next.pcb.footprints[&f.id], *f);
        }
    }
}

fn run(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

#[test]
fn reference_design_is_no_longer_than_with_the_previous_placer() {
    let mut e = Engine::in_memory(Project::new("ref"));
    fixtures::build_schematic(&mut e).unwrap();
    let points = vec![
        Point::mm(0.0, 0.0),
        Point::mm(40.0, 0.0),
        Point::mm(40.0, 30.0),
        Point::mm(0.0, 30.0),
    ];
    assert!(run(&mut e, C::SetBoardOutline { points }).accepted);
    assert!(run(&mut e, C::SyncSchematicToPcb).accepted);
    let mut old = e.project().clone();
    previous::place(&mut old, 1_000_000);
    report("previous placer", &old);
    let auto = |only_unplaced| C::AutoPlace {
        grid: Some(1_000_000),
        only_unplaced,
        bottom_passives: false,
    };
    let r = run(&mut e, auto(false));
    assert!(r.accepted, "{:?}", r.error);
    let p = e.project();
    report("AutoPlace", p);
    assert_legal(p);
    let (new, before) = (signal_length_mm(p), signal_length_mm(&old));
    assert!(new <= before, "{new:.1} mm against {before:.1} mm");
    // The reasons travel with the result.
    let why = r.warnings.iter().find(|w| w.starts_with("why each part"));
    let why = why.expect("a reason per part");
    assert!(why.contains("C3: decoupling on +3V3 for U2 pin 8"), "{why}");

    // Nothing is left to place, so the board is not touched again.
    let again = run(&mut e, auto(true));
    assert!(!again.accepted);
}

/// The placer AutoPlace used before ADR-0081, kept as the baseline: greedy, one pass, each part at
/// the grid position nearest to the connected parts placed so far.
mod previous {
    use super::*;

    fn phase(refdes: &str) -> u8 {
        match refdes.trim_end_matches(|c: char| c.is_ascii_digit()) {
            "J" => 1,
            "U" => 2,
            _ => 3,
        }
    }

    fn shared(a: &FootprintInstance, b: &FootprintInstance) -> usize {
        let nets = |f: &FootprintInstance| -> std::collections::BTreeSet<String> {
            f.pad_nets.values().cloned().collect()
        };
        nets(a).intersection(&nets(b)).count()
    }

    pub fn place(p: &mut Project, grid: Nm) {
        let bb = Rect::from_points(&p.pcb.board.outline).unwrap();
        let inner = bb.inflate(-p.constraints.board_edge_clearance);
        let nets = |f: &FootprintInstance| {
            let mut v: Vec<&String> = f.pad_nets.values().collect();
            v.sort();
            v.dedup();
            v.len()
        };
        let mut order: Vec<Id> = p.pcb.footprints.keys().cloned().collect();
        order.sort_by_key(|id| {
            let f = &p.pcb.footprints[id];
            let r = f.refdes.clone();
            (phase(&r), std::cmp::Reverse(nets(f)), r)
        });
        let mut done: Vec<Id> = vec![];
        for id in order {
            let mut f = p.pcb.footprints[&id].clone();
            // Any IC pad on the rail counted as "the" pad of a bypass capacitor.
            let rail = f.pad_nets.values().find(|n| intel::is_power(n)).cloned();
            let grounded = f.pad_nets.values().any(|n| intel::is_ground(n));
            let mut pads: Vec<Point> = vec![];
            if let Some(rail) = rail.filter(|_| f.refdes.starts_with('C') && grounded) {
                for ic in done.iter().map(|d| &p.pcb.footprints[d]) {
                    if !ic.refdes.starts_with('U') {
                        continue;
                    }
                    for pad in &p.library[&ic.component_id].footprint.pads {
                        if ic.pad_nets.get(&pad.number) == Some(&rail) {
                            pads.push(p.pad_position(ic, pad));
                        }
                    }
                }
            }
            let near: Vec<(Rect, Point, usize)> = done
                .iter()
                .map(|d| &p.pcb.footprints[d])
                .map(|o| (courtyard(p, o), o.position, shared(&f, o)))
                .collect();
            let linked = near.iter().any(|n| n.2 > 0);
            let mut best: Option<(f64, Point, Rotation)> = None;
            let mut y = bb.min.y + grid;
            while y < bb.max.y {
                let mut x = bb.min.x + grid;
                while x < bb.max.x {
                    let at = Point::new(x, y);
                    x += grid;
                    for deg in [0, 90, 180, 270] {
                        f.position = at;
                        f.rotation = Rotation::from_degrees(deg).unwrap();
                        let r = courtyard(p, &f);
                        // Courtyard, then the legend text above it, inside the edge clearance.
                        let top = Point::new(r.max.x, r.max.y + 1_330_000);
                        let dot = Point::new(r.min.x - 450_000, r.min.y);
                        let fits = inner.contains(dot) && inner.contains(top);
                        let hit = |n: &(Rect, Point, usize)| n.0.inflate(300_000).intersects(&r);
                        if !fits || near.iter().any(hit) {
                            continue;
                        }
                        let mut cost: f64 = near.iter().map(|n| n.2 as f64 * at.dist(n.1)).sum();
                        if !linked {
                            cost = at.dist(bb.center()) * 0.5;
                        }
                        if phase(&f.refdes) == 1 {
                            cost = 20.0 * intel::edge_distance(at, &p.pcb.board.outline);
                        }
                        let snap = pads
                            .iter()
                            .map(|q| at.dist(*q))
                            .fold(f64::INFINITY, f64::min);
                        if snap.is_finite() {
                            cost += 10.0 * snap;
                        }
                        if deg != 0 {
                            cost += 1.0;
                        }
                        if best.is_none_or(|b| cost < b.0) {
                            best = Some((cost, at, f.rotation));
                        }
                    }
                }
                y += grid;
            }
            if let Some((_, at, rot)) = best {
                let slot = p.pcb.footprints.get_mut(&id).unwrap();
                (slot.position, slot.rotation) = (at, rot);
                done.push(id);
            }
        }
    }
}
