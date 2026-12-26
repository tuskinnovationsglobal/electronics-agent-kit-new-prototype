//! Declared differential pairs (`Constraints::diff_pairs`, ADR-0055): DRC-024 length skew,
//! DRC-025 gap and DRC-026 differential impedance from the stack-up. A pair with a target impedance
//! but no tolerance or skew limit is judged with EAK's defaults (`pair_rules`). Any other figure the
//! pair does not declare, or a member without tracks, leaves the rule UNKNOWN naming it, never PASS.

use crate::report::{finding, rule, Bound, Finding, RuleInfo, Severity::*};
use eak_core::geom::to_mm;
use eak_core::{DiffPairRule, Nm, Project, Track};
use eak_engineering::copper::CopperItem;
use eak_engineering::impedance::{coupled_tracks, track_gap as gap};
use eak_engineering::netlen::{lengths, pair_lengths, NetPaths};
use eak_engineering::pair_rules;
use eak_engineering::route_rules::FanOut;
use eak_engineering::router::MIN_COUPLED_PCT;
use eak_engineering::routing_intel::{undeclared_groups, undeclared_pairs};
use std::collections::BTreeMap;

/// Below this a pair with a target impedance is two single tracks: an error.
const UNCOUPLED_PCT: f64 = 50.0;

pub(crate) fn rules() -> Vec<RuleInfo> {
    let src = "Project differential-pair declarations (ADR-0055)";
    vec![
        rule(
            "DRC-024",
            "Differential pair length skew",
            "difference of the members' track lengths between the two parts they share that are farthest apart (branches and vias not counted) ≤ the declared max skew; 0.25 mm (EAK default) for a pair with a target impedance and no declared limit",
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
            format!("≥ {MIN_COUPLED_PCT} % of the members' track length farther than 1.8 mm from their pads has the other member beside it on the same layer, at most 1.5 x the declared gap away; below {UNCOUPLED_PCT} % an error for a pair with a target impedance. Both members change layer equally often. Nets named like a fast pair (USB, HDMI, Ethernet, PCIe, MIPI, LVDS) are declared as one"),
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
        "track lengths of the nets of a declared length group, between the two parts they share that are farthest apart (branches and vias not counted), differ by at most the declared tolerance; a data bus named like ULPI, RGMII, GMII, DDR, SDRAM or FMC is declared as a group (warning)",
        "Project length-group declarations (ADR-0099)",
    )
}

/// DRC-040 findings, and why a group could not be judged.
pub(crate) fn check_groups(
    p: &Project,
    copper: &[CopperItem],
    f: &mut Vec<Finding>,
) -> Option<String> {
    let mut unknown = vec![];
    for (base, nets) in undeclared_groups(p) {
        let msg = format!(
            "{base}* ({} nets) is named like a bus with matched lengths and is no length group: its lengths are not controlled",
            nets.len()
        );
        f.push(
            finding("DRC-040", Warning, msg, vec![], None)
                .key(&format!("{base}-undeclared"))
                .fix(format!(
                    "Declare {} and the clock or strobe of the bus with SetLengthGroup and the tolerance of the interface, then clear those nets and run AutoRoute again.",
                    nets.join(", ")
                )),
        );
    }
    for g in &p.constraints.length_groups {
        let paths: Vec<NetPaths> = g.nets.iter().map(|n| NetPaths::of(p, copper, n)).collect();
        let lengths = lengths(&paths);
        let bare = |net: &String| !p.pcb.tracks.values().any(|t| &t.net == net);
        let mut known: Vec<(f64, &String)> = vec![];
        for (net, length) in g.nets.iter().zip(&lengths) {
            match length {
                Some(x) if !bare(net) => known.push((x.nm, net)),
                _ => unknown.push(format!("{}: {net} is not routed end to end", g.name)),
            }
        }
        known.sort_by(|a, b| a.0.total_cmp(&b.0));
        let (Some(&(low, short)), Some(&(high, long))) = (known.first(), known.last()) else {
            continue;
        };
        if high - low <= g.tolerance as f64 + 1.0 {
            continue;
        }
        let (spread, max) = (to_mm((high - low) as Nm), to_mm(g.tolerance));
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
        return;
    }
    // DRC-024: length skew.
    let ids: Vec<String> = pos.iter().chain(&neg).map(|t| t.id.clone()).collect();
    let ways = pair_lengths(p, copper, &pair.positive, &pair.negative);
    let skew = ways.as_ref().map(|[a, b]| (a.nm - b.nm).abs());
    // DRC-037: a member that changes layers more often than the other leaves it there.
    if let Some([a, b]) = ways.filter(|[a, b]| a.changes != b.changes) {
        let msg = format!(
            "pair {name}: {} changes layer {} times on its way and {} {} times",
            pair.positive, a.changes, pair.negative, b.changes
        );
        f.push(
            finding("DRC-037", Warning, msg, ids.clone(), None)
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
        let pct = fan_out.coupled_beyond(&pos, &neg, want) * 100.0;
        if pct < MIN_COUPLED_PCT {
            let msg = format!(
                "pair {name}: only {pct:.0} % of its length beyond the pads' fan-out runs coupled"
            );
            let objs = pos.iter().chain(&neg).map(|t| t.id.clone()).collect();
            let lost = pair.target_zdiff_ohm.is_some() && pct < UNCOUPLED_PCT;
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
