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
use serde_json::json;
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
                tolerance_pct: None,
                pin_uses: Default::default(),
                converter_output: None,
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
            keep: vec![],
            only: None,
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
    // Which part a capacitor serves is a guess in circuits joined by labels alone.
    let guess = |w: &String| w.contains("SetServedPin");
    assert!(
        r.warnings.iter().all(guess),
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
        .map(|f| format!("{} {} {:?}", f.rule_id, f.message, f.location))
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
fn an_ic_without_a_capacitor_gets_one_from_a_bank() {
    // One wired supply for both ICs: the wires do not say whose the capacitors are.
    let mut d = Draw::new(40.0);
    d.part("U1", "ATTINY85_SOIC-8", "ATtiny85");
    for c in ["C1", "C2", "C3"] {
        d.part(c, "C_0603", "100n");
    }
    d.part("J1", "CONN_1x04_P2.54", "Bus");
    d.part("U2", "SHT40_DFN-4", "SHT40");
    for c in ["C1.1", "C2.1", "C3.1"] {
        d.wire(&["U1.8", c]);
    }
    d.wire(&["U1.8", "U2.3"]);
    d.power("+3V3", &["U1.8", "J1.1"]);
    d.power("GND", &["U1.4", "U2.4", "C1.2", "C2.2", "C3.2", "J1.2"]);
    d.net("SDA", &["U1.5", "U2.1", "J1.3"]);
    d.net("SCL", &["U1.7", "U2.2", "J1.4"]);
    let p = laid_out(d);
    // Each IC has at least one of them inside its frame.
    let inside = |ic: &str| {
        let frame = &p.schematic.graphics[&format!("frm_sym_{ic}")].graphic;
        let Graphic::Rectangle { min, max, .. } = frame else {
            panic!("{frame:?}")
        };
        let at = |c: &&&str| p.schematic.symbols[&format!("sym_{c}")].position;
        let within = |c: &&&str| {
            let q = at(c);
            (min.x..=max.x).contains(&q.x) && (min.y..=max.y).contains(&q.y)
        };
        ["C1", "C2", "C3"].iter().filter(within).count()
    };
    let (first, second) = (inside("U1"), inside("U2"));
    assert!(first > 0 && second > 0, "{first} at U1, {second} at U2");
    assert_eq!(first + second, 3);
}

/// Four ICs on one supply, joined by ports, and two capacitors.
fn shared_supply() -> Draw {
    let mut d = Draw::new(40.0);
    for u in ["U1", "U2", "U3", "U4"] {
        d.part(u, "SHT40_DFN-4", "SHT40");
        d.power("+3V3", &[&format!("{u}.3")]);
        d.power("GND", &[&format!("{u}.4")]);
        d.net("SDA", &[&format!("{u}.1")]);
        d.net("SCL", &[&format!("{u}.2")]);
    }
    for c in ["C1", "C2"] {
        d.part(c, "C_0603", "100n");
        d.power("GND", &[&format!("{c}.2")]);
    }
    d
}

fn serves(p: &Project, cap: &str) -> Option<String> {
    let at = p.schematic.serves.get(&format!("sym_{cap}"))?;
    Some(format!("{}.{}", at.symbol_id, at.pin))
}

/// The IC a capacitor stands nearest to.
fn beside(p: &Project, cap: &str) -> String {
    let at = |id: &str| body(p, &p.schematic.symbols[id]).center();
    let cap = at(&format!("sym_{cap}"));
    let far = |u: &str| {
        let u = at(u);
        (((u.0 - cap.0).hypot(u.1 - cap.1)) * 100.0) as i64
    };
    let ics = ["sym_U1", "sym_U2", "sym_U3", "sym_U4"];
    ics.iter().min_by_key(|u| far(u)).unwrap().to_string()
}

#[test]
fn a_capacitor_stays_with_the_ic_it_is_wired_to() {
    let mut d = shared_supply();
    d.wire(&["C1.1", "U4.3"]);
    d.wire(&["C2.1", "U3.3"]);
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let r = layout(&mut e, &sheet);
    assert!(r.accepted && r.warnings.is_empty(), "{r:?}");
    let keeps = |p: &Project| {
        assert_eq!(serves(p, "C1").as_deref(), Some("sym_U4.3"));
        assert_eq!(serves(p, "C2").as_deref(), Some("sym_U3.3"));
        assert_eq!(beside(p, "C1"), "sym_U4");
        assert_eq!(beside(p, "C2"), "sym_U3");
    };
    keeps(e.project());
    // On a larger sheet everything is drawn once more.
    run(
        &mut e,
        C::SetSheetSize {
            sheet_id: sheet.clone(),
            width: 420_000_000,
            height: 297_000_000,
        },
    );
    let r = layout(&mut e, &sheet);
    assert!(r.accepted, "{:?}", r.error);
    keeps(e.project());
}

#[test]
fn a_recorded_pin_decides_where_a_capacitor_is_drawn() {
    let mut d = shared_supply();
    d.power("+3V3", &["C1.1", "C2.1"]);
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let set = |ic: &str, pin: &str| C::SetServedPin {
        capacitor_id: "sym_C1".into(),
        serves: Some(ServedPin {
            symbol_id: ic.into(),
            pin: pin.into(),
        }),
    };
    run(&mut e, set("sym_U4", "3"));
    let r = layout(&mut e, &sheet);
    assert!(r.accepted, "{:?}", r.error);
    // C1 was told, C2 is assumed and said so.
    let note = r.warnings.join("\n");
    assert!(
        note.contains("C2 at ") && !note.contains("C1 at "),
        "{note}"
    );
    assert_eq!(beside(e.project(), "C1"), "sym_U4");
    assert!(serves(e.project(), "C2").is_some());
    // Told otherwise, the next layout moves it.
    run(&mut e, set("sym_U2", "3"));
    let r = layout(&mut e, &sheet);
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(beside(e.project(), "C1"), "sym_U2");
}

fn tried(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

#[test]
fn a_served_pin_is_checked_and_goes_with_its_parts() {
    let mut d = shared_supply();
    d.power("+3V3", &["C1.1", "C2.1"]);
    let mut e = Engine::in_memory(d.p);
    let set = |cap: &str, at: Option<(&str, &str)>| C::SetServedPin {
        capacitor_id: format!("sym_{cap}"),
        serves: at.map(|(ic, pin)| ServedPin {
            symbol_id: format!("sym_{ic}"),
            pin: pin.into(),
        }),
    };
    use CommandError::{Invalid, NotFound, NothingTo, Precondition};
    let on_ground = tried(&mut e, set("C1", Some(("U1", "4"))));
    assert!(
        matches!(on_ground.error, Some(Precondition(_))),
        "{on_ground:?}"
    );
    let no_pin = tried(&mut e, set("C1", Some(("U1", "99"))));
    assert!(matches!(no_pin.error, Some(NotFound(_))), "{no_pin:?}");
    let not_a_capacitor = tried(&mut e, set("U1", Some(("U2", "3"))));
    assert!(
        matches!(not_a_capacitor.error, Some(Invalid(_))),
        "{not_a_capacitor:?}"
    );
    let nothing = tried(&mut e, set("C1", None));
    assert!(matches!(nothing.error, Some(NothingTo(_))), "{nothing:?}");

    let before = nets(e.project());
    run(&mut e, set("C1", Some(("U1", "3"))));
    run(&mut e, set("C2", Some(("U2", "3"))));
    assert_eq!(nets(e.project()), before);
    // Undo and redo, also of the first entry.
    for _ in 0..2 {
        assert!(e.undo(e.project().revision, &Actor::human()).accepted);
    }
    assert!(e.project().schematic.serves.is_empty());
    for _ in 0..2 {
        assert!(e.redo(e.project().revision, &Actor::human()).accepted);
    }
    assert_eq!(serves(e.project(), "C2").as_deref(), Some("sym_U2.3"));
    // An entry goes when either part is deleted.
    for gone in ["sym_U1", "sym_C2"] {
        let symbol_id = gone.into();
        run(&mut e, C::DeleteSymbol { symbol_id });
    }
    assert!(e.project().schematic.serves.is_empty());
}

#[test]
fn a_circuit_block_records_what_its_capacitors_serve() {
    let mut e = Engine::in_memory(Project::new("block"));
    let block = json!({"kind": "ldo_regulator", "regulator": "LD1117S33_SOT-223", "vin_v": 5.0,
        "vin_min_v": 4.75, "vout_v": 3.3, "iout_a": 0.4});
    let r = run(
        &mut e,
        C::AddCircuitBlock {
            sheet_id: None,
            block: serde_json::from_value(block).unwrap(),
            net_bindings: Default::default(),
            position: None,
            passive_size: None,
        },
    );
    let p = e.project();
    let served = &p.schematic.serves;
    assert_eq!(served.len(), 2, "{served:?}");
    assert!(served.values().all(|at| at.symbol_id == r.created[0]));
    let pins: std::collections::BTreeSet<&str> = served.values().map(|x| x.pin.as_str()).collect();
    assert_eq!(pins.len(), 2, "input and output: {served:?}");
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

/// A circuit block, the chip size of its passives and its port bindings.
type Added = (
    serde_json::Value,
    &'static str,
    Vec<(&'static str, &'static str)>,
);

/// A USB sensor node from seven circuit blocks, with a sensor, its capacitor and a data line
/// pull-up placed by hand: the sheet on which the layout of release candidate 8 drew supply ports
/// on signal wires and took parts away from their blocks.
fn node(switch_only: bool) -> Draw {
    let mut e = Engine::in_memory(Project::new("node"));
    let supply = ("vcc", "+3V3");
    let blocks: Vec<Added> = vec![
        (
            json!({"kind": "usb_c_sink", "current_a": 0.3}),
            "0603",
            vec![("vbus", "VBUS"), ("dp", "USB_DP"), ("dm", "USB_DM")],
        ),
        (
            json!({"kind": "ldo_regulator", "regulator": "LD1117S33_SOT-223", "vin_v": 5.0,
                "vin_min_v": 4.75, "vout_v": 3.3, "iout_a": 0.2}),
            "0805",
            vec![("vin", "VBUS"), ("vout", "+3V3")],
        ),
        (
            json!({"kind": "mcu_minimum", "mcu": "STM32F103CB_LQFP-48", "supply_v": 3.3,
                "header": ["VDD", "34", "37", "GND"], "straps": [{"pin": "44", "level": "low"}],
                "pin_nets": {"32": "USB_DM", "33": "USB_DP", "42": "SCL", "43": "SDA",
                    "5": "OSC_IN", "6": "OSC_OUT", "18": "LED"},
                "unused_pins": "no_connect"}),
            "0402",
            vec![("vdd", "+3V3"), ("reset", "NRST")],
        ),
        (
            json!({"kind": "crystal", "frequency_hz": 8e6, "crystal": "XTAL_3225"}),
            "0402",
            vec![("xin", "OSC_IN"), ("xout", "OSC_OUT")],
        ),
        (
            json!({"kind": "reset_button", "supply_v": 3.3, "switch_only": switch_only,
                "switch": "SW_Tactile_6x6_SMD"}),
            "0402",
            if switch_only {
                vec![("out", "NRST")]
            } else {
                vec![supply, ("out", "NRST")]
            },
        ),
        (
            json!({"kind": "i2c_pullups", "supply_v": 3.3, "speed": "fast",
                "bus_capacitance_f": 5e-11}),
            "0402",
            vec![supply, ("sda", "SDA"), ("scl", "SCL")],
        ),
        (
            json!({"kind": "indicator_led", "supply_v": 3.3, "forward_v": 2.0,
                "current_a": 0.003, "drive": "active_high"}),
            "0603",
            vec![("signal", "LED")],
        ),
    ];
    for (block, size, nets) in blocks {
        let nets = nets.into_iter().chain([("gnd", "GND")]);
        let kind = block["kind"].clone();
        let nets = nets.filter(|(port, _)| kind != "i2c_pullups" || *port != "gnd");
        run(
            &mut e,
            C::AddCircuitBlock {
                sheet_id: None,
                block: serde_json::from_value(block).unwrap(),
                net_bindings: nets.map(|(p, n)| (p.into(), n.into())).collect(),
                position: None,
                passive_size: Some(size.into()),
            },
        );
    }
    for (refdes, component, x, y, rotation, pins) in [
        (
            "U90",
            "SHT40_DFN-4",
            251.46,
            101.6,
            Rotation::R0,
            &[("1", "SDA"), ("2", "SCL"), ("3", "+3V3"), ("4", "GND")][..],
        ),
        (
            "C90",
            "C_0402",
            274.32,
            101.6,
            Rotation::R90,
            &[("1", "+3V3"), ("2", "GND")][..],
        ),
        (
            "R90",
            "R_0402",
            200.66,
            101.6,
            Rotation::R90,
            &[("1", "+3V3"), ("2", "USB_DP")][..],
        ),
    ] {
        let placed = run(
            &mut e,
            C::PlaceSymbol {
                sheet_id: None,
                component_id: component.into(),
                position: Point::mm(x, y),
                rotation,
                refdes: Some(refdes.into()),
                value: None,
                mirror: false,
                no_connects: vec![],
            },
        );
        for (pin, net) in pins {
            let (kind, power_style) = match *net {
                "GND" => (LabelKind::Power, Some(PowerStyle::Ground)),
                "+3V3" => (LabelKind::Power, Some(PowerStyle::Rail)),
                _ => (LabelKind::Net, None),
            };
            run(
                &mut e,
                C::LabelPin {
                    symbol_id: placed.created[0].clone(),
                    pin: pin.to_string(),
                    name: net.to_string(),
                    kind,
                    scope: NetScope::Global,
                    power_style,
                },
            );
        }
    }
    let p = e.project().clone();
    let sheet = p.first_sheet_id().unwrap().clone();
    Draw {
        p,
        sheet,
        pitch: 0.0,
    }
}

fn run(e: &mut Engine, command: C) -> CommandResponse {
    let r = e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    });
    assert!(r.accepted, "{:?}", r.error);
    r
}

fn body(p: &Project, s: &SymbolInstance) -> draw::Bounds {
    draw::symbol_body(&p.library[&s.component_id].symbol, s)
}

/// Lay out the node; `laid_out` allows no readability finding above info, SCH-016 included.
fn node_laid_out(switch_only: bool) {
    let p = laid_out(node(switch_only));
    // The parts of a block stand together: no two blocks share an area.
    let hulls: Vec<(&str, draw::Bounds)> = p
        .schematic
        .groups
        .values()
        .filter_map(|g| {
            let members = g.members.iter().filter_map(|m| p.schematic.symbols.get(m));
            let bodies: Vec<draw::Bounds> = members.map(|s| body(&p, s)).collect();
            // A lone switch is no block; it joins the part it resets.
            let whole = bodies.len() > 1;
            let hull = bodies.into_iter().reduce(draw::Bounds::union);
            Some((g.name.as_str(), hull.filter(|_| whole)?))
        })
        .collect();
    assert_eq!(hulls.len(), if switch_only { 6 } else { 7 });
    for (i, (a, x)) in hulls.iter().enumerate() {
        for (b, y) in &hulls[i + 1..] {
            // A crystal is drawn at the MCU it clocks.
            let clock = |s: &str| s.contains("Crystal") || s.contains("MCU");
            let apart = clock(a) && clock(b) || !x.overlaps(y);
            assert!(apart, "{a} and {b} are mixed: {x:?} {y:?}");
        }
    }
    // The capacitor drawn at the sensor stayed there.
    let at = |refdes: &str| {
        let mut all = p.schematic.symbols.values();
        let s = all.find(|s| s.refdes == refdes).unwrap();
        body(&p, s).center()
    };
    let far = |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).hypot(a.1 - b.1);
    let sensor = far(at("C90"), at("U90"));
    assert!(sensor < 50.0, "C90 is {sensor:.0} mm from the sensor");
}

#[test]
fn circuit_blocks_stay_together_without_false_connections() {
    node_laid_out(false);
}

#[test]
fn a_reset_switch_joins_the_mcu_without_false_connections() {
    node_laid_out(true);
}

#[test]
fn tidy_never_spoils_a_sheet_that_is_laid_out() {
    let d = node(true);
    let sheet = d.sheet.clone();
    let tidy = |e: &mut Engine| {
        e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::human(),
            command: C::TidySheet {
                sheet_id: Some(sheet.clone()),
            },
            approval: None,
        })
    };
    let mut e = Engine::in_memory(d.p.clone());
    assert!(layout(&mut e, &sheet).accepted);
    let neat = e.project().clone();
    assert!(matches!(
        tidy(&mut e).error,
        Some(CommandError::NothingTo(_))
    ));
    assert_eq!(e.project(), &neat);
    // And from the rough sheet it draws the same as the layout.
    let mut e = Engine::in_memory(d.p);
    assert!(tidy(&mut e).accepted);
    assert_eq!(drawing(e.project()), drawing(&neat));
}

#[test]
fn capacitors_of_one_supply_stand_in_a_row() {
    let p = laid_out(mcu(41.0));
    let at = |c: &str| p.schematic.symbols[&format!("sym_{c}")].position;
    let row: Vec<Point> = ["C1", "C3", "C4"].map(at).to_vec();
    assert!(row.iter().all(|q| q.y == row[0].y), "{row:?}");
    assert_eq!(row[1].x - row[0].x, row[2].x - row[1].x, "{row:?}");
}

#[test]
fn a_ground_shorted_to_a_supply_is_named() {
    let mut d = ldo(40.0);
    // Dropped on the output capacitor the wrong way round.
    d.part("C9", "C_0805", "10u");
    let at = d.p.schematic.symbols["sym_C2"].position;
    let c9 = d.p.schematic.symbols.get_mut("sym_C9").unwrap();
    c9.position = at;
    c9.rotation = Rotation::R180;
    d.power("GND", &["C9.2"]);
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let r = layout(&mut e, &sheet);
    let told = |w: &String| w.contains("GND and +3V3 are ONE net");
    assert!(
        r.warnings.iter().any(told),
        "{:?} {:?}",
        r.warnings,
        r.error
    );
}

/// A stub that lands on the pin of a neighbour is refused where it happens, not later in a layout.
#[test]
fn a_label_that_shorts_a_supply_to_ground_is_refused() {
    let mut e = Engine::in_memory(Project::new("short"));
    let mut run = |command: C| {
        e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::human(),
            command,
            approval: None,
        })
    };
    let mut part = |refdes: &str, x: f64| {
        let r = run(C::PlaceSymbol {
            sheet_id: None,
            component_id: "R_0603".into(),
            position: Point::mm(x, 101.6),
            rotation: Rotation::R0,
            refdes: Some(refdes.into()),
            value: None,
            mirror: false,
            no_connects: vec![],
        });
        assert!(r.accepted, "{:?}", r.error);
        r.created[0].clone()
    };
    // Pin 2 of R1 and pin 1 of R2 share a point.
    let (a, b) = (part("R1", 101.6), part("R2", 111.76));
    let mut label = |symbol_id: &Id, pin: &str, name: &str| {
        run(C::LabelPin {
            symbol_id: symbol_id.clone(),
            pin: pin.into(),
            name: name.into(),
            kind: LabelKind::Net,
            scope: NetScope::Global,
            power_style: None,
        })
    };
    let r = label(&a, "2", "GND");
    assert!(r.accepted, "{:?}", r.error);
    let r = label(&b, "1", "3V3");
    let error = format!("{:?}", r.error);
    assert!(
        !r.accepted && error.contains("shorts a supply to ground"),
        "{error}"
    );
    // Two signals are joined with a warning.
    let r = label(&a, "1", "SDA");
    assert!(r.accepted && r.warnings.is_empty(), "{:?}", r.warnings);
}

/// The pin order of an HDMI connector: a ground between the pairs.
#[test]
fn a_connector_with_grounds_between_its_signals_is_laid_out() {
    let mut d = Draw::new(40.0);
    d.part("J1", "CONN_1x10_P2.54", "HDMI");
    for pin in 1..=10 {
        let at = format!("J1.{pin}");
        if pin % 3 == 2 {
            d.power("GND", &[&at]);
        } else {
            d.net(&format!("TMDS_{pin}"), &[&at]);
        }
    }
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let before = nets(e.project());
    let r = layout(&mut e, &sheet);
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(before, nets(e.project()));
    let r = eak_validation::readability::run(e.project(), None).report;
    assert_eq!(r.errors, 0, "{:?}", r.findings);
}

#[test]
fn what_does_not_fit_moves_to_larger_and_more_sheets() {
    let mut d = Draw::new(40.0);
    for i in 0..150 {
        d.part(&format!("U{i}"), "ATTINY85_SOIC-8", "ATtiny85");
        d.net("BUS", &[&format!("U{i}.5")]);
    }
    for l in d.p.schematic.labels.values_mut() {
        l.scope = NetScope::Global;
    }
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let before = nets(e.project());
    let r = layout(&mut e, &sheet);
    assert!(r.accepted, "{:?}", r.error);
    let p = e.project();
    assert!(p.schematic.sheets.len() > 1, "{:?}", r.warnings);
    assert!(
        r.warnings.iter().any(|w| w.contains("new sheet")),
        "{:?}",
        r.warnings
    );
    assert_eq!(nets(p), before);
    let report = readability::run(p, None);
    assert_eq!(report.report.errors, 0);
    // A local name holds the parts together: one larger sheet.
    let mut d = Draw::new(40.0);
    for i in 0..150 {
        d.part(&format!("U{i}"), "ATTINY85_SOIC-8", "ATtiny85");
        d.net("BUS", &[&format!("U{i}.5")]);
    }
    let mut e = Engine::in_memory(d.p);
    let r = layout(&mut e, &d.sheet);
    assert!(r.accepted, "{:?}", r.error);
    let p = e.project();
    assert_eq!(p.schematic.sheets.len(), 1);
    assert!(p.schematic.sheets[&d.sheet].width > 420_000_000);
}

#[test]
fn a_sheet_with_a_bus_is_refused() {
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

/// Run the layout with these symbols kept, or with only these arranged.
fn around(e: &mut Engine, keep: &[&str], only: Option<&[&str]>) -> CommandResponse {
    let ids = |v: &[&str]| v.iter().map(|r| format!("sym_{r}")).collect::<Vec<_>>();
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command: C::LayoutSchematic {
            sheet_id: None,
            keep: ids(keep),
            only: only.map(ids),
        },
        approval: None,
    })
}

/// Lay `d` out around `keep`: those stay as they are, nothing else overlaps them, the circuit is
/// the same and a second run finds nothing to do.
fn laid_out_around(d: Draw, keep: &[&str]) -> (Project, Project) {
    let mut e = Engine::in_memory(d.p);
    let before = e.project().clone();
    let r = around(&mut e, keep, None);
    assert!(r.accepted, "{:?}", r.error);
    let after = e.project().clone();
    assert_eq!(nets(&before), nets(&after), "the netlist changed");
    let kept: Vec<String> = keep.iter().map(|r| format!("sym_{r}")).collect();
    for id in &kept {
        let of = |p: &Project| p.schematic.symbols[id].clone();
        assert_eq!(of(&before), of(&after));
    }
    let body = |s: &SymbolInstance| draw::symbol_body(&after.library[&s.component_id].symbol, s);
    let all: Vec<&SymbolInstance> = after.schematic.symbols.values().collect();
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            let fixed = kept.contains(&a.id) && kept.contains(&b.id);
            let apart = fixed || !body(a).overlaps(&body(b));
            assert!(apart, "{} overlaps {}", a.refdes, b.refdes);
        }
    }
    let again = around(&mut e, keep, None);
    assert!(
        matches!(again.error, Some(CommandError::NothingTo(_))),
        "a second layout must find nothing to do: {:?}",
        again.error
    );
    (before, after)
}

#[test]
fn a_kept_part_stays_and_the_rest_is_drawn_around_it() {
    laid_out_around(ldo(40.0), &["U1"]);
    // A net without a name between a kept part and one that moves gets labels on both sides.
    let (_, after) = laid_out_around(mcu(41.0), &["U1", "D1"]);
    let net = netlist::build(&after).pin_net[&("sym_D1".to_string(), "2".to_string())].clone();
    let named = after.schematic.labels.values().filter(|l| l.name == net);
    assert_eq!(named.count(), 2);
}

#[test]
fn a_new_part_joins_a_finished_sheet_without_moving_it() {
    let p = laid_out(mcu(41.0));
    let old = p.clone();
    let mut d = Draw {
        sheet: p.first_sheet_id().unwrap().clone(),
        p,
        pitch: 41.0,
    };
    d.part("R9", "R_0603", "10k");
    let new = d.p.schematic.symbols.get_mut("sym_R9").unwrap();
    new.position = Point::mm(20.32, 12.7);
    let mut e = Engine::in_memory(d.p);
    for (pin, name, kind, scope) in [
        ("1", "SDA", LabelKind::Net, NetScope::Local),
        ("2", "GND", LabelKind::Power, NetScope::Global),
    ] {
        let r = e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::human(),
            command: C::LabelPin {
                symbol_id: "sym_R9".into(),
                pin: pin.into(),
                name: name.into(),
                kind,
                scope,
                power_style: None,
            },
            approval: None,
        });
        assert!(r.accepted, "{:?}", r.error);
    }
    let before = nets(e.project());
    let r = around(&mut e, &[], Some(&["R9"]));
    assert!(r.accepted, "{:?}", r.error);
    let after = e.project();
    assert_eq!(before, nets(after));
    for (id, s) in &old.schematic.symbols {
        assert_eq!(s, &after.schematic.symbols[id]);
    }
    for (id, w) in &old.schematic.wires {
        assert_eq!(Some(w), after.schematic.wires.get(id));
    }
    for (id, l) in &old.schematic.labels {
        assert_eq!(Some(l), after.schematic.labels.get(id));
    }
    for (id, g) in &old.schematic.graphics {
        assert_eq!(Some(g), after.schematic.graphics.get(id));
    }
    let report = readability::run(after, None).report;
    assert_eq!(report.errors, 0, "{:#?}", report.findings);
}

#[test]
fn wires_between_kept_parts_stay_and_branches_to_others_are_cut() {
    let mut d = Draw::new(40.0);
    d.part("R1", "R_0603", "1k");
    d.part("R2", "R_0603", "1k");
    d.part("R3", "R_0603", "1k");
    d.wire(&["R1.2", "R2.1"]);
    d.wire(&["R2.1", "R3.1"]);
    let (before, after) = laid_out_around(d, &["R1", "R2"]);
    let wire = |p: &Project, id: &str| p.schematic.wires.get(id).cloned();
    assert_eq!(wire(&before, "wir_000"), wire(&after, "wir_000"));
    assert_ne!(wire(&before, "wir_001"), wire(&after, "wir_001"));
}

#[test]
fn a_list_of_kept_parts_that_makes_no_sense_is_refused() {
    let mut e = Engine::in_memory(ldo(40.0).p);
    let before = e.project().clone();
    let r = around(&mut e, &["U1"], Some(&["J1"]));
    assert!(matches!(r.error, Some(CommandError::Invalid(_))));
    let r = around(&mut e, &["U7"], None);
    assert!(matches!(r.error, Some(CommandError::NotFound(_))));
    // Nothing to arrange is not "arrange everything".
    let r = around(&mut e, &[], Some(&[]));
    assert!(matches!(r.error, Some(CommandError::NothingTo(_))));
    assert_eq!(e.project(), &before);
}
