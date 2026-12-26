//! A multi-unit symbol from a KiCad library can be placed and wired like any other: every pin is
//! reached from outside the drawing.

use eak_core::kicad_import::{import_footprint, import_symbol_lib};
use eak_core::sexpr::Limits;
use eak_core::{builtin, pinmap, Point, Project};
use eak_engineering::netlist;
use eak_runtime::command::Command as C;
use eak_runtime::{Actor, CommandRequest, Engine};
use eak_validation::readability;
use std::fmt::Write;

/// A made-up part of `gates` two-input gates and a supply unit, on a two-row footprint.
fn part(gates: usize) -> eak_core::ComponentDef {
    let mut units = String::new();
    for g in 0..gates {
        let (n, k) = (g + 1, 3 * g);
        let _ = write!(
            units,
            r#"(symbol "GATES_{n}_1" (rectangle (start -5.08 5.08) (end 5.08 -5.08))
              (pin input line (at -7.62 2.54 0) (length 2.54) (name "A{n}") (number "{}"))
              (pin input line (at -7.62 -2.54 0) (length 2.54) (name "B{n}") (number "{}"))
              (pin output line (at 7.62 0 180) (length 2.54) (name "Y{n}") (number "{}")))"#,
            k + 1,
            k + 2,
            k + 3
        );
    }
    let (n, k) = (gates + 1, 3 * gates);
    let _ = write!(
        units,
        r#"(symbol "GATES_{n}_1" (rectangle (start -2.54 5.08) (end 2.54 -5.08))
          (pin power_in line (at 0 7.62 270) (length 2.54) (name "VCC") (number "{}"))
          (pin power_in line (at 0 -7.62 90) (length 2.54) (name "GND") (number "{}")))"#,
        k + 1,
        k + 2
    );
    let library = format!(
        r#"(kicad_symbol_lib (symbol "GATES" (property "Reference" "U" (at 0 0 0)) {units}))"#
    );
    let mut pads = String::new();
    for n in 1..=k + 2 {
        let (x, y) = (if n % 2 == 1 { -3 } else { 3 }, (n - 1) / 2 * 2);
        let _ = write!(
            pads,
            r#"(pad "{n}" smd rect (at {x} {y}) (size 1.5 1) (layers "F.Cu" "F.Mask"))"#
        );
    }
    let footprint = format!(r#"(footprint "ROWS" (layer "F.Cu") {pads})"#);
    let symbol = import_symbol_lib(&library, Limits::default()).unwrap();
    let footprint = import_footprint(&footprint, Limits::default()).unwrap();
    let mut def = builtin::get("R_0603").unwrap();
    def.id = "GATES".into();
    def.name = "GATES".into();
    def.category = "Logic".into();
    def.refdes_prefix = "U".into();
    def.ratings.clear();
    def.symbol = symbol.symbols[0].def.clone();
    def.footprint = footprint.footprint.unwrap().def;
    def.pin_map = pinmap::suggest_by_number(&def.symbol, &def.footprint);
    def
}

fn run(e: &mut Engine, command: C) -> Vec<String> {
    let r = e.execute(CommandRequest {
        expected_revision: e.project().revision,
        actor: Actor::human(),
        command,
        approval: None,
    });
    assert!(r.accepted, "{:?}", r.error);
    r.created
}

#[test]
fn every_pin_of_a_multi_unit_symbol_can_be_wired() {
    let mut e = Engine::in_memory(Project::new("units"));
    let def = part(4);
    let numbers: Vec<String> = def.symbol.pins.iter().map(|p| p.number.clone()).collect();
    assert_eq!(numbers.len(), 14);
    let definition = Box::new(def);
    run(&mut e, C::UpsertComponentDefinition { definition });
    let place = serde_json::json!({"type": "PlaceSymbol", "component_id": "GATES",
        "position": Point::new(127_000_000, 101_600_000)});
    let symbol = run(&mut e, serde_json::from_value(place).unwrap())[0].clone();
    // The output of each gate to an input of the next, as a chain across the units.
    let wire = |a: &str, b: &str| {
        let c = serde_json::json!({"type": "ConnectPins", "a_symbol": symbol, "a_pin": a,
            "b_symbol": symbol, "b_pin": b});
        serde_json::from_value::<C>(c).unwrap()
    };
    run(&mut e, wire("3", "4"));
    for n in numbers.iter().filter(|n| !["3", "4"].contains(&n.as_str())) {
        let c = serde_json::json!({"type": "LabelPin", "symbol_id": symbol, "pin": n,
            "name": format!("NET{n}"), "kind": "net"});
        run(&mut e, serde_json::from_value(c).unwrap());
    }
    let nets = netlist::build(e.project()).nets;
    assert_eq!(nets.values().filter(|n| !n.pins.is_empty()).count(), 13);
    let found = readability::run(e.project(), None).report.findings;
    let bad: Vec<_> = found
        .iter()
        .filter(|f| ["SCH-003", "SCH-004", "SCH-016"].contains(&f.rule_id.as_str()))
        .collect();
    assert!(bad.is_empty(), "{bad:?}");
}
