//! Declared differential pairs (`Constraints::diff_pairs`, ADR-0055): DRC-024 length skew,
//! DRC-025 gap and DRC-026 differential impedance from the stack-up. A pair with a target impedance
//! but no tolerance or skew limit is judged with EAK's defaults (`pair_rules`). Any other figure the
//! pair does not declare, or a member without tracks, leaves the rule UNKNOWN naming it, never PASS.

use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::geom::to_mm;
use eak_core::{CopperLayer, DiffPairRule, Nm, Point, Project, Track};
use eak_engineering::copper::CopperItem;
use eak_engineering::impedance::{self, coupled_tracks, track_gap as gap};
use eak_engineering::netlen::{lengths, pair_lengths, NetPaths};
use eak_engineering::pair_rules::{
    self, Apart, LEAST_COUPLED_PCT, MAX_UNCOUPLED, MAX_UNCOUPLED_USB2,
};
use eak_engineering::placement_intel::is_ground;
use eak_engineering::route_rules::FanOut;
use eak_engineering::router::MIN_COUPLED_PCT;
use eak_engineering::routing_intel::{undeclared_groups, undeclared_pairs};
use std::collections::BTreeMap;

pub(crate) fn rules() -> Vec<RuleInfo> {
    let src = "Project differential-pair declarations (ADR-0055)";
    vec![
        rule(
            "DRC-024",
            "Differential pair length skew",
            "difference of the members' track lengths between the two parts they share that are farthest apart (branches not counted; a layer change counts the depth between the layers) ≤ the declared max skew; 0.25 mm (EAK default) for a pair with a target impedance and no declared limit",
            src,
        ),
        rule(
            "DRC-025",
            "Differential pair gap",
            "closest edge-to-edge distance between the members' tracks on a shared layer ≥ the declared gap",
            src,
        ),
        rule(
            "DRC-026",
            "Differential pair impedance",
            "each coupled positive-member track farther than 1.8 mm from a pad (a negative track on its layer within twice the declared gap, else twice its width): Zdiff from its width, that gap and the stack-up, within the declared target ± tolerance (±10 % when undeclared); and a declared width and gap that meet the target on at least one signal layer",
            "IPC-2141A eq. 4-9 / 4-10 estimates via eak_engineering::impedance (typically within ±10 % of a field solver); the fabricator's controlled-impedance stack-up is authoritative",
        ),
        rule(
            "DRC-037",
            "Differential pair coupled length",
            format!("≥ {MIN_COUPLED_PCT} % of the members' track length farther than 1.8 mm from their pads has the other member beside it on the same layer, at most 1.5 x the declared gap away, and no stretch over {} mm runs alone; below {LEAST_COUPLED_PCT} % or with a longer stretch an error for a pair with a target impedance. The data lines of USB 2.0 are judged by the stretch alone, up to {} mm. Both members change layer equally often, in vias side by side. Another signal runs at most 5 mm along the pair nearer than 3 times the distance to its plane, 5 times between a transmit and a receive pair (warning). Nets named like a fast pair (USB, HDMI, Ethernet, PCIe, MIPI, LVDS) are declared as one", to_mm(MAX_UNCOUPLED), to_mm(MAX_UNCOUPLED_USB2)),
            "EAK default (engineering judgement, not a standard value)",
        ),
    ]
}

fn tracks<'a>(p: &'a Project, net: &str) -> Vec<&'a Track> {
    p.pcb.tracks.values().filter(|t| t.net == net).collect()
}

pub(crate) fn group_rule() -> RuleInfo {
    rule(
        "DRC-040",
        "Length group",
        "track lengths of the nets of a declared length group, between the two parts they share that are farthest apart (branches not counted), differ by at most the declared tolerance, and their delays by at most the declared max_skew_ps, from the clock where one is named; with neither declared UNKNOWN",
        "Project length-group declarations (ADR-0099); delays from the stack-up: outer layers with the effective permittivity 0.475 er + 0.67 (IPC-2141A), inner layers with er",
    )
}

/// The largest difference in delay: from the clock, or between any two nets.
fn worst_delay<'a>(
    delays: &[(f64, &'a String)],
    clock: Option<&String>,
) -> Option<(f64, &'a String, &'a String)> {
    let from = |x: &&(f64, &String)| clock.is_none_or(|c| c == x.1);
    let pairs = delays
        .iter()
        .filter(from)
        .flat_map(|a| delays.iter().map(move |b| ((b.0 - a.0).abs(), b.1, a.1)));
    pairs
        .filter(|x| x.1 != x.2)
        .max_by(|x, y| x.0.total_cmp(&y.0))
}

/// DRC-040 findings, and why a group could not be judged.
pub(crate) fn check_groups(
    p: &Project,
    copper: &[CopperItem],
    f: &mut Vec<Finding>,
) -> Option<String> {
    let mut unknown = vec![];
    for (base, nets) in undeclared_groups(p) {
        let paths: Vec<NetPaths> = nets.iter().map(|n| NetPaths::of(p, copper, n)).collect();
        let ps: Vec<f64> = lengths(&paths)
            .into_iter()
            .flatten()
            .map(|x| x.ps)
            .collect();
        let most = ps.iter().copied().fold(0.0, f64::max);
        let least = ps.iter().copied().fold(most, f64::min);
        let msg = format!(
            "{base}* ({} nets) is named like a clocked bus with no timing budget: not evaluated, about {:.0} ps between its slowest and its fastest routed net",
            nets.len(),
            most - least
        );
        f.push(
            finding("DRC-040", Info, msg, vec![], None)
                .key(&format!("{base}-undeclared"))
                .fix(format!(
                    "Work out the skew the parts leave (clock period less output delay, setup and flight time) and declare {} with clock_net and max_skew_ps in SetLengthGroup. Do not lengthen tracks without such a budget.",
                    nets.join(", ")
                )),
        );
    }
    for g in &p.constraints.length_groups {
        let nets = g.members();
        let paths: Vec<NetPaths> = nets.iter().map(|n| NetPaths::of(p, copper, n)).collect();
        let lengths = lengths(&paths);
        let bare = |net: &String| !p.pcb.tracks.values().any(|t| &t.net == net);
        let mut known: Vec<(f64, &String)> = vec![];
        let mut timed: Vec<(f64, &String)> = vec![];
        for (net, length) in nets.into_iter().zip(&lengths) {
            match length {
                Some(x) if !bare(net) => {
                    known.push((x.nm, net));
                    timed.push((x.ps, net));
                }
                _ => unknown.push(format!("{}: {net} is not routed end to end", g.name)),
            }
        }
        if let Some((ps, a, b)) = worst_delay(&timed, g.clock_net.as_ref()) {
            match g.max_skew_ps {
                Some(max) if ps > max => {
                    let msg = format!(
                        "length group {}: {a} arrives about {ps:.0} ps apart from {b}, {:.0} ps more than the budget",
                        g.name,
                        ps - max
                    );
                    f.push(
                        finding("DRC-040", Error, msg, vec![], None)
                            .key(&format!("{}-delay", g.name))
                            .measured(ps, "ps")
                            .required(Bound::Max, max, "ps")
                            .fix(format!(
                                "Bring the delays of {a} and {b} within {max:.0} ps (tracks take about 5.5 ps/mm outside and 6.9 ps/mm inside FR-4)."
                            )),
                    );
                }
                None if g.tolerance.is_none() => unknown.push(format!(
                    "{}: no max_skew_ps or tolerance declared; {a} and {b} are about {ps:.0} ps apart",
                    g.name
                )),
                _ => {}
            }
        }
        let Some(tolerance) = g.tolerance else {
            continue;
        };
        known.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (Some(&(low, short)), Some(&(high, long))) = (known.first(), known.last()) else {
            continue;
        };
        if high - low <= tolerance as f64 + 1.0 {
            continue;
        }
        let (spread, max) = (to_mm((high - low) as Nm), to_mm(tolerance));
        let ids = p.pcb.tracks.values().filter(|t| &t.net == short);
        let msg = format!(
            "length group {}: {short} is {spread:.3} mm shorter than {long}",
            g.name
        );
        f.push(
            finding("DRC-040", Error, msg, ids.map(|t| t.id.clone()).collect(), None)
                .key(&g.name)
                .measured(spread, "mm")
                .required(Bound::Max, max, "mm")
                .fix(format!(
                    "Lengthen {short} (AutoRoute adds serpentines where there is room) or shorten {long} until the group is within {max:.3} mm."
                )),
        );
    }
    (!unknown.is_empty()).then(|| unknown.join("; "))
}

/// DRC-024..026 findings for every declared pair, and per rule why a pair was not evaluated.
pub(crate) fn check(
    p: &Project,
    copper: &[CopperItem],
    f: &mut Vec<Finding>,
) -> Vec<(&'static str, String)> {
    let fan_out = FanOut::new(copper);
    let mut unknown: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();
    for pair in &p.constraints.diff_pairs {
        let mut note = |r: &'static str, w: String| unknown.entry(r).or_default().push(w);
        check_pair(p, (copper, &fan_out), pair, f, &mut note);
    }
    for (a, b, ohm) in undeclared_pairs(p) {
        let msg = format!(
            "{a} and {b} are named like a fast differential pair and are not declared as one: spacing, impedance and length are not controlled"
        );
        f.push(
            finding("DRC-037", Warning, msg, vec![], None)
                .key(&format!("{a}/{b}-undeclared"))
                .fix(format!(
                    "Declare {a}/{b} with SetDiffPair and its target_zdiff_ohm (usually {ohm}), then clear the two nets and run AutoRoute again."
                )),
        );
    }
    unknown
        .into_iter()
        .map(|(rule, why)| (rule, why.join("; ")))
        .collect()
}

/// Whether a layer next to `layer` carries a pour. The estimate takes the plane for granted.
fn poured_beside(p: &Project, layer: CopperLayer) -> bool {
    let at = |l| p.pcb.board.stackup.index_of(l);
    let own = at(layer);
    let mut zones = p.pcb.zones.values();
    zones.any(|z| match (own, at(z.layer)) {
        (Some(a), Some(b)) => a.abs_diff(b) == 1,
        _ => false,
    })
}

/// Distance a pair keeps from other signals, in distances to its reference plane, and its transmit
/// pair from its receive pair (EAK defaults: common layout practice, not a standard value).
const SPACING_H: [f64; 2] = [3.0, 5.0];
/// Length a neighbour may run nearer than that.
const NEAR_MM: f64 = 5.0;

/// DRC-037: other signals that run along the pair too close to it.
fn check_neighbours(
    p: &Project,
    fan_out: &FanOut,
    pair: &DiffPairRule,
    members: &[&Track],
    f: &mut Vec<Finding>,
) {
    let stack = &p.pcb.board.stackup;
    let way = |net: &str| {
        let up = net.to_ascii_uppercase();
        (up.contains("TX"), up.contains("RX"))
    };
    let quiet =
        |net: &str| net.is_empty() || is_ground(net) || p.pcb.zones.values().any(|z| z.net == net);
    let mut nets: BTreeMap<&str, Vec<&Track>> = BTreeMap::new();
    for t in p.pcb.tracks.values() {
        if !pair.has(&t.net) && !quiet(&t.net) {
            nets.entry(t.net.as_str()).or_default().push(t);
        }
    }
    let mut close: Vec<(f64, f64, &str)> = vec![];
    for (net, tracks) in nets {
        let (a, b) = (way(&pair.positive), way(net));
        let paired = p.constraints.diff_pairs.iter().any(|d| d.has(net));
        let facing = paired && ((a.0 && b.1) || (a.1 && b.0));
        let times = SPACING_H[usize::from(facing)];
        let (mut sum, mut need) = (0.0, 0.0f64);
        for t in members {
            let Ok(g) = impedance::geometry(stack, t.layer) else {
                continue;
            };
            let apart = times * g.plane_mm();
            sum += fan_out.beside(&[*t], &tracks, (apart * 1e6) as Nm) / 1e6;
            need = need.max(apart);
        }
        if sum > NEAR_MM {
            close.push((sum, need, net));
        }
    }
    close.sort_by(|x, y| y.0.total_cmp(&x.0));
    let Some(&(length, need, net)) = close.first() else {
        return;
    };
    let more = match close.len() {
        1 => String::new(),
        n => format!(" ({} more nets do too)", n - 1),
    };
    let name = format!("{}/{}", pair.positive, pair.negative);
    let msg = format!(
        "pair {name}: {net} runs along it for {length:.1} mm nearer than {need:.2} mm{more}: crosstalk"
    );
    let at = members.first().map(|t| t.a);
    f.push(
        finding("DRC-037", Warning, msg, vec![], at)
            .key(&format!("{name}-neighbour"))
            .fix(format!(
                "Move {net} at least {need:.2} mm (edge to edge) from {name}, or route it on a layer behind a plane."
            )),
    );
}

fn check_pair(
    p: &Project,
    (copper, fan_out): (&[CopperItem], &FanOut),
    pair: &DiffPairRule,
    f: &mut Vec<Finding>,
    note: &mut impl FnMut(&'static str, String),
) {
    let name = format!("{}/{}", pair.positive, pair.negative);
    // DRC-026: the declaration itself, before any track is laid.
    if let (Some(why), Some(target)) = (pair_rules::out_of_band(p, pair), pair.target_zdiff_ohm) {
        let msg =
            format!("pair {name}: the declared size cannot meet {target:.1} Ω differential: {why}");
        let fix = match pair_rules::suggestion(p, pair) {
            Some(size) => format!(
                "Declare {name} with {size}, or leave width and gap out: AutoRoute then works them out. Route the pair again afterwards."
            ),
            None => format!(
                "No width and gap give {target:.1} Ω on this stack-up: change the distance between the signal layer and its plane."
            ),
        };
        f.push(
            finding("DRC-026", Error, msg, vec![], None)
                .key(&format!("{name}-declared"))
                .fix(fix),
        );
    }
    let (pos, neg) = (tracks(p, &pair.positive), tracks(p, &pair.negative));
    if pos.is_empty() || neg.is_empty() {
        for rule in ["DRC-024", "DRC-025", "DRC-026", "DRC-037"] {
            note(rule, format!("{name}: a member has no tracks"));
        }
        // What the stack-up cannot answer is known before a track is laid.
        if pair.target_zdiff_ohm.is_some() {
            if let Some(why) = impedance::unmodelled_text(&p.pcb.board.stackup, true) {
                note("DRC-026", format!("{name}: {why}"));
            }
        }
        return;
    }
    let both: Vec<&Track> = pos.iter().chain(&neg).copied().collect();
    check_neighbours(p, fan_out, pair, &both, f);
    // DRC-024: length skew.
    let ids: Vec<String> = pos.iter().chain(&neg).map(|t| t.id.clone()).collect();
    let ways = pair_lengths(p, copper, &pair.positive, &pair.negative);
    let skew = ways.as_ref().map(|[a, b]| (a.nm - b.nm).abs());
    // DRC-037: a member that changes layers more often than the other leaves it there.
    let split = ways.and_then(|[a, b]| {
        let (na, nb) = (a.changes.len(), b.changes.len());
        if na != nb {
            let at = a.changes.first().or(b.changes.first()).copied();
            return Some((
                format!(
                    "{} changes layer {na} times on its way and {} {nb} times",
                    pair.positive, pair.negative
                ),
                at,
            ));
        }
        let own = p.pcb.vias.values().filter(|v| pair.has(&v.net));
        let widest = own.map(|v| v.diameter).max().unwrap_or(0);
        let pitch = pair.width.unwrap_or(0) + pair.gap.unwrap_or(0);
        // Two vias side by side are at least a via and a gap apart.
        let most = (2 * pitch).max(widest + 2 * pair.gap.unwrap_or(widest)) as f64;
        let alone = |at: &&Point| b.changes.iter().all(|o| o.dist(**at) > most);
        let at = a.changes.iter().find(alone)?;
        Some((
            format!(
                "{} changes layer farther than {:.2} mm from where {} does",
                pair.positive,
                most / 1e6,
                pair.negative
            ),
            Some(*at),
        ))
    });
    if let Some((what, at)) = split {
        let msg = format!("pair {name}: {what}");
        let grade = match pair.target_zdiff_ohm {
            Some(_) => Error,
            None => Warning,
        };
        f.push(
            finding("DRC-037", grade, msg, ids.clone(), at)
                .key(&format!("{name}-layers"))
                .fix(format!(
                    "Route both members of {name} on the same layers, with their vias side by side."
                )),
        );
    }
    match (pair_rules::max_skew(pair), skew) {
        (None, _) => note("DRC-024", format!("{name}: no max skew declared")),
        (_, None) => note(
            "DRC-024",
            format!("{name}: a member's tracks do not join its two ends"),
        ),
        // 1 nm of slack for the rounding of track coordinates.
        (Some(max), Some(skew)) if skew > max as f64 + 1.0 => {
            let skew_mm = to_mm(skew as Nm);
            let msg = format!("pair {name}: members differ in length by {skew_mm:.3} mm");
            let max_mm = to_mm(max);
            f.push(
                finding("DRC-024", Error, msg, ids, None)
                    .key(&name)
                    .measured(skew_mm, "mm")
                    .required(Bound::Max, max_mm, "mm")
                    .fix(format!(
                        "Tune the shorter member of {name} (add length) until the two are within {max_mm:.3} mm."
                    )),
            )
        }
        _ => {}
    }
    // DRC-025: the closest approach of the members on a shared layer.
    let mut closest: Option<(f64, &Track, &Track)> = None;
    for a in &pos {
        for b in neg.iter().filter(|b| b.layer == a.layer) {
            let g = gap(a, b);
            if closest.is_none_or(|c| g < c.0) {
                closest = Some((g, *a, *b));
            }
        }
    }
    match (pair.gap, closest) {
        (None, _) => note("DRC-025", format!("{name}: no gap declared")),
        (Some(_), None) => note("DRC-025", format!("{name}: the members share no layer")),
        // 1 nm of slack for the rounding of track coordinates.
        (Some(want), Some((g, a, b))) if g + 1.0 < want as f64 => {
            let (ta, tb, want_mm) = (&a.id, &b.id, to_mm(want));
            let msg = format!("pair {name}: tracks {ta} and {tb} are closer than the pair gap");
            let objs = vec![ta.clone(), tb.clone()];
            f.push(
                finding("DRC-025", Error, msg, objs, Some(a.a))
                    .key(&name)
                    .mm_min(to_mm(g as Nm), want_mm)
                    .fix(format!(
                        "Space {ta} and {tb} {want_mm:.3} mm apart (edge to edge)."
                    )),
            )
        }
        (Some(_), Some(_)) => {}
    }
    // DRC-037: how much of the pair runs coupled.
    if let Some(want) = pair.gap {
        let run = fan_out.coupled_beyond(&pos, &neg, want);
        let pct = run.0 * 100.0;
        if let Some(apart) = pair_rules::apart(pair, run) {
            let msg = format!(
                "pair {name}: {pct:.0} % of its length beyond the pads' fan-out runs coupled, and one stretch of {:.1} mm does not",
                run.1 / 1e6
            );
            let objs = pos.iter().chain(&neg).map(|t| t.id.clone()).collect();
            let lost = pair.target_zdiff_ohm.is_some() && apart == Apart::Badly;
            let grade = if lost { Error } else { Warning };
            f.push(
                finding("DRC-037", grade, msg, objs, Some(pos[0].a))
                    .key(&name)
                    .measured(pct, "%")
                    .required(Bound::Min, MIN_COUPLED_PCT, "%")
                    .fix(format!(
                        "Place the parts so the pads of {name} face each other, or route the members side by side at the pair gap."
                    )),
            );
        }
    } else {
        note("DRC-037", format!("{name}: no gap declared"));
    }
    // DRC-026: differential impedance of each coupled positive track.
    let (Some(target), Some(tol)) = (pair.target_zdiff_ohm, pair_rules::tolerance_pct(pair)) else {
        note("DRC-026", format!("{name}: no target impedance declared"));
        return;
    };
    // The fan-out at the pads has no controlled impedance: the members come together there.
    let pos: Vec<&Track> = pos.into_iter().filter(|t| !fan_out.holds(t)).collect();
    let coupled = coupled_tracks(&p.pcb.board.stackup, pair.gap, &pos, &neg);
    let none = coupled.is_empty();
    for (a, b, est) in coupled {
        let ohm = match est {
            Err(missing) => {
                let why = format!("{name}: track {} needs {missing}", a.id);
                note("DRC-026", why);
                continue;
            }
            Ok(_) if !poured_beside(p, a.layer) => {
                let layer = a.layer.name();
                note(
                    "DRC-026",
                    format!("{name}: no reference plane, nothing is poured next to {layer}"),
                );
                continue;
            }
            Ok(ohm) => ohm,
        };
        let band = target * tol / 100.0;
        if (ohm - target).abs() > band {
            let (bound, limit) = match ohm > target {
                true => (Bound::Max, target + band),
                false => (Bound::Min, target - band),
            };
            let (ta, tb, layer) = (&a.id, &b.id, a.layer.name());
            let msg = format!(
                "pair {name}: track {ta} is about {ohm:.1} Ω differential, target {target:.1} Ω ± {tol} %"
            );
            let objs = vec![ta.clone(), tb.clone()];
            f.push(
                finding("DRC-026", Error, msg, objs, Some(a.a))
                    .key(&format!("{name}-{ta}"))
                    .measured(ohm, "Ω")
                    .required(bound, limit, "Ω")
                    .fix(format!(
                        "Change the width of {ta} or its gap to {tb} so the pair estimates {target:.1} Ω on {layer}."
                    )),
            );
        }
    }
    if none {
        let why = format!("{name}: no coupled segment outside the fan-out at the pads");
        note("DRC-026", why);
    }
}
