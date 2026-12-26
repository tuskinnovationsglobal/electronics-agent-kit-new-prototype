//! Thermal analysis: copper heating of every track that carries a declared current, and the
//! junction-temperature rule ERC-025, in one report (M8.4, ADR-0091).
//!
//! Copper heating uses `verify::copper_temperature_rise`, the IPC-2221 conductor formula solved
//! for the temperature rise, on each track with the copper weight of its own layer and the
//! project's allowed rise. The conductor temperature is ambient + rise, and is only given when
//! the ambient is declared. Nets without a declared current are listed as not evaluated, never
//! passed. Junction temperatures come from the ERC report (ERC-025): they are not recomputed.

use crate::erc;
use crate::report::project_hash;
use crate::state::CheckState;
use eak_core::{budget, Project};
use eak_engineering::verify::{self, Check, Verdict};
use serde::Serialize;
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TrackHeating {
    pub track_id: String,
    pub net: String,
    pub layer: String,
    pub width_mm: f64,
    pub current_a: f64,
    /// Estimated rise (`value`) against the allowed rise (`limit`), with verdict and source.
    pub check: Check,
    /// Ambient + estimated rise (°C), when the ambient is declared.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conductor_temp_c: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
pub struct VerdictCounts {
    pub pass: usize,
    pub fail: usize,
    pub unknown: usize,
    pub blocked: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ThermalReport {
    pub project_id: String,
    pub revision: u64,
    pub input_sha256: String,
    pub ambient_c: Option<f64>,
    pub allowed_rise_c: f64,
    pub tracks: Vec<TrackHeating>,
    pub track_counts: VerdictCounts,
    /// Hottest estimated track: (track id, rise °C).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hottest: Option<(String, f64)>,
    /// Nets with copper but no declared current: not evaluated.
    pub nets_not_evaluated: Vec<String>,
    /// ERC-025 junction temperature: state and reason from the ERC report.
    pub junction_state: CheckState,
    pub junction_reason: String,
    pub junction_findings: Vec<String>,
    pub assumptions: Vec<&'static str>,
    pub not_implemented: Vec<&'static str>,
}

/// The thermal report of `p`'s current revision.
pub fn analyse(p: &Project) -> ThermalReport {
    budget::phase("copper heating");
    let c = &p.constraints;
    let st = &p.pcb.board.stackup;
    let mut tracks = vec![];
    let mut counts = VerdictCounts::default();
    let mut unevaluated = BTreeSet::new();
    for t in p.pcb.tracks.values() {
        budget::checkpoint();
        let Some(&amps) = c.net_currents_a.get(&t.net) else {
            unevaluated.insert(t.net.clone());
            continue;
        };
        let width_mm = t.width as f64 / 1e6;
        let check = verify::copper_temperature_rise(
            Some(amps),
            width_mm,
            st.copper_oz(t.layer),
            !t.layer.is_outer(),
            Some(c.temp_rise_c),
        );
        match check.verdict {
            Verdict::Pass => counts.pass += 1,
            Verdict::Fail => counts.fail += 1,
            Verdict::Unknown => counts.unknown += 1,
            Verdict::Blocked => counts.blocked += 1,
        }
        let conductor_temp_c = match (c.ambient_temp_c, check.value) {
            (Some(ta), Some(rise)) => Some(ta + rise),
            _ => None,
        };
        tracks.push(TrackHeating {
            track_id: t.id.clone(),
            net: t.net.clone(),
            layer: t.layer.name(),
            width_mm,
            current_a: amps,
            check,
            conductor_temp_c,
        });
    }
    let hottest = tracks
        .iter()
        .filter_map(|t| t.check.value.map(|v| (t.track_id.clone(), v)))
        .max_by(|a, b| a.1.total_cmp(&b.1));
    budget::phase("junction temperatures");
    let erc = erc::run(p);
    let rr = erc.rule_results.iter().find(|r| r.rule_id == "ERC-025");
    let mut not_implemented = vec![
        "heat spreading into zones, planes and neighbouring tracks (each track is isolated)",
        "copper heating of zones and pours carrying current",
        "IPC-2152 conductor sizing",
        "transient and pulsed-current heating",
        "board-level thermal simulation and enclosure airflow",
    ];
    if c.ambient_temp_c.is_none() {
        not_implemented.push("conductor temperature: no ambient temperature is declared");
    }
    ThermalReport {
        project_id: p.id.clone(),
        revision: p.revision,
        input_sha256: project_hash(p),
        ambient_c: c.ambient_temp_c,
        allowed_rise_c: c.temp_rise_c,
        tracks,
        track_counts: counts,
        hottest,
        nets_not_evaluated: unevaluated.into_iter().collect(),
        // With no dissipation declared, ERC-025 looked at no part.
        junction_state: rr
            .filter(|_| !c.part_dissipation_w.is_empty())
            .map_or(CheckState::Unknown, |r| r.state),
        junction_reason: if c.part_dissipation_w.is_empty() {
            "no part has a declared dissipation (part_dissipation_w): no junction was evaluated".into()
        } else {
            rr.map(|r| r.reason.clone()).unwrap_or_default()
        },
        junction_findings: erc
            .findings
            .iter()
            .filter(|f| f.rule_id == "ERC-025")
            .map(|f| f.message.clone())
            .collect(),
        assumptions: vec![
            "steady state at the declared net current through every track of the net",
            "IPC-2221 conductor formula, k 0.048 outer / 0.024 inner; table not verified against the standard text",
            "copper weight of the track's own stackup layer",
        ],
        not_implemented,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use eak_core::{CopperLayer, Point, Track};

    fn board(width_mm: f64, amps: Option<f64>) -> Project {
        let mut p = Project::new("thermal");
        p.pcb.tracks.insert(
            "t1".into(),
            Track {
                id: "t1".into(),
                layer: CopperLayer::Top,
                width: (width_mm * 1e6) as i64,
                a: Point::mm(0.0, 0.0),
                b: Point::mm(10.0, 0.0),
                net: "VIN".into(),
                arc_deg: None,
            },
        );
        if let Some(a) = amps {
            p.constraints.net_currents_a.insert("VIN".into(), a);
        }
        p
    }

    #[test]
    fn a_track_without_a_declared_current_is_not_evaluated_never_passed() {
        let r = analyse(&board(0.5, None));
        assert!(r.tracks.is_empty());
        assert_eq!(r.nets_not_evaluated, ["VIN"]);
        assert_eq!(r.track_counts, VerdictCounts::default());
    }

    #[test]
    fn copper_heating_is_estimated_against_the_allowed_rise() {
        let mut p = board(0.25, Some(3.0));
        p.constraints.ambient_temp_c = Some(40.0);
        let r = analyse(&p);
        assert_eq!(r.tracks.len(), 1);
        let t = &r.tracks[0];
        let rise = t.check.value.unwrap();
        assert_eq!(t.conductor_temp_c, Some(40.0 + rise));
        let expect = if rise <= p.constraints.temp_rise_c {
            Verdict::Pass
        } else {
            Verdict::Fail
        };
        assert_eq!(t.check.verdict, expect);
        assert_eq!(r.hottest.as_ref().unwrap().0, "t1");
        // A much wider track runs cooler.
        let cool = analyse(&board(5.0, Some(3.0)));
        assert!(cool.tracks[0].check.value.unwrap() < rise);
    }
}
