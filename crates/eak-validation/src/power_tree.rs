//! Power the board takes in (DRC-030), from the declared rail voltages and currents and the tree
//! of regulators between them. Summing volts × amps over every rail counts the same energy once
//! per rail it passes through: a 3.3 V load behind an LDO would be counted at 5 V and again at
//! 3.3 V. Here each rail's power is counted once, where it enters the board.
//!
//! * A rail's power is the larger of its own declared V × I and what the regulators it feeds draw
//!   (a declared net current already includes its downstream regulators).
//! * A linear regulator passes the load current: it draws Vin × (Iout + Iq) and dissipates
//!   (Vin − Vout) × Iout + Vin × Iq.
//! * Any other converter draws at least its output power; its losses are not modelled.
//! * The board total is the sum over the rails no regulator on the board feeds.

use crate::requirements::entry_number;
use eak_core::requirements::ReqItemKind;
use eak_core::{ComponentDef, PinType, Project, SymbolInstance};
use eak_engineering::calc::linear_reg_dissipation_w;
use eak_engineering::netlist::{self, Netlist};
use eak_engineering::power::{is_reference_net, net_voltage};
use eak_engineering::rating::QUIESCENT_CURRENT_RATINGS;
use std::collections::{BTreeMap, BTreeSet};

/// What supplies a rail: the rail it is made from, and the linear regulator if it is one.
struct Feed {
    parent: String,
    linear: Option<Linear>,
}

struct Linear {
    refdes: String,
    quiescent_a: f64,
}

pub(crate) struct BoardPower {
    pub total_w: f64,
    /// Dissipation of each linear regulator (reference designator, W).
    pub linear_w: Vec<(String, f64)>,
}

struct Tree {
    /// Declared volts and amps by rail.
    rails: BTreeMap<String, (f64, f64)>,
    /// The feed of each regulated rail.
    feeds: BTreeMap<String, Feed>,
    linear_w: Vec<(String, f64)>,
}

/// A rail name without its `+` or `/` prefix, so requirement rail `3V3` is net `+3V3`.
fn bare(name: &str) -> String {
    name.trim_start_matches(['+', '/']).to_ascii_uppercase()
}

fn is_linear(s: &SymbolInstance, def: &ComponentDef) -> bool {
    [&def.name, &def.category, &def.default_value, &s.value]
        .iter()
        .flat_map(|t| t.split(|c: char| !c.is_ascii_alphanumeric()))
        .any(|w| w.eq_ignore_ascii_case("ldo") || w.eq_ignore_ascii_case("linear"))
}

/// The part's nets on pins of type `t`, reference nets excluded.
fn nets_of(nl: &Netlist, s: &SymbolInstance, def: &ComponentDef, t: PinType) -> Vec<String> {
    let mut out: Vec<String> = def
        .symbol
        .pins
        .iter()
        .filter(|pin| pin.electrical_type == t)
        .filter_map(|pin| nl.pin_net.get(&(s.id.clone(), pin.number.clone())))
        .filter(|n| !is_reference_net(n))
        .cloned()
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Both nets of every inductor: a switching regulator's output pin reaches its rail through one.
fn inductor_nets(p: &Project, nl: &Netlist) -> Vec<(String, String)> {
    let mut out = vec![];
    for s in p.schematic.symbols.values() {
        let Some(def) = p.library.get(&s.component_id) else {
            continue;
        };
        if def.category != "Inductor" {
            continue;
        }
        let nets = nets_of(nl, s, def, PinType::Passive);
        if let [a, b] = nets.as_slice() {
            out.push((a.clone(), b.clone()));
        }
    }
    out
}

impl Tree {
    /// Adds a feed unless the rail has one or it would close a loop.
    fn feed(&mut self, rail: &str, feed: Feed) {
        if self.feeds.contains_key(rail) {
            return;
        }
        let mut at = feed.parent.as_str();
        loop {
            if at == rail {
                return;
            }
            match self.feeds.get(at) {
                Some(up) => at = up.parent.as_str(),
                None => break,
            }
        }
        self.feeds.insert(rail.to_string(), feed);
    }

    fn build(p: &Project) -> Tree {
        let c = &p.constraints;
        let mut rails = BTreeMap::new();
        for (net, &amps) in &c.net_currents_a {
            if let Some(volts) = net_voltage(c, net) {
                rails.insert(net.clone(), (volts.abs(), amps.abs()));
            }
        }
        // Requirement rails, under the name of the net they describe when there is one.
        let nets: BTreeSet<&String> = c
            .net_currents_a
            .keys()
            .chain(c.net_voltages_v.keys())
            .collect();
        let items = p.requirement_set.items.values();
        let mut named: BTreeMap<&str, String> = BTreeMap::new();
        for item in items.filter(|i| i.kind == ReqItemKind::Rail) {
            let net = nets.iter().find(|n| bare(n) == bare(&item.name));
            let key = net.map_or(item.name.clone(), |n| n.to_string());
            named.insert(item.id.as_str(), key.clone());
            let field = |k: &str| item.fields.get(k).and_then(entry_number);
            let volts = c.net_voltages_v.get(&key).copied();
            let amps = c.net_currents_a.get(&key).copied();
            let volts = volts.or_else(|| field("voltage"));
            let amps = amps.or_else(|| field("current_continuous"));
            if let (Some(v), Some(i)) = (volts, amps) {
                rails.entry(key).or_insert((v.abs(), i.abs()));
            }
        }
        rails.retain(|_, (v, _)| *v > 0.0);
        let mut tree = Tree {
            rails,
            feeds: BTreeMap::new(),
            linear_w: vec![],
        };
        tree.schematic_feeds(p);
        // The requirement tree names the parent of rails the schematic does not decide.
        for item in p.requirement_set.items.values() {
            let parent = item.parent.as_deref().and_then(|id| named.get(id));
            let (Some(rail), Some(parent)) = (named.get(item.id.as_str()), parent) else {
                continue;
            };
            if tree.rails.contains_key(rail) && tree.rails.contains_key(parent) {
                let feed = Feed {
                    parent: parent.clone(),
                    linear: None,
                };
                tree.feed(rail, feed);
            }
        }
        tree
    }

    /// Feeds of the parts with a supply input and a supply output pin.
    fn schematic_feeds(&mut self, p: &Project) {
        let nl = netlist::build(p);
        let inductors = inductor_nets(p, &nl);
        for s in p.schematic.symbols.values() {
            let Some(def) = p.library.get(&s.component_id) else {
                continue;
            };
            let outputs = nets_of(&nl, s, def, PinType::PowerOut);
            // The input is the highest rail on the supply pins (an enable or bias rail is lower).
            let mut inputs = nets_of(&nl, s, def, PinType::PowerIn);
            inputs.retain(|n| self.rails.contains_key(n) && !outputs.contains(n));
            let volts = |n: &String| self.rails.get(n).map_or(0.0, |r| r.0);
            let Some(input) = inputs
                .iter()
                .max_by(|a, b| volts(a).total_cmp(&volts(b)))
                .cloned()
            else {
                continue;
            };
            let quiescent = def
                .ratings
                .iter()
                .find(|r| QUIESCENT_CURRENT_RATINGS.contains(&r.name.as_str()) && r.unit == "A");
            for out in outputs {
                let through = inductors.iter().find_map(|(a, b)| {
                    let far = if *a == out {
                        b
                    } else if *b == out {
                        a
                    } else {
                        return None;
                    };
                    self.rails.contains_key(far).then(|| far.clone())
                });
                let rail = if self.rails.contains_key(&out) {
                    out
                } else if let Some(far) = through {
                    far
                } else {
                    continue;
                };
                let linear = is_linear(s, def).then(|| Linear {
                    refdes: s.refdes.clone(),
                    quiescent_a: quiescent.map_or(0.0, |r| r.value.max(0.0)),
                });
                let feed = Feed {
                    parent: input.clone(),
                    linear,
                };
                self.feed(&rail, feed);
            }
        }
    }

    /// Power taken from `rail`: its own loads and every regulator it feeds.
    fn drawn_w(&self, rail: &str, linear_w: &mut Vec<(String, f64)>) -> f64 {
        let (vin, amps) = self.rails.get(rail).copied().unwrap_or((0.0, 0.0));
        let mut fed = 0.0;
        for (child, feed) in self.feeds.iter().filter(|(_, f)| f.parent == rail) {
            let out_w = self.drawn_w(child, linear_w);
            fed += out_w;
            let vout = self.rails.get(child).map_or(0.0, |r| r.0);
            if let (Some(l), true) = (&feed.linear, vout > 0.0) {
                let iout = out_w / vout;
                if let Ok(w) = linear_reg_dissipation_w(vin, vout, iout, l.quiescent_a) {
                    linear_w.push((l.refdes.clone(), w));
                    fed += w;
                }
            }
        }
        fed.max(vin * amps)
    }
}

/// The power the declared rails bring onto the board; `None` without a rail that has both a
/// voltage and a current.
pub(crate) fn board_power(p: &Project) -> Option<BoardPower> {
    let tree = Tree::build(p);
    let mut linear_w = vec![];
    let total_w: f64 = tree
        .rails
        .keys()
        .filter(|r| !tree.feeds.contains_key(*r))
        .map(|r| tree.drawn_w(r, &mut linear_w))
        .sum();
    (total_w > 0.0).then_some(BoardPower { total_w, linear_w })
}
