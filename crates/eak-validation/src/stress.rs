//! Part stress (ERC-022..024): each part's ratings against the conditions the declared net
//! voltages and currents put on it, with the derating facts of `eak_engineering::rating`.
//! A part without the rating, or a pin net without the declared value, leaves the rule UNKNOWN
//! naming it; nothing is assumed (a reference net is 0 V by definition). ERC-011 (capacitor
//! voltage) gets the same fail-closed states.

use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::{ComponentDef, PinType, Project, SymbolInstance};
use eak_engineering::calc::parse_value;
use eak_engineering::current::{self, Basis};
use eak_engineering::netlist::Netlist;
use eak_engineering::power::{is_reference_net, net_voltage};
use eak_engineering::power_path::{self, Kind};
use eak_engineering::rating::{derating, CURRENT_RATINGS, POWER_RATINGS, VOLTAGE_RATINGS};
use eak_engineering::rating::{
    is_known, INPUT_VOLTAGE_RATINGS, RECOMMENDED_SUPPLY_RATINGS, SUPPLY_VOLTAGE_RATINGS,
};
use eak_engineering::rating::{THETA_JA_RATINGS, TJ_MAX_RATINGS};
use eak_engineering::verify::{self, part_rating, Verdict};
use std::collections::{BTreeMap, BTreeSet};

/// Parts whose rated current is a series (through) current: inductors, diodes, transistors, fuses.
const SERIES_PREFIXES: [&str; 4] = ["L", "D", "Q", "F"];

pub(crate) fn rules() -> Vec<RuleInfo> {
    let src = "EAK; derating facts from eak_engineering::rating (DESK component-selection skill)";
    vec![
        rule(
            "ERC-022",
            "Part voltage rating",
            "highest minus lowest declared voltage across the part's pin nets vs its lowest voltage rating: across two nets this is the voltage on the part: above the rating is an error, above the derated limit a warning; across more nets it is an upper bound, and exceeding it is UNKNOWN (capacitors: ERC-011). A transistor in the current path blocks the voltage between its two power nets, a switch node counting as the highest rail it reaches. A supply limit (supply_voltage_max) is compared without derating with the voltage between the part's supply and ground pins only, not with its signal pins; above a recommended operating maximum is a warning",
            src,
        ),
        rule(
            "ERC-023",
            "Part current rating",
            "L, D, Q and F parts: the smaller declared current of a two-net part's nets, else the largest on any pin net (an upper bound: the part may carry less; no-connect pins excluded) vs its derated current rating: within it is a pass, above it UNKNOWN. A transistor, inductor, fuse or shunt in series between two power nets carries the current of the smaller one, shared equally with equal parts in parallel: above its rating is an error. So is a connector whose contacts together are rated below the current of their net",
            src,
        ),
        rule(
            "ERC-024",
            "Resistor power rating",
            "P = ΔV² / R from the declared voltages of the two pin nets, or I² × R for a shunt in the current path, vs the power rating; no derating fact on record, so the limit is the rating",
            src,
        ),
        rule(
            "ERC-025",
            "Junction temperature",
            "parts with a declared dissipation (part_dissipation_w): Tj = Ta + P·θJA from the declared ambient and the part's theta_ja (°C/W) vs its tj_max (°C)",
            verify::SOURCE_TJ,
        ),
    ]
}

/// The lowest rating of `names` in `unit`; `Err` names a matching rating in another unit.
fn lowest(def: &ComponentDef, names: &[&str], unit: &str) -> Result<Option<f64>, String> {
    let mut best: Option<f64> = None;
    for r in def
        .ratings
        .iter()
        .filter(|r| names.contains(&r.name.as_str()))
    {
        if r.unit != unit {
            return Err(format!(
                "rating {} is in {}, expected {unit}",
                r.name, r.unit
            ));
        }
        best = Some(best.map_or(r.value, |b| b.min(r.value)));
    }
    Ok(best)
}

struct Stress {
    rule: &'static str,
    /// Tells apart two findings of one rule on one part (finding id).
    key: &'static str,
    quantity: &'static str,
    unit: &'static str,
    names: &'static [&'static str],
}

const VOLTAGE: Stress = Stress {
    rule: "ERC-022",
    key: "",
    quantity: "voltage",
    unit: "V",
    names: VOLTAGE_RATINGS,
};
/// No derating fact exists for this quantity, so the limit is the rating itself.
const SUPPLY: Stress = Stress {
    rule: "ERC-022",
    key: "supply",
    quantity: "supply voltage",
    unit: "V",
    names: SUPPLY_VOLTAGE_RATINGS,
};
const INPUT: Stress = Stress {
    rule: "ERC-022",
    key: "input",
    quantity: "input voltage",
    unit: "V",
    names: INPUT_VOLTAGE_RATINGS,
};
/// A maker's standoff voltage is a working voltage: no derating.
const STANDOFF: Stress = Stress {
    rule: "ERC-022",
    key: "standoff",
    quantity: "standoff voltage",
    unit: "V",
    names: &["reverse_standoff_voltage"],
};
const CURRENT: Stress = Stress {
    rule: "ERC-023",
    key: "",
    quantity: "current",
    unit: "A",
    names: CURRENT_RATINGS,
};
const POWER: Stress = Stress {
    rule: "ERC-024",
    key: "",
    quantity: "power",
    unit: "W",
    names: POWER_RATINGS,
};

/// One part, one rule: a finding when the stress exceeds the derated limit, else the UNKNOWN or
/// BLOCKED reason (`None` on a pass). `exact` is false when `applied` is only an upper bound on
/// the part's own stress: exceeding it then proves nothing and is UNKNOWN, never FAIL.
fn evaluate(
    s: &SymbolInstance,
    def: &ComponentDef,
    k: &Stress,
    applied: Result<f64, String>,
    exact: bool,
    f: &mut Vec<Finding>,
) -> Option<String> {
    let rating = match lowest(def, k.names, k.unit) {
        Ok(Some(r)) => r,
        Ok(None) => return Some(format!("{}: no {} rating", s.refdes, k.quantity)),
        Err(e) => return Some(format!("{}: BLOCKED: {e}", s.refdes)),
    };
    let applied = match applied {
        Ok(a) => a,
        Err(why) => return Some(format!("{}: {why}", s.refdes)),
    };
    let (fraction, why) = match derating(&s.refdes, k.quantity) {
        Some(d) => (d.max_fraction, d.source),
        None => (1.0, "no derating fact on record"),
    };
    let c = part_rating(Some(applied), Some(rating), fraction, k.unit);
    match c.verdict {
        Verdict::Pass => None,
        Verdict::Unknown | Verdict::Blocked => Some(format!("{}: {}", s.refdes, c.reason)),
        Verdict::Fail if !exact => Some(format!(
            "{}: the upper bound {:.3} {} exceeds the derated limit {:.3} {}; the part's own {} is not known",
            s.refdes,
            applied.abs(),
            k.unit,
            rating * fraction,
            k.unit,
            k.quantity
        )),
        Verdict::Fail => {
            let (u, q, a) = (k.unit, k.quantity, applied.abs());
            let over = a > rating;
            let (severity, limit) = if over {
                (Error, rating)
            } else {
                (Warning, rating * fraction)
            };
            let message = if over {
                format!(
                    "{} sees {a:.3} {u} but is rated {rating} {u} ({q})",
                    s.refdes
                )
            } else {
                format!(
                    "{} sees {a:.3} {u}, above {:.0} % of its {rating} {u} {q} rating ({why})",
                    s.refdes,
                    fraction * 100.0
                )
            };
            f.push(
                finding(
                    k.rule,
                    severity,
                    message,
                    vec![s.id.clone()],
                    Some(s.position),
                )
                .key(k.key)
                .measured(a, u)
                .required(Bound::Max, limit, u)
                .fix(format!(
                    "Choose a part for {} rated above {:.3} {u}, or correct the declared {q} of its nets if it is overstated.",
                    s.refdes,
                    a / fraction
                )),
            );
            None
        }
    }
}

fn has(def: &ComponentDef, names: &[&str]) -> bool {
    def.ratings.iter().any(|r| names.contains(&r.name.as_str()))
}

/// The voltage between a part's supply pins and its ground, and whether it is exact: with
/// several supply rails the rating may cover only one of them, so the span is an upper bound.
fn supply_span(
    p: &Project,
    nl: &Netlist,
    s: &SymbolInstance,
    def: &ComponentDef,
    nc: &BTreeSet<(&str, &str)>,
) -> (Result<f64, String>, bool) {
    let mut nets = BTreeSet::new();
    for pin in &def.symbol.pins {
        if nc.contains(&(s.id.as_str(), pin.number.as_str())) {
            continue;
        }
        if let Some(net) = nl.pin_net.get(&(s.id.clone(), pin.number.clone())) {
            if pin.electrical_type == PinType::PowerIn || is_reference_net(net) {
                nets.insert(net.as_str());
            }
        }
    }
    if nets.len() < 2 {
        let why = "no connected supply and ground pin pair".to_string();
        return (Err(why), false);
    }
    let (mut lo, mut hi, mut undeclared) = (f64::MAX, f64::MIN, vec![]);
    for net in &nets {
        match net_voltage(&p.constraints, net) {
            Some(v) => (lo, hi) = (lo.min(v), hi.max(v)),
            None => undeclared.push(*net),
        }
    }
    let span = if undeclared.is_empty() {
        Ok(hi - lo)
    } else {
        Err(format!("no declared voltage on {}", undeclared.join(", ")))
    };
    (span, nets.len() == 2)
}

/// ERC-022 for the supply of a part: the hard limit, then the recommended operating maximum.
fn check_supply(
    s: &SymbolInstance,
    def: &ComponentDef,
    span: Result<f64, String>,
    exact: bool,
    f: &mut Vec<Finding>,
) -> Vec<String> {
    let mut why = vec![];
    if has(def, SUPPLY_VOLTAGE_RATINGS) {
        why.extend(evaluate(s, def, &SUPPLY, span.clone(), exact, f));
    }
    let recommended = match lowest(def, RECOMMENDED_SUPPLY_RATINGS, "V") {
        Ok(Some(r)) => r,
        Ok(None) => return why,
        Err(e) => {
            why.push(format!("{}: BLOCKED: {e}", s.refdes));
            return why;
        }
    };
    let volts = match span {
        Ok(v) => v,
        // Already said for the hard limit.
        Err(_) if !why.is_empty() => return why,
        Err(e) => {
            why.push(format!("{}: {e}", s.refdes));
            return why;
        }
    };
    let hard = lowest(def, SUPPLY_VOLTAGE_RATINGS, "V").ok().flatten();
    if volts <= recommended || hard.is_some_and(|h| volts > h) {
        return why;
    }
    if !exact {
        why.push(format!(
            "{}: the upper bound {volts:.3} V exceeds the recommended operating maximum {recommended} V; which rail it covers is not known",
            s.refdes
        ));
        return why;
    }
    f.push(
        finding(
            "ERC-022",
            Warning,
            format!(
                "{} is supplied with {volts:.3} V, above its recommended operating maximum {recommended} V",
                s.refdes
            ),
            vec![s.id.clone()],
            Some(s.position),
        )
        .key("supply-recommended")
        .measured(volts, "V")
        .required(Bound::Max, recommended, "V")
        .fix(format!(
            "Lower the supply of {} to {recommended} V or less, or choose a part specified for it.",
            s.refdes
        )),
    );
    why
}

/// The voltage at the input of a converter: on its pins named VIN or IN, or on every supply pin
/// when none has such a name.
fn input_rail(
    p: &Project,
    nl: &Netlist,
    s: &SymbolInstance,
    def: &ComponentDef,
    nc: &BTreeSet<(&str, &str)>,
) -> Result<f64, String> {
    let named = |pin: &&eak_core::SymbolPin| {
        let name = pin.name.to_ascii_uppercase();
        matches!(name.as_str(), "IN" | "VI") || name.contains("VIN")
    };
    let supply = |pin: &&eak_core::SymbolPin| pin.electrical_type == PinType::PowerIn;
    let pins = || def.symbol.pins.iter();
    let mut found: Vec<_> = pins().filter(named).collect();
    if found.is_empty() {
        found = pins().filter(supply).collect();
    }
    let nets: BTreeSet<&str> = found
        .iter()
        .filter(|pin| !nc.contains(&(s.id.as_str(), pin.number.as_str())))
        .filter_map(|pin| nl.pin_net.get(&(s.id.clone(), pin.number.clone())))
        .map(String::as_str)
        .filter(|n| !is_reference_net(n))
        .collect();
    let mut top: Option<f64> = None;
    for net in &nets {
        let Some(v) = net_voltage(&p.constraints, net) else {
            return Err(format!("no declared voltage on {net}"));
        };
        top = Some(top.map_or(v, |t| t.max(v)));
    }
    top.ok_or_else(|| "no connected input pin".to_string())
}

/// Whether every other pin on `net` belongs to a capacitor: no direct current flows there.
fn only_capacitors(p: &Project, nl: &Netlist, net: &str, but: &str) -> bool {
    let others = nl
        .pin_net
        .iter()
        .filter(|((id, _), n)| n.as_str() == net && id != but);
    let mut parts = others.map(|((id, _), _)| {
        let s = p.schematic.symbols.get(id);
        s.and_then(|s| p.library.get(&s.component_id))
            .map(|d| d.category.as_str())
    });
    let mut any = false;
    parts.all(|c| {
        any = true;
        c == Some("Capacitor")
    }) && any
}

/// ERC-022: a clamp that lets more through, at its rated pulse, than a part on its rail stands.
fn clamp_above_limits(
    p: &Project,
    nl: &Netlist,
    s: &SymbolInstance,
    def: &ComponentDef,
    f: &mut Vec<Finding>,
) {
    let Some(clamp) = rated(def, &["clamping_voltage_max"], "V") else {
        return;
    };
    let own = nl
        .pin_net
        .iter()
        .filter(|((id, _), n)| *id == s.id && !is_reference_net(n));
    let nets: BTreeSet<&String> = own.map(|(_, n)| n).collect();
    let mut weakest: Option<(f64, &SymbolInstance)> = None;
    for ((id, number), net) in &nl.pin_net {
        let part = p.schematic.symbols.get(id).filter(|_| nets.contains(net));
        let Some((part, d)) = part.and_then(|x| Some((x, p.library.get(&x.component_id)?))) else {
            continue;
        };
        let mut pins = d.symbol.pins.iter();
        if !pins.any(|x| x.number == *number && x.electrical_type == PinType::PowerIn) {
            continue;
        }
        // The absolute limit where the library has one.
        let limit = rated(d, &["input_voltage_abs_max"], "V")
            .or_else(|| rated(d, &["supply_voltage_abs_max"], "V"))
            .or_else(|| rated(d, INPUT_VOLTAGE_RATINGS, "V"))
            .or_else(|| rated(d, SUPPLY_VOLTAGE_RATINGS, "V"));
        if let Some(l) = limit.filter(|l| weakest.is_none_or(|w| *l < w.0)) {
            weakest = Some((l, part));
        }
    }
    let Some((limit, part)) = weakest.filter(|w| clamp > w.0) else {
        return;
    };
    let message = format!(
        "{} clamps at up to {clamp} V, but {} on the same rail stands {limit} V",
        s.refdes, part.refdes
    );
    let objects = vec![s.id.clone(), part.id.clone()];
    f.push(
        finding("ERC-022", Warning, message, objects, Some(s.position))
            .key("clamp")
            .measured(clamp, "V")
            .required(Bound::Max, limit, "V")
            .fix("The clamping voltage holds at the rated pulse current; at a smaller surge it is lower. Choose a clamp with a lower clamping voltage, or a part that stands more."),
    );
}

/// Ratings whose name no check reads, one finding per library part in use.
fn unread_ratings(p: &Project, f: &mut Vec<Finding>) {
    let mut seen = BTreeSet::new();
    for s in p.schematic.symbols.values() {
        let Some(def) = p.library.get(&s.component_id) else {
            continue;
        };
        if !seen.insert(&s.component_id) {
            continue;
        }
        let names = def.ratings.iter().map(|r| r.name.as_str());
        let unread: Vec<&str> = names.filter(|n| !is_known(n)).collect();
        if unread.is_empty() {
            continue;
        }
        let message = format!(
            "{} ({}): no check uses the rating {}",
            s.refdes,
            def.id,
            unread.join(", ")
        );
        f.push(
            finding("ERC-022", Info, message, vec![s.id.clone()], Some(s.position))
                .key("unread")
                .fix("If it is a limit, enter it under a name the checks read: voltage_max, vds_max, vce_max, reverse_voltage_max, input_voltage_max, supply_voltage_max, reverse_standoff_voltage, current_max, saturation_current, drain_current_max, forward_current_max, power_max. Otherwise check it by hand."),
        );
    }
}

/// The current through one part, or through one contact of a connector (`kind` is `None`).
struct Through {
    kind: Option<Kind>,
    amps: f64,
    /// False when the figure is only the most the part could carry.
    sure: bool,
}

/// Currents of the parts in the current path, by symbol.
fn series_currents(p: &Project) -> BTreeMap<String, Through> {
    let path = power_path::of_schematic(p);
    let currents = current::net_currents(p, &path);
    let stated = |b: Basis| matches!(b, Basis::Declared | Basis::Requirement | Basis::Connector);
    let nets = |e: &power_path::Element| {
        let (a, b) = (e.a.net.clone(), e.b.net.clone());
        if a < b {
            (a, b)
        } else {
            (b, a)
        }
    };
    let mut out = BTreeMap::new();
    for e in &path.elements {
        let ends = [&e.a, &e.b]
            .into_iter()
            .filter(|x| !is_reference_net(&x.net));
        let known = ends.filter_map(|x| currents.get(&x.net));
        let Some(least) = known.min_by(|a, b| a.amps.total_cmp(&b.amps)) else {
            continue;
        };
        let twins = path
            .elements
            .iter()
            .filter(|o| o.kind == e.kind && nets(o) == nets(e));
        let through = Through {
            kind: Some(e.kind),
            amps: least.amps / twins.count().max(1) as f64,
            sure: stated(least.basis)
                && matches!(
                    e.kind,
                    Kind::Transistor | Kind::Inductor | Kind::Fuse | Kind::Shunt
                ),
        };
        out.insert(e.part.clone(), through);
    }
    for t in &path.terminals {
        // A USB connector is rated for all its supply contacts together, others per contact.
        let part = p
            .schematic
            .symbols
            .get(&t.part)
            .map(|s| s.component_id.to_ascii_uppercase());
        let together = part.is_some_and(|id| id.contains("USB"));
        // The contact that carries most. Another connector on the net may share the load.
        let shares = |net: &str| {
            let on = |o: &&power_path::Terminal| o.ends.iter().any(|x| x.net == net);
            path.terminals.iter().filter(on).count() > 1
        };
        let each = t.ends.iter().filter_map(|end| {
            let c = currents.get(&end.net)?;
            let contacts = if together { 1 } else { end.pads.len().max(1) };
            let amps = c.amps / contacts as f64;
            Some((amps, stated(c.basis) && !shares(&end.net)))
        });
        if let Some((amps, sure)) = each.max_by(|a, b| a.0.total_cmp(&b.0)) {
            let kind = None;
            out.insert(t.part.clone(), Through { kind, amps, sure });
        }
    }
    out
}

/// The voltage each power transistor has to block, by symbol. A switch node has no fixed voltage:
/// it swings up to the highest rail it reaches through transistors, and down to ground.
fn blocked_voltages(p: &Project) -> BTreeMap<String, f64> {
    let path = power_path::of_schematic(p);
    let switches = path.elements.iter().filter(|e| e.kind == Kind::Transistor);
    let switches: Vec<_> = switches.collect();
    let c = &p.constraints;
    let mut high: BTreeMap<&str, f64> = BTreeMap::new();
    for net in switches.iter().flat_map(|e| [&e.a.net, &e.b.net]) {
        if let Some(v) = net_voltage(c, net) {
            high.insert(net, v);
        }
    }
    for _ in 0..switches.len() {
        for e in &switches {
            for (from, to) in [(&e.a.net, &e.b.net), (&e.b.net, &e.a.net)] {
                let known = net_voltage(c, to).is_some();
                if let Some(v) = high.get(from.as_str()).copied().filter(|_| !known) {
                    let top = high.entry(to).or_insert(v);
                    *top = top.max(v);
                }
            }
        }
    }
    let mut out = BTreeMap::new();
    for e in switches {
        let volts = match (net_voltage(c, &e.a.net), net_voltage(c, &e.b.net)) {
            (Some(a), Some(b)) => (a - b).abs(),
            _ => [&e.a.net, &e.b.net]
                .iter()
                .filter_map(|n| high.get(n.as_str()))
                .fold(0.0, |m: f64, v| m.max(v.abs())),
        };
        if volts > 0.0 {
            out.insert(e.part.clone(), volts);
        }
    }
    out
}

/// Findings for ERC-022..024, and per rule (ERC-011 included) the reasons it is UNKNOWN.
pub(crate) fn check(
    p: &Project,
    nl: &Netlist,
    f: &mut Vec<Finding>,
) -> Vec<(&'static str, String)> {
    let volts = |net: &&str| net_voltage(&p.constraints, net);
    let amps = &p.constraints.net_currents_a;
    let mut unknown: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    let through = series_currents(p);
    let blocks = blocked_voltages(p);
    // A pin marked no-connect is driven by nothing outside the part, so it stresses nothing.
    let nc: BTreeSet<(&str, &str)> = p
        .schematic
        .no_connects
        .values()
        .map(|n| (n.symbol_id.as_str(), n.pin.as_str()))
        .collect();
    for s in p.schematic.symbols.values() {
        let Some(def) = p.library.get(&s.component_id) else {
            continue;
        };
        let mut nets: Vec<&str> = def
            .symbol
            .pins
            .iter()
            .filter(|pin| !nc.contains(&(s.id.as_str(), pin.number.as_str())))
            .filter_map(|pin| nl.pin_net.get(&(s.id.clone(), pin.number.clone())))
            .map(String::as_str)
            .collect();
        nets.sort_unstable();
        nets.dedup();
        if nets.len() < 2 {
            continue;
        }
        let undeclared: Vec<&str> = nets
            .iter()
            .copied()
            .filter(|n| volts(n).is_none())
            .collect();
        let vs = nets.iter().filter_map(volts);
        let lo = vs.clone().fold(f64::MAX, f64::min);
        let hi = vs.fold(f64::MIN, f64::max);
        let across = if undeclared.is_empty() {
            Ok(hi - lo)
        } else {
            Err(format!("no declared voltage on {}", undeclared.join(", ")))
        };
        // Across exactly two nets the difference is the voltage on the part; with more it bounds
        // every pin pair, and the rating may cover only one of them.
        let exact = nets.len() == 2;
        // The highest declared voltage of its nets against ground.
        let most = if lo <= hi {
            hi.max(0.0) - lo.min(0.0)
        } else {
            0.0
        };
        let mut why: Vec<(&'static str, Option<String>)> = vec![];
        if def.category == "Capacitor" {
            // ERC-011 checks the value; here only whether it could.
            let rated = def.ratings.iter().any(|r| r.name == "voltage");
            let reason = match (&across, rated) {
                (_, false) => Some(format!("{}: no voltage rating", s.refdes)),
                (Err(e), true) => Some(format!("{}: {e}", s.refdes)),
                (Ok(_), true) => None,
            };
            why.push(("ERC-011", reason));
        } else {
            let supply = has(def, SUPPLY_VOLTAGE_RATINGS) || has(def, RECOMMENDED_SUPPLY_RATINGS);
            if supply {
                let (span, one_rail) = supply_span(p, nl, s, def, &nc);
                let v = check_supply(s, def, span, one_rail, f);
                why.extend(v.into_iter().map(|w| ("ERC-022", Some(w))));
            }
            let input = has(def, INPUT_VOLTAGE_RATINGS);
            if input {
                let rail = input_rail(p, nl, s, def, &nc);
                why.push(("ERC-022", evaluate(s, def, &INPUT, rail, true, f)));
            }
            if !(supply || input) || has(def, VOLTAGE_RATINGS) {
                let fuse = def.category == "Fuse"
                    || s.refdes.starts_with('F') && !s.refdes.starts_with("FB");
                let v = match blocks.get(s.id.as_str()) {
                    // A blown fuse has the whole rail across it.
                    _ if fuse => {
                        let v = evaluate(s, def, &VOLTAGE, Ok(most), true, f);
                        v.or_else(|| Some(format!("{}: {}", s.refdes, across.clone().err()?)))
                    }
                    Some(v) if !exact => evaluate(s, def, &VOLTAGE, Ok(*v), true, f),
                    _ => evaluate(s, def, &VOLTAGE, across.clone(), exact, f),
                };
                why.push(("ERC-022", v));
            }
        }
        if has(def, &["reverse_standoff_voltage"]) {
            // A clamp has to stand the rail it hangs on without conducting.
            // A declared rail may already be too high while another net is not declared.
            let v = evaluate(s, def, &STANDOFF, Ok(most), true, f);
            let open = || Some(format!("{}: {}", s.refdes, across.clone().err()?));
            let v = v.or_else(open);
            clamp_above_limits(p, nl, s, def, f);
            why.push(("ERC-022", v));
        }
        let prefix: String = s
            .refdes
            .chars()
            .take_while(char::is_ascii_alphabetic)
            .collect();
        if SERIES_PREFIXES.contains(&prefix.as_str()) {
            // A two-terminal part's current flows through both nets, so the smaller declared
            // net current bounds it; with more nets only the largest does.
            let declared = nets.iter().filter_map(|n| amps.get(*n).copied());
            let bound = if exact {
                declared.reduce(f64::min)
            } else {
                declared.reduce(f64::max)
            };
            let none = || format!("no declared current on {}", nets.join(", "));
            let own = through
                .get(s.id.as_str())
                .filter(|t| t.sure && t.kind != Some(Kind::Shunt));
            let current = own.map(|t| t.amps).or(bound).ok_or_else(none);
            let i = evaluate(s, def, &CURRENT, current, own.is_some(), f);
            why.push(("ERC-023", i));
        } else if let Some(t) = through.get(s.id.as_str()).filter(|t| t.kind.is_none()) {
            if has(def, CURRENT_RATINGS) {
                let i = evaluate(s, def, &CURRENT, Ok(t.amps), t.sure, f);
                why.push(("ERC-023", i));
            }
        }
        if def.category == "Resistor" {
            let own = through.get(s.id.as_str());
            let shunt = own.filter(|t| t.kind == Some(Kind::Shunt));
            let power = match (parse_value(&s.value).filter(|r| *r > 0.0), across) {
                (Some(r), _) if shunt.is_some() => Ok(shunt.map_or(0.0, |t| t.amps * t.amps * r)),
                (Some(_), _) if nets.iter().any(|n| only_capacitors(p, nl, n, &s.id)) => {
                    Err("in series with a capacitor: its power depends on the frequency".into())
                }
                (Some(r), _) if r <= power_path::SHUNT_MAX_OHM => {
                    Err("a shunt without a known current".into())
                }
                (None, _) => Err(format!("value {:?} is not a positive resistance", s.value)),
                (Some(_), _) if nets.len() != 2 => {
                    Err("power is computed for two-terminal resistors only".into())
                }
                (Some(r), Ok(dv)) => Ok(dv * dv / r),
                (Some(_), Err(e)) => Err(e),
            };
            let w = evaluate(s, def, &POWER, power, shunt.is_none_or(|t| t.sure), f);
            why.push(("ERC-024", w));
        }
        for (rule, reason) in why {
            if let Some(r) = reason {
                unknown.entry(rule).or_default().push(r);
            }
        }
    }
    unread_ratings(p, f);
    unknown
        .into_iter()
        .map(|(rule, mut why)| {
            let more = why.len().saturating_sub(10);
            why.truncate(10);
            let tail = match more {
                0 => String::new(),
                n => format!(" and {n} more"),
            };
            let msg = format!("not evaluated for {}{tail}", why.join("; "));
            (rule, msg)
        })
        .collect()
}

/// The first rating of `names` in `unit` (one of another unit counts as absent).
fn rated(def: &ComponentDef, names: &[&str], unit: &str) -> Option<f64> {
    let r = def
        .ratings
        .iter()
        .find(|r| names.contains(&r.name.as_str()));
    r.filter(|r| r.unit == unit).map(|r| r.value)
}

/// ERC-025: each part with a declared dissipation (`Constraints::part_dissipation_w`) against its
/// junction limit, Tj = Ta + P·θJA. Returns why a declared part was not evaluated. Parts without
/// a declared dissipation are not checked (a listed limitation).
pub(crate) fn junction(p: &Project, f: &mut Vec<Finding>) -> Option<String> {
    let c = &p.constraints;
    let mut why = vec![];
    for (refdes, &watts) in &c.part_dissipation_w {
        let sym = p.schematic.symbols.values().find(|s| &s.refdes == refdes);
        let found = sym.and_then(|s| Some((s, p.library.get(&s.component_id)?)));
        let Some((s, def)) = found else {
            why.push(format!("{refdes}: no such part on the schematic"));
            continue;
        };
        let theta = rated(def, THETA_JA_RATINGS, "°C/W");
        let tj_max = rated(def, TJ_MAX_RATINGS, "°C");
        let ch = verify::junction_temperature(Some(watts), theta, c.ambient_temp_c, tj_max);
        match ch.verdict {
            Verdict::Pass => {}
            Verdict::Fail => {
                let (tj, max) = (ch.value.unwrap_or(0.0), ch.limit.unwrap_or(0.0));
                let msg = format!("{refdes} junction estimate {tj:.1} °C exceeds its {max:.0} °C");
                f.push(
                    finding("ERC-025", Error, msg, vec![s.id.clone()], Some(s.position))
                        .measured(tj, "°C")
                        .required(Bound::Max, max, "°C")
                        .fix(format!(
                            "Lower the dissipation of {refdes}, add copper or airflow to cut its θJA, or choose a part rated hotter."
                        )),
                );
            }
            Verdict::Unknown | Verdict::Blocked => why.push(format!("{refdes}: {}", ch.reason)),
        }
    }
    (!why.is_empty()).then(|| why.join("; "))
}
