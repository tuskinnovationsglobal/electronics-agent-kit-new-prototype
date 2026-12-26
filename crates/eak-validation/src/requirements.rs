//! Executable requirements traceability, IEC-style creepage/clearance, and thermal
//! power-density validation rules.
//!
//! Binds `Project::requirement_set` (`eak_core::requirements::RequirementSet`) directly to
//! deterministic `eak-validation` rules so every declared rail voltage, current limit,
//! impedance target, and creepage/clearance requirement produces an explicit Pass / Fail /
//! Unknown proof in `Report`. An UNKNOWN or conflicting value is never evaluated. A recorded but
//! unconfirmed value (NEEDS_CONFIRMATION) is evaluated, and its result is never a Pass: the proof
//! needs a person, and DRC-031 warns with the list of unconfirmed values.

use crate::power_tree;
use crate::report::{Bound, Finding, Report, RuleInfo, Severity};
use crate::state::CheckState;
use eak_core::geom::to_mm;
use eak_core::requirements::{is_domain_path, ReqEntry, ReqItemKind, ReqStatus, ReqUnit, ReqValue};
use eak_core::{CopperLayer, Project};
use eak_engineering::clearance;
use eak_engineering::impedance;
use eak_engineering::power::net_voltage;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

pub(crate) const DRC_030_PARAMETERS: &str = "heat on the board within 150 mW/cm² (<70 °C) / 100 mW/cm² (≥70 °C), a natural-convection budget; heat is part_dissipation_w where declared, linear regulators (LDO or linear in the part name) at (Vin − Vout) × Iout + Vin × Iq, and I²R of shunts. Power that rails only deliver is not counted as heat; UNKNOWN when it could exceed the budget and the losses are not declared. Copper losses are not included";
pub(crate) const DRC_031_PARAMETERS: &str = "Rail voltage, continuous current, and NetClass target_z0_ohm matched to constraints/PCB; an unconfirmed value is compared and warned about, never passed";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequirementProof {
    pub id: String,
    pub category: String,
    pub target: String,
    pub verdict: CheckState,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct RequirementTraceReport {
    pub proofs: Vec<RequirementProof>,
    pub unknown_reasons: Vec<String>,
}

fn req_finding(
    rule_id: &str,
    severity: Severity,
    message: String,
    objects: Vec<String>,
) -> Finding {
    let id = crate::report::finding_id(rule_id, &objects, &message);
    Finding {
        id,
        rule_id: rule_id.into(),
        severity,
        message,
        objects,
        location: None,
        measured: None,
        required: None,
        suggested_fix: Some(
            "Update RequirementSet or design constraints to resolve this mismatch.".into(),
        ),
    }
}

/// A recorded value nobody has confirmed yet (and not in conflict).
fn unconfirmed(entry: &ReqEntry) -> bool {
    entry.status == ReqStatus::NeedsConfirmation && entry.conflicts.is_empty()
}

fn evaluable(entry: &ReqEntry) -> bool {
    matches!(entry.status, ReqStatus::Confirmed | ReqStatus::Derived) || unconfirmed(entry)
}

/// The value the checks compute with: confirmed, derived, or recorded and unconfirmed.
pub(crate) fn entry_number(entry: &ReqEntry) -> Option<f64> {
    if !evaluable(entry) {
        return None;
    }
    match entry.value.as_ref()? {
        ReqValue::Number { value, unit, .. } => Some(scale_to_si(*value, *unit)),
        ReqValue::Range {
            nom,
            max,
            min,
            unit,
        } => nom.or(*max).or(*min).map(|v| scale_to_si(v, *unit)),
        _ => None,
    }
}

fn entry_range_max(entry: &ReqEntry) -> Option<f64> {
    if !evaluable(entry) {
        return None;
    }
    match entry.value.as_ref()? {
        ReqValue::Number { value, unit, .. } => Some(scale_to_si(*value, *unit)),
        ReqValue::Range {
            max,
            nom,
            min,
            unit,
        } => max.or(*nom).or(*min).map(|v| scale_to_si(v, *unit)),
        _ => None,
    }
}

fn scale_to_si(v: f64, unit: ReqUnit) -> f64 {
    match unit {
        ReqUnit::Millivolt | ReqUnit::Milliampere | ReqUnit::Milliwatt => v * 1e-3,
        ReqUnit::Kilovolt => v * 1e3,
        ReqUnit::Micrometre => v * 1e-6,
        ReqUnit::Millimetre => v * 1e-3,
        _ => v,
    }
}

/// IEC-60664-1-style minimum clearance & creepage (mm) for Pollution Degree 2, Material Group IIIa,
/// basic insulation, scaled for altitude > 2000 m.
pub fn iec_limits_mm(working_voltage_v: f64, altitude_m: f64) -> (f64, f64) {
    let v = working_voltage_v.abs();
    let (base_clr, base_crp) = if v <= 50.0 {
        (0.5, 0.6)
    } else if v <= 150.0 {
        (0.8, 1.5)
    } else if v <= 300.0 {
        (1.5, 3.0)
    } else if v <= 600.0 {
        (3.0, 6.0)
    } else {
        (5.5, 11.0)
    };
    let alt_factor = if altitude_m > 2000.0 {
        1.0 + 0.12 * ((altitude_m - 2000.0) / 1000.0)
    } else {
        1.0
    };
    (base_clr * alt_factor, base_crp)
}

/// DRC-029: IEC-style creepage and clearance against `safety.max_working_voltage` and
/// `constraints.net_voltages_v`. Returns an `Unknown` reason when working voltage is missing.
///
/// An unconfirmed working voltage or altitude never relaxes the rule: the larger of it and the
/// declared net voltages (or 2000 m) is used.
pub fn iec_creepage_clearance(p: &Project, f: &mut Vec<Finding>) -> Option<String> {
    let fields = &p.requirement_set.fields;
    let working = fields.get("safety.max_working_voltage");
    let req_voltage = working.and_then(entry_number);
    let assumed = working.is_some_and(unconfirmed);
    let max_net_voltage = p
        .constraints
        .net_voltages_v
        .values()
        .copied()
        .fold(None::<f64>, |acc, v| Some(acc.map_or(v, |a| a.max(v))));

    let working_v = match (req_voltage, max_net_voltage) {
        (Some(r), Some(n)) if assumed => r.abs().max(n.abs()),
        (Some(v), _) | (None, Some(v)) => v,
        (None, None) => {
            return Some(
                "safety.max_working_voltage is not recorded and no net_voltages_v are declared"
                    .into(),
            );
        }
    };

    let altitude = fields.get("environment.altitude");
    let altitude_m = match altitude.and_then(entry_number) {
        Some(m) if altitude.is_some_and(unconfirmed) => m.max(2000.0),
        Some(m) => m,
        None => 2000.0,
    };
    let basis = if assumed {
        "; the working voltage is not confirmed"
    } else {
        ""
    };

    // Nets known to carry a high voltage: the distance that counts is the one kept round them.
    let c = &p.constraints;
    let volts = |net: &str| net_voltage(c, net).unwrap_or(0.0);
    let high: Vec<&String> = c
        .net_voltages_v
        .iter()
        .filter(|(_, v)| v.abs() > 50.0)
        .map(|x| x.0)
        .collect();
    if !high.is_empty() {
        let pads = p
            .pcb
            .footprints
            .values()
            .flat_map(|fp| fp.pad_nets.values());
        let mut nets: BTreeSet<&str> = pads
            .chain(c.net_voltages_v.keys())
            .map(String::as_str)
            .collect();
        if nets.len() < 2 {
            // Nothing else is known yet: any other net.
            nets.insert("");
        }
        for net in high {
            let short = nets
                .iter()
                .filter(|o| **o != net.as_str())
                .filter_map(|other| {
                    let between = (volts(net) - volts(other)).abs();
                    if between <= 50.0 {
                        return None;
                    }
                    let between = between.max(req_voltage.map_or(0.0, f64::abs));
                    let (need, creep) = iec_limits_mm(between, altitude_m);
                    let have = clearance::required(c, net, other, CopperLayer::Top) / 1e6;
                    (have + 1e-6 < need).then_some((
                        need - have,
                        *other,
                        between,
                        have,
                        need,
                        creep,
                    ))
                });
            let mut short: Vec<_> = short.collect();
            short.sort_by(|a, b| b.0.total_cmp(&a.0));
            let Some(&(_, other, between, have, need, creep)) = short.first() else {
                continue;
            };
            let other = if other.is_empty() {
                "other nets"
            } else {
                other
            };
            let more = match short.len() {
                1 => String::new(),
                n => format!(" and to {} more net(s)", n - 1),
            };
            let mut finding = req_finding(
                "DRC-029",
                Severity::Error,
                format!(
                    "IEC-style clearance rule of {net} to {other}{more} is {have:.3} mm, below {need:.3} mm required for {between:.1} V at {altitude_m:.0} m (minimum creepage {creep:.3} mm{basis}); a net without a declared voltage counts as 0 V"
                ),
                vec![],
            )
            .key(net)
            .mm_min(have, need);
            finding.suggested_fix = Some(format!(
                "Put {net} in a net class with at least {need:.3} mm clearance (UpsertNetClass) or set the pair (SetNetPairClearance), and verify surface creepage >= {creep:.3} mm. Low-voltage nets keep their own rule."
            ));
            f.push(finding);
        }
        return None;
    }

    let (req_clr_mm, req_crp_mm) = iec_limits_mm(working_v, altitude_m);
    let actual_clr_mm = to_mm(
        p.constraints
            .min_clearance
            .min(p.constraints.default_class.clearance),
    );

    if working_v > 50.0 && actual_clr_mm + 1e-6 < req_clr_mm {
        let mut finding = req_finding(
            "DRC-029",
            Severity::Error,
            format!(
                "IEC-style clearance {actual_clr_mm:.3} mm is below {req_clr_mm:.3} mm required for {working_v:.1} V at {altitude_m:.0} m (minimum creepage {req_crp_mm:.3} mm{basis})"
            ),
            vec![],
        )
        .mm_min(actual_clr_mm, req_clr_mm);
        finding.suggested_fix = Some(format!(
            "Raise min_clearance / net-class clearance to at least {req_clr_mm:.3} mm (and verify surface creepage >= {req_crp_mm:.3} mm)."
        ));
        f.push(finding);
    }

    None
}

fn polygon_area_mm2(pts: &[eak_core::Point]) -> f64 {
    if pts.len() < 3 {
        return 0.0;
    }
    let mut sum = 0.0;
    for i in 0..pts.len() {
        let j = (i + 1) % pts.len();
        let (x1, y1) = (to_mm(pts[i].x), to_mm(pts[i].y));
        let (x2, y2) = (to_mm(pts[j].x), to_mm(pts[j].y));
        sum += x1 * y2 - x2 * y1;
    }
    0.5 * sum.abs()
}

/// DRC-030: Thermal power-density check (`mW/cm²`) from board outline area and the power the
/// declared rails bring onto the board, a regulator's output not added to its input
/// (`power_tree`). Returns an `Unknown` reason when outline or power data is absent.
pub fn thermal_power_density(p: &Project, f: &mut Vec<Finding>) -> Option<String> {
    let outline = p.pcb.board.outline_path();
    let area_cm2 = polygon_area_mm2(&outline) / 100.0;
    if area_cm2 <= 0.0 {
        return Some(
            "board has no closed outline area for thermal power-density calculation".into(),
        );
    }

    let power = power_tree::board_power(p);
    let heat = power_tree::heat(p, power.as_ref());
    if power.is_none() && heat.parts.is_empty() {
        return Some(
            "no declared rail voltage/current pairs and no part_dissipation_w to compute thermal power density".into(),
        );
    }
    let total_w: f64 = heat.parts.values().map(|(w, _)| w).sum();
    let delivered_w = power.map_or(0.0, |b| b.total_w);

    let max_ambient_c = p
        .requirement_set
        .fields
        .get("environment.operating_temp")
        .and_then(entry_range_max)
        .or(p.constraints.ambient_temp_c)
        .unwrap_or(25.0);

    let limit_mw_cm2 = if max_ambient_c >= 70.0 { 100.0 } else { 150.0 };
    let density_mw_cm2 = (total_w * 1000.0) / area_cm2;

    if density_mw_cm2 > limit_mw_cm2 {
        let mut parts: Vec<_> = heat.parts.iter().collect();
        parts.sort_by(|a, b| b.1 .0.total_cmp(&a.1 .0));
        let parts: Vec<String> = parts
            .iter()
            .take(8)
            .map(|(refdes, (w, source))| format!("{refdes} {w:.2} W ({source})"))
            .collect();
        let linear = format!("; most from {}", parts.join(", "));
        let mut finding = req_finding(
            "DRC-030",
            Severity::Warning,
            format!(
                "estimated heat density {density_mw_cm2:.1} mW/cm² ({total_w:.2} W over {area_cm2:.1} cm²) exceeds {limit_mw_cm2:.1} mW/cm² natural-convection budget at {max_ambient_c:.0} °C{linear}"
            ),
            vec![],
        )
        // To 0.001 mW/cm², so the saved report reads back as the same value.
        .measured((density_mw_cm2 * 1e3).round() / 1e3, "mW/cm2")
        .required(Bound::Max, limit_mw_cm2, "mW/cm2");
        finding.suggested_fix = Some(
            if heat.parts.values().any(|(_, source)| *source == "linear regulator") {
                "Increase board copper/area, add thermal vias/heatsinking, or switch linear regulators to buck stages."
            } else {
                "Increase board copper/area, add thermal vias/heatsinking, or choose parts with lower losses."
            }
            .into(),
        );
        f.push(finding);
        return None;
    }

    // Below the limit with what is known. That settles it when all the power the rails bring in
    // would fit too, or when every part of the current path has a figure.
    let settled = heat.declared && heat.open.is_empty();
    if settled || delivered_w.max(total_w) * 1000.0 / area_cm2 <= limit_mw_cm2 {
        return None;
    }
    let open = if heat.open.is_empty() {
        "the parts that use it".to_string()
    } else {
        heat.open.join(", ")
    };
    Some(format!(
        "{total_w:.2} W of heat is known; the rails deliver {delivered_w:.2} W and how much of it stays on the board is not known: declare part_dissipation_w (SetEngineeringInputs) for {open}"
    ))
}

/// The proof verdicts for a value that matches the constraints and for one that does not, and
/// the severity of the mismatch. An unconfirmed value proves nothing until a person confirms it.
fn verdicts(entry: &ReqEntry) -> (CheckState, CheckState, Severity) {
    if unconfirmed(entry) {
        let open = CheckState::RequiresHumanApproval;
        (open, open, Severity::Warning)
    } else {
        (CheckState::Pass, CheckState::Fail, Severity::Error)
    }
}

/// One warning naming every recorded value nobody has confirmed: evaluated, but not agreed.
fn unconfirmed_values(p: &Project) -> Option<Finding> {
    let paths: Vec<String> = p
        .requirement_set
        .entries()
        .into_iter()
        .filter(|(path, e)| unconfirmed(e) && !is_domain_path(path))
        .map(|(path, _)| path)
        .collect();
    if paths.is_empty() {
        return None;
    }
    let shown = paths.iter().take(10).cloned().collect::<Vec<_>>();
    let more = match paths.len() - shown.len() {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let mut finding = req_finding(
        "DRC-031",
        Severity::Warning,
        format!(
            "{} requirement value(s) used without confirmation: {}{more}",
            paths.len(),
            shown.join(", ")
        ),
        vec![],
    );
    // One finding with a stable id, whichever values it lists.
    finding.id = crate::report::finding_id("DRC-031", &[], "unconfirmed");
    let fix = "Have a person confirm or correct each value in the requirement record.";
    finding.suggested_fix = Some(fix.into());
    Some(finding)
}

/// DRC-031: Bind `RequirementSet` rails, safety voltage, and `NetClass::target_z0_ohm`
/// to `eak-validation` rules, returning deterministic Pass / Fail / Unknown proofs.
pub fn trace_requirements(p: &Project, f: &mut Vec<Finding>) -> RequirementTraceReport {
    let mut out = RequirementTraceReport::default();

    for item in p.requirement_set.items.values() {
        if item.kind != ReqItemKind::Rail {
            continue;
        }
        // Trace rail voltage requirement against constraints.net_voltages_v
        if let Some(v_entry) = item.fields.get("voltage") {
            let (matched, conflict, severity) = verdicts(v_entry);
            match entry_range_max(v_entry) {
                Some(req_v) => {
                    if let Some(&actual_v) = p.constraints.net_voltages_v.get(&item.name) {
                        if (actual_v - req_v).abs() <= 0.05 * req_v.abs().max(1.0) {
                            out.proofs.push(RequirementProof {
                                id: format!("REQ-RAIL-V:{}", item.name),
                                category: "rail_voltage".into(),
                                target: item.name.clone(),
                                verdict: matched,
                                detail: format!(
                                    "net_voltages_v[{0}]={actual_v}V matches {req_v}V",
                                    item.name
                                ),
                            });
                        } else {
                            let msg = format!(
                                "requirement rail {} voltage {req_v} V conflicts with constraints.net_voltages_v ({actual_v} V)",
                                item.name
                            );
                            f.push(req_finding(
                                "DRC-031",
                                severity,
                                msg.clone(),
                                vec![item.id.clone()],
                            ));
                            out.proofs.push(RequirementProof {
                                id: format!("REQ-RAIL-V:{}", item.name),
                                category: "rail_voltage".into(),
                                target: item.name.clone(),
                                verdict: conflict,
                                detail: msg,
                            });
                        }
                    } else {
                        let reason = format!(
                            "rail {} voltage ({req_v} V) has no constraints.net_voltages_v entry",
                            item.name
                        );
                        out.unknown_reasons.push(reason.clone());
                        out.proofs.push(RequirementProof {
                            id: format!("REQ-RAIL-V:{}", item.name),
                            category: "rail_voltage".into(),
                            target: item.name.clone(),
                            verdict: CheckState::Unknown,
                            detail: reason,
                        });
                    }
                }
                None => {
                    let reason =
                        format!("rail {} voltage status is {:?}", item.name, v_entry.status);
                    out.unknown_reasons.push(reason.clone());
                    out.proofs.push(RequirementProof {
                        id: format!("REQ-RAIL-V:{}", item.name),
                        category: "rail_voltage".into(),
                        target: item.name.clone(),
                        verdict: CheckState::Unknown,
                        detail: reason,
                    });
                }
            }
        }

        // Trace rail continuous current requirement against constraints.net_currents_a
        if let Some(i_entry) = item.fields.get("current_continuous") {
            let (matched, conflict, severity) = verdicts(i_entry);
            match entry_number(i_entry) {
                Some(req_a) => {
                    if let Some(&actual_a) = p.constraints.net_currents_a.get(&item.name) {
                        if actual_a + 1e-6 >= req_a {
                            out.proofs.push(RequirementProof {
                                id: format!("REQ-RAIL-I:{}", item.name),
                                category: "rail_current".into(),
                                target: item.name.clone(),
                                verdict: matched,
                                detail: format!(
                                    "net_currents_a[{0}]={actual_a}A covers {req_a}A",
                                    item.name
                                ),
                            });
                        } else {
                            let msg = format!(
                                "requirement rail {} continuous current {req_a} A exceeds constraints.net_currents_a ({actual_a} A)",
                                item.name
                            );
                            f.push(req_finding(
                                "DRC-031",
                                severity,
                                msg.clone(),
                                vec![item.id.clone()],
                            ));
                            out.proofs.push(RequirementProof {
                                id: format!("REQ-RAIL-I:{}", item.name),
                                category: "rail_current".into(),
                                target: item.name.clone(),
                                verdict: conflict,
                                detail: msg,
                            });
                        }
                    } else {
                        let reason = format!("rail {} continuous current ({req_a} A) has no constraints.net_currents_a entry", item.name);
                        out.unknown_reasons.push(reason.clone());
                        out.proofs.push(RequirementProof {
                            id: format!("REQ-RAIL-I:{}", item.name),
                            category: "rail_current".into(),
                            target: item.name.clone(),
                            verdict: CheckState::Unknown,
                            detail: reason,
                        });
                    }
                }
                None => {
                    let reason = format!(
                        "rail {} current_continuous status is {:?}",
                        item.name, i_entry.status
                    );
                    out.unknown_reasons.push(reason.clone());
                    out.proofs.push(RequirementProof {
                        id: format!("REQ-RAIL-I:{}", item.name),
                        category: "rail_current".into(),
                        target: item.name.clone(),
                        verdict: CheckState::Unknown,
                        detail: reason,
                    });
                }
            }
        }
    }

    f.extend(unconfirmed_values(p));

    let copper = eak_engineering::copper::items(p);
    let fan_out = eak_engineering::route_rules::FanOut::new(&copper);

    // Trace single-ended impedance targets declared on NetClass::target_z0_ohm
    for nc in &p.constraints.net_classes {
        let Some(target_z0) = nc.target_z0_ohm else {
            continue;
        };
        let mut checked = false;
        // Tracks without an estimate: UNKNOWN, also beside tracks that have one.
        let mut unmodelled: Vec<String> = vec![];
        for t in p
            .pcb
            .tracks
            .values()
            .filter(|t| nc.nets.iter().any(|n| n == &t.net))
            // A pair member answers to the pair's impedance (DRC-026).
            .filter(|t| !p.constraints.diff_pairs.iter().any(|d| d.has(&t.net)))
            .filter(|t| !fan_out.holds(t))
        {
            let known = impedance::geometry(&p.pcb.board.stackup, t.layer)
                .is_ok_and(|g| impedance::z0(g, t.width).ohm().is_some());
            if !known {
                unmodelled.push(t.id.clone());
            }
            if let Ok(geom) = impedance::geometry(&p.pcb.board.stackup, t.layer) {
                if let impedance::Estimate::Known { ohm, .. } = impedance::z0(geom, t.width) {
                    checked = true;
                    let rel_err = (ohm - target_z0).abs() / target_z0.max(1.0);
                    if rel_err > 0.10 {
                        let msg = format!(
                            "net class {} track {} ({}) has estimated Z0 {ohm:.1} Ω, outside ±10% of target {target_z0:.1} Ω",
                            nc.name, t.id, t.net
                        );
                        f.push(req_finding(
                            "DRC-031",
                            Severity::Error,
                            msg.clone(),
                            vec![t.id.clone()],
                        ));
                        out.proofs.push(RequirementProof {
                            id: format!("REQ-Z0:{}:{}", nc.name, t.id),
                            category: "impedance".into(),
                            target: nc.name.clone(),
                            verdict: CheckState::Fail,
                            detail: msg,
                        });
                    } else {
                        out.proofs.push(RequirementProof {
                            id: format!("REQ-Z0:{}:{}", nc.name, t.id),
                            category: "impedance".into(),
                            target: nc.name.clone(),
                            verdict: CheckState::Pass,
                            detail: format!(
                                "track {} Z0={ohm:.1} Ω within ±10% of {target_z0:.1} Ω",
                                t.id
                            ),
                        });
                    }
                }
            }
        }
        if !checked || !unmodelled.is_empty() {
            let reason = if unmodelled.is_empty() {
                format!(
                    "net class {} declares target_z0_ohm={target_z0} Ω but has no routed tracks with calculable stackup geometry",
                    nc.name
                )
            } else {
                format!(
                    "net class {} declares target_z0_ohm={target_z0} Ω; no impedance estimate for its track(s) {} (no adjacent reference plane, or a width outside the model)",
                    nc.name,
                    unmodelled.join(", ")
                )
            };
            out.unknown_reasons.push(reason.clone());
            out.proofs.push(RequirementProof {
                id: format!("REQ-Z0:{}", nc.name),
                category: "impedance".into(),
                target: nc.name.clone(),
                verdict: CheckState::Unknown,
                detail: reason,
            });
        }
    }

    out
}

/// Standalone requirements-traceability validation `Report`.
pub fn run(p: &Project) -> Report {
    let mut f = Vec::new();
    let iec_unknown = iec_creepage_clearance(p, &mut f);
    let thermal_unknown = thermal_power_density(p, &mut f);
    let trace = trace_requirements(p, &mut f);

    let rules = vec![
        RuleInfo {
            id: "DRC-029".into(),
            description: "IEC-style creepage and clearance".into(),
            parameters: "IEC-60664-1 Pollution Degree 2 clearance & creepage vs safety.max_working_voltage and altitude".into(),
            source: "IEC-60664-1 (table not verified against standard text)".into(),
        },
        RuleInfo {
            id: "DRC-030".into(),
            description: "Thermal power density".into(),
            parameters: DRC_030_PARAMETERS.into(),
            source: "EAK thermal heuristic".into(),
        },
        RuleInfo {
            id: "DRC-031".into(),
            description: "Executable requirements traceability".into(),
            parameters: DRC_031_PARAMETERS.into(),
            source: "EAK RequirementSet".into(),
        },
    ];

    let mut report = Report::new("REQ", p, rules, f, vec![], vec![]);
    if let Some(why) = iec_unknown {
        report = report.degrade("DRC-029", CheckState::Unknown, &why);
    }
    if let Some(why) = thermal_unknown {
        report = report.degrade("DRC-030", CheckState::Unknown, &why);
    }
    if !trace.unknown_reasons.is_empty() {
        report = report.degrade(
            "DRC-031",
            CheckState::Unknown,
            &trace.unknown_reasons.join("; "),
        );
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::geom::Point;
    use eak_core::requirements::{ReqSource, SourceKind};
    use eak_core::{CopperLayer, NetClass, Stackup, Track};

    fn confirmed_num(v: f64, unit: ReqUnit) -> ReqEntry {
        ReqEntry {
            status: ReqStatus::Confirmed,
            value: Some(ReqValue::Number {
                value: v,
                unit,
                tolerance_pct: None,
            }),
            source: Some(ReqSource {
                kind: SourceKind::Engineer,
                reference: "spec-v1".into(),
            }),
            derived_from: vec![],
            owner: Some("engineer".into()),
            risk_if_wrong: None,
            note: None,
            updated_at_ms: 0,
            updated_revision: 0,
            conflicts: vec![],
        }
    }

    #[test]
    fn iec_clearance_and_thermal_density_and_requirements_trace_produce_deterministic_proofs() {
        let mut p = Project::new("req-trace");
        p.pcb.board.outline = vec![
            Point::mm(0.0, 0.0),
            Point::mm(20.0, 0.0),
            Point::mm(20.0, 20.0),
            Point::mm(0.0, 20.0),
        ];
        p.pcb.board.stackup = Stackup::multilayer(4, 1_600_000, 1.0, 0.5, "FR4", 4.5);

        // 240 V working voltage with 0.2 mm clearance -> DRC-029 Fail
        p.requirement_set.fields.insert(
            "safety.max_working_voltage".into(),
            confirmed_num(240.0, ReqUnit::Volt),
        );
        p.constraints.min_clearance = 200_000;
        p.constraints.default_class.clearance = 200_000;

        // Rail 3V3: 3.3 V @ 2 A over 4 cm² = 6.6 W delivered, no losses declared -> DRC-030 Unknown
        // and constraints.net_currents_a["3V3"] = 1.0 < 2.0 -> DRC-031 Fail
        let mut rail_fields = std::collections::BTreeMap::new();
        rail_fields.insert("voltage".into(), confirmed_num(3.3, ReqUnit::Volt));
        rail_fields.insert(
            "current_continuous".into(),
            confirmed_num(2.0, ReqUnit::Ampere),
        );
        p.requirement_set.items.insert(
            "rail-3v3".into(),
            eak_core::requirements::ReqItem {
                id: "rail-3v3".into(),
                kind: ReqItemKind::Rail,
                name: "3V3".into(),
                parent: None,
                fields: rail_fields,
            },
        );
        p.constraints.net_voltages_v.insert("3V3".into(), 3.3);
        p.constraints.net_currents_a.insert("3V3".into(), 1.0);

        // 50 ohm net class with a 50 ohm track
        p.constraints.net_classes.push(NetClass {
            name: "RF50".into(),
            track_width: 300_000,
            clearance: 200_000,
            via_diameter: 600_000,
            via_drill: 300_000,
            nets: vec!["RF_OUT".into()],
            target_z0_ohm: Some(50.0),
        });
        p.pcb.tracks.insert(
            "t1".into(),
            Track {
                id: "t1".into(),
                layer: CopperLayer::Top,
                width: 300_000,
                a: Point::mm(2.0, 2.0),
                b: Point::mm(10.0, 2.0),
                net: "RF_OUT".into(),
                arc_deg: None,
            },
        );

        let report = run(&p);
        assert!(report.findings.iter().any(|f| f.rule_id == "DRC-029"));
        assert_eq!(report.state_of("DRC-030"), CheckState::Unknown);
        assert!(report.findings.iter().any(|f| f.rule_id == "DRC-031"));
        assert_eq!(report.state_of("DRC-029"), CheckState::Fail);
        assert_eq!(report.state_of("DRC-031"), CheckState::Fail);
    }

    /// A 3V3 rail recorded by an agent as an assumption, with matching constraints.
    fn assumed_rail() -> Project {
        let mut p = Project::new("req-assumed");
        let assumed = |v: f64, unit: ReqUnit| ReqEntry {
            status: ReqStatus::NeedsConfirmation,
            source: Some(ReqSource {
                kind: SourceKind::Assumption,
                reference: "typical MCU load".into(),
            }),
            risk_if_wrong: Some("the regulator is re-selected".into()),
            ..confirmed_num(v, unit)
        };
        let fields = [
            ("voltage".to_string(), assumed(3.3, ReqUnit::Volt)),
            (
                "current_continuous".to_string(),
                assumed(0.5, ReqUnit::Ampere),
            ),
        ];
        p.requirement_set.items.insert(
            "rail-3v3".into(),
            eak_core::requirements::ReqItem {
                id: "rail-3v3".into(),
                kind: ReqItemKind::Rail,
                name: "3V3".into(),
                parent: None,
                fields: fields.into(),
            },
        );
        p.constraints.net_voltages_v.insert("3V3".into(), 3.3);
        p.constraints.net_currents_a.insert("3V3".into(), 0.5);
        p
    }

    /// Regression: a value an agent recorded with its source left DRC-031 UNKNOWN, which blocks
    /// every gate, and an agent may not confirm it.
    #[test]
    fn an_unconfirmed_value_is_a_listed_warning_and_a_missing_one_is_unknown() {
        let mut p = assumed_rail();
        let mut f = vec![];
        let trace = trace_requirements(&p, &mut f);
        assert!(
            trace.unknown_reasons.is_empty(),
            "{:?}",
            trace.unknown_reasons
        );
        assert_eq!(trace.proofs.len(), 2);
        for proof in &trace.proofs {
            assert_eq!(proof.verdict, CheckState::RequiresHumanApproval);
        }
        let report = run(&p);
        assert_eq!(report.state_of("DRC-031"), CheckState::Warning);
        let hits: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.rule_id == "DRC-031")
            .collect();
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(hits[0].message.contains("rail-3v3/voltage"));

        // A mismatch with an assumption warns: which of the two is wrong is not settled.
        p.constraints.net_voltages_v.insert("3V3".into(), 5.0);
        let report = run(&p);
        assert_eq!(report.state_of("DRC-031"), CheckState::Warning);
        assert!(report
            .findings
            .iter()
            .any(|f| f.message.contains("conflicts with constraints")));

        // No declared voltage to compare with: UNKNOWN, as for a confirmed value.
        p.constraints.net_voltages_v.clear();
        assert_eq!(run(&p).state_of("DRC-031"), CheckState::Unknown);

        // A value in conflict is not evaluated.
        let mut p = assumed_rail();
        let rail = p.requirement_set.items.get_mut("rail-3v3").unwrap();
        let entry = rail.fields.get_mut("voltage").unwrap();
        entry.conflicts.push(confirmed_num(5.0, ReqUnit::Volt));
        assert_eq!(run(&p).state_of("DRC-031"), CheckState::Unknown);
    }

    #[test]
    fn an_unconfirmed_working_voltage_never_relaxes_the_spacing() {
        let mut p = Project::new("req-hv");
        p.constraints.min_clearance = 200_000;
        p.constraints.default_class.clearance = 200_000;
        p.constraints.net_voltages_v.insert("HV".into(), 240.0);
        let mut low = confirmed_num(12.0, ReqUnit::Volt);
        low.status = ReqStatus::NeedsConfirmation;
        p.requirement_set
            .fields
            .insert("safety.max_working_voltage".into(), low);
        assert_eq!(run(&p).state_of("DRC-029"), CheckState::Fail);
    }

    /// Regression: one 354 V net asked for 3 mm everywhere on the board, which a fine-pitch part
    /// cannot keep, so an honest design could not be released.
    #[test]
    fn only_the_high_voltage_nets_need_the_large_clearance() {
        let mut p = Project::new("relay");
        p.constraints.min_clearance = 150_000;
        p.constraints.default_class.clearance = 150_000;
        for (net, v) in [("COM1", 354.0), ("GND", 0.0), ("+3V3", 3.3)] {
            p.constraints.net_voltages_v.insert(net.into(), v);
        }
        let report = run(&p);
        assert_eq!(report.state_of("DRC-029"), CheckState::Fail);
        assert!(report.findings.iter().any(|f| f.message.contains("COM1")));
        p.constraints.net_classes.push(NetClass {
            name: "MAINS".into(),
            track_width: 1_000_000,
            clearance: 3_000_000,
            via_diameter: 1_200_000,
            via_drill: 600_000,
            nets: vec!["COM1".into()],
            target_z0_ohm: None,
        });
        assert_eq!(run(&p).state_of("DRC-029"), CheckState::Pass);
    }

    #[test]
    fn undeclared_requirements_remain_unknown_never_pass() {
        let p = Project::new("req-unknown");
        let report = run(&p);
        assert_eq!(report.state_of("DRC-029"), CheckState::Unknown);
        assert_eq!(report.state_of("DRC-030"), CheckState::Unknown);
    }
}
