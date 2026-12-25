//! Part stress (ERC-022..024): each part's ratings against the conditions the declared net
//! voltages and currents put on it, with the derating facts of `eak_engineering::rating`.
//! A part without the rating, or a pin net without the declared value, leaves the rule UNKNOWN
//! naming it; nothing is assumed (a reference net is 0 V by definition). ERC-011 (capacitor
//! voltage) gets the same fail-closed states.

use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::{ComponentDef, PinType, Project, SymbolInstance};
use eak_engineering::calc::parse_value;
use eak_engineering::netlist::Netlist;
use eak_engineering::power::{is_reference_net, net_voltage};
use eak_engineering::rating::{derating, CURRENT_RATINGS, POWER_RATINGS, VOLTAGE_RATINGS};
use eak_engineering::rating::{RECOMMENDED_SUPPLY_RATINGS, SUPPLY_VOLTAGE_RATINGS};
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
            "highest minus lowest declared voltage across the part's pin nets vs its lowest voltage rating: across two nets this is the voltage on the part: above the rating is an error, above the derated limit a warning; across more nets it is an upper bound, and exceeding it is UNKNOWN (capacitors: ERC-011). A supply limit (supply_voltage_max) is compared without derating with the voltage between the part's supply and ground pins only, not with its signal pins; above a recommended operating maximum is a warning",
            src,
        ),
        rule(
            "ERC-023",
            "Part current rating",
            "L, D, Q and F parts: the smaller declared current of a two-net part's nets, else the largest on any pin net (an upper bound: the part may carry less; no-connect pins excluded) vs its derated current rating: within it is a pass, above it UNKNOWN (never FAIL, the part current is not known)",
            src,
        ),
        rule(
            "ERC-024",
            "Resistor power rating",
            "P = ΔV² / R from the declared voltages of the two pin nets vs the power rating; no derating fact on record, so the limit is the rating",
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

/// Findings for ERC-022..024, and per rule (ERC-011 included) the reasons it is UNKNOWN.
pub(crate) fn check(
    p: &Project,
    nl: &Netlist,
    f: &mut Vec<Finding>,
) -> Vec<(&'static str, String)> {
    let volts = |net: &&str| net_voltage(&p.constraints, net);
    let amps = &p.constraints.net_currents_a;
    let mut unknown: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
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
            if !supply || has(def, VOLTAGE_RATINGS) {
                let v = evaluate(s, def, &VOLTAGE, across.clone(), exact, f);
                why.push(("ERC-022", v));
            }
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
            let current = bound.ok_or_else(none);
            let i = evaluate(s, def, &CURRENT, current, false, f);
            why.push(("ERC-023", i));
        }
        if def.category == "Resistor" {
            let power = match (parse_value(&s.value).filter(|r| *r > 0.0), across) {
                (None, _) => Err(format!("value {:?} is not a positive resistance", s.value)),
                (Some(_), _) if nets.len() != 2 => {
                    Err("power is computed for two-terminal resistors only".into())
                }
                (Some(r), Ok(dv)) => Ok(dv * dv / r),
                (Some(_), Err(e)) => Err(e),
            };
            let w = evaluate(s, def, &POWER, power, true, f);
            why.push(("ERC-024", w));
        }
        for (rule, reason) in why {
            if let Some(r) = reason {
                unknown.entry(rule).or_default().push(r);
            }
        }
    }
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
