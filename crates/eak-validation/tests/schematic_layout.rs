//! `LayoutSchematic` on sheets as agents leave them: parts dropped in rows, connected by labels on
//! pin tips and by diagonal wires. The netlist must survive exactly and the readability report
//! must be clean.

use eak_core::*;
use eak_engineering::netlist;
use eak_engineering::schematic_draw as draw;
use eak_runtime::command::Command as C;
use eak_runtime::engine::*;
use eak_runtime::CommandError;
use eak_validation::readability;
use std::collections::BTreeMap;

const GRID: Nm = readability::GRID;

struct Draw {
    p: Project,
    sheet: Id,
    /// Column spacing of the rough placement, mm.
    pitch: f64,
}

impl Draw {
    fn new(pitch: f64) -> Draw {
        let p = Project::new("layout");
        let sheet = p.first_sheet_id().unwrap().clone();
        Draw { p, sheet, pitch }
    }

    /// Drop a part on the next place of a rough raster; its symbol id is `sym_<refdes>`.
    fn part(&mut self, refdes: &str, component: &str, value: &str) {
        let def = builtin::get(component).unwrap();
        self.p.library.insert(component.into(), def);
        let n = self.p.schematic.symbols.len();
        let (column, row) = ((n % 6) as f64, (n / 6) as f64);
        let id = format!("sym_{refdes}");
        self.p.schematic.symbols.insert(
            id.clone(),
            SymbolInstance {
                id,
                sheet_id: self.sheet.clone(),
                component_id: component.into(),
                refdes: refdes.into(),
                value: value.into(),
                position: Point::mm(30.3 + self.pitch * column, 190.1 - 33.0 * row),
                rotation: Rotation::R0,
                mirror: false,
                field_visibility: BTreeMap::new(),
                field_placement: BTreeMap::new(),
            },
        );
    }

    fn pin(&self, at: &str) -> Point {
        let (refdes, pin) = at.split_once('.').unwrap();
        let s = &self.p.schematic.symbols[&format!("sym_{refdes}")];
        self.p.pin_position(s, pin).unwrap()
    }

    fn label(&mut self, name: &str, kind: LabelKind, pins: &[&str]) {
        for at in pins {
            let id = format!("lbl_{:03}", self.p.schematic.labels.len());
            let label = NetLabel {
                id: id.clone(),
                sheet_id: self.sheet.clone(),
                name: name.into(),
                position: self.pin(at),
                kind,
                scope: match kind {
                    LabelKind::Power => NetScope::Global,
                    LabelKind::Net => NetScope::Local,
                },
                power_style: None,
                orientation: None,
            };
            self.p.schematic.labels.insert(id, label);
        }
    }

    fn power(&mut self, name: &str, pins: &[&str]) {
        self.label(name, LabelKind::Power, pins);
    }

    fn net(&mut self, name: &str, pins: &[&str]) {
        self.label(name, LabelKind::Net, pins);
    }

    /// Unnamed net: straight wires from pin to pin.
    fn wire(&mut self, pins: &[&str]) {
        for w in pins.windows(2) {
            let id = format!("wir_{:03}", self.p.schematic.wires.len());
            let wire = Wire {
                id: id.clone(),
                sheet_id: self.sheet.clone(),
                a: self.pin(w[0]),
                b: self.pin(w[1]),
            };
            self.p.schematic.wires.insert(id, wire);
        }
    }
}

/// Header, LDO with its input and output capacitor, output header.
fn ldo(pitch: f64) -> Draw {
    let mut d = Draw::new(pitch);
    d.part("J1", "CONN_1x02_P2.54", "5V in");
    d.part("U1", "AMS1117-3.3_SOT-223", "AMS1117-3.3");
    d.part("C1", "C_0805", "10u");
    d.part("C2", "C_0805", "22u");
    d.part("J2", "CONN_1x02_P2.54", "3V3 out");
    d.wire(&["J1.1", "U1.3"]);
    d.net("VIN", &["U1.3", "C1.1"]);
    d.power("+3V3", &["U1.2", "C2.1", "J2.1"]);
    d.power("GND", &["J1.2", "U1.1", "C1.2", "C2.2", "J2.2"]);
    d
}

/// MCU with four decoupling capacitors, reset RC, crystal, I2C sensor with pull-ups, LED and a
/// connector.
fn mcu(pitch: f64) -> Draw {
    let mut d = Draw::new(pitch);
    d.part("U1", "ATTINY85_SOIC-8", "ATtiny85");
    d.part("U2", "SHT40_DFN-4", "SHT40");
    for c in ["C1", "C2", "C3", "C4"] {
        d.part(c, "C_0603", "100n");
    }
    d.part("R1", "R_0603", "10k");
    d.part("C5", "C_0603", "100n");
    d.part("Y1", "XTAL_HC-49US", "8MHz");
    d.part("C6", "C_0603", "18p");
    d.part("C7", "C_0603", "18p");
    d.part("D1", "LED_0603", "Green");
    d.part("R2", "R_0603", "4k7");
    d.part("R3", "R_0603", "4k7");
    d.part("R4", "R_0603", "1k");
    d.part("J1", "CONN_1x04_P2.54", "Program");
    d.power(
        "+3V3",
        &[
            "U1.8", "U2.3", "C1.1", "C2.1", "C3.1", "C4.1", "R1.1", "R2.1", "R3.1", "J1.1",
        ],
    );
    d.power(
        "GND",
        &[
            "U1.4", "U2.4", "C1.2", "C2.2", "C3.2", "C4.2", "C5.2", "C6.2", "C7.2", "D1.1", "J1.2",
        ],
    );
    d.net("RESET", &["U1.1", "R1.2", "C5.1", "J1.3"]);
    d.net("SDA", &["U1.5", "U2.1", "R2.2"]);
    d.net("SCL", &["U1.7", "U2.2", "R3.2"]);
    d.net("XTAL1", &["U1.2", "Y1.1", "C6.1"]);
    d.net("XTAL2", &["U1.3", "Y1.2", "C7.1"]);
    d.net("LED", &["U1.6", "R4.1", "J1.4"]);
    d.wire(&["R4.2", "D1.2"]);
    d
}

fn layout(e: &mut Engine, sheet: &Id) -> CommandResponse {
    let rev = e.project().revision;
    e.execute(CommandRequest {
        expected_revision: rev,
        actor: Actor::human(),
        command: C::LayoutSchematic {
            sheet_id: Some(sheet.clone()),
        },
        approval: None,
    })
}

/// Net name -> (pins, driven by a power port).
fn nets(p: &Project) -> BTreeMap<String, (Vec<String>, bool)> {
    let all = netlist::build(p).nets.into_values();
    all.map(|n| {
        let pins = n.pins.iter().map(|r| format!("{}.{}", r.refdes, r.pin));
        (n.name, (pins.collect(), n.has_power_port))
    })
    .collect()
}

/// Lay `d` out and check everything a layout promises.
fn laid_out(d: Draw) -> Project {
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let before = e.project().clone();
    let r = layout(&mut e, &sheet);
    assert!(r.accepted, "{:?}", r.error);
    let after = e.project().clone();
    assert!(
        r.warnings.is_empty(),
        "{:?}\n{:#?}",
        r.warnings,
        drawing(&after)
    );
    assert_eq!(nets(&before), nets(&after), "the netlist changed");

    let size = draw::page_size(&after.schematic.sheets[&sheet]);
    let page = draw::Bounds::new(0.0, 0.0, size.0, size.1);
    let bodies: Vec<(&str, draw::Bounds)> = after
        .schematic
        .symbols
        .values()
        .map(|s| {
            let (x, y) = (s.position.x, s.position.y);
            assert_eq!((x % GRID, y % GRID), (0, 0), "{} is off grid", s.refdes);
            let body = draw::symbol_body(&after.library[&s.component_id].symbol, s);
            assert!(body.inside(&page), "{} is off the sheet", s.refdes);
            (s.refdes.as_str(), body)
        })
        .collect();
    for (i, (a, x)) in bodies.iter().enumerate() {
        for (b, y) in &bodies[i + 1..] {
            assert!(!x.overlaps(y), "{a} overlaps {b}");
        }
    }
    for w in after.schematic.wires.values() {
        assert!(
            (w.a.x == w.b.x) != (w.a.y == w.b.y),
            "not orthogonal: {w:?}"
        );
        for (a, x) in &bodies {
            let inside = x.length_inside(draw::pos(w.a), draw::pos(w.b));
            assert!(inside < 0.1, "a wire runs through {a}: {w:?}");
        }
    }
    let pins: Vec<Point> = after
        .schematic
        .symbols
        .values()
        .flat_map(|s| draw::placed_pins(&after.library[&s.component_id].symbol, s))
        .map(|q| q.at)
        .collect();
    for l in after.schematic.labels.values() {
        assert!(!pins.contains(&l.position), "{} sits on a pin", l.name);
    }
    let report = readability::run(&after, None);
    let bad: Vec<String> = report
        .report
        .findings
        .iter()
        .filter(|f| f.severity != eak_validation::report::Severity::Info)
        .map(|f| format!("{} {}", f.rule_id, f.message))
        .collect();
    assert!(bad.is_empty(), "{bad:#?}\n{:#?}", drawing(&after));
    assert!(report.neat);

    // The result is stable, and one undo brings the old drawing back.
    let again = layout(&mut e, &sheet);
    assert!(
        matches!(again.error, Some(CommandError::NothingTo(_))),
        "a second layout must find nothing to do: {:?}",
        again.error
    );
    let undone = e.undo(e.project().revision, &Actor::human());
    assert!(undone.accepted, "{:?}", undone.error);
    assert_eq!(e.project().schematic, before.schematic);
    after
}

/// The layout refuses and leaves the project as it was.
fn refused(d: Draw) -> CommandError {
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let before = e.project().clone();
    let r = layout(&mut e, &sheet);
    assert!(!r.accepted);
    assert_eq!(e.project(), &before);
    r.error.unwrap()
}

/// Each capacitor is within `steps` grid units of the nearest IC supply pin on its net.
fn decoupled(p: &Project, caps: &[&str], steps: Nm) {
    let nl = netlist::build(p);
    let at = |id: &str, pin: &str| {
        let s = &p.schematic.symbols[id];
        p.pin_position(s, pin).unwrap()
    };
    for c in caps {
        let id = format!("sym_{c}");
        let rail = &nl.nets[&nl.pin_net[&(id.clone(), "1".to_string())]];
        let supply = |q: &&netlist::PinRef| {
            matches!(q.electrical_type, PinType::PowerIn | PinType::PowerOut)
        };
        let from = at(&id, "1");
        let near = rail.pins.iter().filter(supply).map(|q| {
            let to = at(&q.symbol_id, &q.pin);
            from.dist(to) / GRID as f64
        });
        let near = near.fold(f64::INFINITY, f64::min);
        assert!(near <= steps as f64, "{c} is {near:.1} steps away");
    }
}

/// Everything but the ids.
fn drawing(p: &Project) -> Vec<String> {
    let s = &p.schematic;
    let symbols = s.symbols.values().map(|x| {
        let (at, turn) = (x.position, x.rotation);
        format!("{} {at:?} {turn:?} {}", x.refdes, x.mirror)
    });
    let wires = s.wires.values().map(|w| format!("{:?} {:?}", w.a, w.b));
    let labels = s.labels.values();
    let labels = labels.map(|l| format!("{} {:?} {:?}", l.name, l.kind, l.position));
    let mut v: Vec<String> = symbols.chain(wires).chain(labels).collect();
    v.sort();
    v
}

#[test]
fn an_ldo_with_its_capacitors() {
    let p = laid_out(ldo(40.0));
    decoupled(&p, &["C1", "C2"], 24);
    // The power entry is left of the regulator.
    let x = |id: &str| p.schematic.symbols[id].position.x;
    assert!(x("sym_J1") < x("sym_U1"));
    assert!(x("sym_U1") < x("sym_J2"), "the output is on the right");
}

#[test]
fn an_mcu_with_everything_around_it() {
    let p = laid_out(mcu(41.0));
    decoupled(&p, &["C1", "C2", "C3", "C4"], 40);
    // Grounds hang down and supplies stand up at every decoupling capacitor.
    for c in ["C1", "C2", "C3", "C4"] {
        let s = &p.schematic.symbols[&format!("sym_{c}")];
        let y = |pin: &str| p.pin_position(s, pin).unwrap().y;
        assert!(y("1") > y("2"), "{c} is upside down");
    }
}

#[test]
fn the_same_circuit_gives_the_same_drawing() {
    // Twice from the same drawing, and from another rough placement.
    let first = drawing(&laid_out(mcu(41.0)));
    assert_eq!(first, drawing(&laid_out(mcu(41.0))));
    assert_eq!(first, drawing(&laid_out(mcu(38.7))));
}

#[test]
fn a_module_with_a_label_on_every_pin() {
    let mut d = Draw::new(40.0);
    d.part("U1", "ESP32-C3-MINI-1", "ESP32-C3-MINI-1");
    let pins = d.p.library["ESP32-C3-MINI-1"].symbol.pins.clone();
    for pin in &pins {
        let at = format!("U1.{}", pin.number);
        match pin.electrical_type {
            PinType::NoConnect => {}
            PinType::PowerIn if pin.name.contains("GND") => d.power("GND", &[&at]),
            PinType::PowerIn => d.power("+3V3", &[&at]),
            _ => d.net(&format!("NET_{}", pin.number), &[&at]),
        }
    }
    let p = laid_out(d);
    // Names on the left side of the module grow away from it.
    let left = Some(LabelOrientation::Left);
    assert!(p.schematic.labels.values().any(|l| l.orientation == left));
}

#[test]
fn what_does_not_fit_or_is_not_supported_is_refused() {
    let mut d = Draw::new(40.0);
    for i in 0..200 {
        d.part(&format!("U{i}"), "ATTINY85_SOIC-8", "ATtiny85");
    }
    match refused(d) {
        CommandError::Precondition(m) => assert!(m.contains("larger sheet"), "{m}"),
        other => panic!("{other:?}"),
    }

    let mut d = ldo(40.0);
    let bus = Bus {
        id: "bus_1".into(),
        sheet_id: d.sheet.clone(),
        name: "D[0..1]".into(),
        points: vec![Point::mm(20.0, 20.0), Point::mm(120.0, 20.0)],
    };
    d.p.schematic.buses.insert(bus.id.clone(), bus);
    match refused(d) {
        CommandError::Precondition(m) => assert!(m.contains("buses"), "{m}"),
        other => panic!("{other:?}"),
    }
}
