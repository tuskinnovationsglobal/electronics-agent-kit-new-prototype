//! Revision-bound verification evidence (Spec §9; Execution Instructions §9.1).
//! A report always lists what was NOT checked; "no errors" never means "design correct".

use crate::causes::Cause;
use crate::state::{
    subsystem_of, CheckState, Currency, Detectability, Likelihood, RiskRecord, RuleResult,
    Severity as RiskSeverity,
};
use eak_core::{Id, Point, Project};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// A measured value with its engineering unit (`mm`, `V`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Quantity {
    pub value: f64,
    pub unit: String,
}

/// Direction of a limit: `Min` means the measured value must be at least the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Bound {
    Min,
    Max,
}

/// The limit a measured value was checked against.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Limit {
    pub bound: Bound,
    pub value: f64,
    pub unit: String,
}

/// One actionable rule violation. Fields added after the first release are
/// `#[serde(default)]`, so reports written before them still deserialise.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    /// Stable id `<rule_id>-<12 hex>` derived from the rule, the sorted object ids and a
    /// semantic discriminator; empty only in reports written before ids existed.
    #[serde(default)]
    pub id: String,
    pub rule_id: String,
    pub severity: Severity,
    pub message: String,
    /// Canonical EAK-IR ids of affected objects (for cross-probing).
    pub objects: Vec<Id>,
    /// In the coordinate space of the report's editor: schematic for ERC, board for DRC/MECH.
    #[serde(default)]
    pub location: Option<Point>,
    /// Measured value, only for quantitative rules.
    #[serde(default)]
    pub measured: Option<Quantity>,
    /// Limit the measured value was checked against, only for quantitative rules.
    #[serde(default)]
    pub required: Option<Limit>,
    /// Suggested correction in engineering language; never a guarantee of correctness.
    #[serde(default)]
    pub suggested_fix: Option<String>,
    /// Cause, net, sheet, owner and origin (ADR-0128); written beside the fields above.
    #[serde(flatten)]
    pub trace: Trace,
}

/// Where a finding belongs and where it comes from (ADR-0128). `net` and `cause` follow from the
/// project; the rest needs the journal and is absent for a project without one.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Trace {
    /// Id of the entry of [`Report::causes`] that explains this finding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause: Option<String>,
    /// Set by a rule that knows better than the grouping which findings belong together, for
    /// example a net and the kind of its copper. Findings of one rule with one key are one cause.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cause_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net: Option<String>,
    /// The second net of a short or a clearance.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other_net: Option<String>,
    /// Name of the schematic sheet the part or drawing belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zone: Option<String>,
    /// Name of the floorplan zone (ADR-0132) the finding lies in, for a finding on the board.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_zone: Option<String>,
    /// Whose the object is: its author (ADR-0131).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced_at_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced_by: Option<String>,
    /// No earlier report bounds the origin: the revision is the last edit of the objects.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub introduced_estimated: bool,
    /// Which of several edits brought the finding is not known: it came after this revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced_after_revision: Option<u64>,
    /// The call that settles this finding, tried on a copy: `{"tool", "arguments"}`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<serde_json::Value>,
}

/// Deterministic finding id: rule id plus the first 12 hex digits of SHA-256 over the rule id,
/// the sorted, de-duplicated object ids and a discriminator `key`.
pub fn finding_id(rule_id: &str, objects: &[Id], key: &str) -> String {
    let mut objs: Vec<&str> = objects.iter().map(String::as_str).collect();
    objs.sort_unstable();
    objs.dedup();
    let mut h = Sha256::new();
    h.update(rule_id.as_bytes());
    for o in objs {
        h.update([0x1f]);
        h.update(o.as_bytes());
    }
    h.update([0x1e]);
    h.update(key.as_bytes());
    let hex = format!("{:x}", h.finalize());
    format!("{rule_id}-{}", &hex[..12])
}

/// Millimetres rounded to 1 nm, the resolution of canonical geometry.
fn round_mm(v: f64) -> f64 {
    (v * 1e6).round() / 1e6
}

impl Finding {
    /// Sets the discriminator used for the id when one rule can fire several times on the
    /// same objects (a pin number, `drill`/`ring`, a track end, a net name).
    pub(crate) fn key(mut self, key: &str) -> Self {
        self.id = finding_id(&self.rule_id, &self.objects, key);
        self
    }
    pub(crate) fn measured(mut self, value: f64, unit: &str) -> Self {
        self.measured = Some(Quantity {
            value,
            unit: unit.into(),
        });
        self
    }
    pub(crate) fn required(mut self, bound: Bound, value: f64, unit: &str) -> Self {
        self.required = Some(Limit {
            bound,
            value,
            unit: unit.into(),
        });
        self
    }
    /// Measured and minimum required length, both in millimetres (rounded to 1 nm).
    pub(crate) fn mm_min(self, measured_mm: f64, required_mm: f64) -> Self {
        self.measured(round_mm(measured_mm), "mm")
            .required(Bound::Min, round_mm(required_mm), "mm")
    }
    pub(crate) fn fix(mut self, fix: impl Into<String>) -> Self {
        self.suggested_fix = Some(fix.into());
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RuleInfo {
    pub id: String,
    pub description: String,
    /// Rule parameters actually used (human readable).
    pub parameters: String,
    /// Standard/source the rule derives from and its verification status.
    pub source: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Outcome {
    /// Every implemented rule ran and produced no error. Does not prove correctness.
    NoErrorsInImplementedChecks,
    Errors,
    /// No error, but only part of the rules or of the design was looked at (`Report::coverage`).
    Incomplete,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub check: String,
    pub project_id: Id,
    pub revision: u64,
    /// SHA-256 of the canonical EAK-IR the check ran against.
    pub input_sha256: String,
    pub tool: String,
    pub rules: Vec<RuleInfo>,
    /// What the findings come down to, most errors first (ADR-0128). Every finding belongs to one.
    #[serde(default)]
    pub causes: Vec<Cause>,
    pub findings: Vec<Finding>,
    pub outcome: Outcome,
    pub errors: usize,
    pub warnings: usize,
    /// Checks a professional flow would include that this build does not perform.
    pub not_implemented: Vec<String>,
    pub limitations: Vec<String>,
    /// What could not be judged, by rule and reason, with the length of long lists (ADR-0128).
    #[serde(default)]
    pub not_evaluated: Vec<NotEvaluated>,
    /// The texts that `not_evaluated`, `limitations` and the rule reasons shorten, whole: the
    /// saved report stays complete evidence.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub full_lists: Vec<FullText>,
    /// One explicit state per rule; a rule that could not be evaluated is `UNKNOWN`, never `PASS`.
    #[serde(default)]
    pub rule_results: Vec<RuleResult>,
    /// Worst rule state; `UNKNOWN` in reports written before per-rule states existed.
    #[serde(default)]
    pub overall: CheckState,
    /// What a run over part of the rules or of the board covered (ADR-0123); `None` for a check
    /// that ran whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub coverage: Option<crate::partial::Coverage>,
}

/// One rule that could not be judged, wholly or in part (ADR-0128).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NotEvaluated {
    pub rule_id: String,
    pub state: CheckState,
    pub reason: String,
    /// Length of the list the reason names, when it was too long to print; 0 when it is whole.
    #[serde(default)]
    pub count: usize,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub first: Vec<String>,
}

/// A text that was shortened: the reason of a rule, or a limitation (no rule id).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FullText {
    pub rule_id: String,
    pub text: String,
}

/// Lists up to this length are printed whole.
const LIST_WHOLE: usize = 20;
/// Entries printed of a longer list.
const LIST_SHOWN: usize = 6;

/// `text` as it is printed: a long list keeps its first entries and its length.
pub fn shortened(text: &str) -> String {
    shorten(text).map_or_else(|| text.to_string(), |s| s.text)
}

pub(crate) struct Short {
    pub(crate) text: String,
    pub(crate) items: Vec<String>,
}

/// `text` with every list in it cut to its first entries and its length; `None` when no list is
/// long. Lists are what the rules join with `; ` or, inside one clause, with `, `.
pub(crate) fn shorten(text: &str) -> Option<Short> {
    let clauses: Vec<&str> = text.split("; ").collect();
    if clauses.len() > LIST_WHOLE {
        let shown = clauses[..LIST_SHOWN].join("; ");
        return Some(Short {
            text: format!("{shown}; and {} more", clauses.len() - LIST_SHOWN),
            items: clauses.into_iter().map(String::from).collect(),
        });
    }
    let mut items = vec![];
    let mut out = vec![];
    for clause in clauses {
        let words: Vec<&str> = clause.split(", ").collect();
        if words.len() <= LIST_WHOLE {
            out.push(clause.to_string());
            continue;
        }
        // The first entry follows the lead-in, the last one is followed by the rest of the clause.
        let (lead, first) = words[0].rsplit_once(": ").unwrap_or(("", words[0]));
        let end = words[words.len() - 1];
        let (last, rest) = end.split_at(end.find(" (").unwrap_or(end.len()));
        let mut names = vec![first];
        names.extend(&words[1..words.len() - 1]);
        names.push(last);
        let colon = if lead.is_empty() { "" } else { ": " };
        out.push(format!(
            "{lead}{colon}{} and {} more{rest}",
            names[..LIST_SHOWN].join(", "),
            names.len() - LIST_SHOWN
        ));
        items.extend(names.into_iter().map(String::from));
    }
    (!items.is_empty()).then(|| Short {
        text: out.join("; "),
        items,
    })
}

pub fn project_hash(p: &Project) -> String {
    let mut h = Sha256::new();
    h.update(eak_core::to_json(p).as_bytes());
    format!("{:x}", h.finalize())
}

impl Report {
    pub fn new(
        check: &str,
        p: &Project,
        rules: Vec<RuleInfo>,
        mut findings: Vec<Finding>,
        not_implemented: Vec<String>,
        limitations: Vec<String>,
    ) -> Report {
        // The project's rule configuration (ADR-0046, AD-8): a disabled rule's findings are not
        // reported and an overridden rule's findings carry the configured severity. The state at
        // default severities is kept for overridden rules, for the gates.
        let cfg = &p.constraints.rules;
        let defaults: BTreeMap<String, CheckState> = rules
            .iter()
            .filter(|r| {
                cfg.get(&r.id)
                    .is_some_and(|c| c.enabled && c.severity.is_some())
            })
            .map(|r| (r.id.clone(), rule_state(&findings, &r.id)))
            .collect();
        findings.retain(|f| cfg.get(&f.rule_id).is_none_or(|c| c.enabled));
        for f in &mut findings {
            if let Some(s) = cfg.get(&f.rule_id).and_then(|c| c.severity) {
                f.severity = Severity::from(s);
            }
        }
        findings.sort_by(|a, b| {
            b.severity
                .cmp(&a.severity)
                .then(a.rule_id.cmp(&b.rule_id))
                .then(a.message.cmp(&b.message))
                .then(a.id.cmp(&b.id))
        });
        // Ids must be unique within a report; a residual collision gets a deterministic suffix.
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();
        for f in &mut findings {
            let n = seen.entry(f.id.clone()).or_insert(0);
            *n += 1;
            if *n > 1 {
                f.id = format!("{}-{}", f.id, n);
            }
        }
        let errors = findings
            .iter()
            .filter(|f| f.severity == Severity::Error)
            .count();
        let warnings = findings
            .iter()
            .filter(|f| f.severity == Severity::Warning)
            .count();
        let rule_results: Vec<RuleResult> = rules
            .iter()
            .map(|r| {
                let c = cfg.get(&r.id);
                if c.is_some_and(|c| !c.enabled) {
                    return RuleResult {
                        rule_id: r.id.clone(),
                        state: CheckState::Disabled,
                        reason: DISABLED_REASON.into(),
                        severity_override: None,
                        default_state: None,
                    };
                }
                let state = rule_state(&findings, &r.id);
                RuleResult {
                    rule_id: r.id.clone(),
                    state,
                    reason: String::new(),
                    severity_override: c.and_then(|c| c.severity).map(Severity::from),
                    default_state: defaults.get(&r.id).copied().filter(|d| *d != state),
                }
            })
            .collect();
        let mut report = Report {
            check: check.into(),
            project_id: p.id.clone(),
            revision: p.revision,
            input_sha256: project_hash(p),
            tool: format!("eak-validation {}", env!("CARGO_PKG_VERSION")),
            rules,
            causes: vec![],
            findings,
            outcome: if errors == 0 {
                Outcome::NoErrorsInImplementedChecks
            } else {
                Outcome::Errors
            },
            errors,
            warnings,
            not_implemented,
            limitations,
            not_evaluated: vec![],
            full_lists: vec![],
            rule_results,
            overall: CheckState::Pass,
            coverage: None,
        };
        for i in 0..report.limitations.len() {
            if let Some(short) = shorten(&report.limitations[i]) {
                let whole = std::mem::replace(&mut report.limitations[i], short.text);
                report.full_lists.push(FullText {
                    rule_id: String::new(),
                    text: whole,
                });
            }
        }
        crate::causes::locate(p, &mut report.findings);
        report.group(p, false);
        report.recompute_overall();
        report
    }

    /// Groups the findings by cause again, after their origin has been filled in.
    /// `stitching_pending`: copper was poured and `StitchZones` has not run since.
    pub fn group(&mut self, p: &Project, stitching_pending: bool) {
        self.causes = crate::causes::assign(
            p,
            &self.rules,
            &self.rule_results,
            &mut self.findings,
            stitching_pending,
        );
        self.causes
            .extend(crate::causes::unevaluated(&self.not_evaluated));
    }

    fn recompute_overall(&mut self) {
        self.overall = self
            .rule_results
            .iter()
            // A severity override changes the findings, never the verdict: the overall state
            // is at least the rule's state at its default severities.
            .fold(CheckState::NotApplicable, |s, r| {
                s.worst(r.state.worst(r.default_state.unwrap_or(r.state)))
            });
        // A report that ran no rule at all certifies nothing.
        if self.rule_results.is_empty() {
            self.overall = CheckState::Unknown;
        }
    }

    /// Records that `rule_id` could not be fully evaluated. The worse of the existing state
    /// and `state` is kept, so a deterministic `FAIL` is never softened to `UNKNOWN`.
    pub(crate) fn degrade(mut self, rule_id: &str, state: CheckState, reason: &str) -> Report {
        if let Some(r) = self
            .rule_results
            .iter_mut()
            .find(|r| r.rule_id == rule_id && r.state != CheckState::Disabled)
        {
            // The part that was not judged is listed also when the rest of the rule failed.
            let mut row = NotEvaluated {
                rule_id: rule_id.into(),
                state,
                reason: reason.into(),
                count: 0,
                first: vec![],
            };
            if let Some(short) = shorten(reason) {
                self.full_lists.push(FullText {
                    rule_id: rule_id.into(),
                    text: reason.into(),
                });
                row.reason = short.text;
                row.count = short.items.len();
                row.first = short.items.into_iter().take(LIST_SHOWN).collect();
            }
            if r.state.worst(state) != r.state {
                r.state = state;
                r.reason = row.reason.clone();
            }
            if !self.not_evaluated.contains(&row) {
                self.not_evaluated.push(row);
            }
            self.causes.retain(|c| c.unknown_rules.is_empty());
            self.causes
                .extend(crate::causes::unevaluated(&self.not_evaluated));
        }
        self.recompute_overall();
        self
    }

    /// State of one rule; `Unknown` when the report has no such rule.
    pub fn state_of(&self, rule_id: &str) -> CheckState {
        self.rule_results
            .iter()
            .find(|r| r.rule_id == rule_id)
            .map_or(CheckState::Unknown, |r| r.state)
    }

    /// A report speaks only for the project id, revision and canonical content it ran on.
    pub fn currency(&self, p: &Project) -> Currency {
        if self.project_id == p.id
            && self.revision == p.revision
            && self.input_sha256 == project_hash(p)
        {
            Currency::Current
        } else {
            Currency::Stale {
                result_revision: self.revision,
                project_revision: p.revision,
            }
        }
    }

    /// The state this report certifies for `p`: `Unknown` when it is stale, else `overall`.
    pub fn state_for(&self, p: &Project) -> CheckState {
        match self.currency(p) {
            Currency::Current => self.overall,
            Currency::Stale { .. } => CheckState::Unknown,
        }
    }

    /// Risk records for every failing or unknown rule. Axes stay separate (no combined score);
    /// a `FAIL` is detected, an `UNKNOWN` is by definition not checked.
    pub fn risks(&self) -> Vec<RiskRecord> {
        self.rule_results
            .iter()
            .filter(|r| {
                matches!(
                    r.state,
                    CheckState::Fail | CheckState::Unknown | CheckState::Disabled
                )
            })
            .map(|r| {
                let failed = r.state == CheckState::Fail;
                let ids: Vec<String> = self
                    .findings
                    .iter()
                    .filter(|f| f.rule_id == r.rule_id && f.severity == Severity::Error)
                    .map(|f| f.id.clone())
                    .collect();
                let severity = if failed {
                    RiskSeverity::High
                } else {
                    RiskSeverity::Medium
                };
                RiskRecord {
                    id: format!("RISK-{}", r.rule_id),
                    subsystem: subsystem_of(&r.rule_id).into(),
                    severity,
                    likelihood: if failed {
                        Likelihood::Likely
                    } else {
                        Likelihood::Possible
                    },
                    detectability: if failed {
                        Detectability::Detected
                    } else {
                        Detectability::NotChecked
                    },
                    consequence: if failed {
                        format!(
                            "{} reports a violation that must be resolved before release",
                            r.rule_id
                        )
                    } else {
                        format!("{} could not be evaluated: {}", r.rule_id, r.reason)
                    },
                    evidence: std::iter::once(format!(
                        "{} report, revision {}",
                        self.check, self.revision
                    ))
                    .chain(ids)
                    .collect(),
                    mitigation: None,
                    approval_required: severity >= RiskSeverity::High,
                }
            })
            .collect()
    }
}

/// Why a disabled rule has no result.
pub const DISABLED_REASON: &str =
    "disabled in the project's rule configuration: not evaluated, not a pass (ADR-0046)";

impl From<eak_core::RuleSeverity> for Severity {
    fn from(s: eak_core::RuleSeverity) -> Severity {
        match s {
            eak_core::RuleSeverity::Error => Severity::Error,
            eak_core::RuleSeverity::Warning => Severity::Warning,
            eak_core::RuleSeverity::Info => Severity::Info,
        }
    }
}

/// A rule's state from its findings: the worst finding decides (`Info` findings pass).
fn rule_state(findings: &[Finding], rule_id: &str) -> CheckState {
    findings
        .iter()
        .filter(|f| f.rule_id == rule_id)
        .fold(CheckState::Pass, |s, f| {
            s.worst(match f.severity {
                Severity::Error => CheckState::Fail,
                Severity::Warning => CheckState::Warning,
                Severity::Info => CheckState::Pass,
            })
        })
}

pub(crate) fn rule(
    id: &str,
    description: &str,
    parameters: impl Into<String>,
    source: &str,
) -> RuleInfo {
    RuleInfo {
        id: id.into(),
        description: description.into(),
        parameters: parameters.into(),
        source: source.into(),
    }
}

pub(crate) fn finding(
    rule_id: &str,
    severity: Severity,
    message: impl Into<String>,
    objects: Vec<Id>,
    location: Option<Point>,
) -> Finding {
    Finding {
        id: finding_id(rule_id, &objects, ""),
        rule_id: rule_id.into(),
        severity,
        message: message.into(),
        objects,
        location,
        measured: None,
        required: None,
        suggested_fix: None,
        trace: Trace::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_list_keeps_its_length_and_the_words_around_it() {
        let nets: Vec<String> = (0..212).map(|i| format!("NET_{i}")).collect();
        let text = format!(
            "no voltage for: {} (class checked; voltage not)",
            nets.join(", ")
        );
        let s = shorten(&text).unwrap();
        assert_eq!(s.items, nets);
        assert_eq!(
            s.text,
            "no voltage for: NET_0, NET_1, NET_2, NET_3, NET_4, NET_5 and 206 more (class checked; voltage not)"
        );
        let clauses: Vec<String> = (0..30).map(|i| format!("N{i}: no path")).collect();
        let s = shorten(&clauses.join("; ")).unwrap();
        assert!(s.text.ends_with("N5: no path; and 24 more"), "{}", s.text);
        assert!(shorten("no current for: A, B, C").is_none());
    }

    #[test]
    fn a_shortened_reason_is_a_row_with_its_count_and_the_whole_list_stays_at_hand() {
        let p = Project::new("long");
        let nets: Vec<String> = (0..50).map(|i| format!("N{i}")).collect();
        let why = format!("no declared current for: {}", nets.join(", "));
        let rules = vec![rule("DRC-008", "", "", ""), rule("DRC-027", "", "", "")];
        let r = Report::new("DRC", &p, rules, vec![], vec![], vec![])
            .degrade("DRC-008", CheckState::Unknown, &why)
            .degrade("DRC-027", CheckState::Unknown, &why);
        assert_eq!(r.state_of("DRC-008"), CheckState::Unknown);
        assert_eq!(r.not_evaluated.len(), 2);
        assert_eq!(
            (r.not_evaluated[0].count, r.not_evaluated[0].first.len()),
            (50, 6)
        );
        assert_eq!(r.full_lists[0].text, why);
        // One missing declaration behind two rules is one cause.
        assert_eq!(r.causes.len(), 1, "{:?}", r.causes);
        assert_eq!(r.causes[0].unknown_rules, ["DRC-008", "DRC-027"]);
        assert_eq!(r.causes[0].findings, 0);
    }
}
