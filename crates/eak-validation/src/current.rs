//! Current intent (ADR-0088): the findings of DRC-008 and DRC-027 for copper between the power
//! parts of a net, and ERC-033 for power nets whose current nobody declared.

use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::geom::{point_segment_distance, to_mm};
use eak_core::Project;
use eak_engineering::copper::ItemKind;
use eak_engineering::current::{net_currents, Basis, CopperCheck, NetCurrent, GENEROUS_PLATING_UM};
use eak_engineering::ipc;
use eak_engineering::power_path::{self, Kind};
use std::collections::BTreeMap;

/// A neck of a pour that would get hotter than this (°C above ambient) is an error, below it a
/// warning. EAK default.
const NECK_RISE_C: f64 = 40.0;
/// A transistor rated for at least this much (A) is there to switch power.
const POWER_TRANSISTOR_A: f64 = 5.0;
/// Above this rating, or beside a shunt, a net with no known current stops the design.
const HIGH_CURRENT_A: f64 = 10.0;

pub(crate) fn rule_033() -> RuleInfo {
    rule(
        "ERC-033",
        "Current of power nets",
        "every net through a transistor rated 5 A or more, a current shunt or a converter output has a declared current (SetNetCurrent). A warning names the value EAK assumes and its source; with no source it is an error at a shunt or a transistor rated 10 A or more",
        "EAK (ADR-0088)",
    )
}

/// Tracks, vias and necks of pours that cannot carry what flows between the power parts of their net.
pub(crate) fn weak_findings(
    p: &Project,
    currents: &BTreeMap<String, NetCurrent>,
    carried: &CopperCheck,
    f: &mut Vec<Finding>,
) {
    let rise = p.constraints.temp_rise_c;
    for w in &carried.weak {
        let Some(net) = currents.get(&w.net) else {
            continue;
        };
        let severity = match net.basis {
            Basis::ConverterRating => Warning,
            _ => Error,
        };
        let why = format!("{:.2} A ({})", net.amps, net.source);
        let id = &w.object_id;
        let pour = format!(
            "Pour {} over the pads of its power parts (AddZone on each outer layer), or widen the copper. If the current is wrong, set it with SetNetCurrent.",
            w.net
        );
        if let Some(t) = p.pcb.tracks.get(id).filter(|_| w.kind == ItemKind::Track) {
            let oz = p.pcb.board.stackup.copper_oz(t.layer).unwrap_or(0.0);
            let Ok(need) = ipc::trace_width_mm(w.needs_a, !t.layer.is_outer(), oz, rise) else {
                let message = format!(
                    "current sizing for {} failed: no copper weight on {}",
                    w.net,
                    t.layer.name()
                );
                f.push(
                    finding("DRC-008", Error, message, vec![id.clone()], Some(t.a)).fix(format!(
                        "Give {} its copper weight in the stack-up (SetStackup).",
                        t.layer.name()
                    )),
                );
                continue;
            };
            let message = format!(
                "track on {} is {:.3} mm, enough for {:.2} A, but the way between its power parts carries {why}: it needs ≥ {need:.3} mm (IPC-2221, ΔT {rise} °C, {oz} oz; table not verified against standard text)",
                w.net,
                to_mm(t.width),
                w.carries_a
            );
            f.push(
                finding("DRC-008", severity, message, vec![id.clone()], Some(t.a))
                    .mm_min(to_mm(t.width), need)
                    .fix(pour),
            );
        } else if let Some((at, width)) = w.neck {
            let Some(zone) = p.pcb.zones.get(id) else {
                continue;
            };
            let oz = p.pcb.board.stackup.copper_oz(zone.layer).unwrap_or(0.0);
            let inner = !zone.layer.is_outer();
            let hot =
                ipc::temp_rise_c(w.needs_a, width * ipc::MIL_PER_MM, inner, oz).unwrap_or(f64::MAX);
            let need = ipc::trace_width_mm(w.needs_a, inner, oz, rise).unwrap_or(0.0);
            // The formula is for a long track; copper on both sides cools a short neck.
            let severity = if hot > NECK_RISE_C { severity } else { Warning };
            // The track of another net that takes the copper away here.
            let reach = |t: &&eak_core::Track| {
                point_segment_distance(at, t.a, t.b) - (t.width / 2 + zone.clearance) as f64
            };
            let others = p.pcb.tracks.values();
            let cutter = others
                .filter(|t| t.layer == zone.layer && t.net != zone.net)
                .filter(|t| reach(t) <= width * 1e6 + 300_000.0)
                .min_by(|a, b| reach(a).total_cmp(&reach(b)));
            let cut = cutter.map_or(String::new(), |t| {
                format!(" beside track {} ({}), which cuts it", t.id, t.net)
            });
            let message = format!(
                "pour of {} on {} narrows to {width:.2} mm{cut}, enough for {:.2} A, but the way between its power parts carries {why}: ΔT {rise} °C needs {need:.2} mm, and this neck would rise about {hot:.0} °C as a long track (IPC-2221, {oz} oz; table not verified against standard text)",
                w.net,
                zone.layer.name(),
                w.carries_a
            );
            f.push(
                finding("DRC-008", severity, message, vec![id.clone()], Some(at))
                    .key(&format!("neck:{}:{}", at.x, at.y))
                    .mm_min(width, need)
                    .fix(format!(
                        "Widen the pour here: move the tracks and parts that cut it, pour {} on another layer too and join the pours with vias, use heavier copper (SetStackup), or allow a higher temperature rise (SetDesignRules temp_rise_c).",
                        w.net
                    )),
            );
        } else if let Some(v) = p.pcb.vias.get(id) {
            let each = ipc::MIL_PER_MM * to_mm(v.drill);
            let plating = p.constraints.via_plating_um.unwrap_or(GENEROUS_PLATING_UM) / 25.4;
            let count = ipc::vias_required(net.amps, each, plating, rise, 0.8).unwrap_or(1);
            let message = format!(
                "via {id} on {} can carry {:.2} A but {:.2} A has to pass it: the way between the power parts carries {why}",
                w.net, w.carries_a, w.needs_a
            );
            f.push(
                finding("DRC-027", severity, message, vec![id.clone()], Some(v.position))
                    .measured(w.needs_a, "A")
                    .required(Bound::Max, w.carries_a, "A")
                    .fix(format!(
                        "Use {count} vias of this drill side by side (AddVia), or a larger drill, for {}.",
                        w.net
                    )),
            );
        }
    }
}

pub(crate) fn limitations(
    currents: &BTreeMap<String, NetCurrent>,
    carried: &CopperCheck,
) -> Vec<String> {
    let mut out = vec![];
    let assumed: Vec<String> = currents
        .iter()
        .filter(|(_, c)| c.basis != Basis::Declared)
        .map(|(net, c)| format!("{net} {:.2} A ({})", c.amps, c.source))
        .collect();
    if !assumed.is_empty() {
        out.push(format!(
            "DRC-008 and DRC-027 use assumed currents where none is declared: {}. Declare them with SetNetCurrent",
            assumed.join("; ")
        ));
    }
    if !carried.checked.is_empty() {
        let nets: Vec<&str> = carried.checked.iter().map(String::as_str).collect();
        out.push(format!(
            "DRC-008 and DRC-027 check the way between the power parts of {}; the current in a branch to another part, ripple current in capacitors and the split between parallel paths are not checked",
            nets.join(", ")
        ));
    }
    out
}

/// The parts (id, reference) with a contact on one net, and what is not declared there.
type Contacts = (Vec<(String, String)>, Vec<&'static str>);

/// Relay and other switch contacts, by net: the parts, and what is not declared. What a contact
/// switches comes from outside the board and may be mains: nothing here can guess it.
fn contacts(p: &Project) -> BTreeMap<String, Contacts> {
    let nl = eak_engineering::netlist::build(p);
    let c = &p.constraints;
    let mut out: BTreeMap<String, Contacts> = BTreeMap::new();
    for s in p.schematic.symbols.values() {
        let Some(def) = p.library.get(&s.component_id) else {
            continue;
        };
        let relay = format!("{} {} {}", def.category, def.name, def.id).to_ascii_lowercase();
        let rated = def.ratings.iter().any(|r| r.name.contains("contact"));
        if !rated && !relay.contains("relay") {
            continue;
        }
        for pin in &def.symbol.pins {
            let name = pin.name.to_ascii_uppercase();
            let name = name.trim_end_matches(|x: char| x.is_ascii_digit() || x == '_');
            if !matches!(name, "COM" | "NO" | "NC" | "COMMON") {
                continue;
            }
            let Some(net) = nl.pin_net.get(&(s.id.clone(), pin.number.clone())) else {
                continue;
            };
            // A contact wired to nothing carries nothing.
            if nl.pin_net.values().filter(|n| *n == net).count() < 2 {
                continue;
            }
            let mut missing = vec![];
            if eak_engineering::power::net_voltage(c, net).is_none() {
                missing.push("voltage (SetNetVoltage)");
            }
            if !c.net_currents_a.contains_key(net) {
                missing.push("current (SetNetCurrent)");
            }
            if !missing.is_empty() {
                let entry = out.entry(net.clone()).or_default();
                entry.0.push((s.id.clone(), s.refdes.clone()));
                entry.1 = missing;
            }
        }
    }
    out
}

/// ERC-033.
pub(crate) fn undeclared(p: &Project, f: &mut Vec<Finding>) {
    for (net, (parts, missing)) in contacts(p) {
        let names: Vec<&str> = parts.iter().map(|x| x.1.as_str()).collect();
        let missing = missing.join(" and ");
        let message = format!(
            "{net} is switched by a contact of {} and has no declared {missing}: it may carry mains, so its clearance and copper cannot be checked",
            names.join(", ")
        );
        let at = p.schematic.symbols.get(&parts[0].0).map(|s| s.position);
        let objects = parts.iter().map(|x| x.0.clone()).collect();
        let fix = format!("Declare the {missing} of {net}: what the contact switches, at the highest supply it is sold for.");
        f.push(
            finding("ERC-033", Error, message, objects, at)
                .key(&format!("contact:{net}"))
                .fix(fix),
        );
    }
    let path = power_path::of_schematic(p);
    let currents = net_currents(p, &path);
    // Per net: the parts that show it carries a load, and whether they must have a figure.
    let mut nets: BTreeMap<&str, (Vec<&str>, Vec<&str>, bool)> = BTreeMap::new();
    for e in &path.elements {
        let (power, high) = match (e.kind, e.rating_a) {
            (Kind::Shunt, _) => (true, true),
            (Kind::Transistor, Some(a)) => (a >= POWER_TRANSISTOR_A, a >= HIGH_CURRENT_A),
            _ => (false, false),
        };
        for end in e.ends().into_iter().filter(|_| power) {
            let n = nets.entry(&end.net).or_default();
            n.0.push(&e.refdes);
            n.1.push(&e.part);
            n.2 |= high;
        }
    }
    for c in &path.converters {
        for end in c
            .switch
            .iter()
            .chain(&c.outputs)
            .filter(|_| c.output_max_a.is_some_and(|a| a >= 2.0))
        {
            let n = nets.entry(&end.net).or_default();
            n.0.push(&c.refdes);
            n.1.push(&c.part);
        }
    }
    for (net, (names, parts, high)) in nets {
        let declared = p.constraints.net_currents_a.contains_key(net);
        if declared || eak_engineering::power::is_reference_net(net) {
            continue;
        }
        let names = names.join(", ");
        let (severity, message) = match currents.get(net) {
            Some(c) => (
                Warning,
                format!(
                    "{net} is a power net ({names}) without a declared current; EAK works with {:.2} A ({})",
                    c.amps, c.source
                ),
            ),
            None => (
                if high { Error } else { Warning },
                format!("{net} is a power net ({names}) and nothing says how much current it carries: tracks, vias and pours cannot be sized"),
            ),
        };
        let objects: Vec<String> = parts.iter().map(|x| x.to_string()).collect();
        let at = p.schematic.symbols.get(parts[0]).map(|s| s.position);
        f.push(
            finding("ERC-033", severity, message, objects, at)
                .key(net)
                .fix(format!(
                "Set the continuous current: SetNetCurrent {{\"net\": \"{net}\", \"amps\": ...}}."
            )),
        );
    }
}
