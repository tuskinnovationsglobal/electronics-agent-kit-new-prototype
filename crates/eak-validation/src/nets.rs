//! What a schematic review looks for net by net (ADR-0105): whether a supply really comes from
//! somewhere (ERC-003), names that reach a single pin (ERC-034), and a microcontroller that nobody
//! can program (ERC-035).

use crate::erc::is_ground_net;
use crate::report::{finding, rule, Finding, RuleInfo, Severity::*};
use eak_core::{geom::to_mm, ComponentDef, Id, PinType, Point, Project};
use eak_engineering::calc::parse_value;
use eak_engineering::netlist::{self, Net, Netlist};
use eak_engineering::placement_intel::is_power;
use std::collections::BTreeSet;

/// A series resistor up to this (ohm) passes a supply; above it, it is a pull-up or a divider.
const SUPPLY_RESISTOR_OHM: f64 = 10.0;

pub(crate) fn rules() -> Vec<RuleInfo> {
    vec![
        rule(
            "ERC-034",
            "Name that reaches one pin",
            "a named net has at least two pins, or a no-connect marker on its only pin",
            "EAK (ADR-0105)",
        ),
        rule(
            "ERC-035",
            "Programming access",
            "each microcontroller has a debug, programming, UART or USB pin on a connector or a test point, directly or through one series part or interface chip",
            "EAK (ADR-0105)",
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
    is(
        def,
        &[
            "connector",
            "terminal",
            "battery",
            "test point",
            "header",
            "solar",
        ],
    )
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
        "inductor",
        "ferrite",
        "diode",
        "transistor",
        "mosfet",
        "fuse",
        "switch",
        "relay",
        "jumper",
        "transformer",
        "shunt",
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

/// Wires tried one by one to find the one that shorts two supplies.
const TRIED: usize = 60;

/// ERC-005. Several names on a net are a warning; two supplies, a supply and ground, or names of
/// two isolation domains are a short, and the finding says which wire or pins made it. Two grounds
/// of one circuit (AGND and GND) stay a warning.
pub(crate) fn several_names(p: &Project, net: &Net, at: Option<Point>) -> Finding {
    let names = net.label_names.join(", ");
    let rails = net.label_names.iter().filter(|n| is_power(n)).count();
    let ground = net.label_names.iter().any(|n| is_ground_net(n));
    let labels = net.label_names.iter();
    let domains: BTreeSet<&str> = labels
        .filter_map(|n| p.constraints.isolation_domain(n))
        .map(|d| d.name.as_str())
        .collect();
    let isolation = if domains.len() > 1 {
        let domains: Vec<&str> = domains.into_iter().collect();
        format!(
            "; this joins the isolation domains {}",
            domains.join(" and ")
        )
    } else {
        String::new()
    };
    if rails + usize::from(ground) < 2 && isolation.is_empty() {
        return finding(
            "ERC-005",
            Warning,
            format!("one net carries several names: {names}"),
            net.label_ids.clone(),
            at,
        )
        .fix(format!(
            "Keep one name for this net: rename or remove the extra labels ({names}), or separate the wires if they were not meant to be joined."
        ));
    }
    // Without the wire each name keeps pins of its own. A label's own stub also separates the
    // names, but leaves one of them without a pin.
    let bridge: Option<&Id> = net.wire_ids.iter().take(TRIED).find(|w| {
        let mut cut = p.clone();
        cut.schematic.wires.remove(*w);
        let nets = netlist::build(&cut).nets;
        let mut parts = nets
            .values()
            .filter(|n| net.label_names.iter().any(|x| n.label_names.contains(x)));
        parts.all(|n| n.label_names.len() < net.label_names.len() && !n.pins.is_empty())
    });
    if let Some(w) = bridge.and_then(|id| p.schematic.wires.get(id)) {
        let mm = |q: Point| format!("({:.2}, {:.2})", to_mm(q.x), to_mm(q.y));
        return finding(
            "ERC-005",
            Error,
            format!(
                "{names} are shorted: wire {} from {} to {} mm joins them{isolation}",
                w.id,
                mm(w.a),
                mm(w.b)
            ),
            vec![w.id.clone()],
            Some(w.a),
        )
        .fix(format!(
            "Delete wire {} (DeleteWire), or route it so that it does not touch the other supply.",
            w.id
        ));
    }
    let pins: Vec<String> = net
        .pins
        .iter()
        .take(8)
        .map(|q| format!("{}.{}", q.refdes, q.pin))
        .collect();
    finding(
        "ERC-005",
        Error,
        format!(
            "{names} are shorted: labels, pins or wires of both lie on one another, on the net of {}{isolation}",
            pins.join(", ")
        ),
        net.label_ids.clone(),
        at,
    )
    .fix("Undo the last placement or label, or move the part so that its pins do not touch the wires and pins of another net.")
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
        "SWD", "SWCLK", "SWDIO", "JTAG", "TCK", "TMS", "TDI", "UPDI", "PDI", "PGC", "PGD", "ICSP",
        "TX", "RX", "D+", "D-", "USB", "DFU",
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
