//! What a schematic review looks for net by net (ADR-0105): whether a supply really comes from
//! somewhere (ERC-003), names that reach a single pin (ERC-034), and a microcontroller that nobody
//! can program (ERC-035).

use crate::design_review::{converter_drives, input_name, kind_of, leading_value, Kind};
use crate::erc::is_ground_net;
use crate::report::{finding, rule, Finding, RuleInfo, Severity::*};
use eak_core::{geom::to_mm, ComponentDef, Id, PinType, Point, Project};
use eak_engineering::netlist::{self, Net, Netlist};
use eak_engineering::placement_intel::is_power;
use std::collections::{BTreeMap, BTreeSet};

/// A series resistor up to this (ohm) passes a supply (inrush and filter resistors); above it, it is
/// a pull-up or a divider.
const SUPPLY_RESISTOR_OHM: f64 = 100.0;
/// The same for a part with several resistors, whose pins are not told apart.
const NETWORK_OHM: f64 = 10.0;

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

/// What a part does with a supply on one of its nets.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Series {
    /// Hands it on: a small resistor, an inductor, a ferrite, a fuse.
    Plain,
    /// Hands it on one way or at times: a diode, a transistor, a switch, a coupling capacitor.
    Switched,
    /// A resistor too large for a supply.
    Large,
    No,
}

fn series(p: &Project, nl: &Netlist, symbol_id: &str, def: &ComponentDef) -> Series {
    let Some(s) = p.schematic.symbols.get(symbol_id) else {
        return Series::No;
    };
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
    match kind_of(s, def) {
        Kind::Resistor => {
            let limit = match def.symbol.pins.len() {
                0..=2 => SUPPLY_RESISTOR_OHM,
                _ => NETWORK_OHM,
            };
            match leading_value(&s.value) {
                Some(ohm) if ohm <= limit => Series::Plain,
                _ => Series::Large,
            }
        }
        Kind::Inductor | Kind::Ferrite | Kind::Fuse => Series::Plain,
        Kind::Diode | Kind::Transistor | Kind::Switch => Series::Switched,
        Kind::Capacitor if couples(p, nl, symbol_id, def) => Series::Switched,
        _ if is(def, &through) => Series::Switched,
        _ => Series::No,
    }
}

/// Whether a capacitor carries the energy of a SEPIC, Zeta or Cuk converter: an inductor on both
/// of its nets, neither of them ground.
fn couples(p: &Project, nl: &Netlist, symbol_id: &str, def: &ComponentDef) -> bool {
    let coil = |id: &str| {
        let s = p.schematic.symbols.get(id);
        let def = part(p, id);
        s.zip(def)
            .is_some_and(|(s, d)| kind_of(s, d) == Kind::Inductor)
    };
    def.symbol.pins.iter().all(|q| {
        let name = nl.pin_net.get(&(symbol_id.to_string(), q.number.clone()));
        let net = name.and_then(|n| nl.nets.get(n));
        net.is_some_and(|n| {
            !is_ground_net(&n.name)
                && !n.has_power_port
                && n.pins.iter().any(|x| coil(&x.symbol_id))
        })
    })
}

/// How a supply net gets its supply.
pub(crate) enum Feed {
    Fed,
    /// Only through resistors too large for a supply, by reference designator and value.
    Behind(Vec<String>),
    Nothing,
}

/// Whether something feeds `net`: a power output, the output or switch node of a converter, a
/// connector or battery, or a series part (diode, inductor, fuse, transistor, small resistor) from
/// another net that is fed. A power port only names the net.
pub(crate) fn feed(p: &Project, nl: &Netlist, net: &Net) -> Feed {
    let mut large = BTreeMap::new();
    if fed(p, nl, net, &mut large) {
        return Feed::Fed;
    }
    large.retain(|far, _| {
        let far = nl.nets.get(*far);
        far.is_some_and(|n| fed(p, nl, n, &mut BTreeMap::new()))
    });
    if large.is_empty() {
        return Feed::Nothing;
    }
    Feed::Behind(large.into_values().collect())
}

/// Whether a source is on `net` or behind its series parts. `large` collects the nets behind
/// resistors that do not pass a supply, each with its resistor.
fn fed<'a>(
    p: &Project,
    nl: &'a Netlist,
    net: &'a Net,
    large: &mut BTreeMap<&'a str, String>,
) -> bool {
    // With each net, whether only plain series parts lead to it from `net`.
    let mut seen: BTreeSet<(&str, bool)> = BTreeSet::from([(net.name.as_str(), true)]);
    let mut open = vec![(net, true)];
    while let Some((n, plain)) = open.pop() {
        for pin in &n.pins {
            if pin.electrical_type == PinType::PowerOut {
                return true;
            }
            let (Some(s), Some(def)) = (
                p.schematic.symbols.get(&pin.symbol_id),
                part(p, &pin.symbol_id),
            ) else {
                continue;
            };
            // Imported regulators often have untyped output pins.
            let untyped = pin.electrical_type == PinType::Passive && def.category == "Power";
            // An output behind a filter feeds the net; on the net itself it is ERC-014's.
            let filtered = pin.electrical_type == PinType::Output && plain && n.name != net.name;
            if untyped || is_entry(def) {
                return true;
            }
            // The inductor of a boost converter leads from its input to its switch node, which does
            // not feed that input.
            let own_input = || {
                let nets = seen.iter().filter_map(|(name, _)| nl.nets.get(*name));
                nets.flat_map(|x| &x.pins).any(|q| {
                    let input = q.electrical_type == PinType::PowerIn || input_name(&q.pin_name);
                    q.symbol_id == pin.symbol_id && input
                })
            };
            if (filtered || converter_drives(s, def, &pin.pin_name)) && !own_input() {
                return true;
            }
            let kind = series(p, nl, &pin.symbol_id, def);
            if kind == Series::No {
                continue;
            }
            for other in &def.symbol.pins {
                let key = (pin.symbol_id.clone(), other.number.clone());
                let next = nl.pin_net.get(&key).and_then(|name| nl.nets.get(name));
                let Some(next) = next.filter(|x| x.name != n.name && !is_ground_net(&x.name))
                else {
                    continue;
                };
                if kind == Series::Large {
                    large.insert(&next.name, format!("{} ({})", s.refdes, s.value_text()));
                    continue;
                }
                let plain = plain && kind == Series::Plain;
                if seen.insert((next.name.as_str(), plain)) {
                    open.push((next, plain));
                }
            }
        }
    }
    false
}

/// Wires tried one by one to find the one that shorts two supplies.
const TRIED: usize = 60;

/// ERC-005. Several names on a net are a warning; two supplies, a supply and ground, or names of
/// two isolation domains are a short, and the finding lists the wires that carry it. Two grounds
/// of one circuit (AGND and GND) stay a warning. Which of the wires is the wrong one is not in the
/// drawing: any wire on the way separates the names when it goes, and most of them leave a pin on
/// the wrong net. The harness finds the edit that joined the nets in the journal (ADR-0128).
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
    let mut cut = p.clone();
    let bridges: Vec<&eak_core::Wire> = net
        .wire_ids
        .iter()
        .take(TRIED)
        .filter_map(|id| {
            let w = cut.schematic.wires.remove(id)?;
            let apart = {
                let nets = netlist::build(&cut).nets;
                let mut parts = nets
                    .values()
                    .filter(|n| net.label_names.iter().any(|x| n.label_names.contains(x)));
                parts.all(|n| n.label_names.len() < net.label_names.len() && !n.pins.is_empty())
            };
            cut.schematic.wires.insert(id.clone(), w);
            p.schematic.wires.get(id).filter(|_| apart)
        })
        .collect();
    let mm = |q: Point| format!("({:.2}, {:.2})", to_mm(q.x), to_mm(q.y));
    if let Some(w) = bridges.first() {
        let (how, fix) = match bridges.len() {
            1 => (
                format!("wire {} from {} to {} mm joins them", w.id, mm(w.a), mm(w.b)),
                format!("Take back the edit that joined them. If wire {} is that edit, delete it (DeleteWire); otherwise move the part or label that landed on the other net.", w.id),
            ),
            n => {
                let ids: Vec<&str> = bridges.iter().take(12).map(|w| w.id.as_str()).collect();
                let more = match n - ids.len() {
                    0 => String::new(),
                    more => format!(" and {more} more"),
                };
                (
                    format!("the way between them runs over wires {}{more}, from {} mm", ids.join(", "), mm(w.a)),
                    "Take back the edit that joined them: undo it, or delete the one wire that should not be there. Deleting another wire of the list also separates the names, but leaves pins on the wrong net.".to_string(),
                )
            }
        };
        return finding(
            "ERC-005",
            Error,
            format!("{names} are shorted: {how}{isolation}"),
            bridges.iter().map(|w| w.id.clone()).collect(),
            Some(w.a),
        )
        .fix(fix);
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
