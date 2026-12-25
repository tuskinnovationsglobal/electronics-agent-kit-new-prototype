//! Result files, the Markdown table and the gate.

use crate::boards::Set;
use crate::score::{CaseResult, Status};
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::path::Path;

/// Raised when a field changes meaning; a baseline of another version is not compared.
pub const RESULTS_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Results {
    pub version: u32,
    /// Commit the results were measured on (empty when unknown).
    pub commit: String,
    pub cases: Vec<CaseResult>,
}

impl Results {
    pub fn read(path: &Path) -> Result<Results, String> {
        let text =
            std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let r: Results =
            serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if r.version != RESULTS_VERSION {
            return Err(format!(
                "{}: results version {}, this build writes {RESULTS_VERSION}",
                path.display(),
                r.version
            ));
        }
        Ok(r)
    }

    /// The same case in this file.
    fn matching(&self, c: &CaseResult) -> Option<&CaseResult> {
        self.cases
            .iter()
            .find(|b| b.board == c.board && b.mode == c.mode)
    }
}

/// Kind of an inconsistency: the text before its first colon (`DRC-002`, `CLAIM`, ...).
fn kind(inconsistency: &str) -> &str {
    inconsistency.split(':').next().unwrap_or(inconsistency)
}

/// Reasons to fail the job. Low scores and timeouts are never among them: only a crash, a board
/// that no longer builds, or a disagreement between router, connectivity and DRC of a kind the
/// baseline does not already record for that case.
pub fn gate(results: &Results, baseline: Option<&Results>) -> Vec<String> {
    let mut out = vec![];
    for c in &results.cases {
        let name = format!("{} ({})", c.board, c.mode.label());
        if matches!(c.status, Status::Crash | Status::BuildFailed) {
            out.push(format!("{name}: {:?}: {}", c.status, c.detail));
        }
        let known = baseline
            .and_then(|b| b.matching(c))
            .map_or(&[] as &[String], |b| b.inconsistencies.as_slice());
        for i in &c.inconsistencies {
            if !known.iter().any(|k| kind(k) == kind(i)) {
                out.push(format!("{name}: inconsistent: {i}"));
            }
        }
    }
    out
}

/// `value` with its change against the baseline, if there is one and it differs.
fn with_delta(value: f64, base: Option<f64>, decimals: usize) -> String {
    let mut out = format!("{value:.decimals$}");
    if let Some(d) = base.map(|b| value - b) {
        if d.abs() >= 0.5 * 10f64.powi(-(decimals as i32)) {
            let _ = write!(out, " ({d:+.decimals$})");
        }
    }
    out
}

fn row(c: &CaseResult, base: Option<&CaseResult>) -> String {
    let head = format!(
        "| `{}` | {} | {} | {} | {}",
        c.board,
        c.level,
        c.copper_layers,
        c.mode.label(),
        c.connections
    );
    let status = match c.status {
        Status::Ok if c.inconsistencies.is_empty() => "ok",
        Status::Ok => "INCONSISTENT",
        Status::Timeout => "TIMEOUT",
        Status::Crash => "CRASH",
        Status::BuildFailed => "BUILD FAILED",
    };
    if c.status != Status::Ok {
        return format!("{head} | – | – | – | – | – | – | – | {status} |");
    }
    let base = base.filter(|b| b.status == Status::Ok);
    let ratio = c.length_ratio.map_or("–".into(), |v| {
        with_delta(v, base.and_then(|b| b.length_ratio), 2)
    });
    let detour = c
        .worst_detour
        .as_ref()
        .map_or("–".into(), |d| format!("{:.1} {}", d.ratio, d.net));
    let coupled: Vec<f64> = c.pairs.iter().map(|p| p.coupled_fraction).collect();
    let pairs = if coupled.is_empty() {
        "–".into()
    } else {
        let mean = coupled.iter().sum::<f64>() / coupled.len() as f64;
        format!("{:.0} %", 100.0 * mean)
    };
    format!(
        "{head} | {} | {} | {} | {ratio} | {detour} | {pairs} | {:.1} | {status} |",
        with_delta(c.completion_pct, base.map(|b| b.completion_pct), 1),
        with_delta(
            c.drc_errors_excluding_unrouted as f64,
            base.map(|b| b.drc_errors_excluding_unrouted as f64),
            0
        ),
        with_delta(c.vias as f64, base.map(|b| b.vias as f64), 0),
        c.route_s
    )
}

/// The results as Markdown: one table per set, then what is wrong.
pub fn markdown(results: &Results, baseline: Option<&Results>) -> String {
    let mut out = String::from("## Routing benchmark\n\n");
    out.push_str(match baseline {
        Some(_) => "Numbers in brackets are changes against the committed baseline.\n",
        None => "No baseline to compare with.\n",
    });
    for set in [Set::Tuning, Set::HeldOut] {
        let cases: Vec<&CaseResult> = results.cases.iter().filter(|c| c.set == set).collect();
        if cases.is_empty() {
            continue;
        }
        let _ = write!(
            out,
            "\n### {} boards\n\n\
             | Board | Level | Layers | Placement | Connections | Routed % | DRC errors | Vias \
             | Length ratio | Worst detour | Pairs coupled | Route s | Status |\n\
             |---|---|---|---|---|---|---|---|---|---|---|---|---|\n",
            set.label()
        );
        for c in cases {
            let base = baseline.and_then(|b| b.matching(c));
            let _ = writeln!(out, "{}", row(c, base));
        }
    }
    let notes: Vec<String> = results
        .cases
        .iter()
        .flat_map(|c| {
            let name = format!("`{}` ({})", c.board, c.mode.label());
            let detail = (!c.detail.is_empty()).then(|| format!("{name}: {}", c.detail));
            let odd = c.inconsistencies.iter().map(|i| format!("{name}: {i}"));
            let odd: Vec<String> = odd.collect();
            detail.into_iter().chain(odd)
        })
        .collect();
    if !notes.is_empty() {
        out.push_str("\n### Timeouts, crashes and inconsistencies\n\n");
        for n in notes {
            let _ = writeln!(out, "- {}", n.replace('\n', " "));
        }
    }
    out.push_str(
        "\nDRC errors leave out DRC-004 (open connections), which \"Routed %\" already shows. \
         Metrics are explained in `docs/qa/ROUTING_BENCHMARK.md`. A score is not a statement \
         that a board is correct.\n",
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::boards;
    use crate::score::Mode;

    fn results(status: Status, inconsistencies: &[&str]) -> Results {
        let board = boards::all().remove(0);
        let mut c = CaseResult::empty(&board, Mode::Given, status, "");
        c.inconsistencies = inconsistencies.iter().map(|s| s.to_string()).collect();
        Results {
            version: RESULTS_VERSION,
            commit: String::new(),
            cases: vec![c],
        }
    }

    #[test]
    fn low_scores_and_timeouts_pass_the_gate_and_crashes_do_not() {
        assert!(gate(&results(Status::Ok, &[]), None).is_empty());
        assert!(gate(&results(Status::Timeout, &[]), None).is_empty());
        assert_eq!(gate(&results(Status::Crash, &[]), None).len(), 1);
    }

    #[test]
    fn only_a_new_kind_of_inconsistency_fails_the_gate() {
        let base = results(Status::Ok, &["DRC-002: 0 before, 3 after"]);
        let same = results(Status::Ok, &["DRC-002: 0 before, 9 after"]);
        let new = results(Status::Ok, &["DRC-019: 0 before, 1 after"]);
        assert!(gate(&same, Some(&base)).is_empty());
        assert_eq!(gate(&same, None).len(), 1);
        assert_eq!(gate(&new, Some(&base)).len(), 1);
    }

    #[test]
    fn deltas_are_shown_only_when_they_are_visible() {
        assert_eq!(with_delta(90.0, Some(80.0), 1), "90.0 (+10.0)");
        assert_eq!(with_delta(90.0, Some(90.01), 1), "90.0");
        assert_eq!(with_delta(3.0, None, 0), "3");
    }
}
