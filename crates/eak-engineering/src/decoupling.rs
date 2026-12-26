//! Which pin a decoupling capacitor serves (ADR-0113): the one answer that the schematic layout,
//! the placement and the read tools share.
//!
//! A capacitor on a supply that many ICs use is wired to all of them, so the netlist alone does not
//! say whose it is. In this order: the recorded pin (`Schematic::serves`), the only part whose supply
//! pins it is wired to, the only part with supply pins in its group. A capacitor without any of these
//! has no answer here, and the caller applies its own rule.

use crate::netlist::{self, Netlist};
use crate::schematic_draw::looks_like_ground;
use eak_core::{Id, PinType, Project, SymbolInstance};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

/// How the pin a capacitor serves is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// Set by `SetServedPin`, a circuit block or an earlier layout.
    Recorded,
    /// Drawn wires join it to the supply pins of one part.
    Wired,
    /// One part of its group has supply pins on its net.
    Grouped,
}

/// The pin a capacitor serves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Served {
    pub symbol_id: Id,
    pub pin: String,
    pub net: String,
    pub basis: Basis,
}

/// Whether a supply pin (symbol, pin) belongs to a capacitor in one of the ways above.
type Joined<'a> = &'a dyn Fn(&Id, &str) -> bool;

/// Whether a symbol is a capacitor with two pins.
pub fn is_capacitor(p: &Project, s: &SymbolInstance) -> bool {
    p.library.get(&s.component_id).is_some_and(|d| {
        d.symbol.pins.len() == 2 && d.category.to_ascii_lowercase().contains("capacitor")
    })
}

/// The supply side of a capacitor to ground: its pin and net.
pub fn supply_side<'a>(p: &Project, nl: &'a Netlist, cap: &str) -> Option<(String, &'a str)> {
    let s = p.schematic.symbols.get(cap)?;
    if !is_capacitor(p, s) {
        return None;
    }
    let pins = p.library[&s.component_id].symbol.pins.iter();
    let sides: Vec<(String, &str)> = pins
        .filter_map(|q| {
            let net = nl.pin_net.get(&(s.id.clone(), q.number.clone()))?;
            Some((q.number.clone(), net.as_str()))
        })
        .collect();
    let ground = |n: &str| looks_like_ground(n.rsplit('/').next().unwrap_or_default());
    match &sides[..] {
        [a, b] if ground(a.1) != ground(b.1) => Some(if ground(a.1) { b } else { a }.clone()),
        _ => None,
    }
}

/// The pin each decoupling capacitor serves, by capacitor symbol id. `nl` is the netlist of `p`.
pub fn served_pins(p: &Project, nl: &Netlist) -> BTreeMap<Id, Served> {
    let sch = &p.schematic;
    let mut caps: Vec<(&SymbolInstance, String, &str)> = sch
        .symbols
        .values()
        .filter_map(|s| supply_side(p, nl, &s.id).map(|(pin, net)| (s, pin, net)))
        .collect();
    // C2 before C10, so that capacitors take the pins of an IC in their own order.
    caps.sort_by(|(a, ..), (b, ..)| {
        (a.refdes.len(), &a.refdes, &a.id).cmp(&(b.refdes.len(), &b.refdes, &b.id))
    });

    let mut out: BTreeMap<Id, Served> = BTreeMap::new();
    let mut load: BTreeMap<(Id, String), usize> = BTreeMap::new();
    for (cap, _, net) in &caps {
        let Some(at) = sch.serves.get(&cap.id) else {
            continue;
        };
        // Out of date once the pin is on another net.
        if nl.pin_net.get(&(at.symbol_id.clone(), at.pin.clone())) == Some(&net.to_string()) {
            *load
                .entry((at.symbol_id.clone(), at.pin.clone()))
                .or_default() += 1;
            let served = Served {
                symbol_id: at.symbol_id.clone(),
                pin: at.pin.clone(),
                net: net.to_string(),
                basis: Basis::Recorded,
            };
            out.insert(cap.id.clone(), served);
        }
    }

    // What drawn wires alone join.
    let mut drawn = p.clone();
    drawn.schematic.labels.clear();
    drawn.schematic.buses.clear();
    drawn.schematic.bus_entries.clear();
    let drawn = netlist::build(&drawn);
    for (cap, own, net) in &caps {
        if out.contains_key(&cap.id) {
            continue;
        }
        let supply: Vec<(&Id, &str)> = nl.nets[*net]
            .pins
            .iter()
            .filter(|q| {
                let power = matches!(q.electrical_type, PinType::PowerIn | PinType::PowerOut);
                let part = sch.symbols.get(&q.symbol_id);
                power && part.is_some_and(|s| !is_capacitor(p, s))
            })
            .map(|q| (&q.symbol_id, q.pin.as_str()))
            .collect();
        let piece = |id: &Id, pin: &str| drawn.pin_net.get(&(id.clone(), pin.to_string()));
        let mine = piece(&cap.id, own);
        let group = sch.group_of(&cap.id);
        let wired = |id: &Id, pin: &str| mine.is_some() && piece(id, pin) == mine;
        let grouped = |id: &Id, _: &str| group.is_some_and(|g| g.members.contains(id));
        let ways: [(Basis, Joined); 2] = [(Basis::Wired, &wired), (Basis::Grouped, &grouped)];
        for (basis, joined) in ways {
            let pins: Vec<_> = supply.iter().filter(|(id, pin)| joined(id, pin)).collect();
            let parts: BTreeSet<&Id> = pins.iter().map(|(id, _)| *id).collect();
            if parts.len() != 1 {
                continue;
            }
            // The pin with the fewest capacitors.
            let key = |q: &(&Id, &str)| (q.0.clone(), q.1.to_string());
            let fewest = |q: &&&(&Id, &str)| load.get(&key(q)).copied().unwrap_or(0);
            let Some(best) = pins.iter().min_by_key(fewest) else {
                continue;
            };
            let (symbol_id, pin) = key(best);
            *load.entry((symbol_id.clone(), pin.clone())).or_default() += 1;
            let served = Served {
                symbol_id,
                pin,
                net: net.to_string(),
                basis,
            };
            out.insert(cap.id.clone(), served);
            break;
        }
    }
    out
}
