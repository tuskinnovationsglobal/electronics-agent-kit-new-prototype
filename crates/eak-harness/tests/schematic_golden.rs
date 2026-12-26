//! Whole schematics as a weak agent leaves them: circuit blocks and parts dropped anywhere, a
//! label on every pin, then `LayoutSchematic` with its defaults (ADR-0112). The drawing that comes
//! out is compared with the one in `tests/golden`, so every change of the engine that a reader of
//! the schematic would see is in the diff of a pull request.
//!
//! `EAK_SCHEMATIC_RENDERS=<folder>` writes the drawings there as PNG and SVG. CI uploads that
//! folder as `schematic-renders`; to accept a change, look at the PNG files and copy the SVG files
//! to `tests/golden`.

use eak_core::*;
use eak_engineering::netlist;
use eak_engineering::schematic_draw as draw;
use eak_manufacturing::{picture, schematic_doc};
use eak_runtime::command::Command as C;
use eak_runtime::engine::*;
use eak_validation::readability;
use eak_validation::report::Severity;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;

struct Agent {
    e: Engine,
    sheet: Id,
    placed: usize,
}

impl Agent {
    fn new(name: &str) -> Agent {
        let e = Engine::in_memory(Project::new(name));
        let sheet = e.project().first_sheet_id().unwrap().clone();
        let mut a = Agent {
            e,
            sheet,
            placed: 0,
        };
        a.size(1200, 840);
        a
    }

    /// Parts are dropped on a large sheet, clear of each other: pins that touch are connected.
    fn size(&mut self, width: Nm, height: Nm) {
        self.run(C::SetSheetSize {
            sheet_id: self.sheet.clone(),
            width: width * 1_000_000,
            height: height * 1_000_000,
        });
    }

    fn run(&mut self, command: C) -> CommandResponse {
        let r = self.e.execute(CommandRequest {
            expected_revision: self.e.project().revision,
            actor: Actor::human(),
            command,
            approval: None,
        });
        assert!(r.accepted, "{:?}", r.error);
        r
    }

    fn sheet(&mut self, name: &str) {
        let made = self.run(C::AddSheet { name: name.into() });
        self.sheet = made.created[0].clone();
        self.placed = 0;
        self.size(1200, 840);
    }

    fn block(&mut self, block: Value, nets: &[(&str, &str)]) {
        self.run(C::AddCircuitBlock {
            sheet_id: Some(self.sheet.clone()),
            block: serde_json::from_value(block).unwrap(),
            net_bindings: nets
                .iter()
                .map(|(p, n)| ((*p).into(), (*n).into()))
                .collect(),
            position: None,
            passive_size: None,
        });
    }

    /// Drop a part anywhere and put a label on each pin; `!` marks a pin as not connected.
    fn part(&mut self, refdes: &str, component: &str, value: &str, pins: &[(&str, &str)]) {
        let (column, row) = ((self.placed % 24) as f64, (self.placed / 24) as f64);
        self.placed += 1;
        let made = self.run(C::PlaceSymbol {
            sheet_id: Some(self.sheet.clone()),
            component_id: component.into(),
            position: Point::mm(30.48 + 45.72 * column, 330.2 - 50.8 * row),
            rotation: Rotation::R0,
            refdes: Some(refdes.into()),
            value: (!value.is_empty()).then(|| value.into()),
            mirror: false,
            no_connects: vec![],
        });
        let symbol_id = made.created[0].clone();
        for (pin, net) in pins {
            let (symbol_id, pin) = (symbol_id.clone(), pin.to_string());
            if *net == "!" {
                self.run(C::SetNoConnect { symbol_id, pin });
                continue;
            }
            let supply = [
                "GND", "3V3", "5V", "VIN", "VBUS", "24V", "BAT+", "PACK+", "PACK-",
            ];
            let supply = supply.contains(net);
            self.run(C::LabelPin {
                symbol_id,
                pin,
                name: net.to_string(),
                kind: if supply {
                    LabelKind::Power
                } else {
                    LabelKind::Net
                },
                scope: NetScope::Global,
                power_style: None,
            });
        }
    }

    fn two(&mut self, refdes: &str, component: &str, value: &str, a: &str, b: &str) {
        self.part(refdes, component, value, &[("1", a), ("2", b)]);
    }
}

/// The net of every pin.
fn nets(p: &Project) -> BTreeMap<(Id, String), String> {
    netlist::build(p).pin_net.into_iter().collect()
}

/// Lay out every sheet, then check and compare the drawing.
fn drawn_as_expected(name: &str, mut a: Agent) {
    let before = nets(a.e.project());
    let sheets: Vec<Id> = {
        let all = a.e.project().sheets_in_order();
        all.iter().map(|s| s.id.clone()).collect()
    };
    for sheet_id in sheets {
        a.sheet = sheet_id.clone();
        a.size(297, 210);
        let r = a.run(C::LayoutSchematic {
            sheet_id: Some(sheet_id),
            keep: vec![],
            only: None,
        });
        for w in &r.warnings {
            println!("{name}: {w}");
        }
    }
    let p = a.e.project().clone();
    assert_eq!(before, nets(&p), "the netlist changed");

    let tb = schematic_doc::TitleBlock {
        project: name.into(),
        revision: 1,
        date: "2026-12-26".into(),
        status: "DRAFT - NOT FOR FABRICATION".into(),
        input_sha256: "0".repeat(64),
    };
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let out = std::env::var_os("EAK_SCHEMATIC_RENDERS").map(std::path::PathBuf::from);
    let mut changed = vec![];
    for page in schematic_doc::pages(&p, &tb) {
        let stem = format!("{name}-{}", page.number);
        let svg = without_ids(&schematic_doc::svg(&page, name));
        if let Some(out) = &out {
            std::fs::create_dir_all(out).unwrap();
            let png = picture::png(&picture::of_page(&page), 2400).unwrap();
            std::fs::write(out.join(format!("{stem}.png")), png.bytes).unwrap();
            std::fs::write(out.join(format!("{stem}.svg")), &svg).unwrap();
        }
        let old = std::fs::read_to_string(golden.join(format!("{stem}.svg")));
        if old.map(|t| t.replace("\r\n", "\n")).ok().as_ref() != Some(&svg) {
            changed.push(stem);
        }
    }

    let r = readability::run(&p, None);
    println!("{name}: score {:?}, neat {}", r.score, r.neat);
    let found = r.report.findings.iter();
    let bad: Vec<String> = found
        .filter(|f| f.severity != Severity::Info)
        .map(|f| format!("{} {}", f.rule_id, f.message))
        .collect();
    assert!(bad.is_empty(), "{name}: {bad:#?}");
    assert!(
        changed.is_empty(),
        "the drawing of {changed:?} differs from tests/golden: look at the PNG files of the CI artifact `schematic-renders` and, if they are right, copy its SVG files there"
    );
}

/// The SVG without object ids, which are random, its elements in the order of their text.
fn without_ids(svg: &str) -> String {
    let (mut elements, mut head, mut tail) = (vec![], vec![], vec![]);
    let mut inside = false;
    for line in svg.lines() {
        if line.starts_with("<g ") {
            inside = true;
            head.push(line.to_string());
        } else if line.contains(" class=\"") {
            let mut text = line.to_string();
            if let Some(i) = text.find(" data-id=\"") {
                let end = text[i + 10..].find('"').map_or(text.len(), |n| i + 11 + n);
                text.replace_range(i..end, "");
            }
            elements.push(text);
        } else if inside {
            tail.push(line.to_string());
        } else {
            head.push(line.to_string());
        }
    }
    elements.sort();
    head.extend(elements);
    head.extend(tail);
    head.join("\n") + "\n"
}

fn usb_mcu_board() -> Agent {
    let mut a = Agent::new("usb-mcu-board");
    a.block(json!({"kind": "usb_c_sink"}), &[]);
    a.block(
        json!({"kind": "ldo_regulator", "regulator": "AP2112K-3.3_SOT-23-5", "vin_v": 5.0,
            "vout_v": 3.3, "iout_a": 0.2}),
        &[("vin", "VBUS")],
    );
    a.block(
        json!({"kind": "mcu_minimum", "mcu": "STM32F103CB_LQFP-48", "supply_v": 3.3,
            "header": ["VDD", "GND", "PA13/SWDIO", "PA14/SWCLK", "RESET"],
            "straps": [{"pin": "BOOT0", "level": "low"}],
            "pin_nets": {"PB6": "SCL", "PB7": "SDA", "PA11/USB_DM": "USB_DM",
                "PA12/USB_DP": "USB_DP", "PD0/OSC_IN": "OSC_IN", "PD1/OSC_OUT": "OSC_OUT",
                "PC13": "LED", "PA2": "UART_TX", "PA3": "UART_RX", "PA0": "BTN"},
            "unused_pins": "no_connect"}),
        &[],
    );
    a.block(
        json!({"kind": "crystal", "frequency_hz": 8e6, "load_capacitance_f": 1.2e-11}),
        &[("xin", "OSC_IN"), ("xout", "OSC_OUT")],
    );
    a.block(
        json!({"kind": "i2c_pullups", "supply_v": 3.3, "speed": "fast",
            "bus_capacitance_f": 1e-10}),
        &[],
    );
    a.block(
        json!({"kind": "indicator_led", "supply_v": 3.3, "forward_v": 2.0, "current_a": 0.005}),
        &[("signal", "LED")],
    );
    a.block(
        json!({"kind": "reset_button", "supply_v": 3.3}),
        &[("out", "BTN")],
    );
    a.part(
        "U20",
        "SHT40_DFN-4",
        "",
        &[("1", "SDA"), ("2", "SCL"), ("3", "3V3"), ("4", "GND")],
    );
    a.two("C20", "C_0603", "100n", "3V3", "GND");
    a.part(
        "U21",
        "AT24C256C_SOIC-8",
        "",
        &[
            ("1", "GND"),
            ("2", "GND"),
            ("3", "GND"),
            ("4", "GND"),
            ("5", "SDA"),
            ("6", "SCL"),
            ("7", "GND"),
            ("8", "3V3"),
        ],
    );
    a.two("C21", "C_0603", "100n", "3V3", "GND");
    a.part(
        "J20",
        "CONN_1x04_P2.54",
        "",
        &[
            ("1", "3V3"),
            ("2", "GND"),
            ("3", "UART_TX"),
            ("4", "UART_RX"),
        ],
    );
    a
}

fn buck_parts(a: &mut Agent) {
    a.two("J1", "TERM_1x02_P5.08", "", "VIN_RAW", "GND");
    a.two("D1", "SMAJ24A_SMA", "", "VIN_RAW", "GND");
    a.two("FB1", "FB_0805", "", "VIN_RAW", "VIN");
    a.part(
        "U1",
        "LMR33630_HSOIC-8",
        "",
        &[
            ("1", "GND"),
            ("2", "VIN"),
            ("3", "EN"),
            ("4", "PG"),
            ("5", "FB"),
            ("6", "VCC"),
            ("7", "BOOT"),
            ("8", "SW"),
            ("9", "GND"),
        ],
    );
    for c in ["C1", "C2", "C3"] {
        a.two(c, "C_1210", "10u", "VIN", "GND");
    }
    a.two("C4", "C_0603", "100n", "VIN", "GND");
    a.two("C5", "C_0603", "1u", "VCC", "GND");
    a.two("C6", "C_0603", "100n", "BOOT", "SW");
    a.two("L1", "L_SRP1038A", "6.8u", "SW", "5V");
    for c in ["C7", "C8", "C9"] {
        a.two(c, "C_1210", "22u", "5V", "GND");
    }
    a.two("R1", "R_0603", "100k", "5V", "FB");
    a.two("R2", "R_0603", "24.9k", "FB", "GND");
    a.two("R3", "R_0603", "100k", "VIN", "EN");
    a.two("R4", "R_0603", "33k", "EN", "GND");
    a.two("R5", "R_0603", "10k", "5V", "PG");
    a.two("R6", "R_0603", "1k", "5V", "LEDA");
    a.two("D2", "LED_0603", "Green", "GND", "LEDA");
}

fn buck_converter() -> Agent {
    let mut a = Agent::new("buck-converter");
    buck_parts(&mut a);
    a.two("J2", "TERM_1x02_P5.08", "", "5V", "GND");
    a
}

fn two_sheets() -> Agent {
    let mut a = Agent::new("two-sheets");
    buck_parts(&mut a);
    a.block(
        json!({"kind": "ldo_regulator", "regulator": "LD1117S33_SOT-223", "vin_v": 5.0,
            "vin_min_v": 4.75, "vout_v": 3.3, "iout_a": 0.4}),
        &[("vin", "5V"), ("vout", "3V3")],
    );
    a.sheet("Control");
    a.block(
        json!({"kind": "mcu_minimum", "mcu": "ESP32-C3-MINI-1", "supply_v": 3.3,
            "header": ["VDD", "GND", "TXD0", "RXD0", "RESET", "IO9"],
            "straps": [{"pin": "IO2", "level": "high"}, {"pin": "IO8", "level": "high"},
                {"pin": "IO9", "level": "high"}],
            "pin_nets": {"IO4": "SDA", "IO5": "SCL", "IO6": "GATE1", "IO7": "GATE2",
                "IO0": "VSENSE"},
            "unused_pins": "no_connect"}),
        &[],
    );
    a.block(
        json!({"kind": "i2c_pullups", "supply_v": 3.3, "speed": "fast",
            "bus_capacitance_f": 1e-10}),
        &[],
    );
    a.block(
        json!({"kind": "resistor_divider", "vin_v": 5.0, "vout_v": 1.65}),
        &[("vin", "5V"), ("out", "VSENSE")],
    );
    a.part(
        "U30",
        "SHT40_DFN-4",
        "",
        &[("1", "SDA"), ("2", "SCL"), ("3", "3V3"), ("4", "GND")],
    );
    a.two("C30", "C_0603", "100n", "3V3", "GND");
    for (n, gate) in [(1, "GATE1"), (2, "GATE2")] {
        let (load, pulled) = (format!("LOAD{n}"), format!("G{n}"));
        a.part(
            &format!("Q{n}"),
            "AO3400A_SOT-23",
            "",
            &[("1", &pulled), ("2", "GND"), ("3", &load)],
        );
        a.two(&format!("R3{n}"), "R_0603", "100R", gate, &pulled);
        a.two(&format!("R4{n}"), "R_0603", "100k", &pulled, "GND");
        a.two(&format!("D3{n}"), "SS14_SMA", "", "5V", &load);
        a.two(&format!("J3{n}"), "TERM_1x02_P5.08", "", "5V", &load);
    }
    a
}

/// Three supplies from one input: every converter with its own parts, the input ones at the input.
fn three_bucks() -> Agent {
    let mut a = Agent::new("three-bucks");
    a.two("J1", "TERM_1x02_P5.08", "", "12V", "GND");
    a.two("D1", "SMAJ24A_SMA", "", "12V", "GND");
    for (n, out) in [(1, "5V"), (2, "3V3"), (3, "1V8")] {
        let net = |s: &str| format!("{s}_{out}");
        let (en, fb, vcc, boot, sw) = (net("EN"), net("FB"), net("VCC"), net("BOOT"), net("SW"));
        a.part(
            &format!("U{n}"),
            "LMR33630_HSOIC-8",
            "",
            &[
                ("1", "GND"),
                ("2", "12V"),
                ("3", &en),
                ("5", &fb),
                ("6", &vcc),
                ("7", &boot),
                ("8", &sw),
                ("9", "GND"),
            ],
        );
        a.two(&format!("C{n}1"), "C_1210", "10u", "12V", "GND");
        a.two(&format!("C{n}2"), "C_0603", "100n", "12V", "GND");
        a.two(&format!("C{n}3"), "C_0603", "1u", &vcc, "GND");
        a.two(&format!("C{n}4"), "C_0603", "100n", &boot, &sw);
        a.two(&format!("L{n}"), "L_SRP1038A", "6.8u", &sw, out);
        a.two(&format!("C{n}5"), "C_1210", "22u", out, "GND");
        a.two(&format!("C{n}6"), "C_1210", "22u", out, "GND");
        a.two(&format!("R{n}1"), "R_0603", "100k", out, &fb);
        a.two(&format!("R{n}2"), "R_0603", "24.9k", &fb, "GND");
        a.two(&format!("R{n}3"), "R_0603", "100k", "12V", &en);
        a.two(&format!("C{n}7"), "C_0603", "10n", &en, "GND");
    }
    a
}

/// The switched low side of a battery pack: every part carries the current.
fn power_path() -> Agent {
    let mut a = Agent::new("power-path");
    a.two("J1", "TERM_1x02_P5.08", "", "BAT+", "GND");
    a.two("FB1", "FB_0805", "", "BAT+", "PACK+");
    for (n, gate) in [(1, "DSG"), (2, "DSG"), (3, "CHG"), (4, "CHG")] {
        let pulled = format!("G{n}");
        let source = if n < 3 { "SHUNT" } else { "PACK-" };
        a.part(
            &format!("Q{n}"),
            "AO3400A_SOT-23",
            "",
            &[("1", &pulled), ("2", source), ("3", "FET_MID")],
        );
        a.two(&format!("R{n}"), "R_0603", "10", gate, &pulled);
    }
    a.two("R5", "R_0603", "5m", "GND", "SHUNT");
    a.two("R6", "R_0603", "1M", "DSG", "SHUNT");
    a.two("R7", "R_0603", "1M", "CHG", "PACK-");
    a.two("C1", "C_0603", "100n", "PACK+", "PACK-");
    a.two("D1", "SMAJ24A_SMA", "", "PACK+", "PACK-");
    a.two("J2", "TERM_1x02_P5.08", "", "PACK+", "PACK-");
    a
}

/// Everything on one sheet, too much for it.
fn crowded() -> Agent {
    let mut a = Agent::new("crowded");
    buck_parts(&mut a);
    a.block(
        json!({"kind": "ldo_regulator", "regulator": "LD1117S33_SOT-223", "vin_v": 5.0,
            "vin_min_v": 4.75, "vout_v": 3.3, "iout_a": 0.4}),
        &[("vin", "5V"), ("vout", "3V3")],
    );
    for n in 0..8 {
        let bus = |pin: &str| format!("{pin}{n}");
        let (sda, scl) = (bus("SDA"), bus("SCL"));
        a.part(
            &format!("U{}", 20 + n),
            "AT24C256C_SOIC-8",
            "",
            &[
                ("1", "GND"),
                ("2", "GND"),
                ("3", "GND"),
                ("4", "GND"),
                ("5", &sda),
                ("6", &scl),
                ("7", "GND"),
                ("8", "3V3"),
            ],
        );
        a.two(&format!("C{}", 20 + n), "C_0603", "100n", "3V3", "GND");
        a.two(&format!("R{}", 20 + n), "R_0603", "4.7k", "3V3", &sda);
        a.two(&format!("R{}", 40 + n), "R_0603", "4.7k", "3V3", &scl);
        a.part(
            &format!("J{}", 20 + n),
            "CONN_1x04_P2.54",
            "",
            &[("1", "3V3"), ("2", "GND"), ("3", &sda), ("4", &scl)],
        );
    }
    a
}

#[test]
fn a_usb_mcu_board() {
    drawn_as_expected("usb-mcu-board", usb_mcu_board());
}

#[test]
fn a_buck_converter() {
    drawn_as_expected("buck-converter", buck_converter());
}

#[test]
fn a_design_on_two_sheets() {
    drawn_as_expected("two-sheets", two_sheets());
}

#[test]
fn a_power_path() {
    let mut a = power_path();
    a.size(297, 210);
    a.run(C::LayoutSchematic {
        sheet_id: None,
        keep: vec![],
        only: None,
    });
    let p = a.e.project();
    // One function: no fuse, terminal or transistor is an island of its own.
    let titles = p.schematic.graphics.keys();
    assert_eq!(titles.filter(|id| id.starts_with("frt_")).count(), 1);
    // A wire, not two labels, joins the transistors.
    let mid = p.schematic.labels.values().filter(|l| l.name == "FET_MID");
    assert!(mid.count() <= 1);
    drawn_as_expected("power-path", power_path());
}

#[test]
fn a_crowded_sheet() {
    drawn_as_expected("crowded", crowded());
}

/// The parts of a function are inside its frame, and nothing else is.
#[test]
fn every_part_stands_in_the_frame_of_its_function() {
    let mut a = usb_mcu_board();
    a.size(297, 210);
    a.run(C::LayoutSchematic {
        sheet_id: None,
        keep: vec![],
        only: None,
    });
    let p = a.e.project().clone();
    let frames: Vec<draw::Bounds> = draw::draw_sheet(&p, None)
        .iter()
        .filter(|d| d.role == draw::Role::Drawing)
        .map(|d| d.shape.bounds())
        .collect();
    assert!(frames.len() > 5, "{} frames", frames.len());
    for s in p.schematic.symbols.values() {
        let body = draw::symbol_body(&p.library[&s.component_id].symbol, s);
        let holds = frames.iter().filter(|f| body.inside(f)).count();
        assert_eq!(holds, 1, "{} is in {holds} frames", s.refdes);
    }
    // Laying it out again, by either command, finds nothing to do.
    for command in [
        C::LayoutSchematic {
            sheet_id: None,
            keep: vec![],
            only: None,
        },
        C::TidySheet { sheet_id: None },
    ] {
        let r = a.e.execute(CommandRequest {
            expected_revision: a.e.project().revision,
            actor: Actor::human(),
            command,
            approval: None,
        });
        assert!(!r.accepted, "the second layout changed the sheet");
    }
    assert_eq!(a.e.project().schematic, p.schematic);
}

#[test]
fn three_converters_from_one_input() {
    drawn_as_expected("three-bucks", three_bucks());
}

/// The power and interface blocks with their example values, all on one sheet.
#[test]
fn the_power_and_interface_blocks() {
    let mut a = Agent::new("power-blocks");
    let kinds = [
        "input_protection",
        "buck_converter",
        "half_bridge",
        "current_sense",
        "low_side_switch",
        "opto_input",
        "rs485_port",
    ];
    let mut drawn = 0;
    for block in eak_engineering::circuit_blocks::CircuitBlock::examples() {
        let block = serde_json::to_value(&block).unwrap();
        if kinds.iter().any(|k| block["kind"] == *k) {
            a.block(block, &[]);
            drawn += 1;
        }
    }
    assert_eq!(drawn, kinds.len());
    drawn_as_expected("power-blocks", a);
}
