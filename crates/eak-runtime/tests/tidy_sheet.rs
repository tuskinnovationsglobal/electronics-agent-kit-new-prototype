//! `TidySheet` must never change a connection. Each test draws a sheet, tidies it and compares
//! the whole netlist (net names, pins, power ports and buses) with the one before.
//!
//! Every sheet here has a bus: without one `TidySheet` is `LayoutSchematic` (ADR-0112), whose tests
//! are in `eak-validation` and `eak-harness`.

use eak_core::*;
use eak_engineering::netlist;
use eak_engineering::schematic_draw as draw;
use eak_runtime::command::Command as C;
use eak_runtime::engine::*;
use eak_runtime::CommandError;
use std::collections::BTreeMap;

const GRID: Nm = 2_540_000;

/// A one-sheet project drawn directly, so a test controls every coordinate.
struct Draw {
    p: Project,
    sheet: Id,
}

impl Draw {
    fn new() -> Draw {
        let mut p = Project::new("tidy");
        let sheet = p.first_sheet_id().unwrap().clone();
        let bus = Bus {
            id: "bus_0".into(),
            sheet_id: sheet.clone(),
            name: "Z[0..1]".into(),
            points: vec![Point::mm(5.0, 5.0), Point::mm(8.0, 5.0)],
        };
        p.schematic.buses.insert(bus.id.clone(), bus);
        Draw { p, sheet }
    }

    /// Place `refdes`; its symbol id is `sym_<refdes>`.
    fn part(&mut self, refdes: &str, component: &str, x: f64, y: f64) {
        if !self.p.library.contains_key(component) {
            let def = builtin::get(component).unwrap();
            self.p.library.insert(component.into(), def);
        }
        let id = format!("sym_{refdes}");
        self.p.schematic.symbols.insert(
            id.clone(),
            SymbolInstance {
                id,
                sheet_id: self.sheet.clone(),
                component_id: component.into(),
                refdes: refdes.into(),
                value: String::new(),
                position: Point::mm(x, y),
                rotation: Rotation::R0,
                mirror: false,
                field_visibility: BTreeMap::new(),
                field_placement: Default::default(),
                tolerance_pct: None,
                pin_uses: Default::default(),
                converter_output: None,
            },
        );
    }

    fn pin(&self, refdes: &str, pin: &str) -> Point {
        let s = &self.p.schematic.symbols[&format!("sym_{refdes}")];
        self.p.pin_position(s, pin).unwrap()
    }

    /// Wires through `points`, one per segment.
    fn wire(&mut self, points: &[Point]) {
        for w in points.windows(2) {
            let id = format!("wir_{:03}", self.p.schematic.wires.len());
            self.p.schematic.wires.insert(
                id.clone(),
                Wire {
                    id,
                    sheet_id: self.sheet.clone(),
                    a: w[0],
                    b: w[1],
                },
            );
        }
    }

    fn label(&mut self, name: &str, at: Point, kind: LabelKind, scope: NetScope) {
        let id = format!("lbl_{:03}", self.p.schematic.labels.len());
        self.p.schematic.labels.insert(
            id.clone(),
            NetLabel {
                id,
                sheet_id: self.sheet.clone(),
                name: name.into(),
                position: at,
                kind,
                scope,
                power_style: None,
                orientation: None,
            },
        );
    }

    fn power(&mut self, name: &str, at: Point) {
        self.label(name, at, LabelKind::Power, NetScope::Global);
    }

    fn net(&mut self, name: &str, at: Point) {
        self.label(name, at, LabelKind::Net, NetScope::Local);
    }
}

fn tidy(e: &mut Engine, sheet: &Id) -> CommandResponse {
    let rev = e.project().revision;
    e.execute(CommandRequest {
        expected_revision: rev,
        actor: Actor::human(),
        command: C::TidySheet {
            sheet_id: Some(sheet.clone()),
        },
        approval: None,
    })
}

/// Net name -> (pins, driven by a power port).
fn nets(p: &Project) -> BTreeMap<String, (Vec<String>, bool)> {
    netlist::build(p)
        .nets
        .into_values()
        .map(|n| {
            let pins = n.pins.iter().map(|r| format!("{}.{}", r.refdes, r.pin));
            (n.name, (pins.collect(), n.has_power_port))
        })
        .collect()
}

/// Tidy `d` and check everything a tidy promises, then that a second tidy has nothing to do and
/// that one undo restores the drawing.
fn tidied(d: Draw) -> (Project, CommandResponse) {
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let before = e.project().clone();
    let r = tidy(&mut e, &sheet);
    assert!(r.accepted, "{:?}", r.error);
    let after = e.project().clone();
    assert_eq!(nets(&before), nets(&after), "tidy changed the netlist");
    let (a, b) = (netlist::build(&before), netlist::build(&after));
    assert_eq!(a.pin_net, b.pin_net);
    assert_eq!(a.buses, b.buses);
    assert_eq!(a.bus_entries, b.bus_entries);
    let sh = &after.schematic.sheets[&sheet];
    for s in after.schematic.symbols.values() {
        let at = s.position;
        assert_eq!((at.x % GRID, at.y % GRID), (0, 0), "{} off grid", s.refdes);
        for pin in &after.library[&s.component_id].symbol.pins {
            let q = s.place(pin.position);
            let inside = q.x >= 0 && q.y >= 0 && q.x <= sh.width && q.y <= sh.height;
            assert!(inside, "{} is off the sheet", s.refdes);
        }
    }
    for w in after.schematic.wires.values() {
        assert!(w.a.x == w.b.x || w.a.y == w.b.y, "diagonal wire {w:?}");
    }
    let again = tidy(&mut e, &sheet);
    assert!(
        matches!(again.error, Some(CommandError::NothingTo(_))),
        "a second tidy must find nothing to do: {:?}",
        again.error
    );
    let undone = e.undo(e.project().revision, &Actor::human());
    assert!(undone.accepted, "{:?}", undone.error);
    assert_eq!(e.project().schematic, before.schematic);
    (after, r)
}

/// Tidy is refused and leaves the project exactly as it was.
fn refused(d: Draw) -> CommandError {
    let sheet = d.sheet.clone();
    let mut e = Engine::in_memory(d.p);
    let before = e.project().clone();
    let r = tidy(&mut e, &sheet);
    assert!(!r.accepted);
    assert_eq!(e.project(), &before, "a refused tidy must change nothing");
    r.error.unwrap()
}

/// An off-grid MCU with a +3V3 rail and a GND rail that feed three decoupling capacitors through
/// T-junctions, labels in the middle of wires, power ports on pins and unnamed signal nets.
fn mcu_sheet() -> Draw {
    let mut d = Draw::new();
    d.part("U1", "ATTINY85_SOIC-8", 101.3, 100.7);
    for (refdes, y) in [("C1", 120.0), ("C2", 130.0), ("C10", 140.0)] {
        d.part(refdes, "C_0603", 140.0, y);
    }
    d.part("R1", "R_0603", 60.0, 104.51);
    d.part("R2", "R_0603", 130.0, 80.0);
    d.part("R3", "R_0603", 160.0, 80.0);

    // +3V3: from the VCC pin to a vertical rail, one branch per capacitor.
    let vcc = d.pin("U1", "8");
    let rail = mm(120.0);
    d.wire(&[vcc, Point::new(rail, vcc.y), Point::mm(120.0, 140.0)]);
    d.power("+3V3", Point::mm(120.0, 112.0));
    d.wire(&[Point::mm(150.0, 90.0), Point::mm(150.0, 140.0)]);
    d.power("GND", Point::mm(150.0, 95.0));
    for c in ["C1", "C2", "C10"] {
        let (a, b) = (d.pin(c, "1"), d.pin(c, "2"));
        d.wire(&[Point::new(rail, a.y), a]);
        d.wire(&[b, Point::mm(150.0, to_mm(b.y))]);
    }
    let gnd = d.pin("U1", "4");
    d.power("GND", gnd);

    // Reset pull-up with a local label in the middle of its wire.
    let (up, reset) = (d.pin("R1", "2"), d.pin("U1", "1"));
    d.wire(&[up, reset]);
    d.net("RESET", Point::new(mm(75.0), reset.y));
    let top = d.pin("R1", "1");
    d.power("+3V3", top);

    // Two unnamed nets.
    let (from, to) = (d.pin("U1", "5"), d.pin("R2", "1"));
    let x = mm(115.0);
    d.wire(&[from, Point::new(x, from.y), Point::new(x, to.y), to]);
    let (from, to) = (d.pin("R2", "2"), d.pin("R3", "1"));
    d.wire(&[from, to]);
    let end = d.pin("R3", "2");
    d.power("GND", end);
    d
}

fn to_mm(v: Nm) -> f64 {
    v as f64 / 1e6
}

fn mm(v: f64) -> Nm {
    Point::mm(v, 0.0).x
}

#[test]
fn an_mcu_sheet_with_rails_junctions_and_mid_wire_labels_keeps_its_netlist() {
    let d = mcu_sheet();
    let n = nets(&d.p);
    // The drawing means what the comment says.
    assert_eq!(n["GND"].0, ["C1.2", "C10.2", "C2.2", "R3.2", "U1.4"]);
    assert_eq!(n["+3V3"].0, ["C1.1", "C10.1", "C2.1", "R1.1", "U1.8"]);
    assert_eq!(n["N_R2_1"].0, ["R2.1", "U1.5"]);
    assert_eq!(n["N_R2_2"].0, ["R2.2", "R3.1"]);
    let (after, _) = tidied(d);
    // The mid-wire label is still there, and the local net keeps its name.
    assert!(after.schematic.labels.values().any(|l| l.name == "RESET"));
}

#[test]
fn rotated_and_mirrored_parts_keep_their_netlist() {
    let mut d = mcu_sheet();
    d.part("R4", "R_0603", 40.0, 40.0);
    d.part("U2", "ATTINY85_SOIC-8", 70.0, 50.0);
    for (id, rotation) in [("sym_R4", Rotation::R90), ("sym_U2", Rotation::R270)] {
        let s = d.p.schematic.symbols.get_mut(id).unwrap();
        s.rotation = rotation;
        s.mirror = true;
    }
    let (a, b) = (d.pin("R4", "1"), d.pin("U2", "6"));
    let (x, y) = (mm(45.0), mm(70.0));
    d.wire(&[a, Point::new(x, a.y), Point::new(x, y)]);
    d.wire(&[Point::new(x, y), Point::new(b.x, y), b]);
    assert_eq!(nets(&d.p)["N_R4_1"].0, ["R4.1", "U2.6"]);
    tidied(d);
}

#[test]
fn wires_that_would_cross_foreign_pins_are_routed_around_them() {
    let mut d = Draw::new();
    // Every part has rows and columns of its own; the tidy packs them into one line, where a
    // straight wire between far parts would run over all pins in between.
    for i in 0..8 {
        let (x, y) = (30.0 + 25.0 * i as f64, 20.0 + 20.0 * i as f64);
        d.part(&format!("R{}", i + 1), "R_0603", x, y);
    }
    for (a, b) in [(1, 8), (2, 7), (3, 6), (4, 5)] {
        let from = d.pin(&format!("R{a}"), "1");
        let to = d.pin(&format!("R{b}"), "1");
        d.wire(&[from, Point::new(from.x, to.y), to]);
    }
    let n = nets(&d.p);
    assert_eq!(n["N_R1_1"].0, ["R1.1", "R8.1"]);
    assert_eq!(n.len(), 12);
    tidied(d);
}

#[test]
fn a_new_wire_goes_around_a_ground_port_and_its_name() {
    let sheet = || {
        let mut d = Draw::new();
        d.part("R1", "R_0603", 50.0, 50.0);
        d.part("R2", "R_0603", 90.0, 50.0);
        let (a, b) = (d.pin("R1", "2"), d.pin("R2", "1"));
        d.wire(&[a, b]);
        d
    };
    let (free, _) = tidied(sheet());
    let wires: Vec<&Wire> = free.schematic.wires.values().collect();
    assert_eq!(wires.len(), 1, "{wires:?}");
    let (a, b) = (wires[0].a, wires[0].b);
    assert_eq!(a.y, b.y);

    // A ground port in the way: that wire would run between its symbol and its name, 2.54 mm
    // below its connection point.
    let mut d = sheet();
    d.power("GND", Point::new((a.x + b.x) / 2, a.y + GRID));
    let (after, _) = tidied(d);
    let port = after.schematic.labels.values().next().unwrap();
    let ink = draw::draw_label(port);
    let ink = ink.iter().map(|d| d.shape.bounds());
    let ink = ink.reduce(draw::Bounds::union).unwrap();
    assert!(ink.length_inside(draw::pos(a), draw::pos(b)) > 0.0);
    assert!(after.schematic.wires.len() > 1);
    for w in after.schematic.wires.values() {
        let inside = ink.length_inside(draw::pos(w.a), draw::pos(w.b));
        assert!(inside <= 0.0, "{w:?} runs through the port");
    }
}

#[test]
fn pins_that_touch_without_a_wire_stay_connected() {
    let mut d = Draw::new();
    d.part("R1", "R_0603", 50.8, 50.8);
    d.part("R2", "R_0603", 60.96, 50.8);
    assert_eq!(nets(&d.p)["N_R1_2"].0, ["R1.2", "R2.1"]);
    tidied(d);
}

#[test]
fn buses_and_wiring_without_pins_stay_where_they_are() {
    let mut d = Draw::new();
    d.part("R1", "R_0603", 60.0, 100.0);
    d.part("R2", "R_0603", 60.0, 60.0);
    // The bus runs through the place the first symbol would otherwise get.
    let sheet = d.sheet.clone();
    d.p.schematic.buses.insert(
        "bus_1".into(),
        Bus {
            id: "bus_1".into(),
            sheet_id: sheet.clone(),
            name: "D[0..1]".into(),
            points: vec![Point::mm(20.0, 175.0), Point::mm(120.0, 175.0)],
        },
    );
    let wire_point = Point::mm(32.54, 172.46);
    d.p.schematic.bus_entries.insert(
        "be_0".into(),
        BusEntry {
            id: "be_0".into(),
            sheet_id: sheet,
            bus_id: "bus_1".into(),
            bus_point: Point::mm(30.0, 175.0),
            wire_point,
        },
    );
    let port = Point::mm(110.0, 175.0);
    d.label("D[0..1]", port, LabelKind::Net, NetScope::Global);
    let pin = d.pin("R1", "1");
    d.wire(&[wire_point, Point::new(wire_point.x, pin.y), pin]);
    d.net("D0", Point::new(wire_point.x, mm(150.0)));
    // A labelled wire that reaches no pin.
    d.wire(&[Point::mm(30.0, 185.0), Point::mm(60.0, 185.0)]);
    d.net("SPARE", Point::mm(45.0, 185.0));
    let before = d.p.schematic.clone();
    let (after, _) = tidied(d);
    assert_eq!(after.schematic.buses, before.buses);
    assert_eq!(after.schematic.bus_entries, before.bus_entries);
    let at = |s: &Schematic, name: &str| {
        let l = s.labels.values().find(|l| l.name == name);
        l.map(|l| l.position)
    };
    for name in ["D[0..1]", "SPARE"] {
        assert_eq!(at(&after.schematic, name), at(&before, name), "{name}");
    }
}

/// R1.2 wired to R2.1, on symbols whose pins lie inside the body: no wire can leave them without
/// crossing a symbol.
fn unroutable() -> Draw {
    let mut d = Draw::new();
    d.part("R1", "R_0603", 50.0, 50.0);
    d.part("R2", "R_0603", 80.0, 90.0);
    let def = d.p.library.get_mut("R_0603").unwrap();
    def.symbol.body_half_w = 10_000_000;
    def.symbol.body_half_h = 3_000_000;
    let (a, b) = (d.pin("R1", "2"), d.pin("R2", "1"));
    d.wire(&[a, Point::new(a.x, b.y), b]);
    d
}

#[test]
fn a_connection_without_a_clean_route_becomes_net_labels() {
    let (after, r) = tidied(unroutable());
    let named = |l: &&NetLabel| l.name == "N_R1_2";
    assert_eq!(after.schematic.labels.values().filter(named).count(), 2);
    assert!(after.schematic.wires.is_empty());
    assert!(
        r.warnings.iter().any(|w| w.contains("N_R1_2")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn a_connection_that_can_be_neither_wired_nor_named_is_refused_atomically() {
    let mut d = unroutable();
    // The automatic name already names something else on this sheet.
    d.net("N_R1_2", Point::mm(200.0, 20.0));
    match refused(d) {
        CommandError::Precondition(m) => assert!(m.contains("N_R1_2"), "{m}"),
        other => panic!("expected a precondition refusal, got {other:?}"),
    }
}

#[test]
fn a_sheet_that_is_too_small_is_refused_atomically() {
    let mut d = mcu_sheet();
    let sheet = d.sheet.clone();
    d.p.schematic.sheets.get_mut(&sheet).unwrap().height = 30_000_000;
    match refused(d) {
        CommandError::Precondition(m) => assert!(m.contains("do not fit"), "{m}"),
        other => panic!("expected a precondition refusal, got {other:?}"),
    }
}

#[test]
fn passives_stay_beside_the_ic_they_serve_in_natural_order() {
    let mut d = Draw::new();
    d.part("U1", "ATTINY85_SOIC-8", 60.0, 60.0);
    d.part("U2", "ATTINY85_SOIC-8", 160.0, 60.0);
    // C1 serves U2; C2 and C10 serve U1. All share GND.
    for (refdes, x, rail) in [("C10", 60.0, "VA"), ("C2", 90.0, "VA"), ("C1", 30.0, "VB")] {
        d.part(refdes, "C_0603", x, 120.0);
        let (a, b) = (d.pin(refdes, "1"), d.pin(refdes, "2"));
        d.power(rail, a);
        d.power("GND", b);
    }
    for (refdes, rail) in [("U1", "VA"), ("U2", "VB")] {
        let (a, b) = (d.pin(refdes, "8"), d.pin(refdes, "4"));
        d.power(rail, a);
        d.power("GND", b);
    }
    let (after, _) = tidied(d);
    let at = |refdes: &str| after.schematic.symbols[&format!("sym_{refdes}")].position;
    let far = |a: &str, b: &str| at(a).dist(at(b));
    assert!(far("C1", "U2") < far("C1", "U1"));
    assert!(far("C2", "U1") < far("C2", "U2"));
    assert!(far("C10", "U1") < far("C10", "U2"));
    // Reading order: top to bottom, then left to right.
    let (c2, c10) = (at("C2"), at("C10"));
    assert!((c2.x, -c2.y) < (c10.x, -c10.y), "C2 comes before C10");
}
