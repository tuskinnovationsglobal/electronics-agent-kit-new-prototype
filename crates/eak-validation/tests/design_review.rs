//! Design review checks (ERC-026..032): for each rule a circuit that passes, one that is
//! reported and one the rule cannot judge (UNKNOWN with the reason, never PASS). Every circuit
//! is built with typed commands.

use eak_core::{builtin, Id, LabelKind, PinType, Point, Project, Rating, Rotation};
use eak_runtime::{fixtures, Actor, Command as C, CommandRequest, Engine};
use eak_validation::{erc, Bound, CheckState, Finding, Severity};

/// Builds a schematic from parts whose pins are labelled with their nets.
struct Board {
    e: Engine,
    skip: Vec<String>,
    placed: usize,
}

impl Board {
    fn new() -> Board {
        Board::without(&[])
    }

    /// A board that leaves out the parts with these reference designators.
    fn without(skip: &[&str]) -> Board {
        Board {
            e: Engine::in_memory(Project::new("review")),
            skip: skip.iter().map(|s| s.to_string()).collect(),
            placed: 0,
        }
    }

    fn run(&mut self, command: C) -> Option<Id> {
        let r = self.e.execute(CommandRequest {
            expected_revision: self.e.project().revision,
            actor: Actor::human(),
            command,
            approval: None,
        });
        assert!(r.accepted, "{}: {:?}", r.command, r.error);
        r.created.first().cloned()
    }

    /// Places `component` and labels its pins: `nets` is `1=GND 2=+3V3`; an empty `value` keeps
    /// the library's.
    fn part(&mut self, component: &str, refdes: &str, value: &str, nets: &str) {
        if self.skip.iter().any(|s| s == refdes) {
            return;
        }
        let (col, row) = (self.placed % 7, self.placed / 7);
        self.placed += 1;
        let id = self.run(C::PlaceSymbol {
            sheet_id: None,
            component_id: component.into(),
            position: Point::mm(30.0 + 40.0 * col as f64, 30.0 + 50.0 * row as f64),
            rotation: Rotation::R0,
            refdes: Some(refdes.into()),
            value: Some(value.to_string()).filter(|v| !v.is_empty()),
            mirror: false,
            no_connects: vec![],
        });
        let id = id.expect("symbol id");
        for word in nets.split_whitespace() {
            let (pin, net) = word.split_once('=').expect("pin=net");
            self.run(C::LabelPin {
                symbol_id: id.clone(),
                pin: pin.into(),
                name: net.into(),
                kind: LabelKind::Net,
                scope: Default::default(),
                power_style: None,
            });
        }
    }

    /// Adds a library part made from the built-in `base` with these pin names, in order.
    fn define(&mut self, base: &str, id: &str, name: &str, pins: &str) {
        let mut def = builtin::get(base).expect("built-in part");
        def.id = id.into();
        def.name = name.into();
        for (pin, name) in def.symbol.pins.iter_mut().zip(pins.split_whitespace()) {
            pin.name = name.into();
        }
        self.run(C::UpsertComponentDefinition {
            definition: Box::new(def),
        });
    }

    fn done(self) -> Project {
        self.e.project().clone()
    }
}

fn found(p: &Project, rule: &str) -> Vec<Finding> {
    let mut f = erc::run(p).findings;
    f.retain(|f| f.rule_id == rule);
    for f in &f {
        assert!(!f.objects.is_empty() && f.location.is_some(), "{f:?}");
        assert!(f.suggested_fix.is_some(), "{f:?}");
    }
    f
}

/// The rule reports exactly one finding, a warning whose message has all these words.
fn one(p: &Project, rule: &str, words: &[&str]) -> Finding {
    let mut f = found(p, rule);
    assert_eq!(f.len(), 1, "{f:?}");
    let f = f.remove(0);
    assert_eq!(f.severity, Severity::Warning, "{f:?}");
    for w in words {
        assert!(f.message.contains(w), "{w}: {}", f.message);
    }
    f
}

fn passes(p: &Project, rule: &str) {
    let r = erc::run(p);
    let rr = r.rule_results.iter().find(|x| x.rule_id == rule).unwrap();
    assert!(found(p, rule).is_empty(), "{:?}", found(p, rule));
    assert_eq!(rr.state, CheckState::Pass, "{rule}: {}", rr.reason);
}

/// The rule is UNKNOWN without a finding; its reason names what was not checked, and the
/// report's limitations repeat it.
fn unknown(p: &Project, rule: &str, words: &str) {
    let r = erc::run(p);
    let rr = r.rule_results.iter().find(|x| x.rule_id == rule).unwrap();
    assert!(found(p, rule).is_empty(), "{:?}", found(p, rule));
    assert_eq!(rr.state, CheckState::Unknown, "{rule}");
    assert!(rr.reason.contains("not checked"), "{}", rr.reason);
    assert!(rr.reason.contains(words), "{}", rr.reason);
    let listed = |l: &String| l.starts_with(rule) && l.contains(words);
    assert!(r.limitations.iter().any(listed), "{:?}", r.limitations);
}

fn set_value(p: &mut Project, refdes: &str, value: &str) {
    let mut all = p.schematic.symbols.values_mut();
    all.find(|s| s.refdes == refdes).unwrap().value = value.into();
}

/// An LDO, an ESP32-C3 module and an I2C sensor with everything they need.
fn sensor_board(skip: &[&str]) -> Board {
    let mut b = Board::without(skip);
    b.part("AMS1117-3.3_SOT-223", "U1", "", "1=GND 2=+3V3 3=+5V");
    b.part("C_0805", "C1", "10u", "1=+5V 2=GND");
    b.part("C_0805", "C2", "10u", "1=+3V3 2=GND");
    let nets = "1=GND 3=+3V3 8=EN 18=SDA 19=SCL";
    b.part("ESP32-C3-MINI-1", "U2", "", nets);
    b.part("C_0603", "C3", "100n", "1=+3V3 2=GND");
    b.part("SHT40_DFN-4", "U3", "", "1=SDA 2=SCL 3=+3V3 4=GND");
    b.part("C_0603", "C4", "100n", "1=+3V3 2=GND");
    b.part("R_0603", "R1", "4k7", "1=+3V3 2=SDA");
    b.part("R_0603", "R2", "4k7", "1=+3V3 2=SCL");
    b.part("R_0603", "R3", "10k", "1=+3V3 2=EN");
    b.part("C_0603", "C5", "1u", "1=EN 2=GND");
    b
}

#[test]
fn the_reference_design_passes_every_review_rule() {
    let mut e = Engine::in_memory(Project::new("ref"));
    fixtures::build_schematic(&mut e).unwrap();
    for n in 26..=32 {
        passes(e.project(), &format!("ERC-{n:03}"));
    }
}

#[test]
fn a_complete_sensor_board_passes_and_a_stripped_one_does_not() {
    let p = sensor_board(&[]).done();
    for n in 26..=32 {
        passes(&p, &format!("ERC-{n:03}"));
    }
    // The live test this module answers: no decoupling, no I2C pull-ups, no EN pull-up.
    let p = sensor_board(&["C3", "C4", "R1", "R2", "R3"]).done();
    one(&p, "ERC-026", &["+3V3", "U2.3V3 (3)", "U3.VDD (3)"]);
    let i2c = found(&p, "ERC-027");
    assert_eq!(i2c.len(), 2, "{i2c:?}");
    assert!(i2c.iter().any(|f| f.message.contains("net SDA has no")));
    assert!(i2c.iter().any(|f| f.message.contains("net SCL has no")));
    one(&p, "ERC-028", &["U2", "enable pin EN (8)", "only C5"]);
}

#[test]
fn erc_026_counts_capacitors_per_ic() {
    // One of the two IC capacitors is missing: the net still has two, ERC-010 is content.
    let p = sensor_board(&["C4"]).done();
    assert!(found(&p, "ERC-010").is_empty());
    one(&p, "ERC-026", &["2 supply pin(s) share 1", "(C3)"]);
    // Bulk capacitors do not decouple an IC.
    let mut p = sensor_board(&[]).done();
    set_value(&mut p, "C3", "100u");
    set_value(&mut p, "C4", "47uF/10V");
    one(&p, "ERC-026", &["share 0", "3 more are bulk"]);
    // A value that cannot be read may or may not decouple.
    set_value(&mut p, "C3", "tbd");
    set_value(&mut p, "C4", "100n");
    unknown(&p, "ERC-026", "the value of C3 cannot be read");
    // An IC whose library part has no supply pin cannot be judged.
    let mut p = sensor_board(&[]).done();
    let def = p.library.get_mut("SHT40_DFN-4").unwrap();
    def.symbol.pins[2].name = "A1".into();
    def.symbol.pins[2].electrical_type = PinType::Bidirectional;
    unknown(&p, "ERC-026", "U3: no supply pin");
}

#[test]
fn erc_026_names_the_supply_pin_left_without_a_capacitor() {
    let mut b = Board::new();
    b.part("ATTINY85_SOIC-8", "U1", "", "4=GND 8=+5V");
    b.part("C_0603", "C1", "100n", "1=+5V 2=GND");
    b.part("R_0603", "R1", "1k", "1=A 2=B");
    b.part("ATTINY85_SOIC-8", "U2", "", "4=GND 8=+5V");
    let f = one(&b.done(), "ERC-026", &["left for U2.VCC (8);"]);
    assert_eq!(f.objects.len(), 1, "{f:?}");
}

#[test]
fn erc_027_wants_one_pull_up_of_a_sane_value() {
    let mut b = sensor_board(&[]);
    b.part("R_0603", "R4", "10k", "1=+3V3 2=SDA");
    one(&b.done(), "ERC-027", &["SDA", "2 pull-up resistors", "R4"]);

    let mut p = sensor_board(&[]).done();
    set_value(&mut p, "R1", "330R");
    let f = one(&p, "ERC-027", &["SDA", "330 Ω", "1 kΩ"]);
    assert_eq!(f.measured.unwrap().value, 330.0);
    assert_eq!(f.required.unwrap().bound, Bound::Min);
    // 5 V needs (5 - 0.4) V / 3 mA = 1533 Ω.
    set_value(&mut p, "R1", "1k5");
    passes(&p, "ERC-027");
    p.constraints.net_voltages_v.insert("+3V3".into(), 5.0);
    let f = one(&p, "ERC-027", &["SDA"]);
    assert_eq!(f.required.unwrap().value, 1533.0);
}

#[test]
fn erc_027_follows_series_resistors_and_leaves_off_board_buses_open() {
    // The pull-up may sit on either side of a damping resistor.
    let mut b = Board::new();
    b.part("SHT40_DFN-4", "U1", "", "1=SDA 2=SCL 3=+3V3 4=GND");
    b.part("R_0603", "R1", "33", "1=SDA 2=SDA_MCU");
    b.part("R_0603", "R2", "4k7", "1=+3V3 2=SDA_MCU");
    b.part("R_0603", "R3", "4k7", "1=+3V3 2=SCL");
    passes(&b.done(), "ERC-027");
    // Only the sensor is here: the pull-ups may be on the board J1 leads to.
    let mut b = Board::new();
    b.part("SHT40_DFN-4", "U1", "", "1=SDA 2=SCL 3=+3V3 4=GND");
    let nets = "1=+3V3 2=GND 3=SDA 4=SCL";
    b.part("CONN_1x04_P2.54", "J1", "", nets);
    unknown(&b.done(), "ERC-027", "leaves the board through J1");
}

#[test]
fn erc_028_accepts_ties_and_no_connect_and_asks_about_connectors() {
    let ldo = |en: &str| {
        let mut b = Board::new();
        let nets = format!("1=VIN 2=GND 5=+3V3 {en}");
        b.part("LDO_SOT-23-5", "U1", "", &nets);
        b
    };
    passes(&ldo("3=VIN").done(), "ERC-028");
    one(&ldo("3=EN").done(), "ERC-028", &["U1 enable pin EN (3)"]);
    one(&ldo("").done(), "ERC-028", &["U1 enable pin EN (3)"]);
    // Explicitly marked no-connect.
    let mut b = ldo("");
    let u1 = b.e.project().schematic.symbols.keys().next().cloned();
    b.run(C::SetNoConnect {
        symbol_id: u1.unwrap(),
        pin: "3".into(),
    });
    passes(&b.done(), "ERC-028");
    // A connector may drive it.
    let mut b = ldo("3=EN");
    b.part("CONN_1x02_P2.54", "J1", "", "1=EN 2=GND");
    unknown(&b.done(), "ERC-028", "J1.P1 may set it");
    // The ATtiny's bidirectional reset pin may have an internal pull-up.
    let mut b = Board::new();
    b.part("ATTINY85_SOIC-8", "U1", "", "1=RST 4=GND 8=+5V");
    unknown(&b.done(), "ERC-028", "internal pull");
}

/// A USB-C receptacle J1 with CC1 and CC2 on these nets.
fn usb_c(cc1: &str, cc2: &str) -> Board {
    let mut b = Board::new();
    let pins = "VBUS CC1 CC2 D+ D- GND";
    b.define("CONN_1x06_P2.54", "USB_C", "USB-C receptacle", pins);
    let nets = format!("1=VBUS 2={cc1} 3={cc2} 6=GND");
    b.part("USB_C", "J1", "", &nets);
    b
}

#[test]
fn erc_029_wants_one_rd_per_cc_pin() {
    let mut b = usb_c("CC1", "CC2");
    b.part("R_0603", "R1", "5.1k", "1=CC1 2=GND");
    b.part("R_0603", "R2", "5k1 1%", "1=CC2 2=GND");
    let mut p = b.done();
    passes(&p, "ERC-029");
    set_value(&mut p, "R2", "56k");
    let f = one(&p, "ERC-029", &["J1 CC2", "56 kΩ", "R2"]);
    assert_eq!(f.measured.unwrap().value, 56000.0);
    assert_eq!(f.required.unwrap().value, 5610.0);
    set_value(&mut p, "R2", "tbd");
    unknown(&p, "ERC-029", "value 'tbd' of R2");

    let mut b = usb_c("CC1", "CC2");
    b.part("R_0603", "R1", "5.1k", "1=CC1 2=GND");
    one(&b.done(), "ERC-029", &["J1 CC2", "no 5.1 kΩ"]);

    let mut b = usb_c("CC", "CC");
    b.part("R_0603", "R1", "5.1k", "1=CC 2=GND");
    one(&b.done(), "ERC-029", &["J1", "share net CC"]);
}

#[test]
fn erc_029_does_not_judge_sources_or_unnamed_cc_pins() {
    let mut b = usb_c("CC1", "CC2");
    b.part("R_0603", "R1", "56k", "1=CC1 2=VBUS");
    b.part("R_0603", "R2", "56k", "1=CC2 2=VBUS");
    unknown(&b.done(), "ERC-029", "a source, not a sink");

    let mut b = Board::new();
    let pins = "A4 A5 B5 A6 A7 A1";
    b.define("CONN_1x06_P2.54", "USB_C", "USB-C receptacle", pins);
    b.part("USB_C", "J1", "", "1=VBUS 6=GND");
    unknown(&b.done(), "ERC-029", "without pins named CC1 and CC2");
}

/// A crystal (library CL 20 pF) with these load capacitors; an empty value leaves one out.
fn crystal(c1: &str, c2: &str) -> Project {
    let mut b = Board::new();
    b.part("XTAL_HC-49US", "Y1", "", "1=XIN 2=XOUT");
    for (refdes, value, net) in [("C1", c1, "XIN"), ("C2", c2, "XOUT")] {
        if !value.is_empty() {
            b.part("C_0603", refdes, value, &format!("1={net} 2=GND"));
        }
    }
    b.done()
}

#[test]
fn erc_030_checks_presence_match_and_value() {
    // CL 20 pF: 2 (20 - 7) = 26 pF to 2 (20 - 2) = 36 pF each.
    passes(&crystal("33p", "33pF/50V"), "ERC-030");
    one(&crystal("33p", ""), "ERC-030", &["Y1 pin 2", "XOUT"]);
    let f = one(&crystal("10p", "10p"), "ERC-030", &["26 to 36 pF"]);
    assert_eq!(f.measured.unwrap().value, 10.0);
    assert_eq!(f.required.unwrap().value, 26.0);
    one(&crystal("27p", "39p"), "ERC-030", &["differ", "27 pF"]);
    // Without a CL rating the values cannot be judged.
    let mut p = crystal("33p", "33p");
    p.library.get_mut("XTAL_HC-49US").unwrap().ratings.clear();
    unknown(&p, "ERC-030", "no load_capacitance rating");
    unknown(&crystal("33p", "tbd"), "ERC-030", "C2 is not a cap");
}

/// The LMR33630 buck converter: VIN to +5V through L1.
fn buck(skip: &[&str]) -> Project {
    let mut b = Board::without(skip);
    let nets = "1=GND 2=VIN 3=VIN 5=FB 6=VCC 7=BOOT 8=SW 9=GND";
    b.part("LMR33630_HSOIC-8", "U1", "", nets);
    b.part("C_1210", "C1", "10u", "1=VIN 2=GND");
    b.part("C_0603", "C2", "1u", "1=VCC 2=GND");
    b.part("C_0603", "C3", "100n", "1=BOOT 2=SW");
    b.part("L_SRP1038A", "L1", "", "1=SW 2=+5V");
    b.part("C_1210", "C4", "22u", "1=+5V 2=GND");
    b.done()
}

#[test]
fn erc_031_checks_linear_and_switching_regulators() {
    let p = sensor_board(&["C1"]).done();
    one(&p, "ERC-031", &["U1 input net +5V", "VIN"]);
    let p = sensor_board(&["C2", "C3", "C4"]).done();
    one(&p, "ERC-031", &["U1 output net +3V3", "VOUT"]);

    passes(&buck(&[]), "ERC-031");
    one(&buck(&["C1"]), "ERC-031", &["U1 input net VIN"]);
    one(&buck(&["C2"]), "ERC-031", &["U1 output net VCC"]);
    let p = buck(&["C4"]);
    one(&p, "ERC-031", &["U1 output net +5V", "through L1"]);
    // Without the inductor the output net is not known.
    unknown(&buck(&["L1"]), "ERC-031", "no output found");
}

#[test]
fn erc_031_wants_a_real_output_capacitor() {
    // Decoupling capacitors on the output net are not the output capacitor.
    let mut p = sensor_board(&["C2"]).done();
    let words = ["U1 output net +3V3", "0 capacitor(s) of 1 µF"];
    one(&p, "ERC-031", &words);
    set_value(&mut p, "C3", "tbd");
    unknown(&p, "ERC-031", "the value of C3 cannot be read");
    // The part's own minimum counts when the library has it.
    let mut p = sensor_board(&[]).done();
    passes(&p, "ERC-031");
    let def = p.library.get_mut("AMS1117-3.3_SOT-223").unwrap();
    def.ratings.push(Rating {
        name: "output_capacitance_min".into(),
        value: 22e-6,
        unit: "F".into(),
        source: "test".into(),
        verified: false,
    });
    one(&p, "ERC-031", &["0 capacitor(s) of 22 µF"]);
    set_value(&mut p, "C2", "22u");
    passes(&p, "ERC-031");
    // An ESR resistor in series with the output capacitor.
    let mut b = sensor_board(&["C2"]);
    b.part("R_0603", "R4", "0.22", "1=+3V3 2=ESR");
    b.part("C_0805", "C6", "22u", "1=ESR 2=GND");
    passes(&b.done(), "ERC-031");
}

#[test]
fn erc_032_wants_a_resistance_in_series_with_an_led() {
    // LED pin 1 is the cathode, pin 2 the anode.
    let mut b = Board::new();
    b.part("R_0603", "R1", "330", "1=+3V3 2=A1");
    b.part("LED_0603", "D1", "", "1=GND 2=A1");
    passes(&b.done(), "ERC-032");

    // Straight across the supply is certain, so it is an error.
    let mut b = Board::new();
    b.part("LED_0603", "D1", "", "1=GND 2=+3V3");
    let f = found(&b.done(), "ERC-032");
    assert_eq!(f.len(), 1, "{f:?}");
    assert_eq!(f[0].severity, Severity::Error);

    // From a GPIO, and through a transistor switch.
    let mut b = Board::new();
    b.part("ATTINY85_SOIC-8", "U1", "", "4=GND 5=LED 8=+5V");
    b.part("LED_0603", "D1", "", "1=GND 2=LED");
    one(&b.done(), "ERC-032", &["D1", "U1.PB0", "GND"]);
    let switched = |source: &str| {
        let mut b = Board::new();
        b.part("LED_0603", "D1", "", "1=K1 2=+5V");
        let nets = format!("1=GATE 2={source} 3=K1");
        b.part("Q_NMOS_SOT-23", "Q1", "", &nets);
        b.part("R_0603", "R1", "100", "1=S1 2=GND");
        b.done()
    };
    one(&switched("GND"), "ERC-032", &["D1", "+5V", "GND"]);
    passes(&switched("S1"), "ERC-032");

    // What the connector leads to is not known.
    let mut b = Board::new();
    b.part("LED_0603", "D1", "", "1=GND 2=A1");
    b.part("CONN_1x02_P2.54", "J1", "", "1=A1 2=GND");
    unknown(&b.done(), "ERC-032", "leaves through J1");
}

// ---- ERC-003, ERC-004, ERC-014, ERC-034, ERC-035 (ADR-0105)

/// `component` with some pins retyped.
fn retyped(b: &mut Board, base: &str, id: &str, names: &str, types: &[PinType]) {
    let mut def = builtin::get(base).expect("built-in part");
    def.id = id.into();
    def.name = id.into();
    def.category = "MCU".into();
    let pins = def.symbol.pins.iter_mut().zip(names.split_whitespace());
    for ((pin, name), t) in pins.zip(types) {
        pin.name = name.into();
        pin.electrical_type = *t;
    }
    b.run(C::UpsertComponentDefinition {
        definition: Box::new(def),
    });
}

const HEADER: &str = "CONN_1x04_P2.54";

#[test]
fn a_supply_is_followed_through_series_parts_to_its_source() {
    use PinType::*;
    let board = |series: &str, value: &str| {
        let mut b = Board::new();
        let types = [PowerIn, PowerIn, Bidirectional, Bidirectional];
        retyped(&mut b, HEADER, "CHIP", "VDD GND IO1 IO2", &types);
        b.part("CONN_1x02_P2.54", "J1", "", "1=5V 2=GND");
        b.part(series, "X1", value, "1=5V 2=VDDA");
        b.part("CHIP", "U1", "", "1=VDDA 2=GND");
        b.done()
    };
    assert!(found(&board("R_0603", "2R2"), "ERC-003").is_empty());
    let pulled = found(&board("R_0603", "10k"), "ERC-003");
    assert_eq!(pulled.len(), 1, "a pull-up feeds nothing: {pulled:?}");
    assert!(pulled[0].message.contains("VDDA"));
}

#[test]
fn outputs_of_one_part_with_one_name_are_one_driver() {
    use PinType::*;
    let board = |second: &str| {
        let mut b = Board::new();
        let types = [PowerOut, PowerOut, PowerIn, PowerIn];
        let names = format!("VDD1.8 {second} VDD GND");
        retyped(&mut b, HEADER, "PHY", &names, &types);
        b.part("PHY", "U6", "", "1=PHY_1V8 2=PHY_1V8 4=GND");
        b.done()
    };
    assert!(found(&board("VDD1.8"), "ERC-004").is_empty());
    assert_eq!(found(&board("VOUT"), "ERC-004").len(), 1);
}

#[test]
fn a_strap_tied_to_a_rail_is_one_warning() {
    use PinType::*;
    let mut b = Board::new();
    let supply = [PowerIn, PowerIn, PowerIn, PowerIn];
    retyped(&mut b, HEADER, "LOAD", "VDD1 VDD2 VDD3 VDD4", &supply);
    let strap = [Bidirectional, PowerIn, PowerIn, PowerIn];
    retyped(&mut b, HEADER, "CHIP", "STRAP VDD GND GND2", &strap);
    b.part("LOAD", "U1", "", "1=3V3 2=3V3 3=3V3 4=3V3");
    b.part("CHIP", "U2", "", "1=3V3 2=3V3 3=GND 4=GND");
    assert_eq!(found(&b.done(), "ERC-014").len(), 1);
}

#[test]
fn a_name_used_once_is_reported_unless_the_pin_is_marked() {
    let mut b = Board::new();
    b.part("CONN_1x02_P2.54", "J1", "", "1=NRST 2=GND");
    b.part("R_0603", "R1", "10k", "1=U7_RESET 2=GND");
    let p = b.done();
    let f = found(&p, "ERC-034");
    assert_eq!(f.len(), 2, "both ends of the broken reset line: {f:?}");
    assert!(f.iter().any(|x| x.message.contains("U7_RESET")));
    // Spelled alike they are one net.
    let mut b = Board::new();
    b.part("CONN_1x02_P2.54", "J1", "", "1=NRST 2=GND");
    b.part("R_0603", "R1", "10k", "1=NRST 2=GND");
    assert!(found(&b.done(), "ERC-034").is_empty());
}

#[test]
fn a_microcontroller_needs_a_way_to_be_programmed() {
    use PinType::*;
    let board = |header: &str| {
        let mut b = Board::new();
        let types = [PowerIn, PowerIn, Bidirectional, Bidirectional];
        retyped(&mut b, HEADER, "CHIP", "VDD GND SWDIO SWCLK", &types);
        b.part("CHIP", "U1", "", "1=3V3 2=GND 3=SWDIO 4=SWCLK");
        b.part(HEADER, "J1", "", header);
        b.done()
    };
    assert!(found(&board("1=3V3 2=GND 3=SWDIO 4=SWCLK"), "ERC-035").is_empty());
    let f = one(&board("1=3V3 2=GND"), "ERC-035", &["U1", "programmed"]);
    assert!(f.suggested_fix.unwrap().contains("header"));
}

// ---- Declared pin uses, converters with a coupling capacitor, sources behind series parts
// (ADR-0130)

/// The LMR33630 pins with a power stage of its own around the switch node: `stage` lists part,
/// designator, value and nets.
fn stage(stage: &[(&str, &str, &str, &str)]) -> Board {
    let mut b = Board::new();
    let nets = "1=GND 2=VIN 3=VIN 5=FB 6=VCC 7=BOOT 8=SW 9=GND";
    b.part("LMR33630_HSOIC-8", "U1", "", nets);
    b.part("C_1210", "C1", "10u", "1=VIN 2=GND");
    b.part("C_0603", "C2", "1u", "1=VCC 2=GND");
    b.part("C_0603", "C3", "100n", "1=BOOT 2=SW");
    for (component, refdes, value, nets) in stage {
        b.part(component, refdes, value, nets);
    }
    b
}

const COIL: &str = "L_SRP1038A";
const DIODE: &str = "SS14_SMA";
const COUPLING: (&str, &str, &str, &str) = ("C_1210", "C5", "10u", "1=SW 2=N");

/// Without its output capacitor the converter is reported at VOUT through `by`; with it the rule
/// passes.
fn finds_output(parts: &[(&str, &str, &str, &str)], by: &str) {
    let bare = stage(parts).done();
    one(&bare, "ERC-031", &["U1 output net VOUT", "through", by]);
    let mut b = stage(parts);
    b.part("C_1210", "C9", "22u", "1=VOUT 2=GND");
    passes(&b.done(), "ERC-031");
}

#[test]
fn boost_and_inverting_outputs_are_behind_the_diode() {
    // SS14 pin 1 is the cathode.
    let boost = [
        (COIL, "L1", "", "1=VIN 2=SW"),
        (DIODE, "D1", "", "1=VOUT 2=SW"),
    ];
    finds_output(&boost, "D1");
    let inverting = [
        (COIL, "L1", "", "1=SW 2=GND"),
        (DIODE, "D1", "", "1=SW 2=VOUT"),
    ];
    finds_output(&inverting, "D1");
}

#[test]
fn sepic_cuk_and_zeta_outputs_are_behind_the_coupling_capacitor() {
    let sepic = [
        (COIL, "L1", "", "1=VIN 2=SW"),
        COUPLING,
        (COIL, "L2", "", "1=N 2=GND"),
        (DIODE, "D1", "", "1=VOUT 2=N"),
    ];
    finds_output(&sepic, "D1, coupled by C5");
    let cuk = [
        (COIL, "L1", "", "1=VIN 2=SW"),
        COUPLING,
        (DIODE, "D1", "", "1=GND 2=N"),
        (COIL, "L2", "", "1=N 2=VOUT"),
    ];
    finds_output(&cuk, "L2, coupled by C5");
    let zeta = [
        (COIL, "L1", "", "1=SW 2=GND"),
        COUPLING,
        (DIODE, "D1", "", "1=N 2=GND"),
        (COIL, "L2", "", "1=N 2=VOUT"),
    ];
    finds_output(&zeta, "L2, coupled by C5");
    // A snubber is not a coupling capacitor.
    let snubber = [
        (COIL, "L1", "", "1=VIN 2=SW"),
        COUPLING,
        ("R_0603", "R1", "10", "1=N 2=GND"),
    ];
    unknown(&stage(&snubber).done(), "ERC-031", "no output found");
}

/// Adds a coupled inductor: windings between pins 1 and 2, and 3 and 4.
fn coupled(b: &mut Board) {
    let mut def = builtin::get(HEADER).expect("built-in part");
    def.id = "COUPLED".into();
    def.name = "Two windings on one core".into();
    def.category = "Inductor".into();
    b.run(C::UpsertComponentDefinition {
        definition: Box::new(def),
    });
}

#[test]
fn a_coupled_inductor_is_one_part_of_a_sepic_or_zeta() {
    let board = |windings: &str, diode: &str| {
        let mut b = stage(&[COUPLING, (DIODE, "D1", "", diode)]);
        coupled(&mut b);
        b.part("COUPLED", "L1", "", windings);
        b.done()
    };
    let sepic = board("1=VIN 2=SW 3=N 4=GND", "1=VOUT 2=N");
    one(&sepic, "ERC-031", &["VOUT", "through D1, coupled by C5"]);
    let zeta = board("1=SW 2=GND 3=N 4=VOUT", "1=N 2=GND");
    one(&zeta, "ERC-031", &["VOUT", "through L1, coupled by C5"]);
}

#[test]
fn a_declared_output_is_checked_and_an_impossible_one_is_unknown() {
    // A transistor as rectifier: nothing says which way the energy goes.
    let sync = [
        (COIL, "L1", "", "1=VIN 2=SW"),
        ("Q_NMOS_SOT-23", "Q1", "", "1=GATE 2=SW 3=VOUT"),
    ];
    let mut p = stage(&sync).done();
    unknown(&p, "ERC-031", "no output found");
    let declare = |p: &mut Project, net: &str| {
        let mut all = p.schematic.symbols.values_mut();
        let u1 = all.find(|s| s.refdes == "U1").unwrap();
        u1.converter_output = Some(net.into());
    };
    declare(&mut p, "VOUT");
    one(
        &p,
        "ERC-031",
        &["U1 output net VOUT", "declared by a person"],
    );
    declare(&mut p, "GONE");
    unknown(&p, "ERC-031", "there is no such net");
    declare(&mut p, "VIN");
    unknown(&p, "ERC-031", "it is the input");
}

#[test]
fn a_rail_behind_a_filter_or_an_inductor_is_fed() {
    use PinType::*;
    let chip = |b: &mut Board, rail: &str| {
        let types = [PowerIn, PowerIn, Bidirectional, Bidirectional];
        retyped(b, HEADER, "CHIP", "VDD GND IO1 IO2", &types);
        b.part("CHIP", "U2", "", &format!("1={rail} 2=GND"));
    };
    let filtered = |part: &str, value: &str| {
        let mut b = Board::new();
        let mut def = builtin::get(part).expect("built-in part");
        def.id = "SERIES".into();
        def.name = "MY-4R7".into();
        def.category = "Passive".into();
        b.run(C::UpsertComponentDefinition {
            definition: Box::new(def),
        });
        b.part("CONN_1x02_P2.54", "J1", "", "1=5V 2=GND");
        b.part("SERIES", "X1", value, "1=5V 2=VDDA");
        chip(&mut b, "VDDA");
        found(&b.done(), "ERC-003")
    };
    // Known by its designator prefix when the category says nothing.
    assert!(filtered(COIL, "").is_empty());
    assert!(filtered("R_0603", "47 1%").is_empty());
    let f = filtered("R_0603", "10k");
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].message.contains("only through X1 (10k)"), "{f:?}");

    // The switch node of a converter feeds what is behind its inductor, not its own input.
    let mut b = stage(&[(COIL, "L1", "", "1=SW 2=VOUT")]);
    chip(&mut b, "VOUT");
    let f = found(&b.done(), "ERC-003");
    assert!(!f.iter().any(|x| x.message.contains("VOUT")), "{f:?}");
    assert!(f.iter().any(|x| x.message.contains("net VIN")), "{f:?}");
    let f = found(&stage(&[(COIL, "L1", "", "1=VIN 2=SW")]).done(), "ERC-003");
    assert!(f.iter().any(|x| x.message.contains("net VIN")), "{f:?}");
}

#[test]
fn a_declared_pin_use_settles_a_pin_conflict() {
    use PinType::*;
    let board = |uses: &[(&str, eak_core::PinUse)]| {
        let mut b = Board::new();
        let chip = [Bidirectional, PowerIn, PowerIn, Bidirectional];
        retyped(&mut b, HEADER, "CHIP", "IO1 VDD GND IO2", &chip);
        let sensor = [Output, PowerIn, PowerIn, Passive];
        retyped(&mut b, HEADER, "SENSOR", "INT VDD GND X", &sensor);
        b.part("CHIP", "U1", "", "1=SIG 2=3V3 3=GND");
        b.part("SENSOR", "U2", "", "1=SIG 2=3V3 3=GND");
        let mut p = b.done();
        for (pin, used) in uses {
            let mut all = p.schematic.symbols.values_mut();
            let u1 = all.find(|s| s.refdes == "U1").unwrap();
            u1.pin_uses.insert(pin.to_string(), *used);
        }
        p
    };
    let undecided = board(&[]);
    let f = one(&undecided, "ERC-014", &["U1.IO1", "U2.INT"]);
    let fix = f.suggested_fix.unwrap();
    assert!(fix.contains("SetPinUse") && fix.contains("U1.IO1"), "{fix}");
    let mut all = undecided.schematic.symbols.values();
    let u1 = all.find(|s| s.refdes == "U1").unwrap();
    assert_eq!(f.objects[0], u1.id, "the pin with a choice comes first");
    let reads = board(&[("1", eak_core::PinUse::Input)]);
    assert!(found(&reads, "ERC-014").is_empty());
    let drives = board(&[("1", eak_core::PinUse::Output)]);
    assert_eq!(found(&drives, "ERC-004").len(), 1, "two outputs");
}

#[test]
fn an_amplifier_output_into_an_open_pin_is_an_analogue_input() {
    use PinType::*;
    let mut b = Board::new();
    let chip = [Bidirectional, PowerIn, PowerIn, Bidirectional];
    retyped(&mut b, HEADER, "CHIP", "PA0/ADC0 VDD GND IO2", &chip);
    b.part("CHIP", "U1", "", "1=SENSE 2=3V3 3=GND");
    let nets = "1=SENSE 2=GND 3=IN 4=SENSE 5=3V3";
    b.part("MCP6001_SOT-23-5", "U2", "", nets);
    let mut p = b.done();
    assert!(found(&p, "ERC-014").is_empty());
    // Declared as a pin that also drives, it is a conflict.
    let mut all = p.schematic.symbols.values_mut();
    let u1 = all.find(|s| s.refdes == "U1").unwrap();
    let both = eak_core::PinUse::Bidirectional;
    u1.pin_uses.insert("1".into(), both);
    assert_eq!(found(&p, "ERC-014").len(), 1);
}

#[test]
fn a_resistor_value_with_a_tolerance_is_a_value() {
    let mut b = Board::new();
    b.part("R_0603", "R1", "49.9 1%", "1=A 2=B");
    let mut p = b.done();
    assert!(found(&p, "ERC-013").is_empty());
    // As a file from before the tolerance field has it.
    set_value(&mut p, "R1", "49.9 1%");
    assert!(found(&p, "ERC-013").is_empty());
    set_value(&mut p, "R1", "tbd 1%");
    assert_eq!(found(&p, "ERC-013").len(), 1);
}

// ---- ERC-036 (ADR-0127)

/// J1 feeds VIN, a 10 A fuse leads to +5V and two loads take it, each with a supply current of at
/// most 2 A.
fn fused_rail() -> Project {
    let mut b = Board::new();
    let rated = |name: &str, value: f64| Rating {
        name: name.into(),
        value,
        unit: "A".into(),
        source: "synthetic".into(),
        verified: false,
    };
    let mut fuse = builtin::get("R_0603").unwrap();
    (fuse.id, fuse.name) = ("FUSE".into(), "Fuse".into());
    fuse.category = "Fuse".into();
    fuse.default_value = "FUSE".into();
    fuse.ratings = vec![rated("current", 10.0)];
    let mut load = builtin::get("R_0603").unwrap();
    (load.id, load.name) = ("LOAD".into(), "Load".into());
    load.category = "Module".into();
    load.default_value = "LOAD".into();
    load.ratings = vec![rated("supply_current_max", 2.0)];
    for (pin, name) in load.symbol.pins.iter_mut().zip(["VDD", "GND"]) {
        (pin.name, pin.electrical_type) = (name.into(), PinType::PowerIn);
    }
    for def in [fuse, load] {
        let definition = Box::new(def);
        b.run(C::UpsertComponentDefinition { definition });
    }
    b.part("TERM_1x02_P5.08", "J1", "", "1=GND 2=VIN");
    b.part("FUSE", "F1", "", "1=VIN 2=+5V");
    b.part("LOAD", "U1", "", "1=+5V 2=GND");
    b.part("LOAD", "U2", "", "1=+5V 2=GND");
    b.done()
}

fn draws(p: &mut Project, refdes: &str, amps: f64) {
    let mut all = p.schematic.symbols.values();
    let id = all.find(|s| s.refdes == refdes).unwrap().id.clone();
    let flow = eak_core::PinFlow::Sink;
    let pin = ("1".to_string(), eak_core::PinCurrent { amps, flow });
    p.constraints.pin_currents.insert(id, [pin].into());
}

fn doubt(p: &Project) -> (CheckState, Vec<Finding>) {
    (erc::run(p).state_of("ERC-036"), found(p, "ERC-036"))
}

#[test]
fn a_current_below_its_requirement_is_an_error() {
    let mut p = fused_rail();
    let item = serde_json::json!({"id": "rail_1", "kind": "rail", "name": "5V", "fields": {
        "current_continuous": {"status": "CONFIRMED", "updated_at_ms": 0, "updated_revision": 0,
            "value": {"kind": "number", "value": 3.0, "unit": "A"}}}});
    let item = serde_json::from_value(item).unwrap();
    p.requirement_set.items.insert("rail_1".into(), item);
    p.constraints.net_currents_a.insert("+5V".into(), 2.5);
    let (state, f) = doubt(&p);
    assert_eq!((state, f.len()), (CheckState::Fail, 1), "{f:?}");
    assert_eq!(f[0].severity, Severity::Error);
    let says = "requirement rail 5V states 3 A";
    assert!(f[0].message.contains(says), "{}", f[0].message);
    let offer = eak_validation::suggested_current(&p, &f[0]);
    assert_eq!(offer, Some(("+5V".to_string(), Some(3.0))));
    p.constraints.net_currents_a.insert("+5V".into(), 3.0);
    assert_eq!(doubt(&p), (CheckState::Pass, vec![]));
}

#[test]
fn a_current_far_below_the_fuse_is_held_for_a_person() {
    let mut p = fused_rail();
    p.constraints.net_currents_a.insert("VIN".into(), 1.9);
    let (state, f) = doubt(&p);
    assert_eq!((state, f.len()), (CheckState::Unknown, 1), "{f:?}");
    assert_eq!(f[0].severity, Severity::Warning);
    let says = "fuse F1 rated 10 A";
    assert!(f[0].message.contains(says), "{}", f[0].message);
    // A fuse is larger than its load: from a fifth of its rating on there is nothing to ask.
    p.constraints.net_currents_a.insert("VIN".into(), 2.0);
    assert_eq!(doubt(&p), (CheckState::Pass, vec![]));
}

#[test]
fn loads_that_draw_more_than_their_net_are_an_error() {
    let mut p = fused_rail();
    p.constraints.net_currents_a.insert("+5V".into(), 2.5);
    draws(&mut p, "U1", 1.5);
    draws(&mut p, "U2", 1.0);
    assert_eq!(doubt(&p), (CheckState::Pass, vec![]));
    draws(&mut p, "U2", 1.5);
    let (state, f) = doubt(&p);
    assert_eq!((state, f.len()), (CheckState::Fail, 1), "{f:?}");
    let says = "the loads of +5V are declared to draw 3.000 A together, but the net only 2.5 A";
    assert_eq!(f[0].message, says);
}

#[test]
fn supply_pins_far_below_the_rating_of_their_part_are_held_for_a_person() {
    let mut p = fused_rail();
    draws(&mut p, "U1", 0.09);
    let (state, f) = doubt(&p);
    assert_eq!((state, f.len()), (CheckState::Unknown, 1), "{f:?}");
    let says = "supply pins of U1 are declared to draw 0.09 A together";
    assert!(f[0].message.contains(says), "{}", f[0].message);
    draws(&mut p, "U1", 0.1);
    assert_eq!(doubt(&p), (CheckState::Pass, vec![]));
}
