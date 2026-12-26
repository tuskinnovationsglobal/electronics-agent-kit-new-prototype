//! Who draws the current of a net, who delivers it, and what each track and via of the net carries
//! (ADR-0127).
//!
//! [`ends`] lists the parts that take part in the current of a net. A declared pin current
//! (`SetPinCurrent`) comes first. Without one the library decides: supply pins draw, supply outputs
//! deliver, a series part or a connector may do either, and capacitors, logic inputs, gates, sense
//! and feedback pins and large resistors carry no load current.
//!
//! [`solve`] turns the copper into a resistor network ([`crate::pathres`]) and gives every track and
//! via the least and the most it can carry. The split between loads whose current nobody declared is
//! unknown, but their sum is not: the current of a piece is linear in the split, so its extremes lie
//! where the loads take all they can, one after the other. Only pins of one part share evenly, and
//! that assumption is named.

use crate::copper::{CopperItem, ItemKind, ZoneFill};
use crate::pathres::{self, pad_at, pad_label, resistors, solve_for, Network, Resistors};
use crate::placement_intel::{classify, Role as PartRole};
use crate::power;
use crate::power_path::{self, Kind, PowerPath};
use eak_core::library::SymbolPin;
use eak_core::{ComponentDef, FootprintInstance, Id, PinFlow, PinType, Point, Project};
use std::collections::{BTreeMap, BTreeSet};

/// A resistor of at least this many ohms takes no load current, when no voltage says how much.
const HIGH_OHM: f64 = 1000.0;
/// Loads that together take at most this share of the current of a net are left out.
const SMALL_SHARE: f64 = 0.05;
/// More loads of unknown current than this are not told apart.
const MAX_UNKNOWN: usize = 48;
/// Currents below this (A) are the rounding of the solver.
const NOISE_A: f64 = 1e-6;

/// How sure it is that a part feeds the net. The surest ones present are taken for its supplies.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Feeds {
    /// A supply output, or a pin declared as a source.
    Surely,
    /// A connector or a part in series with the supply.
    Perhaps,
    /// A logic output.
    Weakly,
    Never,
}

/// The pins of one part on a net that share a current.
#[derive(Debug, Clone, PartialEq)]
pub struct End {
    /// Footprint id.
    pub part: Id,
    pub symbol_id: Id,
    pub refdes: String,
    pub pins: Vec<String>,
    pub pads: Vec<String>,
    pub feeds: Feeds,
    /// The pads are one conductor inside the part.
    pub joined: bool,
    /// Declared current of the pins together (A).
    pub amps: Option<f64>,
    /// The most the part takes (A), from a rating or its resistance.
    pub limit_a: Option<f64>,
}

/// Names of pins that measure or steer and take no load current.
fn senses(name: &str) -> bool {
    let name = name.to_ascii_uppercase();
    let mut words = name.split(|c: char| !c.is_ascii_alphanumeric());
    let word = |w: &str| {
        let w = w.trim_end_matches(|c: char| c.is_ascii_digit());
        matches!(
            w,
            "FB" | "SENSE"
                | "SNS"
                | "VSENSE"
                | "VSNS"
                | "ISENSE"
                | "KELVIN"
                | "ADJ"
                | "COMP"
                | "EN"
                | "ENABLE"
                | "PG"
                | "PGOOD"
                | "VREF"
                | "REF"
                | "BIAS"
                | "VBIAS"
        )
    };
    words.any(word)
}

fn rating(def: &ComponentDef, names: &[&str]) -> Option<f64> {
    let good = |v: f64| v.is_finite() && v > 0.0;
    let mut all = def.ratings.iter();
    all.find(|r| names.contains(&r.name.as_str()) && r.unit == "A" && good(r.value))
        .map(|r| r.value)
}

fn pads_on(def: &ComponentDef, fp: &FootprintInstance, pin: &SymbolPin, net: &str) -> Vec<String> {
    let pads = def.pin_map.get(&pin.number).into_iter().flatten();
    pads.filter(|pad| fp.pad_nets.get(*pad).is_some_and(|n| n == net))
        .cloned()
        .collect()
}

/// What an undeclared pin does: its place among the supplies, whether its pads are one conductor
/// and the most it takes. `None` for a pin without load current.
fn role(
    p: &Project,
    path: &PowerPath,
    fp: &FootprintInstance,
    def: &ComponentDef,
    pin: &SymbolPin,
    net: &str,
) -> Option<(Feeds, bool, Option<f64>)> {
    if pin.electrical_type == PinType::NoConnect {
        return None;
    }
    if let Some(c) = path.converters.iter().find(|c| c.part == fp.id) {
        let on = |e: &power_path::End| e.net == net;
        if c.switch.iter().chain(&c.outputs).any(on) {
            return Some((Feeds::Surely, true, c.output_max_a));
        }
    }
    if let Some(e) = path.elements.iter().find(|e| e.part == fp.id) {
        if let Some(far) = e.across(net) {
            // An inductor behind a switch pin is the output of the converter.
            let switched = path.converters.iter().any(|c| {
                c.switch.as_ref().is_some_and(|s| s.net == far.net)
                    && c.inputs.iter().all(|i| i.net != net)
            });
            let feeds = if e.kind == Kind::Inductor && switched {
                Feeds::Surely
            } else {
                Feeds::Perhaps
            };
            // A diode across a coil carries current only while the coil switches off.
            let across = |o: &FootprintInstance| {
                let has = |n: &str| o.pad_nets.values().any(|x| x == n);
                o.id != fp.id && has(net) && has(&far.net)
            };
            if e.kind == Kind::Diode && p.pcb.footprints.values().any(across) {
                return None;
            }
            return Some((feeds, true, None));
        }
    }
    let part = classify(&fp.refdes, Some(def));
    let category = def.category.to_ascii_lowercase();
    if matches!(
        part,
        PartRole::MountingHole | PartRole::Crystal | PartRole::Protection
    ) || category.contains("capacitor")
        || category.contains("test")
        || path.caps.iter().any(|c| c.part == fp.id)
    {
        return None;
    }
    if part == PartRole::Connector {
        let each = rating(def, &["current", "current_max", "contact_current_max"]);
        let pads = fp.pad_nets.values().filter(|n| *n == net).count();
        return Some((Feeds::Perhaps, true, each.map(|a| a * pads.max(1) as f64)));
    }
    let symbol = p.schematic.symbols.get(&fp.symbol_id);
    let value = symbol.map_or(def.default_value.as_str(), |s| s.value.as_str());
    if category.contains("resistor") {
        let Some(ohm) = power_path::ohms(value) else {
            // `0`, `0R`: a link.
            return Some((Feeds::Perhaps, true, None));
        };
        let nets = fp.pad_nets.values();
        let volts = nets.filter_map(|n| power::net_voltage(&p.constraints, n));
        let volts = volts.map(f64::abs).fold(0.0, f64::max);
        return match volts > 0.0 {
            true => Some((Feeds::Never, true, Some(volts / ohm))),
            false if ohm >= HIGH_OHM => None,
            false => Some((Feeds::Never, true, None)),
        };
    }
    if senses(&pin.name) {
        return None;
    }
    match pin.electrical_type {
        PinType::PowerOut => Some((Feeds::Surely, true, rating(def, &["output_current_max"]))),
        PinType::PowerIn => Some((Feeds::Never, false, rating(def, &["supply_current_max"]))),
        PinType::Output | PinType::OpenCollector => Some((Feeds::Weakly, false, None)),
        PinType::Input | PinType::Bidirectional | PinType::NoConnect => None,
        PinType::Passive => {
            let gate = ["G", "GATE", "B", "BASE"];
            let name = pin.name.to_ascii_uppercase();
            let steers = category.contains("transistor") || category.contains("mosfet");
            if steers && gate.contains(&name.as_str()) {
                return None;
            }
            Some((Feeds::Never, false, rating(def, &["forward_current_max"])))
        }
    }
}

/// The parts that take part in the current of `net`, as placed on the board.
pub fn ends(p: &Project, path: &PowerPath, net: &str) -> Vec<End> {
    let mut out: Vec<End> = vec![];
    for fp in p.pcb.footprints.values() {
        if !fp.pad_nets.values().any(|n| n == net) {
            continue;
        }
        let Some(def) = p.library.get(&fp.component_id) else {
            continue;
        };
        let declared = p.constraints.pin_currents.get(&fp.symbol_id);
        let mut rest: Vec<End> = vec![];
        for pin in &def.symbol.pins {
            let pads = pads_on(def, fp, pin, net);
            if pads.is_empty() {
                continue;
            }
            let own = |feeds, joined, amps, limit_a| End {
                part: fp.id.clone(),
                symbol_id: fp.symbol_id.clone(),
                refdes: fp.refdes.clone(),
                pins: vec![pin.number.clone()],
                pads: pads.clone(),
                feeds,
                joined,
                amps,
                limit_a,
            };
            if let Some(i) = declared.and_then(|d| d.get(&pin.number)) {
                if i.amps > 0.0 {
                    let feeds = match i.flow {
                        PinFlow::Source => Feeds::Surely,
                        PinFlow::Sink => Feeds::Never,
                    };
                    out.push(own(feeds, true, Some(i.amps), None));
                }
                continue;
            }
            let Some((feeds, joined, limit_a)) = role(p, path, fp, def, pin, net) else {
                continue;
            };
            match rest.iter_mut().find(|e| e.feeds == feeds) {
                Some(e) => {
                    e.pins.push(pin.number.clone());
                    e.pads.extend(pads);
                }
                None => rest.push(own(feeds, joined, None, limit_a)),
            }
        }
        out.extend(rest);
    }
    out
}

/// Whether an undeclared pad of the net takes no load current, and what a declared one carries (A).
pub fn pad_amps(p: &Project, path: &PowerPath, part: &str, pad: &str) -> Option<f64> {
    let fp = p.pcb.footprints.get(part)?;
    let def = p.library.get(&fp.component_id)?;
    let net = fp.pad_nets.get(pad)?;
    let mut pins = def.symbol.pins.iter();
    let pin = pins.find(|pin| {
        let pads = def.pin_map.get(&pin.number);
        pads.is_some_and(|pads| pads.iter().any(|x| x == pad))
    })?;
    let declared = p.constraints.pin_currents.get(&fp.symbol_id);
    if let Some(i) = declared.and_then(|d| d.get(&pin.number)) {
        let pads = pads_on(def, fp, pin, net).len().max(1);
        return Some(i.amps / pads as f64);
    }
    role(p, path, fp, def, pin, net).is_none().then_some(0.0)
}

/// Where a piece of copper stands in its net.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Nearly all loads lie behind it.
    Trunk,
    Branch,
    /// One pin lies behind it.
    Stub,
}

impl Place {
    pub fn name(self) -> &'static str {
        match self {
            Place::Trunk => "trunk",
            Place::Branch => "branch",
            Place::Stub => "stub",
        }
    }
}

/// What one track or via carries.
#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub least_a: f64,
    pub most_a: f64,
    pub place: Place,
}

/// Who draws how much of the current of a net.
#[derive(Debug, Clone, Default)]
pub struct Demand {
    /// Ends that may deliver the current.
    pub sources: Vec<End>,
    /// Loads with a known current, brought up to the total of the net when nothing else draws.
    pub fixed: Vec<(End, f64)>,
    /// Loads that share `rest_a` in an unknown way, each with the most it takes.
    pub unknown: Vec<(End, f64)>,
    pub rest_a: f64,
}

impl Demand {
    /// The current of `net` (A) told apart by its parts. An error says why it cannot be.
    pub fn of(ends: Vec<End>, total_a: f64) -> Result<Demand, String> {
        let d = Demand::split(ends, total_a, true)?;
        if d.unknown.len() > MAX_UNKNOWN {
            return Err(format!(
                "{} parts draw from it and nobody declared how much each takes",
                d.unknown.len()
            ));
        }
        Ok(d)
    }

    /// The same with every load, or without the small ones.
    fn split(ends: Vec<End>, total_a: f64, leave_small: bool) -> Result<Demand, String> {
        let best = ends.iter().map(|e| e.feeds).min();
        let Some(best) = best.filter(|f| *f != Feeds::Never) else {
            return Err("no part on it is known to feed it".into());
        };
        let feeds = |e: &&End| e.feeds == best;
        let sources: Vec<End> = ends.iter().filter(feeds).cloned().collect();
        // A sure supply draws nothing; of several connectors any may be the load.
        let sinks = ends.iter().filter(|e| e.feeds != Feeds::Surely);
        let (known, open): (Vec<&End>, Vec<&End>) = sinks.partition(|e| e.amps.is_some());
        let mut fixed: Vec<(End, f64)> = known
            .into_iter()
            .map(|e| (e.clone(), e.amps.unwrap_or(0.0)))
            .collect();
        let sum: f64 = fixed.iter().map(|x| x.1).sum();
        let mut rest_a = (total_a - sum).max(0.0);
        let mut unknown: Vec<(End, f64)> = open
            .into_iter()
            .map(|e| (e.clone(), e.limit_a.unwrap_or(f64::INFINITY).min(rest_a)))
            .collect();
        // A pull-up more or less does not matter.
        unknown.sort_by(|a, b| a.1.total_cmp(&b.1));
        let mut small = 0.0;
        let drop = unknown.iter().take_while(|x| {
            small += x.1;
            small <= SMALL_SHARE * total_a
        });
        let drop = drop.count();
        if leave_small && (drop < unknown.len() || !fixed.is_empty()) {
            unknown.drain(..drop);
        }
        let only_source = |e: &End| sources.len() == 1 && sources[0] == *e;
        unknown.retain(|x| !only_source(&x.0));
        if unknown.is_empty() {
            if sum <= 0.0 {
                return Err("no part on it is known to draw current".into());
            }
            // Nobody else draws: the total of the net stands, in the proportion declared.
            let scale = (total_a / sum).max(1.0);
            fixed.iter_mut().for_each(|x| x.1 *= scale);
            rest_a = 0.0;
        }
        let room: f64 = unknown.iter().map(|x| x.1).sum();
        if rest_a > 0.0 && room < rest_a {
            unknown.iter_mut().for_each(|x| x.1 *= rest_a / room);
        }
        Ok(Demand {
            sources,
            fixed,
            unknown,
            rest_a,
        })
    }

    pub fn total_a(&self) -> f64 {
        self.rest_a + self.fixed.iter().map(|x| x.1).sum::<f64>()
    }

    /// The pins whose current would settle the split, when it is open: every load without one.
    pub fn open_ends(&self) -> Vec<&End> {
        let all: Vec<&End> = self.unknown.iter().map(|x| &x.0).collect();
        let known = all.len() < 2 && all.iter().all(|e| e.pins.len() < 2);
        if known {
            vec![]
        } else {
            all
        }
    }

    /// Parts whose pins were taken to share their current evenly.
    pub fn even(&self) -> Vec<String> {
        let shared = self.unknown.iter().filter(|x| !x.0.joined);
        let shared = shared.filter(|x| x.0.pads.len() > 1);
        shared
            .map(|x| format!("{} ({} pins)", x.0.refdes, x.0.pins.len()))
            .collect()
    }
}

/// The currents of a net.
#[derive(Debug, Clone, Default)]
pub struct Solved {
    /// By track or via. One that no known supply reaches has no entry.
    pub segments: BTreeMap<(ItemKind, Id), Segment>,
    /// Pads the copper does not join to a supply yet, as `U1.A3`.
    pub apart: Vec<String>,
}

/// Fill the loads up to `rest` in the order given: the sum of `amps * value`.
fn poured(order: &[(f64, f64)], rest: f64) -> f64 {
    let mut left = rest;
    let mut sum = 0.0;
    for (value, most) in order {
        let amps = most.min(left);
        sum += amps * value;
        left -= amps;
        if left <= 0.0 {
            break;
        }
    }
    sum
}

/// The drop from the supply of a net to one pad of a load (V), over every split of the current
/// nobody declared.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadDrop {
    pub part: Id,
    /// `U1.3`.
    pub to: String,
    pub at: Point,
    pub least_v: f64,
    pub most_v: f64,
}

/// The drops of a net.
#[derive(Debug, Clone)]
pub struct Drops {
    /// Pads of the supply, as `U2.1+U2.2`.
    pub from: String,
    pub loads: Vec<LoadDrop>,
    /// Parts whose undeclared current leaves the split open.
    pub open: Vec<String>,
}

/// Pads of a load and their nodes.
type Pads = Vec<(String, usize)>;

/// The current of `net` its loads are declared to draw together (A).
pub fn declared_a(p: &Project, path: &PowerPath, net: &str) -> f64 {
    let ends = ends(p, path, net).into_iter();
    let loads = ends.filter(|e| e.feeds != Feeds::Surely);
    loads.filter_map(|e| e.amps).sum()
}

/// The drop from the supply of `net` to every load, each drawing its own current. `items` are all
/// its copper items; it has no pour. An error says which input is missing.
pub fn drops(
    p: &Project,
    path: &PowerPath,
    net: &str,
    items: &[&CopperItem],
    total_a: f64,
) -> Result<Drops, String> {
    let c = &p.constraints;
    let ambient = c
        .ambient_temp_c
        .ok_or("missing input: ambient temperature")?;
    let temp_k = ambient + c.temp_rise_c + 273.15;
    let mut all = ends(p, path, net);
    // The only part with a supply output on the net feeds it, a connector too.
    let outputs = pathres::source_pads(p, net);
    if let (1, Some(part)) = (outputs.len(), outputs.keys().next()) {
        let undeclared = all
            .iter_mut()
            .filter(|e| e.part == *part && e.amps.is_none());
        undeclared.for_each(|e| e.feeds = Feeds::Surely);
    }
    let demand = Demand::split(all, total_a, false)?;
    let feeders: BTreeSet<&str> = demand.sources.iter().map(|e| e.refdes.as_str()).collect();
    if feeders.len() != 1 {
        let all: Vec<&str> = feeders.into_iter().collect();
        return Err(format!(
            "missing input: source pad (any of {} may feed the net; declare which with SetPinCurrent)",
            all.join(", ")
        ));
    }
    let Resistors {
        mut dsu,
        pad_node,
        res,
    } = resistors(p, items, &[], temp_k, c.via_plating_um).map_err(|e| e.1)?;
    let pads = |e: &End| -> Pads {
        let node = |pad: &String| pad_node.get(&(e.part.clone(), pad.clone())).copied();
        let found = e.pads.iter().filter_map(|x| Some((x.clone(), node(x)?)));
        found.collect()
    };
    // The supply is one conductor inside its part.
    let source: Vec<(String, usize)> = demand.sources.iter().flat_map(&pads).collect();
    let Some(first) = source.first().map(|x| x.1) else {
        return Err("missing input: source pad (the supply has no pad on the copper)".into());
    };
    source.iter().for_each(|x| dsu.union(first, x.1));
    let fixed = demand.fixed.iter().map(|x| (x, true));
    let loads = fixed.chain(demand.unknown.iter().map(|x| (x, false)));
    let loads: Vec<(&(End, f64), bool, Pads)> =
        loads.map(|(x, known)| (x, known, pads(&x.0))).collect();
    for ((e, _), _, nodes) in &loads {
        if e.joined {
            nodes.windows(2).for_each(|w| dsu.union(w[0].1, w[1].1));
        }
    }
    let mut index: BTreeMap<usize, usize> = BTreeMap::new();
    let mut at = |x: usize| {
        let root = dsu.find(x);
        let next = index.len();
        *index.entry(root).or_insert(next)
    };
    let ground = at(first);
    let edges: Vec<(usize, usize)> = res.iter().map(|r| (at(r.a), at(r.b))).collect();
    let nodes: Vec<Vec<usize>> = loads
        .iter()
        .map(|(_, _, nodes)| nodes.iter().map(|x| at(x.1)).collect())
        .collect();
    let mut g: Network = vec![vec![]; index.len()];
    for ((a, b), r) in edges.iter().zip(&res).filter(|(e, _)| e.0 != e.1) {
        g[*a].push((*b, 1.0 / r.ohm));
        g[*b].push((*a, 1.0 / r.ohm));
    }
    // The voltages one ampere of each load makes, shared evenly by its pads.
    let mut ohms: Vec<Vec<f64>> = vec![];
    for own in &nodes {
        eak_core::budget::checkpoint();
        let mut amps = vec![0.0; g.len()];
        for n in own {
            amps[*n] += 1.0 / own.len() as f64;
        }
        let v = solve_for(&g, &[ground], amps, 1e-10);
        ohms.push(v.ok_or("the network solver did not converge")?);
    }
    let mut out = vec![];
    for (((e, _), _, names), own) in loads.iter().zip(&nodes) {
        for ((pad, _), n) in names.iter().zip(own) {
            let mut fixed_v = 0.0;
            let mut split: Vec<(f64, f64)> = vec![];
            for (((_, amps), known, _), v) in loads.iter().zip(&ohms) {
                match known {
                    true => fixed_v += amps * v[*n],
                    false => split.push((v[*n], *amps)),
                }
            }
            split.sort_by(|a, b| a.0.total_cmp(&b.0));
            let least_v = fixed_v + poured(&split, demand.rest_a);
            split.reverse();
            out.push(LoadDrop {
                part: e.part.clone(),
                to: pad_label(p, &e.part, pad),
                at: pad_at(p, &e.part, pad),
                least_v,
                most_v: fixed_v + poured(&split, demand.rest_a),
            });
        }
    }
    let from: Vec<String> = demand
        .sources
        .iter()
        .flat_map(|e| e.pads.iter().map(|pad| pad_label(p, &e.part, pad)))
        .collect();
    let open: BTreeSet<&str> = demand.unknown.iter().map(|x| x.0.refdes.as_str()).collect();
    Ok(Drops {
        from: from.join("+"),
        loads: out,
        open: open.into_iter().map(String::from).collect(),
    })
}

/// Solve the copper of a net for the currents of `demand`. `items` are all its copper items and
/// `fills` its pours.
pub fn solve(
    p: &Project,
    items: &[&CopperItem],
    fills: &[&ZoneFill],
    demand: &Demand,
    plating_um: f64,
) -> Result<Solved, String> {
    // The split depends on ratios of resistances only, so the temperature does not matter.
    const TEMP_K: f64 = 293.15;
    let Resistors {
        mut dsu,
        pad_node,
        res,
    } = resistors(p, items, fills, TEMP_K, Some(plating_um)).map_err(|e| e.1)?;
    let loads = || {
        let fixed = demand.fixed.iter().map(|x| &x.0);
        fixed.chain(demand.unknown.iter().map(|x| &x.0))
    };
    let pad = |e: &End, pad: &String| pad_node.get(&(e.part.clone(), pad.clone())).copied();
    for e in demand.sources.iter().chain(loads()).filter(|e| e.joined) {
        let nodes: Vec<usize> = e.pads.iter().filter_map(|x| pad(e, x)).collect();
        nodes.windows(2).for_each(|w| dsu.union(w[0], w[1]));
    }
    let mut index: BTreeMap<usize, usize> = BTreeMap::new();
    let mut at = |dsu: &mut crate::pathres::Dsu, x: usize| {
        let root = dsu.find(x);
        let next = index.len();
        *index.entry(root).or_insert(next)
    };
    let edges: Vec<(usize, usize)> = res
        .iter()
        .map(|r| (at(&mut dsu, r.a), at(&mut dsu, r.b)))
        .collect();
    let mut nodes_of = |e: &End| -> Vec<(String, usize)> {
        let found = e.pads.iter().filter_map(|x| Some((x.clone(), pad(e, x)?)));
        let found: Vec<(String, usize)> = found.collect();
        let mut out: Vec<(String, usize)> = vec![];
        for (name, n) in found {
            let node = at(&mut dsu, n);
            // Pads that are one conductor count once.
            if !e.joined || out.is_empty() {
                out.push((name, node));
            }
        }
        out
    };
    let sources: Vec<Vec<(String, usize)>> = demand.sources.iter().map(&mut nodes_of).collect();
    let fixed: Vec<Vec<(String, usize)>> = demand.fixed.iter().map(|x| nodes_of(&x.0)).collect();
    let unknown: Vec<Vec<(String, usize)>> =
        demand.unknown.iter().map(|x| nodes_of(&x.0)).collect();
    let mut g: Network = vec![vec![]; index.len()];
    for ((a, b), r) in edges.iter().zip(&res).filter(|(e, _)| e.0 != e.1) {
        g[*a].push((*b, 1.0 / r.ohm));
        g[*b].push((*a, 1.0 / r.ohm));
    }
    // Connected parts of the copper.
    let mut part = vec![usize::MAX; g.len()];
    let mut parts = 0;
    for start in 0..g.len() {
        if part[start] != usize::MAX {
            continue;
        }
        part[start] = parts;
        let mut stack = vec![start];
        while let Some(n) = stack.pop() {
            for &(m, _) in &g[n] {
                if part[m] == usize::MAX {
                    part[m] = parts;
                    stack.push(m);
                }
            }
        }
        parts += 1;
    }

    let mut out = Solved::default();
    for here in 0..parts {
        let inside = |ends: &[Vec<(String, usize)>]| -> Vec<Vec<usize>> {
            let keep = |e: &Vec<(String, usize)>| {
                let nodes = e.iter().map(|x| x.1).filter(|n| part[*n] == here);
                nodes.collect::<Vec<usize>>()
            };
            ends.iter().map(keep).collect()
        };
        let (src, fix, unk) = (inside(&sources), inside(&fixed), inside(&unknown));
        let Some(ground) = src.iter().flatten().next().copied() else {
            continue;
        };
        let run = |amps: Vec<f64>| {
            solve_for(&g, &[ground], amps, 1e-8)
                .ok_or_else(|| "the network solver did not converge".to_string())
        };
        // One ampere into an end, shared evenly by its pads.
        let unit = |nodes: &[usize]| -> Result<Option<Vec<f64>>, String> {
            if nodes.is_empty() {
                return Ok(None);
            }
            let mut amps = vec![0.0; g.len()];
            for n in nodes {
                amps[*n] += 1.0 / nodes.len() as f64;
            }
            run(amps).map(Some)
        };
        let from: Vec<Option<Vec<f64>>> = src.iter().map(|n| unit(n)).collect::<Result<_, _>>()?;
        // A connector may be a supply and a load: solve it once.
        let mut into: Vec<Option<Vec<f64>>> = vec![];
        for (k, nodes) in unk.iter().enumerate() {
            let twin = demand
                .sources
                .iter()
                .position(|s| *s == demand.unknown[k].0);
            into.push(match twin {
                Some(s) => from[s].clone(),
                None => unit(nodes)?,
            });
        }
        let mut drawn = vec![0.0; g.len()];
        let mut counted = vec![0.0; g.len()];
        let mut fixed_a = 0.0;
        let mut fixed_pins = 0.0;
        for (nodes, (_, amps)) in fix.iter().zip(&demand.fixed) {
            for n in nodes {
                drawn[*n] += amps / nodes.len() as f64;
                counted[*n] += 1.0;
                fixed_pins += 1.0;
            }
            if !nodes.is_empty() {
                fixed_a += amps;
            }
        }
        let drawn = run(drawn)?;
        let counted = run(counted)?;
        // Declared supplies share the current as declared.
        let given: Vec<Option<f64>> = demand.sources.iter().map(|s| s.amps).collect();
        let feeding: Vec<Vec<f64>> = if given.iter().all(Option::is_some) {
            let mut mix = vec![0.0; g.len()];
            let mut sum = 0.0;
            for (v, amps) in from.iter().zip(&given) {
                let (Some(v), Some(amps)) = (v, amps) else {
                    continue;
                };
                mix.iter_mut().zip(v).for_each(|(m, x)| *m += amps * x);
                sum += amps;
            }
            mix.iter_mut().for_each(|m| *m /= sum);
            vec![mix]
        } else {
            from.iter().flatten().cloned().collect()
        };
        let present: Vec<Option<usize>> = if feeding.len() == from.iter().flatten().count() {
            let there = (0..from.len()).filter(|k| from[*k].is_some());
            there.map(Some).collect()
        } else {
            vec![None]
        };
        for (edge, r) in edges.iter().zip(&res).filter(|(e, _)| part[e.0] == here) {
            let Some(of) = r.of.clone() else { continue };
            let amps = |v: &[f64]| (v[edge.0] - v[edge.1]) / r.ohm;
            let (fixed_here, pins_here) = (amps(&drawn), amps(&counted));
            // Several sure supplies may feed at once and cancel each other in a piece between them.
            let mixed = feeding.len() > 1 && demand.sources[0].feeds == Feeds::Surely;
            let mut ranges: Vec<(f64, f64)> = vec![];
            let mut behind: f64 = 0.0;
            let mut all_pins: f64 = 1.0;
            for (source, own) in feeding.iter().zip(&present) {
                let source = amps(source);
                let mut split: Vec<(f64, f64)> = vec![];
                let mut pins = (fixed_pins * source - pins_here).abs();
                let mut all = fixed_pins;
                for (k, v) in into.iter().enumerate() {
                    let same = own.is_some_and(|s| demand.sources[s] == demand.unknown[k].0);
                    let Some(v) = v.as_ref().filter(|_| !same) else {
                        continue;
                    };
                    let i = amps(v);
                    split.push((i, demand.unknown[k].1));
                    pins += (source - i).abs() * unk[k].len() as f64;
                    all += unk[k].len() as f64;
                }
                let room: f64 = split.iter().map(|x| x.1).sum();
                let rest = demand.rest_a.min(room);
                let base = (fixed_a + rest) * source - fixed_here;
                split.sort_by(|a, b| a.0.total_cmp(&b.0));
                let high = base - poured(&split, rest);
                split.reverse();
                ranges.push((base - poured(&split, rest), high));
                if pins > behind {
                    (behind, all_pins) = (pins, all);
                }
            }
            if mixed {
                let low = ranges.iter().map(|x| x.0).fold(f64::INFINITY, f64::min);
                let high = ranges.iter().map(|x| x.1).fold(f64::NEG_INFINITY, f64::max);
                ranges = vec![(low, high)];
            }
            let least = |(low, high): &(f64, f64)| match *low <= 0.0 && *high >= 0.0 {
                true => 0.0,
                false => low.abs().min(high.abs()),
            };
            let most = |(low, high): &(f64, f64)| low.abs().max(high.abs());
            let round = |amps: f64| (amps / NOISE_A).round() * NOISE_A;
            let least_a = round(ranges.iter().map(least).fold(f64::INFINITY, f64::min));
            let most_a = round(ranges.iter().map(most).fold(0.0, f64::max));
            let place = if behind >= 0.9 * all_pins {
                Place::Trunk
            } else if behind <= 1.5 {
                Place::Stub
            } else {
                Place::Branch
            };
            let next = Segment {
                least_a,
                most_a,
                place,
            };
            // An object in several pieces is as good as its worst one.
            match out.segments.get_mut(&of) {
                Some(s) => {
                    s.least_a = s.least_a.max(least_a);
                    if most_a > s.most_a {
                        (s.most_a, s.place) = (most_a, place);
                    }
                }
                None => {
                    out.segments.insert(of, next);
                }
            }
        }
    }
    let mut fed = vec![false; parts];
    for (_, n) in sources.iter().flatten() {
        fed[part[*n]] = true;
    }
    for (e, nodes) in loads().zip(fixed.iter().chain(&unknown)) {
        let away = nodes.iter().filter(|(_, n)| !fed[part[*n]]);
        out.apart
            .extend(away.map(|(pad, _)| format!("{}.{pad}", e.refdes)));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::BoardGeometry;
    use eak_core::geom::mm;
    use eak_core::{CopperLayer, Point, Rotation, Side, Track, Zone};

    /// A terminal with `pad` on VIN at (`x`, `y`), the other one on ground.
    fn terminal(p: &mut Project, refdes: &str, pad: &str, x: f64, y: f64) {
        let def = eak_core::builtin::get("TERM_1x02_P5.08").unwrap();
        let at = def.footprint.pads.iter().find(|d| d.number == pad).unwrap();
        let at = at.position;
        let net = |n: &str| if n == pad { "VIN" } else { "GND" };
        let fp = FootprintInstance {
            id: format!("fp_{refdes}"),
            symbol_id: format!("sym_{refdes}"),
            component_id: def.id.clone(),
            refdes: refdes.into(),
            position: Point::new(mm(x) - at.x, mm(y) - at.y),
            rotation: Rotation::R0,
            side: Side::Top,
            locked: false,
            pad_nets: ["1", "2"].map(|n| (n.into(), net(n).into())).into(),
        };
        p.library.insert(def.id.clone(), def);
        p.pcb.footprints.insert(fp.id.clone(), fp);
    }

    fn track(p: &mut Project, id: &str, width: f64, a: (f64, f64), b: (f64, f64)) {
        let t = Track {
            id: id.into(),
            layer: CopperLayer::Top,
            width: mm(width),
            a: Point::mm(a.0, a.1),
            b: Point::mm(b.0, b.1),
            net: "VIN".into(),
            arc_deg: None,
        };
        p.pcb.tracks.insert(id.into(), t);
    }

    fn pour(p: &mut Project, id: &str, x: (f64, f64), y: (f64, f64)) {
        let zone = Zone {
            id: id.into(),
            layer: CopperLayer::Top,
            net: "VIN".into(),
            outline: [(x.0, y.0), (x.1, y.0), (x.1, y.1), (x.0, y.1)]
                .map(|(x, y)| Point::mm(x, y))
                .to_vec(),
            clearance: 200_000,
        };
        p.pcb.zones.insert(id.into(), zone);
    }

    /// Two terminals 30 mm apart.
    fn feed() -> Project {
        let mut p = Project::new("mesh");
        p.pcb.board.outline = [(-10.0, -20.0), (60.0, -20.0), (60.0, 30.0), (-10.0, 30.0)]
            .map(|(x, y)| Point::mm(x, y))
            .to_vec();
        terminal(&mut p, "J1", "2", 10.0, 5.0);
        terminal(&mut p, "J2", "1", 40.0, 5.0);
        p
    }

    fn amps(p: &Project, total: f64) -> BTreeMap<String, f64> {
        let geo = BoardGeometry::build(p);
        let items: Vec<&CopperItem> = geo.copper.iter().filter(|i| i.net == "VIN").collect();
        let fills: Vec<&ZoneFill> = geo.fills.iter().filter(|f| f.net == "VIN").collect();
        let ends = ends(p, &power_path::of_board(p), "VIN");
        let demand = Demand::of(ends, total).unwrap();
        let solved = solve(p, &items, &fills, &demand, 25.0).unwrap();
        assert!(solved.apart.is_empty(), "{:?}", solved.apart);
        let mut out = BTreeMap::new();
        for ((_, id), s) in solved.segments {
            assert!((s.least_a - s.most_a).abs() < 1e-3, "{id}: {s:?}");
            out.insert(id, s.most_a);
        }
        out
    }

    /// Two equal bridges between two pours, in mirror image: each carries half.
    #[test]
    fn equal_bridges_between_two_pours_share_the_current() {
        let mut p = feed();
        pour(&mut p, "left", (0.0, 20.0), (-5.0, 15.0));
        pour(&mut p, "right", (30.0, 50.0), (-5.0, 15.0));
        track(&mut p, "low", 1.0, (18.0, 0.0), (32.0, 0.0));
        track(&mut p, "high", 1.0, (18.0, 10.0), (32.0, 10.0));
        let i = amps(&p, 3.0);
        assert!((i["low"] - 1.5).abs() < 0.05, "{i:?}");
        assert!((i["low"] + i["high"] - 3.0).abs() < 0.01, "{i:?}");
    }

    /// A pour 10 mm wide beside a track of 1 mm between two wide bars. In squares of copper: about
    /// 2.6 through the pour (24 mm between the bars, and the way along them) and 33 through the
    /// track, so the track takes 3 A x 2.6 / 35.6 = 0.22 A.
    #[test]
    fn a_pour_and_a_track_beside_it_divide_the_current_by_resistance() {
        let mut p = feed();
        pour(&mut p, "pour", (10.0, 40.0), (0.0, 10.0));
        track(&mut p, "bar1", 6.0, (10.0, -4.0), (10.0, 10.0));
        track(&mut p, "bar2", 6.0, (40.0, -4.0), (40.0, 10.0));
        track(&mut p, "track", 1.0, (10.0, -4.0), (40.0, -4.0));
        let i = amps(&p, 3.0);
        assert!((0.18..0.26).contains(&i["track"]), "{i:?}");
    }

    #[test]
    fn a_net_without_a_supply_is_not_solved() {
        let mut p = feed();
        p.pcb.footprints.clear();
        assert!(Demand::of(ends(&p, &power_path::of_board(&p), "VIN"), 1.0).is_err());
    }

    #[test]
    fn names_of_pins_that_measure() {
        for name in ["FB", "FB1", "VSENSE", "OUT_SNS", "EN", "V_REF", "ADJ"] {
            assert!(senses(name), "{name}");
        }
        for name in ["VIN", "VDD", "VOUT", "A1", "BAT", "SW"] {
            assert!(!senses(name), "{name}");
        }
    }
}
