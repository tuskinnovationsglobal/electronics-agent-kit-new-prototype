//! Circuit blocks (ADR-0077): each block on an empty sheet makes exactly the planned netlist,
//! with the computed values, in one undoable revision, and ERC reports no error in it.

use eak_core::*;
use eak_engineering::circuit_blocks::*;
use eak_engineering::netlist;
use eak_runtime::command::Command as C;
use eak_runtime::{Actor, CommandError, CommandRequest, CommandResponse, Engine};
use std::collections::BTreeMap;

fn engine() -> Engine {
    Engine::in_memory(Project::new("blocks"))
}

fn run(e: &mut Engine, command: C) -> CommandResponse {
    e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    })
}

fn add_bound(e: &mut Engine, block: CircuitBlock, nets: &[(&str, &str)]) -> CommandResponse {
    let bind = |(port, net): &(&str, &str)| (port.to_string(), net.to_string());
    run(
        e,
        C::AddCircuitBlock {
            sheet_id: None,
            block: Box::new(block),
            net_bindings: nets.iter().map(bind).collect(),
            position: None,
            passive_size: None,
        },
    )
}

/// Add a block that must be accepted, as one revision.
fn add(e: &mut Engine, block: CircuitBlock) -> CommandResponse {
    let r = add_bound(e, block, &[]);
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(r.revision_after, r.revision_before + 1);
    assert_neat(e);
    r
}

/// Net name -> its pins as `REFDES.PIN`, without pins that are alone and unlabelled.
fn topology(e: &Engine) -> BTreeMap<String, Vec<String>> {
    netlist::build(e.project())
        .nets
        .into_values()
        .filter(|n| n.pins.len() > 1 || !n.label_ids.is_empty())
        .map(|n| {
            let mut pins: Vec<String> = n
                .pins
                .iter()
                .map(|x| format!("{}.{}", x.refdes, x.pin))
                .collect();
            pins.sort();
            (n.name, pins)
        })
        .collect()
}

fn assert_topology(e: &Engine, want: &[(&str, &str)]) {
    let want: BTreeMap<String, Vec<String>> = want
        .iter()
        .map(|(net, pins)| {
            let mut pins: Vec<String> = pins.split(' ').map(String::from).collect();
            pins.sort();
            (net.to_string(), pins)
        })
        .collect();
    assert_eq!(topology(e), want);
}

fn assert_values(e: &Engine, want: &[(&str, &str)]) {
    for (refdes, value) in want {
        let mut symbols = e.project().schematic.symbols.values();
        let s = symbols.find(|s| s.refdes == *refdes);
        assert_eq!(s.map(|s| s.value.as_str()), Some(*value), "{refdes}");
    }
}

/// What a block draws has no readability error, so it does not hold the PCB gate by itself.
fn assert_neat(e: &Engine) {
    let r = eak_validation::readability::run(e.project(), None).report;
    let errors: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.severity == eak_validation::Severity::Error)
        .map(|f| &f.message)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// ERC-003 is left out: a block alone on a sheet has no supply yet.
fn assert_no_erc_errors(e: &Engine) {
    let r = eak_validation::erc::run(e.project());
    let errors: Vec<_> = r
        .findings
        .iter()
        .filter(|f| f.severity == eak_validation::Severity::Error)
        .filter(|f| f.rule_id != "ERC-003")
        .map(|f| &f.message)
        .collect();
    assert!(errors.is_empty(), "{errors:?}");
}

/// A header part with its pins renamed: `names` in pin order.
fn part(id: &str, prefix: &str, category: &str, names: &[&str]) -> C {
    let mut d = builtin::get(&format!("CONN_1x{:02}_P2.54", names.len())).unwrap();
    d.id = id.into();
    d.name = id.into();
    d.refdes_prefix = prefix.into();
    d.category = category.into();
    for (pin, name) in d.symbol.pins.iter_mut().zip(names) {
        pin.name = name.to_string();
    }
    C::UpsertComponentDefinition {
        definition: Box::new(d),
    }
}

fn usb_parts(e: &mut Engine) {
    let usb = [
        "VBUS", "GND", "CC1", "CC2", "D+", "D-", "D+", "D-", "SBU1", "SHIELD",
    ];
    let esd = ["I/O1", "GND", "I/O2", "I/O2", "VBUS", "I/O1"];
    for command in [
        part("TEST_USB_C", "J", "Connector", &usb),
        part("TEST_ESD", "U", "Protection", &esd),
    ] {
        let r = run(e, command);
        assert!(r.accepted, "{:?}", r.error);
    }
}

fn usb() -> UsbCSink {
    UsbCSink {
        receptacle: Some("TEST_USB_C".into()),
        esd_part: Some("TEST_ESD".into()),
        ..UsbCSink::default()
    }
}

#[test]
fn usb_c_sink_has_separate_rd_and_protected_data() {
    let mut e = engine();
    usb_parts(&mut e);
    add(&mut e, CircuitBlock::UsbCSink(usb()));
    assert_topology(
        &e,
        &[
            ("VBUS", "J1.1 U1.5 C1.1"),
            ("GND", "J1.2 J1.10 U1.2 R1.2 R2.2 C1.2"),
            ("J1_CC1", "J1.3 R1.1"),
            ("J1_CC2", "J1.4 R2.1"),
            ("USB_DP", "J1.5 J1.7 U1.1 U1.6"),
            ("USB_DM", "J1.6 J1.8 U1.3 U1.4"),
        ],
    );
    assert_values(&e, &[("R1", "5.1k"), ("R2", "5.1k"), ("C1", "4.7u")]);
    assert_eq!(e.project().schematic.no_connects.len(), 1, "SBU1");
    assert_eq!(e.project().constraints.net_voltages_v["VBUS"], 5.0);
    assert_no_erc_errors(&e);
}

#[test]
fn usb_c_sink_finds_the_library_parts() {
    let mut e = engine();
    let r = add(&mut e, CircuitBlock::examples().swap_remove(0));
    assert!(!r.warnings.iter().any(|w| w.contains("incomplete")));
    assert_topology(
        &e,
        &[
            ("VBUS", "J1.A4 U1.5 C1.1"),
            ("GND", "J1.A1 J1.S1 U1.2 R1.2 R2.2 C1.2"),
            ("J1_CC1", "J1.A5 R1.1"),
            ("J1_CC2", "J1.B5 R2.1"),
            ("USB_DP", "J1.A6 J1.B6 U1.1 U1.6"),
            ("USB_DM", "J1.A7 J1.B7 U1.3 U1.4"),
        ],
    );
    assert_no_erc_errors(&e);
}

#[test]
fn usb_c_power_only_with_rc_shield() {
    let mut e = engine();
    usb_parts(&mut e);
    let q = UsbCSink {
        usb2_data: Some(false),
        shield: Some(ShieldTie::Rc),
        current_a: Some(1.5),
        ..usb()
    };
    let r = add(&mut e, CircuitBlock::UsbCSink(q));
    assert!(r.warnings.iter().any(|w| w.contains("CC voltage")));
    assert_topology(
        &e,
        &[
            ("VBUS", "J1.1 C1.1"),
            ("GND", "J1.2 R1.2 R2.2 C1.2 R3.2 C2.2"),
            ("J1_CC1", "J1.3 R1.1"),
            ("J1_CC2", "J1.4 R2.1"),
            ("J1_SHIELD", "J1.10 R3.1 C2.1"),
        ],
    );
    assert_values(&e, &[("R3", "1M"), ("C2", "4.7n")]);
    assert_eq!(e.project().schematic.no_connects.len(), 5);
    assert_no_erc_errors(&e);
}

#[test]
fn usb_c_with_a_pd_controller_has_no_rd_of_its_own() {
    let mut e = engine();
    usb_parts(&mut e);
    let q = UsbCSink {
        usb2_data: Some(false),
        pd_controller: Some(true),
        current_a: Some(5.0),
        ..usb()
    };
    let r = add(&mut e, CircuitBlock::UsbCSink(q.clone()));
    assert!(r.warnings.iter().any(|w| w.contains("current_max")));
    assert_topology(
        &e,
        &[
            ("VBUS", "J1.1 C1.1"),
            ("GND", "J1.2 J1.10 C1.2"),
            ("USB_CC1", "J1.3"),
            ("USB_CC2", "J1.4"),
        ],
    );
    assert_eq!(e.project().constraints.net_voltages_v["VBUS"], 20.0);
    let without = UsbCSink {
        pd_controller: None,
        ..q
    };
    let r = add_bound(&mut e, CircuitBlock::UsbCSink(without), &[]);
    assert!(format!("{:?}", r.error).contains("pd_controller: true"));
}

#[test]
fn a_regulator_is_judged_by_its_rating_and_not_by_its_name() {
    let mut e = engine();
    let mut d = builtin::get("AP2112K-3.3_SOT-23-5").unwrap();
    d.id = "TPS70933".into();
    d.name = "TPS70933 30 V 150 mA 3.3 V LDO".into();
    d.default_value = "TPS70933".into();
    let q = |regulator: &str, vout_v: f64| {
        CircuitBlock::LdoRegulator(LdoRegulator {
            regulator: regulator.into(),
            vin_v: 5.0,
            vout_v,
            iout_a: 0.1,
            ..Default::default()
        })
    };
    let mut unrated = d.clone();
    unrated.id = "UNRATED".into();
    unrated.ratings.retain(|r| r.name != "output_voltage");
    for definition in [d, unrated] {
        let definition = Box::new(definition);
        let r = run(&mut e, C::UpsertComponentDefinition { definition });
        assert!(r.accepted, "{:?}", r.error);
    }
    let r = add_bound(&mut e, q("TPS70933", 1.8), &[]);
    assert!(format!("{:?}", r.error).contains("its output is 3.3 V"));
    add(&mut e, q("TPS70933", 3.3));
    let r = add_bound(&mut e, q("UNRATED", 3.3), &[]);
    let said = r
        .warnings
        .iter()
        .any(|w| w.contains("no output_voltage rating"));
    assert!(said, "{:?} {:?}", r.error, r.warnings);
}

#[test]
fn a_missing_part_is_named_and_nothing_changes() {
    let mut e = engine();
    let q = UsbCSink {
        receptacle: Some("NO_SUCH_PART".into()),
        ..UsbCSink::default()
    };
    let r = add_bound(&mut e, CircuitBlock::UsbCSink(q), &[]);
    let want = CommandError::NotFound("part NO_SUCH_PART not in library".into());
    assert_eq!(r.error, Some(want));
    assert_eq!(e.project().revision, 0);
    assert!(e.project().schematic.symbols.is_empty());
}

#[test]
fn ldo_regulator_with_enable_pull_up() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(1));
    assert_topology(
        &e,
        &[
            ("5V", "U1.1 C1.1 R1.1"),
            ("3V3", "U1.5 C2.1"),
            ("GND", "U1.2 C1.2 C2.2"),
            ("U1_EN", "U1.3 R1.2"),
        ],
    );
    assert_values(&e, &[("C1", "10u"), ("C2", "10u"), ("R1", "100k")]);
    assert_no_erc_errors(&e);
}

#[test]
fn ldo_regulator_with_output_esr() {
    let mut e = engine();
    let q = LdoRegulator {
        regulator: "AMS1117-3.3_SOT-223".into(),
        vin_v: 5.0,
        vout_v: 3.3,
        iout_a: 0.3,
        output_esr_ohm: Some(0.22),
        ..LdoRegulator::default()
    };
    add(&mut e, CircuitBlock::LdoRegulator(q));
    assert_topology(
        &e,
        &[
            ("5V", "U1.3 C1.1"),
            ("3V3", "U1.2 R1.1"),
            ("N_C2_1", "R1.2 C2.1"),
            ("GND", "U1.1 C1.2 C2.2"),
        ],
    );
    assert_values(&e, &[("R1", "0.22"), ("C2", "22u")]);
    assert_no_erc_errors(&e);
}

#[test]
fn mcu_minimum_system() {
    let mut e = engine();
    let q = McuMinimum {
        mcu: "ATTINY85_SOIC-8".into(),
        supply_v: 3.3,
        straps: vec![Strap {
            pin: "PB3".into(),
            level: StrapLevel::Low,
            ohm: Some(4700.0),
        }],
        header: ["VDD", "GND", "RESET", "PB0"].map(String::from).to_vec(),
        pin_nets: [("PB1".to_string(), "SDA".to_string())].into(),
        unused_pins: Some(UnusedPins::NoConnect),
        ..McuMinimum::default()
    };
    add(&mut e, CircuitBlock::McuMinimum(q));
    assert_topology(
        &e,
        &[
            ("3V3", "U1.8 J1.1 C1.1 C2.1 R1.1"),
            ("GND", "U1.4 J1.2 C1.2 C2.2 C3.2 R2.2"),
            ("NRST", "U1.1 J1.3 R1.2 C3.1"),
            ("U1_PB0", "U1.5 J1.4"),
            ("U1_PB3", "U1.2 R2.1"),
            ("SDA", "U1.6"),
        ],
    );
    let want = [
        ("C1", "100n"),
        ("C2", "10u"),
        ("C3", "100n"),
        ("R1", "10k"),
        ("R2", "4.7k"),
    ];
    assert_values(&e, &want);
    assert_no_erc_errors(&e);
}

#[test]
fn esp32_module_gets_its_enable_delay_and_straps() {
    let mut e = engine();
    let mut block = CircuitBlock::examples().swap_remove(2);
    if let CircuitBlock::McuMinimum(q) = &mut block {
        q.unused_pins = Some(UnusedPins::NoConnect);
    }
    add(&mut e, block);
    let nets = topology(&e);
    assert_eq!(nets["NRST"], ["C3.1", "J1.5", "R1.2", "U1.8"]);
    assert_eq!(nets["U1_IO9"], ["J1.6", "R4.2", "U1.23"]);
    assert_eq!(nets["U1_IO2"], ["R2.2", "U1.5"]);
    assert_values(&e, &[("C3", "1u"), ("R1", "10k"), ("R4", "10k")]);
    assert_no_erc_errors(&e);
}

/// A pin labelled NRST after the block joins the reset; a second MCU's reset only when bound.
#[test]
fn resets_have_the_standard_name_and_join_only_on_request() {
    let mcu = || {
        CircuitBlock::McuMinimum(McuMinimum {
            mcu: "ATTINY85_SOIC-8".into(),
            supply_v: 3.3,
            unused_pins: Some(UnusedPins::NoConnect),
            ..McuMinimum::default()
        })
    };
    let mut e = engine();
    let first = add(&mut e, mcu());
    let told = |r: &CommandResponse, a: &str| r.warnings.iter().any(|w| w.contains(a));
    assert!(!told(&first, "NOT connected"));
    let second = add(&mut e, mcu());
    assert!(told(&second, "bind reset to NRST"), "{:?}", second.warnings);
    let nets = topology(&e);
    assert!(nets["NRST"].contains(&"U1.1".to_string()));
    assert!(!nets["NRST"].contains(&"U2.1".to_string()));
    assert!(nets["U2_NRST"].contains(&"U2.1".to_string()));

    let button = CircuitBlock::ResetButton(ResetButton {
        supply_v: 3.3,
        switch_only: Some(true),
        ..ResetButton::default()
    });
    let loose = add(&mut e, button.clone());
    assert!(told(&loose, "bind out to NRST"), "{:?}", loose.warnings);
    let bound = add_bound(&mut e, button, &[("out", "NRST")]);
    assert!(bound.accepted && !told(&bound, "NOT connected"));
    assert!(topology(&e)["NRST"].contains(&"SW2.1".to_string()));
}

#[test]
fn stm32_analog_ground_is_not_a_supply() {
    let mut e = engine();
    let q = McuMinimum {
        mcu: "STM32F103CB_LQFP-48".into(),
        supply_v: 3.3,
        straps: vec![Strap {
            pin: "BOOT0".into(),
            level: StrapLevel::Low,
            ohm: None,
        }],
        unused_pins: Some(UnusedPins::NoConnect),
        ..McuMinimum::default()
    };
    add(&mut e, CircuitBlock::McuMinimum(q));
    let nets = topology(&e);
    let mcu = |net: &str| {
        let pins = nets[net].iter().filter(|x| x.starts_with("U1."));
        pins.cloned().collect::<Vec<_>>()
    };
    // VSSA is pin 8; VBAT 1, VDDA 9 and the three VDD pins get a capacitor each.
    assert_eq!(mcu("GND"), ["U1.23", "U1.35", "U1.47", "U1.8"]);
    assert_eq!(mcu("3V3"), ["U1.1", "U1.24", "U1.36", "U1.48", "U1.9"]);
    assert_values(&e, &[("C5", "100n"), ("C6", "10u"), ("C7", "100n")]);
    assert_no_erc_errors(&e);
}

#[test]
fn i2c_pull_ups_once_per_bus() {
    let mut e = engine();
    let block = CircuitBlock::examples().swap_remove(3);
    add(&mut e, block.clone());
    let want = [("3V3", "R1.1 R2.1"), ("SDA", "R1.2"), ("SCL", "R2.2")];
    assert_topology(&e, &want);
    assert_values(&e, &[("R1", "1.8k"), ("R2", "1.8k")]);
    assert_no_erc_errors(&e);
    // A second pair on the same bus is refused, on another bus it is not.
    let r = add_bound(&mut e, block.clone(), &[]);
    assert!(matches!(r.error, Some(CommandError::Precondition(_))));
    let r = add_bound(&mut e, block, &[("sda", "SDA2"), ("scl", "SCL2")]);
    assert!(r.accepted, "{:?}", r.error);
}

#[test]
fn indicator_leds() {
    let mut e = engine();
    let block = CircuitBlock::examples().swap_remove(4);
    add(&mut e, block.clone());
    // Pin 2 of the LED is the anode. (3.3 V - 2 V) / 5 mA = 260 Ω, next E24 value 270 Ω.
    let want = [("3V3", "R1.1"), ("N_D1_2", "R1.2 D1.2"), ("GND", "D1.1")];
    assert_topology(&e, &want);
    assert_values(&e, &[("R1", "270")]);
    assert_no_erc_errors(&e);

    // A second one, driven low by a signal, joins the rail and stays clear of the first.
    let CircuitBlock::IndicatorLed(mut q) = block else {
        panic!("the fifth example is the LED");
    };
    q.drive = Some(LedDrive::ActiveLow);
    let nets = [("signal", "LED_N")];
    let r = add_bound(&mut e, CircuitBlock::IndicatorLed(q), &nets);
    assert!(r.accepted, "{:?}", r.error);
    let nets = topology(&e);
    assert_eq!(nets["3V3"], ["R1.1", "R2.1"]);
    assert_eq!(nets["LED_N"], ["D2.1"]);
    assert_no_erc_errors(&e);
}

#[test]
fn crystal_load_capacitors() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(5));
    // 2 * (12 pF - 3 pF) = 18 pF.
    assert_topology(
        &e,
        &[
            ("Y1_XIN", "Y1.1 C1.1"),
            ("Y1_XOUT", "Y1.3 C2.1"),
            ("GND", "Y1.2 C1.2 C2.2"),
        ],
    );
    assert_values(&e, &[("C1", "18p"), ("C2", "18p"), ("Y1", "16MHz")]);
    assert_no_erc_errors(&e);
}

#[test]
fn reset_button_with_debounce() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(6));
    assert_topology(
        &e,
        &[
            ("3V3", "R1.1"),
            ("SW1_OUT", "SW1.1 R1.2 C1.1"),
            ("GND", "SW1.2 C1.2"),
        ],
    );
    assert_values(&e, &[("R1", "10k"), ("C1", "100n")]);
    assert_no_erc_errors(&e);
}

#[test]
fn resistor_divider() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(7));
    let want = [("12V", "R1.1"), ("R1_OUT", "R1.2 R2.1"), ("GND", "R2.2")];
    assert_topology(&e, &want);
    // 10 kΩ * (12 / 3 - 1) = 30 kΩ, nearest E96 value 30.1 kΩ.
    assert_values(&e, &[("R1", "30.1k"), ("R2", "10k")]);
    assert_no_erc_errors(&e);
}

#[test]
fn blocks_pass_the_design_review_rules() {
    for block in CircuitBlock::examples() {
        let kind = block.kind();
        let mut e = engine();
        add(&mut e, block);
        let r = eak_validation::erc::run(e.project());
        let review: Vec<_> = r
            .findings
            .iter()
            .filter(|f| ("ERC-026"..="ERC-032").contains(&f.rule_id.as_str()))
            .map(|f| &f.message)
            .collect();
        assert!(review.is_empty(), "{kind}: {review:?}");
    }
}

/// Messages of one rule after these parts are deleted and the rest is left as drawn.
fn without(e: &Engine, gone: &[&str], rule: &str) -> Vec<String> {
    let mut p = e.project().clone();
    let before = p.schematic.symbols.len();
    let kept = |s: &SymbolInstance| !gone.contains(&s.refdes.as_str());
    p.schematic.symbols.retain(|_, s| kept(s));
    assert_eq!(p.schematic.symbols.len() + gone.len(), before);
    let mut f = eak_validation::erc::run(&p).findings;
    f.retain(|f| f.rule_id == rule);
    f.into_iter().map(|f| f.message).collect()
}

/// LDO (U1, input C1, output C2), STM32 (U2, C3 to C7 at its five supply pins, bulk C8, reset
/// C9) and a sensor (U3, C10) on one 3V3 rail.
#[test]
fn removing_capacitors_from_a_shared_rail_is_reported() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(1));
    let q = McuMinimum {
        mcu: "STM32F103CB_LQFP-48".into(),
        supply_v: 3.3,
        straps: vec![Strap {
            pin: "BOOT0".into(),
            level: StrapLevel::Low,
            ohm: None,
        }],
        unused_pins: Some(UnusedPins::NoConnect),
        ..McuMinimum::default()
    };
    add(&mut e, CircuitBlock::McuMinimum(q));
    // The sensor has a sheet of its own; global power labels join the rails.
    let first = e.project().schematic.sheets.keys().next().cloned();
    let sheet = C::AddSheet {
        name: "Sensor".into(),
    };
    let sheet = run(&mut e, sheet).created.first().cloned();
    assert!(sheet.is_some() && sheet != first);
    let sensor = [("3", "3V3"), ("4", "GND")];
    let capacitor = [("1", "3V3"), ("2", "GND")];
    for (component, value, x, nets) in [
        ("SHT40_DFN-4", None, 80.0, sensor),
        ("C_0603", Some("100n"), 140.0, capacitor),
    ] {
        let place = C::PlaceSymbol {
            sheet_id: sheet.clone(),
            component_id: component.into(),
            position: Point::mm(x, 100.0),
            rotation: Rotation::R0,
            refdes: None,
            value: value.map(String::from),
            mirror: false,
            no_connects: vec![],
        };
        let r = run(&mut e, place);
        assert!(r.accepted, "{:?}", r.error);
        for (pin, net) in nets {
            let label = C::LabelPin {
                symbol_id: r.created[0].clone(),
                pin: pin.into(),
                name: net.into(),
                kind: LabelKind::Power,
                scope: NetScope::Global,
                power_style: None,
            };
            let r = run(&mut e, label);
            assert!(r.accepted, "{:?}", r.error);
        }
    }
    assert_values(&e, &[("C2", "10u"), ("C7", "100n"), ("C8", "10u")]);
    assert_values(&e, &[("C9", "100n"), ("C10", "100n")]);
    for rule in ["ERC-026", "ERC-031"] {
        let state = eak_validation::erc::run(e.project()).state_of(rule);
        assert_eq!(state, eak_validation::CheckState::Pass, "{rule}");
    }

    // The regulator's output capacitor: the bulk capacitor of the STM32 does not replace it.
    let f = without(&e, &["C2"], "ERC-031");
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].contains("U1 output net 3V3"), "{f:?}");
    assert!(f[0].contains("bulk capacitor of U2"), "{f:?}");
    assert!(without(&e, &["C2"], "ERC-026").is_empty());

    // One, three and four of the six 100 nF capacitors.
    let gone = ["C3", "C4", "C5", "C6"];
    for n in [1, 3, 4] {
        let f = without(&e, &gone[..n], "ERC-026");
        assert_eq!(f.len(), 1, "{f:?}");
        let count = format!("6 supply pin(s) share {} local", 6 - n);
        assert!(f[0].contains(&count), "{f:?}");
        assert!(f[0].contains("left for U"), "{f:?}");
        assert!(without(&e, &gone[..n], "ERC-031").is_empty());
    }
    let f = without(&e, &["C10"], "ERC-026");
    assert_eq!(f.len(), 1, "{f:?}");
}

#[test]
fn an_indicator_led_without_its_resistor_is_reported() {
    let rule = "ERC-032";
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(4));
    let mut p = e.project().clone();
    let r = eak_validation::erc::run(&p);
    assert_eq!(r.state_of(rule), eak_validation::CheckState::Pass);
    // A 0 Ω link in place of the resistor limits nothing.
    let mut symbols = p.schematic.symbols.values_mut();
    symbols.find(|s| s.refdes == "R1").unwrap().value = "0".into();
    let mut f = eak_validation::erc::run(&p).findings;
    f.retain(|f| f.rule_id == rule);
    assert_eq!(f.len(), 1, "{f:?}");
    assert!(f[0].message.contains("D1"), "{f:?}");
    // With the resistor deleted the LED hangs open: not a pass either.
    p.schematic.symbols.retain(|_, s| s.refdes != "R1");
    let r = eak_validation::erc::run(&p);
    assert_ne!(r.state_of(rule), eak_validation::CheckState::Pass);
}

#[test]
fn a_block_is_one_undo_step_and_one_group() {
    let mut e = engine();
    let before = e.project().clone();
    add(&mut e, CircuitBlock::examples().swap_remove(6));
    assert_eq!(e.project().schematic.groups.len(), 1);
    let r = e.undo(e.project().revision, &Actor::human());
    assert!(r.accepted, "{:?}", r.error);
    assert_eq!(e.project().schematic, before.schematic);
    assert_eq!(e.project().constraints, before.constraints);
}

#[test]
fn blocks_join_by_rail_and_never_overlap() {
    let mut e = engine();
    for i in [1, 3, 4, 5, 6] {
        add(&mut e, CircuitBlock::examples().swap_remove(i));
    }
    // LDO output, I2C pull-ups, LED and button pull-up share the rail; the regulator drives it.
    let nets = topology(&e);
    for pin in ["U1.5", "C2.1", "R2.1", "R3.1", "R4.1", "R5.1"] {
        assert!(nets["3V3"].iter().any(|x| x == pin), "{pin}: {nets:?}");
    }
    assert_no_erc_errors(&e);
    let report = eak_validation::readability::run(e.project(), None);
    let overlaps: Vec<_> = report
        .report
        .findings
        .iter()
        .filter(|f| f.severity == eak_validation::Severity::Error)
        .collect();
    assert!(overlaps.is_empty(), "{overlaps:?}");
}

#[test]
fn contradictions_with_the_design_are_refused() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(4));
    let revision = e.project().revision;
    let led = |supply_v: f64| {
        CircuitBlock::IndicatorLed(IndicatorLed {
            supply_v,
            forward_v: 2.0,
            current_a: 0.005,
            ..IndicatorLed::default()
        })
    };
    // 3V3 is declared at 3.3 V.
    let r = add_bound(&mut e, led(5.0), &[("vcc", "3V3")]);
    assert!(matches!(r.error, Some(CommandError::Precondition(_))));
    // An automatic net name is not a label to join by.
    let r = add_bound(&mut e, led(5.0), &[("vcc", "N_D1_2")]);
    assert!(matches!(r.error, Some(CommandError::Precondition(_))));
    assert_eq!(e.project().revision, revision);
}

/// Refdes, pin name -> net.
fn net_of(e: &Engine, refdes: &str, pin: &str) -> String {
    let p = e.project();
    let s = p.schematic.symbols.values().find(|s| s.refdes == refdes);
    let s = s.unwrap_or_else(|| panic!("no {refdes}"));
    let def = &p.library[&s.component_id];
    let number = &def
        .symbol
        .pins
        .iter()
        .find(|x| x.name == pin)
        .unwrap()
        .number;
    let want = format!("{refdes}.{number}");
    let hit = topology(e)
        .into_iter()
        .find(|(_, pins)| pins.contains(&want));
    hit.map(|h| h.0).unwrap_or_default()
}

/// The net of a pin written `REFDES.PIN`.
fn net_at(e: &Engine, pin: &str) -> String {
    let hit = topology(e)
        .into_iter()
        .find(|(_, pins)| pins.iter().any(|p| p == pin));
    hit.unwrap_or_else(|| panic!("{pin} is on no net")).0
}

fn part_of(e: &Engine, refdes: &str) -> String {
    let mut all = e.project().schematic.symbols.values();
    all.find(|s| s.refdes == refdes)
        .unwrap()
        .component_id
        .clone()
}

#[test]
fn buck_converter_with_divider_and_an_inductor_above_the_current_limit() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(8));
    assert_topology(
        &e,
        &[
            ("24V", "U1.2 C1.1 C2.1 R3.1"),
            ("5V", "L1.2 C5.1 C6.1 R1.1"),
            ("GND", "U1.1 U1.9 C1.2 C2.2 C4.2 C5.2 C6.2 R2.2"),
            ("U1_SW", "U1.8 C3.2 L1.1"),
            ("U1_BOOT", "U1.7 C3.1"),
            ("U1_VCC", "U1.6 C4.1"),
            ("U1_FB", "U1.5 R1.2 R2.1"),
            ("U1_EN", "U1.3 R3.2"),
        ],
    );
    assert_values(&e, &[("L1", "22u"), ("R1", "40.2k"), ("R2", "10k")]);
    let coil = builtin::get(&part_of(&e, "L1")).unwrap();
    let saturation = coil.ratings.iter().find(|r| r.name == "saturation_current");
    assert!(saturation.unwrap().value >= 5.05, "{}", coil.id);
    assert_no_erc_errors(&e);
}

#[test]
fn buck_converter_refuses_what_it_cannot_judge() {
    let q = |converter: &str, vin_v: f64, vout_v: f64| {
        CircuitBlock::BuckConverter(BuckConverter {
            converter: converter.into(),
            vin_v,
            vout_v,
            iout_a: 1.0,
            ..Default::default()
        })
    };
    for (block, want) in [
        (q("TPS563200_SOT-23-6", 24.0, 5.0), "input_voltage_max"),
        (q("AP63203_TSOT-26", 24.0, 5.0), "its output is 3.3 V"),
        (q("TPS563200_SOT-23-6", 5.0, 5.0), "above output voltage"),
        // Needs parts the block does not draw.
        (q("TPS54560B_HSOIC-8", 24.0, 5.0), "switching_frequency_hz"),
    ] {
        let r = add_bound(&mut engine(), block, &[]);
        assert!(format!("{:?}", r.error).contains(want), "{want}: {r:?}");
    }
    // A fixed version has no divider: FB sits on the output.
    let mut e = engine();
    add(&mut e, q("AP63203_TSOT-26", 24.0, 3.3));
    assert_eq!(net_of(&e, "U1", "FB"), "3V3");
}

#[test]
fn input_protection_puts_the_body_diode_towards_the_load() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(9));
    assert_eq!(net_of(&e, "Q1", "D"), "Q1_FUSED");
    assert_eq!(net_of(&e, "Q1", "S"), "24V");
    assert_eq!(net_of(&e, "D1", "K"), "Q1_FUSED");
    assert_eq!(net_of(&e, "D1", "A"), "GND");
    assert_eq!(net_of(&e, "D2", "K"), "24V");
    assert_eq!(net_of(&e, "D2", "A"), "Q1_GATE");
    assert_values(&e, &[("F1", "4A")]);
    assert_no_erc_errors(&e);
}

#[test]
fn half_bridge_boots_from_the_phase_and_drives_both_gates() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(10));
    for (part, pin, net) in [
        ("Q1", "D", "24V"),
        ("Q1", "S", "U1_PHASE"),
        ("Q2", "D", "U1_PHASE"),
        ("Q2", "S", "GND"),
        ("Q1", "G", "U1_GH"),
        ("Q2", "G", "U1_GL"),
        ("U1", "HS", "U1_PHASE"),
        ("D1", "A", "12V"),
        ("D1", "K", "U1_BOOT"),
    ] {
        assert_eq!(net_of(&e, part, pin), net, "{part}.{pin}");
    }
    // The current asked for is declared, so that the copper can be sized (ERC-033).
    let amps = &e.project().constraints.net_currents_a;
    assert_eq!(amps.get("24V"), Some(&15.0));
    assert_eq!(amps.get("U1_PHASE"), Some(&15.0));
    assert_eq!(amps.get("12V"), None);
    assert_no_erc_errors(&e);
}

#[test]
fn current_sense_keeps_the_sense_lines_apart_from_the_current() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(11));
    assert_values(&e, &[("R1", "10m")]);
    assert_eq!(part_of(&e, "R1"), "R_Shunt_2512_4T");
    assert_eq!(net_of(&e, "U1", "IN+"), net_of(&e, "R1", "S1"));
    assert_eq!(net_of(&e, "U1", "IN-"), net_of(&e, "R1", "S2"));
    assert_ne!(net_of(&e, "R1", "I1"), net_of(&e, "R1", "S1"));
    assert_no_erc_errors(&e);
}

#[test]
fn low_side_switch_is_off_when_undriven_and_clamps_the_coil() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(12));
    for (part, pin, net) in [
        ("Q1", "D", "Q1_LOAD"),
        ("Q1", "S", "GND"),
        ("Q1", "G", "Q1_GATE"),
        ("D1", "K", "24V"),
        ("D1", "A", "Q1_LOAD"),
    ] {
        assert_eq!(net_of(&e, part, pin), net, "{part}.{pin}");
    }
    assert_eq!(net_at(&e, "R2.1"), "Q1_GATE");
    assert_eq!(net_at(&e, "R2.2"), "GND");
    assert_no_erc_errors(&e);
}

#[test]
fn opto_input_limits_the_led_current_and_keeps_the_sides_apart() {
    let mut e = engine();
    add(&mut e, CircuitBlock::examples().swap_remove(13));
    // (24 V - 1.2 V) / 5 mA = 4.56 kΩ, 4.7 kΩ in E24: 111 mW in a 250 mW size.
    assert_values(&e, &[("R1", "4.7k"), ("R2", "10k")]);
    assert_eq!(part_of(&e, "R1"), "R_1206");
    assert_eq!(net_of(&e, "D1", "K"), net_of(&e, "U1", "A"));
    assert_eq!(net_of(&e, "D1", "A"), net_of(&e, "U1", "K"));
    assert_ne!(net_of(&e, "U1", "K"), net_of(&e, "U1", "E"));
    assert_no_erc_errors(&e);
    // Too little LED current for the pull-up is refused.
    let weak = CircuitBlock::OptoInput(OptoInput {
        input_v: 24.0,
        supply_v: 3.3,
        current_a: Some(0.0005),
        ..OptoInput::default()
    });
    let r = add_bound(&mut engine(), weak, &[]);
    assert!(format!("{:?}", r.error).contains("may not pull"), "{r:?}");
}

#[test]
fn rs485_port_listens_until_told_and_ends_the_line() {
    let mut e = engine();
    let block = CircuitBlock::Rs485Port(Rs485Port {
        supply_v: 3.3,
        bias: Some(true),
        ..Rs485Port::default()
    });
    add(&mut e, block);
    assert_eq!(net_of(&e, "U1", "DE"), net_of(&e, "U1", "nRE"));
    // Pull-down of the direction, receiver pull-up, termination, then the two bias resistors.
    assert_values(
        &e,
        &[
            ("R1", "10k"),
            ("R2", "10k"),
            ("R3", "120"),
            ("R4", "430"),
            ("R5", "430"),
        ],
    );
    assert_eq!(net_at(&e, "R1.2"), "GND");
    assert_eq!(net_at(&e, "R4.2"), net_of(&e, "U1", "A"));
    assert_eq!(net_at(&e, "R5.1"), net_of(&e, "U1", "B"));
    assert_no_erc_errors(&e);
}
