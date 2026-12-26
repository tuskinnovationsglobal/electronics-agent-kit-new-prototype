//! Current intent (ADR-0088, ADR-0127): the findings of DRC-008 and DRC-027 for the copper of nets
//! with a known current, ERC-033 for power nets whose current nobody declared, and ERC-036 for
//! declared currents the design contradicts.

use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::geom::{point_segment_distance, to_mm};
use eak_core::{PinFlow, PinType, Project};
use eak_engineering::copper::ItemKind;
use eak_engineering::current::{
    doubts, evidence, Basis, CopperCheck, Evidence, NetCurrent, Unsettled, Weak,
    GENEROUS_PLATING_UM,
};
use eak_engineering::ipc;
use eak_engineering::power_path::{self, Kind};
use eak_engineering::sinks::Place;
use std::collections::{BTreeMap, BTreeSet};

/// A neck of a pour that would get hotter than this (°C above ambient) is an error, below it a
/// warning. EAK default.
const NECK_RISE_C: f64 = 40.0;
/// A transistor rated for at least this much (A) is there to switch power.
const POWER_TRANSISTOR_A: f64 = 5.0;
/// Above this rating, or beside a shunt, a net with no known current stops the design.
const HIGH_CURRENT_A: f64 = 10.0;

/// ERC-036.
pub(crate) const DOUBT: &str = "ERC-036";

pub(crate) fn rule_033() -> RuleInfo {
    rule(
        "ERC-033",
        "Current of power nets",
        "every net through a transistor rated 5 A or more, a current shunt or a converter output has a declared current (SetNetCurrent). Without one the current is unknown: the finding lists what the design says about it, and it is an error at a shunt or a transistor rated 10 A or more",
        "EAK (ADR-0088, ADR-0127)",
    )
}

pub(crate) fn rule_036() -> RuleInfo {
    rule(
        DOUBT,
        "Declared current against the design",
        "a declared current below what a requirement states, or loads that together draw more than their net, are errors. One far below the rating of the parts on the net (fuse under 20 %, connector text under 30 %, contacts of 10 A or more under 2 %, transistors of 10 A or more under 1 %, converter output under 2 %, supply pins under 5 %) is a warning, and the rule stays UNKNOWN until it is corrected or a person accepts it",
        "EAK (ADR-0127)",
    )
}

/// ` (trunk)`, for messages.
fn place(w: &Weak) -> String {
    w.place
        .map_or(String::new(), |x| format!(" ({})", x.name()))
}

/// Tracks, vias and necks of pours that cannot carry the current that passes them.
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
        // Copper beside it could take the rest: it only gets warmer than the design allows.
        let severity = |hot: f64| match w.crowded && hot <= NECK_RISE_C {
            true => Warning,
            false => Error,
        };
        let why = format!("{:.2} A ({})", net.amps, net.source);
        let beside = if w.crowded {
            ". The copper beside it could take more, but the current divides by resistance"
        } else {
            ""
        };
        let id = &w.object_id;
        let pour = format!(
            "Widen it, or pour {} over the pads of its power parts (AddZone on each outer layer). If the current is wrong, correct what the loads draw (SetPinCurrent) or the net carries (SetNetCurrent).",
            w.net
        );
        if let Some(t) = p.pcb.tracks.get(id).filter(|_| w.kind == ItemKind::Track) {
            let oz = p.pcb.board.stackup.copper_oz(t.layer).unwrap_or(0.0);
            let inner = !t.layer.is_outer();
            let Ok(need) = ipc::trace_width_mm(w.needs_a, inner, oz, rise) else {
                f.push(unsized_track(p, &w.net, id));
                continue;
            };
            let width = to_mm(t.width) * ipc::MIL_PER_MM;
            let hot = ipc::temp_rise_c(w.needs_a, width, inner, oz).unwrap_or(f64::MAX);
            let message = format!(
                "track on {}{} is {:.3} mm, enough for {:.2} A, but {:.2} A passes it and needs ≥ {need:.3} mm; the net carries {why}{beside} (IPC-2221, ΔT {rise} °C, {oz} oz; table not verified against standard text)",
                w.net,
                place(w),
                to_mm(t.width),
                w.carries_a,
                w.needs_a
            );
            f.push(
                finding(
                    "DRC-008",
                    severity(hot),
                    message,
                    vec![id.clone()],
                    Some(t.a),
                )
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
            let severity = if hot > NECK_RISE_C { Error } else { Warning };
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
                "pour of {} on {} narrows to {width:.2} mm{cut}, enough for {:.2} A, but {:.2} A has to pass and needs ≥ {need:.2} mm; the net carries {why}. This neck would rise about {hot:.0} °C as a long track, {rise} °C is allowed (IPC-2221, {oz} oz; table not verified against standard text)",
                w.net,
                zone.layer.name(),
                w.carries_a,
                w.needs_a
            );
            f.push(
                finding("DRC-008", severity, message, vec![id.clone()], Some(at))
                    .key(&format!("neck:{}:{}", at.x, at.y))
                    .mm_min(width, need)
                    .fix(format!(
                        "Widen the pour here: move the tracks and parts that cut it, pour {} on another layer too and join the pours with vias, or use heavier copper (SetStackup).",
                        w.net
                    )),
            );
        } else if let Some(v) = p.pcb.vias.get(id) {
            let each = ipc::MIL_PER_MM * to_mm(v.drill);
            let plating = p.constraints.via_plating_um.unwrap_or(GENEROUS_PLATING_UM) / 25.4;
            let count = ipc::vias_required(w.needs_a, each, plating, rise, 0.8).unwrap_or(1);
            let hot = if w.needs_a > 1.5 * w.carries_a {
                f64::MAX
            } else {
                0.0
            };
            let message = format!(
                "via {id} on {}{} can carry {:.2} A but {:.2} A passes it; the net carries {why}{beside}",
                w.net,
                place(w),
                w.carries_a,
                w.needs_a
            );
            f.push(
                finding("DRC-027", severity(hot), message, vec![id.clone()], Some(v.position))
                    .measured(w.needs_a, "A")
                    .required(Bound::Max, w.carries_a, "A")
                    .fix(format!(
                        "Use {count} vias of this drill side by side here (AddVia), or a larger drill, for {}.",
                        w.net
                    )),
            );
        }
    }
    for u in &carried.unsettled {
        let (vias, copper): (Vec<&Weak>, Vec<&Weak>) =
            u.weak.iter().partition(|w| w.kind == ItemKind::Via);
        for (rule, weak) in [("DRC-008", copper), ("DRC-027", vias)] {
            f.extend(open_split(p, u, rule, weak));
        }
    }
}

fn unsized_track(p: &Project, net: &str, id: &str) -> Finding {
    let t = p.pcb.tracks.get(id);
    let layer = t.map_or("its layer".to_string(), |t| t.layer.name());
    let message = format!(
        "current sizing for {net} failed: no allowed temperature rise, or no copper weight on {layer}"
    );
    finding("DRC-008", Error, message, vec![id.into()], t.map(|t| t.a)).fix(format!(
        "Check the declared current for {net}, the temperature rise and the copper weight; current capacity could not be computed from them."
    ))
}

/// One finding for all copper of a net that is large enough or not depending on how the loads
/// share its current. Its id depends on the net alone.
fn open_split(p: &Project, u: &Unsettled, rule: &str, mut weak: Vec<&Weak>) -> Option<Finding> {
    let rise = p.constraints.temp_rise_c;
    let lack = |w: &Weak| w.needs_a / w.carries_a.max(1e-9);
    // Tracks before necks, the worst first.
    weak.sort_by(|a, b| {
        let first = a.neck.is_some().cmp(&b.neck.is_some());
        let first = first.then(lack(b).total_cmp(&lack(a)));
        first.then_with(|| a.object_id.cmp(&b.object_id))
    });
    let worst = *weak.first()?;
    let id = &worst.object_id;
    let count = |of: Place| weak.iter().filter(|w| w.place == Some(of)).count();
    let kinds: Vec<String> = [Place::Trunk, Place::Branch, Place::Stub]
        .into_iter()
        .filter(|x| count(*x) > 0)
        .map(|x| format!("{} {}", count(x), x.name()))
        .collect();
    let kinds = match kinds.is_empty() {
        true => String::new(),
        false => format!(" ({})", kinds.join(", ")),
    };
    let (what, at, example) = if let Some(v) = p.pcb.vias.get(id).filter(|_| rule == "DRC-027") {
        let text = format!(
            "via {id} can carry {:.2} A and may have to carry {:.2} A",
            worst.carries_a, worst.needs_a
        );
        ("via(s)", v.position, text)
    } else if let Some((at, width)) = worst.neck {
        let text = format!(
            "a neck of {width:.2} mm is enough for {:.2} A and may have to carry {:.2} A",
            worst.carries_a, worst.needs_a
        );
        ("track(s) or neck(s) of pours", at, text)
    } else {
        let t = p.pcb.tracks.get(id)?;
        let text = format!(
            "a track of {:.3} mm is enough for {:.2} A and may have to carry {:.2} A",
            to_mm(t.width),
            worst.carries_a,
            worst.needs_a
        );
        ("track(s) or neck(s) of pours", t.a, text)
    };
    let message = format!(
        "{} {what} on {}{kinds} are too small for the most they may carry, and what they do carry is not known: {}. The worst: {example} (IPC-2221, ΔT {rise} °C; table not verified against standard text)",
        weak.len(),
        u.net,
        u.why
    );
    let pins: usize = u.loads.iter().map(|l| l.2.len()).sum();
    let fix = if pins > 0 {
        let some = u.loads.iter().take(6).map(|l| {
            let pins: Vec<&str> = l.2.iter().take(6).map(String::as_str).collect();
            let more = if l.2.len() > 6 { ", ..." } else { "" };
            format!("{} pin {}{more}", l.1, pins.join(", "))
        });
        let some: Vec<String> = some.collect();
        let more = if u.loads.len() > 6 { "; ..." } else { "" };
        format!(
            "Declare the current of {pins} pin(s) on {} with SetPinCurrent: {}{more}. Each piece of copper is then held to what it carries. Else size all of it for the whole current of the net.",
            u.net,
            some.join("; ")
        )
    } else {
        format!(
            "Size this copper of {} for the whole current of the net, or correct that current (SetNetCurrent).",
            u.net
        )
    };
    let mut out = finding(rule, Error, message, vec![], Some(at))
        .key(&format!("split:{}", u.net))
        .fix(fix);
    let mut seen = BTreeSet::new();
    let ids = weak.iter().map(|w| w.object_id.clone());
    out.objects = ids.filter(|id| seen.insert(id.clone())).collect();
    if rule == "DRC-027" {
        let out = out.measured(worst.needs_a, "A");
        return Some(out.required(Bound::Max, worst.carries_a, "A"));
    }
    let (layer, width) = match (worst.neck, p.pcb.tracks.get(id)) {
        (Some((_, width)), _) => (p.pcb.zones.get(id)?.layer, width),
        (None, Some(t)) => (t.layer, to_mm(t.width)),
        _ => return Some(out),
    };
    let oz = p.pcb.board.stackup.copper_oz(layer).unwrap_or(0.0);
    match ipc::trace_width_mm(worst.needs_a, !layer.is_outer(), oz, rise) {
        Ok(need) => Some(out.mm_min(width, need)),
        Err(_) => Some(unsized_track(p, &u.net, id)),
    }
}

/// Why DRC-008 and DRC-027 cannot judge all copper of the nets with a known current.
pub(crate) fn unsolved(p: &Project, carried: &CopperCheck) -> (Option<String>, Option<String>) {
    let nets = &carried.unsolved;
    let why: Vec<String> = nets.iter().map(|(n, why)| format!("{n}: {why}")).collect();
    let copper = (!why.is_empty()).then(|| why.join("; "));
    let c = &p.constraints;
    let declared = |v: &eak_core::Via| c.net_currents_a.contains_key(&v.net);
    let plating = c.via_plating_um.is_none() && p.pcb.vias.values().any(declared);
    let plating = plating.then(|| {
        "missing input: via plating thickness (via_plating_um, SetEngineeringInputs)".to_string()
    });
    let vias: Vec<String> = plating.into_iter().chain(copper.clone()).collect();
    (copper, (!vias.is_empty()).then(|| vias.join("; ")))
}

pub(crate) fn limitations(
    currents: &BTreeMap<String, NetCurrent>,
    carried: &CopperCheck,
) -> Vec<String> {
    let mut out = vec![];
    let judged = |net: &String| carried.checked.contains(net);
    let assumed: Vec<String> = currents
        .iter()
        .filter(|(net, c)| c.basis != Basis::Declared && judged(net))
        .map(|(net, c)| format!("{net} {:.2} A ({})", c.amps, c.source))
        .collect();
    if !assumed.is_empty() {
        out.push(format!(
            "DRC-008 and DRC-027 judge these nets by what the design says about their current, and stay UNKNOWN until it is declared (SetNetCurrent): {}",
            assumed.join("; ")
        ));
    }
    if !carried.checked.is_empty() {
        let nets: Vec<&str> = carried.checked.iter().map(String::as_str).collect();
        out.push(format!(
            "DRC-008 and DRC-027 check the way between the power parts of {}; with a declared net current each track and via is held to what it carries in the resistance network of the copper, from the supplies to the loads (SetPinCurrent), at direct current. Ripple current in capacitors is not checked",
            nets.join(", ")
        ));
    }
    let even = carried.assumed.iter();
    let even: Vec<String> = even
        .map(|(net, parts)| format!("{net}: {}", parts.join(", ")))
        .collect();
    if !even.is_empty() {
        out.push(format!(
            "DRC-008 and DRC-027 assume that the pins of one part share its current evenly, where SetPinCurrent does not say otherwise: {}",
            even.join("; ")
        ));
    }
    out
}

/// What the design says about the current of a net, for messages.
fn says(evidence: &[Evidence]) -> String {
    let all: Vec<&str> = evidence.iter().take(4).map(|e| e.source.as_str()).collect();
    all.join("; ")
}

/// The nets of ERC-033 and ERC-036 with the best figure the design has for their current (A): what
/// a requirement asks, else the strongest rating. For a proposal, never for a check.
pub fn suggested_current(p: &Project, f: &Finding) -> Option<(String, Option<f64>)> {
    let of = |net: &str| crate::report::finding_id(&f.rule_id, &f.objects, net) == f.id;
    let nl = eak_engineering::netlist::build(p);
    let mut nets = nl.nets.values().map(|n| n.name.clone());
    let net = nets.find(|n| of(n) || of(&format!("contact:{n}")))?;
    let path = power_path::of_schematic(p);
    let mut all = evidence(p, &path).remove(&net).unwrap_or_default();
    let stated = !all.is_empty() && all[0].required;
    if !stated {
        // A part cannot carry more than its rating: the smallest one limits the net.
        all.sort_by(|a, b| a.amps.total_cmp(&b.amps));
    }
    Some((net, all.first().map(|e| e.amps)))
}

/// ERC-036. Returns why the rule stays UNKNOWN.
pub(crate) fn doubtful(p: &Project, f: &mut Vec<Finding>) -> Option<String> {
    let path = power_path::of_schematic(p);
    let nl = eak_engineering::netlist::build(p);
    let on = |net: &str| -> Vec<String> {
        let pins = nl.nets.values().find(|n| n.name == net);
        let ids: BTreeSet<String> = pins
            .into_iter()
            .flat_map(|n| n.pins.iter().map(|x| x.symbol_id.clone()))
            .collect();
        ids.into_iter().collect()
    };
    let place = |ids: &[String]| {
        let first = p.schematic.symbols.get(ids.first()?)?;
        Some(first.position)
    };
    let mut open = vec![];
    for d in doubts(p, &path) {
        let objects = on(&d.net);
        // A net nobody drew: nothing to hold.
        if objects.is_empty() {
            continue;
        }
        let e = &d.evidence;
        let (severity, message) = if e.required {
            (Error, format!(
                "{} is declared to carry {} A, but {} states {} A: every current check of this net passes too easily",
                d.net, d.declared_a, e.source, e.amps
            ))
        } else {
            open.push(format!("{} {} A", d.net, d.declared_a));
            (Warning, format!(
                "{} is declared to carry {} A, far below what its parts are made for ({}): every current check of this net passes if that is wrong",
                d.net, d.declared_a, e.source
            ))
        };
        let at = place(&objects);
        f.push(
            finding(DOUBT, severity, message, objects, at)
                .key(&d.net)
                .fix(format!(
                    "Declare the highest continuous current of {} (SetNetCurrent). If {} A is right, a person has to confirm it: the release stays held until then.",
                    d.net, d.declared_a
                )),
        );
    }
    // Loads against their net, and against the supply current of their part.
    let mut drawn: BTreeMap<&str, f64> = BTreeMap::new();
    for (id, pins) in &p.constraints.pin_currents {
        let Some(s) = p.schematic.symbols.get(id) else {
            continue;
        };
        let mut supply = 0.0;
        let mut whole = true;
        let def = p.library.get(&s.component_id);
        for pin in def.iter().flat_map(|d| &d.symbol.pins) {
            let net = nl.pin_net.get(&(id.clone(), pin.number.clone()));
            let Some(net) = net else { continue };
            let ground = eak_engineering::power::is_reference_net(net);
            let own = pins.get(&pin.number);
            if let Some(i) = own.filter(|i| i.flow == PinFlow::Sink) {
                *drawn.entry(net).or_default() += i.amps;
            }
            if pin.electrical_type == PinType::PowerIn && !ground {
                whole &= own.is_some();
                supply += own.map_or(0.0, |i| i.amps);
            }
        }
        let rated = def.and_then(|d| {
            let mut all = d.ratings.iter();
            all.find(|r| r.name == "supply_current_max" && r.unit == "A")
        });
        if let Some(r) = rated.filter(|r| whole && supply < 0.05 * r.value) {
            open.push(format!("{} {supply} A", s.refdes));
            let message = format!(
                "the supply pins of {} are declared to draw {supply} A together, far below its supply current of {} A",
                s.refdes, r.value
            );
            f.push(
                finding(DOUBT, Warning, message, vec![id.clone()], Some(s.position))
                    .key("supply")
                    .fix("Declare the highest current of each supply pin (SetPinCurrent)."),
            );
        }
    }
    for (net, amps) in drawn {
        let Some(&whole) = p.constraints.net_currents_a.get(net) else {
            continue;
        };
        if amps <= whole * 1.01 {
            continue;
        }
        let objects = on(net);
        let at = place(&objects);
        let message = format!(
            "the loads of {net} are declared to draw {amps:.3} A together, but the net only {whole} A"
        );
        f.push(
            finding(DOUBT, Error, message, objects, at)
                .key(&format!("sum:{net}"))
                .fix(format!(
                    "Declare at least {amps:.3} A for {net} (SetNetCurrent), or correct the loads (SetPinCurrent)."
                )),
        );
    }
    (!open.is_empty()).then(|| {
        format!(
            "declared currents far below what the parts are made for, not confirmed by a person: {}",
            open.join(", ")
        )
    })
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
    let known = evidence(p, &path);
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
        let severity = if high { Error } else { Warning };
        let what = "its current is unknown, so its tracks, vias and pours cannot pass";
        let message = match known.get(net) {
            Some(all) => format!(
                "{net} is a power net ({names}) without a declared current: {what}. The design says: {}",
                says(all)
            ),
            None => format!("{net} is a power net ({names}) and nothing says how much current it carries: {what}"),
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
