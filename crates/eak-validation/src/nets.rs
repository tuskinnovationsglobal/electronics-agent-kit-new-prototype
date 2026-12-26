//! What a schematic review looks for net by net (ADR-0103): whether a supply really comes from
//! somewhere (ERC-003), names that reach a single pin (ERC-034), and a microcontroller that nobody
//! can program (ERC-035).

use crate::erc::is_ground_net;
use crate::report::{finding, rule, Finding, RuleInfo, Severity::*};
use eak_core::{ComponentDef, PinType, Project};
use eak_engineering::calc::parse_value;
use eak_engineering::netlist::{Net, Netlist};
use std::collections::BTreeSet;

/// A series resistor up to this (ohm) passes a supply; above it, it is a pull-up or a divider.
const SUPPLY_RESISTOR_OHM: f64 = 10.0;

pub(crate) fn rules() -> Vec<RuleInfo> {
    vec![
        rule(
            "ERC-034",
            "Name that reaches one pin",
            "a named net has at least two pins, or a no-connect marker on its only pin",
            "EAK (ADR-0103)",
        ),
        rule(
            "ERC-035",
            "Programming access",
            "each microcontroller has a debug, programming, UART or USB pin on a connector or a test point, directly or through one series part or interface chip",
            "EAK (ADR-0103)",
        ),
    ]
}

fn part<'a>(p: &'a Project, symbol_id: &str) -> Option<&'a ComponentDef> {
    let s = p.schematic.symbols.get(symbol_id)?;
    p.library.get(&s.component_id)
}

fn is(def: &ComponentDef, words: &[&str]) -> bool {
    let text = format!("{} {}", def.category, def.name).to_ascii_lowercase();
    words.iter().any(|w| text.contains(w))
}

/// Where a supply can enter a schematic.
fn is_entry(def: &ComponentDef) -> bool {
    is(def, &["connector", "terminal", "battery", "test point", "header", "solar"])
}

/// Whether a series part hands a supply on from one of its nets to another.
fn passes_supply(p: &Project, symbol_id: &str, def: &ComponentDef) -> bool {
    if def.category == "Resistor" {
        let value = p.schematic.symbols.get(symbol_id).map(|s| s.value.as_str());
        return value
            .and_then(parse_value)
            .is_some_and(|ohm| ohm <= SUPPLY_RESISTOR_OHM);
    }
    let through = [
        "inductor", "ferrite", "diode", "transistor", "mosfet", "fuse", "switch", "relay",
        "jumper", "transformer", "shunt",
    ];
    is(def, &through)
}

/// Whether something feeds `net`: a power output, a connector or battery, or a series part (diode,
/// inductor, fuse, transistor, small resistor) from another net that is fed. A power port only
/// names the net.
pub(crate) fn driven(p: &Project, nl: &Netlist, net: &Net) -> bool {
    let mut seen: BTreeSet<&str> = BTreeSet::from([net.name.as_str()]);
    let mut open = vec![net];
    while let Some(n) = open.pop() {
        for pin in &n.pins {
            if pin.electrical_type == PinType::PowerOut {
                return true;
            }
            let Some(def) = part(p, &pin.symbol_id) else {
                continue;
            };
            // Imported regulators often have untyped output pins.
            let untyped = pin.electrical_type == PinType::Passive && def.category == "Power";
            if untyped || is_entry(def) {
                return true;
            }
            if !passes_supply(p, &pin.symbol_id, def) {
                continue;
            }
            for other in &def.symbol.pins {
                let key = (pin.symbol_id.clone(), other.number.clone());
                let next = nl.pin_net.get(&key).and_then(|name| nl.nets.get(name));
                let Some(next) = next.filter(|x| !is_ground_net(&x.name)) else {
                    continue;
                };
                if seen.insert(next.name.as_str()) {
                    open.push(next);
                }
            }
        }
    }
    false
}

/// ERC-034.
pub(crate) fn lone_names(
    p: &Project,
    nl: &Netlist,
    no_connect: &BTreeSet<(String, String)>,
    f: &mut Vec<Finding>,
) {
    let on_bus: BTreeSet<&str> = nl
        .buses
        .values()
        .filter_map(|b| b.members.as_ref())
        .flatten()
        .map(String::as_str)
        .collect();
    let mut names: Vec<&Net> = nl.nets.values().collect();
    names.retain(|n| !n.label_ids.is_empty() && !on_bus.contains(n.name.as_str()));
    for net in names {
        let [pin] = net.pins.as_slice() else {
            continue;
        };
        let marked = no_connect.contains(&(pin.symbol_id.clone(), pin.pin.clone()));
        let port = part(p, &pin.symbol_id).is_some_and(|d| is(d, &["test point"]));
        if marked || port || is_ground_net(&net.name) {
            continue;
        }
        let at = p
            .schematic
            .symbols
            .get(&pin.symbol_id)
            .and_then(|s| p.pin_position(s, &pin.pin));
        f.push(
            finding(
                "ERC-034",
                Warning,
                format!(
                    "net {} reaches only {}.{} ({}): the name is used nowhere else, so the pin is not connected",
                    net.name, pin.refdes, pin.pin, pin.pin_name
                ),
                vec![pin.symbol_id.clone()],
                at,
            )
            .key(&format!("net:{}", net.name))
            .fix(format!(
                "Connect {} where it belongs (is it spelled differently there?), bring it to a connector or a test point, or delete the label and mark the pin no-connect.",
                net.name
            )),
        );
    }
}

/// Whether a pin name offers a way to load firmware.
fn loads_firmware(pin: &str) -> bool {
    let n = pin.to_ascii_uppercase();
    [
        "SWD", "SWCLK", "SWDIO", "JTAG", "TCK", "TMS", "TDI", "UPDI", "PDI", "PGC", "PGD",
        "ICSP", "TX", "RX", "D+", "D-", "USB", "DFU",
    ]
    .iter()
    .any(|w| n.contains(w))
}

/// ERC-035.
pub(crate) fn no_way_in(p: &Project, nl: &Netlist, f: &mut Vec<Finding>) {
    let reaches = |net: &Net, own: &str, hop: bool| -> bool {
        net.pins.iter().filter(|q| q.symbol_id != own).any(|q| {
            let Some(def) = part(p, &q.symbol_id) else {
                return false;
            };
            if is_entry(def) {
                return true;
            }
            let bridge = def.symbol.pins.len() == 2 || is(def, &["interface", "protection", "usb"]);
            hop && bridge
                && def.symbol.pins.iter().any(|o| {
                    let key = (q.symbol_id.clone(), o.number.clone());
                    let far = nl.pin_net.get(&key).and_then(|n| nl.nets.get(n));
                    far.is_some_and(|x| {
                        x.name != net.name
                            && !is_ground_net(&x.name)
                            && !x.has_power_port
                            && x.pins
                                .iter()
                                .any(|e| part(p, &e.symbol_id).is_some_and(is_entry))
                    })
                })
        })
    };
    for s in p.schematic.symbols.values() {
        let Some(def) = p.library.get(&s.component_id) else {
            continue;
        };
        if !def.category.eq_ignore_ascii_case("MCU") {
            continue;
        }
        let mut ways = def.symbol.pins.iter().filter(|q| loads_firmware(&q.name));
        if ways.clone().next().is_none() {
            continue; // the pin names say nothing: no basis for a finding
        }
        let open = ways.any(|q| {
            let net = nl.pin_net.get(&(s.id.clone(), q.number.clone()));
            net.and_then(|n| nl.nets.get(n))
                .is_some_and(|n| reaches(n, &s.id, true))
        });
        if open {
            continue;
        }
        f.push(
            finding(
                "ERC-035",
                Warning,
                format!(
                    "{} ({}) cannot be programmed: none of its debug, UART or USB pins reaches a connector or a test point",
                    s.refdes, s.value
                ),
                vec![s.id.clone()],
                Some(s.position),
            )
            .fix(format!(
                "Bring the programming pins of {} (SWD, JTAG, UART with boot and reset, or USB) with ground to a header or to test points.",
                s.refdes
            )),
        );
    }
}
