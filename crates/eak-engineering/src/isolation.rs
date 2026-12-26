//! What the schematic says about voltages and isolation beyond what was declared (ADR-0110):
//!
//! * the parts that are isolation barriers (relays with contact pins, optocouplers, isolators,
//!   transformers, isolated converters);
//! * the isolation domain of every net: from the nets a domain names, through ordinary parts, up
//!   to the next barrier part or connector;
//! * a voltage range for a signal net nobody described: between ground and the highest supply of
//!   the ICs on it, carried on through resistors, diodes, fuses and beads.
//!
//! Read from library categories, pin names and ratings, so it is a heuristic. A derived voltage is
//! only a bound: a check may pass with it, but a shortfall that rests on it is UNKNOWN, and nets
//! where the bound could be wrong (inductors, bootstrap and switch pins, relay contacts) get none.

use crate::netlist;
use crate::placement_intel::{classify, Role};
use crate::power::{is_reference_net, net_voltage};
use eak_core::{ComponentDef, Constraints, Id, PinType, Project};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque};

/// Voltages up to this one (V) ask for no more than the smallest spacing, so there is nothing to
/// derive on a board that declares no higher one.
const NOTHING_TO_DERIVE_V: f64 = 30.0;

/// The voltage range of a net nobody declared.
#[derive(Debug, Clone, PartialEq)]
pub struct Derived {
    pub low: f64,
    pub high: f64,
    /// The net the upper end comes from.
    pub from: String,
}

/// A part that keeps two circuits apart.
#[derive(Debug, Clone, PartialEq)]
pub struct BarrierPart {
    pub symbol: Id,
    pub refdes: String,
    pub nets: BTreeSet<String>,
    /// Its contacts are all declared at 60 V or less.
    pub low_voltage: bool,
}

/// An ordinary part with nets of two domains.
#[derive(Debug, Clone, PartialEq)]
pub struct Bridge {
    pub symbol: Id,
    pub refdes: String,
    pub nets: [String; 2],
    pub domains: [String; 2],
}

#[derive(Debug, Clone, Default)]
pub struct Circuit {
    pub derived: BTreeMap<String, Derived>,
    /// Domain name of each net it could be found for.
    pub domain_of: BTreeMap<String, String>,
    pub barriers: Vec<BarrierPart>,
    pub bridges: Vec<Bridge>,
    /// Nets with a pin, except those of no-connect pins only.
    pub nets: BTreeSet<String>,
}

/// The pole of a relay contact pin (`COM1` and `NO1` are pole `1`), `None` for any other pin.
fn contact_pole(name: &str) -> Option<String> {
    let name = name.to_ascii_uppercase();
    let stem = name.trim_end_matches(|x: char| x.is_ascii_digit() || x == '_');
    matches!(stem, "COM" | "NO" | "NC" | "COMMON").then(|| name[stem.len()..].to_string())
}

/// A part with switching contacts: a relay. Many ICs have a pin named NC, so the name of a pin is
/// not enough.
fn is_relay(def: &ComponentDef) -> bool {
    let rated = def.ratings.iter().any(|r| r.name.starts_with("contact_"));
    (rated || def.category.to_ascii_lowercase().contains("relay"))
        && def
            .symbol
            .pins
            .iter()
            .any(|x| contact_pole(&x.name).is_some())
}

/// Whether the pin is a relay contact.
pub fn is_contact(def: &ComponentDef, pin: &str) -> bool {
    is_relay(def) && contact_pole(pin).is_some()
}

/// Whether the part keeps two circuits apart.
pub fn is_barrier(def: &ComponentDef) -> bool {
    if is_relay(def) {
        return true;
    }
    if def
        .ratings
        .iter()
        .any(|r| r.name.starts_with("isolation_voltage"))
    {
        return true;
    }
    let category = def.category.to_ascii_lowercase();
    let text = format!("{category} {}", def.name.to_ascii_lowercase());
    let words = [
        "optocoupler",
        "photocoupler",
        "opto-coupler",
        "digital isolator",
    ];
    category.contains("transformer") || words.iter().any(|w| text.contains(w))
}

/// Which side of the part's insulation a pin is on, where its name tells.
fn side(def: &ComponentDef, name: &str, kind: PinType) -> Option<bool> {
    let name = name.to_ascii_uppercase();
    let stem = name.trim_end_matches(|x: char| x.is_ascii_digit() || matches!(x, '_' | '+' | '-'));
    let text = format!("{} {}", def.category, def.name).to_ascii_lowercase();
    if kind == PinType::NoConnect {
        return None;
    }
    if is_relay(def) {
        return Some(contact_pole(&name).is_some());
    }
    if text.contains("coupler") {
        return Some(!matches!(
            stem,
            "A" | "K" | "AN" | "CA" | "ANODE" | "CATHODE"
        ));
    }
    if ["PRI", "TD", "TCT"].iter().any(|k| name.starts_with(k)) {
        return Some(false);
    }
    if ["SEC", "MX", "MCT"].iter().any(|k| name.starts_with(k)) {
        return Some(true);
    }
    if stem.contains("VIN") || stem.contains("VOUT") {
        return Some(stem.contains("VOUT"));
    }
    let supply = ["VCC", "VDD", "GND"].iter().any(|k| stem.starts_with(k));
    match name.chars().last() {
        Some('1') if supply => Some(false),
        Some('2') if supply => Some(true),
        _ => None,
    }
}

/// Whether the part is a capacitor made to bridge insulation (class Y).
pub fn is_y_capacitor(def: &ComponentDef) -> bool {
    let text = format!("{} {}", def.name, def.mpn.as_deref().unwrap_or("")).to_ascii_uppercase();
    let mut words = text.split(|x: char| !x.is_ascii_alphanumeric());
    def.category.to_ascii_lowercase().contains("capacitor")
        && (text.contains("SAFETY") || words.any(|w| matches!(w, "Y1" | "Y2" | "X1Y1" | "X1Y2")))
}

/// Isolating parts with one net on both sides of their insulation: symbol, reference and net. A
/// relay whose contacts are all declared at 60 V or less may switch its own supply.
pub fn shorted_barriers(p: &Project, nl: &netlist::Netlist) -> Vec<(Id, String, String)> {
    let mut out = vec![];
    for s in p.schematic.symbols.values() {
        let Some(def) = p.library.get(&s.component_id) else {
            continue;
        };
        let y = is_y_capacitor(def);
        if !y && !is_barrier(def) {
            continue;
        }
        let mut sides: [BTreeSet<&str>; 2] = Default::default();
        let mut contacts_low = is_relay(def);
        for (i, pin) in def.symbol.pins.iter().enumerate() {
            let Some(net) = nl.pin_net.get(&(s.id.clone(), pin.number.clone())) else {
                continue;
            };
            let far = if y {
                Some(i > 0)
            } else {
                side(def, &pin.name, pin.electrical_type)
            };
            if let Some(far) = far {
                sides[usize::from(far)].insert(net);
            }
            if is_contact(def, &pin.name) {
                let volts = net_voltage(&p.constraints, net);
                // A contact wired to nothing carries nothing of its own.
                let alone = nl.nets.get(net).is_some_and(|n| n.pins.len() < 2);
                contacts_low &= volts.map_or(alone, |v| v.abs() <= 60.0);
            }
        }
        if contacts_low {
            continue;
        }
        for net in sides[0].intersection(&sides[1]) {
            out.push((s.id.clone(), s.refdes.clone(), net.to_string()));
        }
    }
    out
}

/// A part of the schematic with the nets of its pins.
struct Part<'a> {
    symbol: &'a Id,
    refdes: &'a str,
    def: &'a ComponentDef,
    role: Role,
    barrier: bool,
    relay: bool,
    /// Pin name, type and net.
    pins: Vec<(&'a str, PinType, &'a str)>,
}

impl Part<'_> {
    fn category(&self, words: &[&str]) -> bool {
        let category = self.def.category.to_ascii_lowercase();
        words.iter().any(|w| category.contains(w))
    }

    /// The nets of a relay's contacts, by pole.
    fn poles(&self) -> BTreeMap<String, BTreeSet<&str>> {
        let mut out: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
        for (name, _, net) in self.pins.iter().filter(|_| self.relay) {
            if let Some(pole) = contact_pole(name) {
                out.entry(pole).or_default().insert(net);
            }
        }
        out
    }
}

/// Reads the schematic of `p`.
pub fn circuit(p: &Project) -> Circuit {
    let nl = netlist::build(p);
    let c = &p.constraints;
    let mut parts = vec![];
    for s in p.schematic.symbols.values() {
        let Some(def) = p.library.get(&s.component_id) else {
            continue;
        };
        let pins = def.symbol.pins.iter().filter_map(|x| {
            let net = nl.pin_net.get(&(s.id.clone(), x.number.clone()))?;
            Some((x.name.as_str(), x.electrical_type, net.as_str()))
        });
        parts.push(Part {
            symbol: &s.id,
            refdes: &s.refdes,
            def,
            role: classify(&s.refdes, Some(def)),
            barrier: is_barrier(def) || is_y_capacitor(def),
            relay: is_relay(def),
            pins: pins.collect(),
        });
    }
    let mut out = Circuit::default();
    for part in &parts {
        let real = part.pins.iter().filter(|x| x.1 != PinType::NoConnect);
        out.nets.extend(real.map(|x| x.2.to_string()));
    }
    for part in parts.iter().filter(|x| x.barrier) {
        let contacts: Vec<&str> = part.poles().into_values().flatten().collect();
        let volts = |net: &str| net_voltage(c, net);
        let wired = |net: &str| nl.nets.get(net).is_some_and(|n| n.pins.len() > 1);
        let low = |net: &&str| volts(net).map_or(!wired(net), |v| v.abs() <= 60.0);
        let any = contacts.iter().any(|n| volts(n).is_some());
        out.barriers.push(BarrierPart {
            symbol: part.symbol.clone(),
            refdes: part.refdes.into(),
            nets: part.pins.iter().map(|x| x.2.to_string()).collect(),
            low_voltage: any && contacts.iter().all(low),
        });
    }
    out.derived = derive(c, &parts);
    domains(c, &parts, &mut out);
    out
}

fn derive(c: &Constraints, parts: &[Part]) -> BTreeMap<String, Derived> {
    // Nets whose voltage the supplies on them do not bound.
    let mut open: BTreeSet<&str> = BTreeSet::new();
    let mut found: BTreeMap<String, Derived> = BTreeMap::new();
    let raise = |found: &mut BTreeMap<String, Derived>, net: &str, new: &Derived| {
        let mut changed = !found.contains_key(net);
        let have = found.entry(net.into()).or_insert_with(|| new.clone());
        if new.high > have.high {
            have.high = new.high;
            have.from = new.from.clone();
            changed = true;
        }
        if new.low < have.low {
            have.low = new.low;
            changed = true;
        }
        changed
    };
    for part in parts {
        let boosted = |name: &str| {
            let n = name.to_ascii_uppercase();
            ["BOOT", "BST", "SW", "PH", "LX", "VCP", "CPH", "CPL"]
                .iter()
                .any(|k| {
                    n.strip_prefix(k)
                        .is_some_and(|r| r.chars().all(|x| x.is_ascii_digit()))
                })
        };
        let coil = part.category(&["inductor", "transformer"]);
        for (name, _, net) in &part.pins {
            if coil || boosted(name) || (part.relay && contact_pole(name).is_some()) {
                open.insert(net);
            }
        }
        // The highest and lowest supply of the part, when every supply is known.
        let supplies: Option<Vec<(&str, f64)>> = part
            .pins
            .iter()
            .filter(|x| x.1 == PinType::PowerIn)
            .map(|x| net_voltage(c, x.2).map(|v| (x.2, v)))
            .collect();
        let Some(supplies) = supplies else { continue };
        let Some(top) = supplies
            .iter()
            .filter(|x| !is_reference_net(x.0) && !c.is_domain_ground(x.0))
            .max_by(|a, b| a.1.total_cmp(&b.1))
        else {
            continue;
        };
        let range = Derived {
            low: supplies.iter().fold(0.0, |m, x| f64::min(m, x.1)),
            high: top.1.max(0.0),
            from: top.0.into(),
        };
        for (_, kind, net) in &part.pins {
            let signal = matches!(
                kind,
                PinType::Input | PinType::Output | PinType::Bidirectional
            );
            if signal && net_voltage(c, net).is_none() {
                raise(&mut found, net, &range);
            }
        }
    }
    // Through two-pin parts that neither store energy nor isolate, until nothing changes.
    let through: Vec<(&str, &str)> = parts
        .iter()
        .filter(|x| x.category(&["resistor", "diode", "led", "fuse", "ferrite", "bead"]))
        .filter_map(|x| match x.pins[..] {
            [a, b] if a.2 != b.2 => Some((a.2, b.2)),
            _ => None,
        })
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        for (a, b) in through.iter().flat_map(|(a, b)| [(*a, *b), (*b, *a)]) {
            if net_voltage(c, b).is_some() || open.contains(a) {
                continue;
            }
            let from = match net_voltage(c, a) {
                Some(v) => Derived {
                    low: v.min(0.0),
                    high: v.max(0.0),
                    from: a.into(),
                },
                None => match found.get(a) {
                    Some(d) => d.clone(),
                    None => continue,
                },
            };
            changed |= raise(&mut found, b, &from);
        }
    }
    // Ground alone bounds nothing.
    found.retain(|net, d| {
        !open.contains(net.as_str()) && !is_reference_net(&d.from) && !c.is_domain_ground(&d.from)
    });
    found
}

fn domains(c: &Constraints, parts: &[Part], out: &mut Circuit) {
    let mut queue: VecDeque<String> = VecDeque::new();
    for d in &c.isolation_domains {
        for net in &d.nets {
            out.domain_of.insert(net.clone(), d.name.clone());
            queue.push_back(net.clone());
        }
    }
    if queue.is_empty() {
        return;
    }
    // Groups of nets that are one circuit: an ordinary part, or one pole of a relay.
    let mut groups: Vec<(usize, BTreeSet<&str>)> = vec![];
    for (i, part) in parts.iter().enumerate() {
        if part.barrier {
            groups.extend(part.poles().into_values().map(|nets| (i, nets)));
        } else if part.role != Role::Connector {
            groups.push((i, part.pins.iter().map(|x| x.2).collect()));
        }
    }
    let mut on: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (g, (_, nets)) in groups.iter().enumerate() {
        for net in nets {
            on.entry(net).or_default().push(g);
        }
    }
    let mut bridged = BTreeSet::new();
    while let Some(net) = queue.pop_front() {
        let domain = out.domain_of[&net].clone();
        for &g in on.get(net.as_str()).into_iter().flatten() {
            let (part, nets) = &groups[g];
            for other in nets {
                match out.domain_of.get(*other) {
                    None => {
                        out.domain_of.insert(other.to_string(), domain.clone());
                        queue.push_back(other.to_string());
                    }
                    Some(d) if *d != domain && bridged.insert(g) => out.bridges.push(Bridge {
                        symbol: parts[*part].symbol.clone(),
                        refdes: parts[*part].refdes.into(),
                        nets: [net.clone(), other.to_string()],
                        domains: [domain.clone(), d.clone()],
                    }),
                    Some(_) => {}
                }
            }
        }
    }
}

/// `c` with every net the circuit gives a domain added to that domain.
pub fn with_domains(c: &Constraints, circuit: &Circuit) -> Constraints {
    let mut out = c.clone();
    for d in &mut out.isolation_domains {
        let mine = circuit.domain_of.iter().filter(|x| *x.1 == d.name);
        // In net order, as the binary search over them needs.
        d.nets = mine.map(|x| x.0.clone()).collect();
    }
    out
}

/// The constraints the routers, the zone fill and the rule export work with: the declared ones,
/// plus the domain of every net and the upper end of every derived voltage. Borrowed where that
/// cannot change a spacing.
pub fn effective(p: &Project) -> Cow<'_, Constraints> {
    let c = &p.constraints;
    let volts = c
        .net_voltages_v
        .values()
        .fold(0.0f64, |m, v| m.max(v.abs()));
    if c.isolation_domains.is_empty() && volts <= NOTHING_TO_DERIVE_V {
        return Cow::Borrowed(c);
    }
    let circuit = circuit(p);
    let mut out = with_domains(c, &circuit);
    for (net, d) in circuit.derived {
        out.net_voltages_v.entry(net).or_insert(d.high);
    }
    Cow::Owned(out)
}

/// `p` with its [`effective`] constraints.
pub fn effective_project(p: &Project) -> Cow<'_, Project> {
    match effective(p) {
        Cow::Borrowed(_) => Cow::Borrowed(p),
        Cow::Owned(constraints) => {
            let mut out = p.clone();
            out.constraints = constraints;
            Cow::Owned(out)
        }
    }
}
