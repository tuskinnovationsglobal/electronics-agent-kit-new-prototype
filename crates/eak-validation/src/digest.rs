//! A report as an agent reads it (ADR-0128): the causes first, then a few findings of each, with
//! filters, and the whole list on request. The saved evidence and the gates always hold every
//! finding; what is left out here is counted here.

use crate::causes::Cause;
use crate::report::{shortened, Finding, Report, Severity};
use serde_json::{json, Value};
use std::collections::BTreeMap;

/// Up to this many findings are printed without being asked for.
const INLINE: usize = 20;
/// Causes printed; the rest is one line with its totals.
const CAUSES: usize = 25;
/// Findings of each of the first [`LEADING`] causes; the causes after them show one.
const PER_CAUSE: usize = 3;
const LEADING: usize = 8;

/// What to show of a report.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub full: bool,
    pub cause: Option<String>,
    pub rules: Vec<String>,
    pub net: Option<String>,
    pub owner: Option<String>,
    /// The schematic sheet.
    pub zone: Option<String>,
    /// The floorplan zone of the board.
    pub floor_zone: Option<String>,
    pub introduced_since: Option<u64>,
    /// A rule id: print whole what it could not judge.
    pub not_evaluated: Option<String>,
}

impl Query {
    /// Reads the tool arguments; those of other names are not looked at.
    pub fn from_args(args: &Value) -> Result<Query, String> {
        let text = |key: &str| match args.get(key) {
            None | Some(Value::Null) => Ok(None),
            Some(Value::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
            Some(_) => Err(format!("{key} must be a non-empty text")),
        };
        let full = match args.get("full") {
            None | Some(Value::Null) => false,
            Some(v) => v.as_bool().ok_or("full must be true or false")?,
        };
        let introduced_since = match args.get("introduced_since") {
            None | Some(Value::Null) => None,
            Some(v) => Some(
                v.as_u64()
                    .ok_or("introduced_since must be a revision number")?,
            ),
        };
        let rules = match args.get("rules") {
            None | Some(Value::Null) => vec![],
            Some(v) => {
                let ids = v.as_array().ok_or("rules must be a list of rule ids")?;
                let ids: Option<Vec<String>> = ids
                    .iter()
                    .map(|r| r.as_str().map(|s| s.trim().to_uppercase()))
                    .collect();
                ids.ok_or("rules must be a list of rule ids")?
            }
        };
        Ok(Query {
            full,
            cause: text("cause")?,
            rules,
            net: text("net")?,
            owner: text("owner")?,
            zone: text("zone")?,
            floor_zone: text("floor_zone")?,
            introduced_since,
            not_evaluated: text("not_evaluated")?.map(|r| r.to_uppercase()),
        })
    }

    fn filters(&self) -> bool {
        *self
            != Query {
                full: self.full,
                not_evaluated: self.not_evaluated.clone(),
                ..Query::default()
            }
    }

    fn matches(&self, f: &Finding) -> bool {
        let same = |want: &Option<String>, have: &[&Option<String>]| {
            let Some(want) = want else { return true };
            have.iter()
                .filter_map(|h| h.as_deref())
                .any(|h| h.eq_ignore_ascii_case(want))
        };
        let t = &f.trace;
        // The actor label is `agent:<name>@<session>`: the name alone is enough.
        let owned = self.owner.as_ref().is_none_or(|want| {
            let have = t.owner.as_deref().unwrap_or("").to_lowercase();
            !have.is_empty() && have.contains(&want.to_lowercase())
        });
        // After an open interval the finding may be younger than the revision asked for.
        let recent = self.introduced_since.is_none_or(|since| {
            t.introduced_at_revision.is_some_and(|at| at >= since)
                || t.introduced_after_revision.is_some()
        });
        owned
            && recent
            && same(&self.cause, &[&t.cause])
            && same(&self.net, &[&t.net, &t.other_net])
            && same(&self.zone, &[&t.zone])
            && same(&self.floor_zone, &[&t.floor_zone])
            && (self.rules.is_empty() || self.rules.contains(&f.rule_id))
    }
}

/// `r` as an agent reads it. The counts at the top are those of the whole report, always.
pub fn report(r: &Report, q: &Query) -> Value {
    let mut out = json!({
        "check": r.check,
        "revision": r.revision,
        "input_sha256": r.input_sha256,
        "tool": r.tool,
        "outcome": r.outcome,
        "overall": r.overall,
        "errors": r.errors,
        "warnings": r.warnings,
        "rules_evaluated": r.rules.len(),
        "findings_total": r.findings.len(),
    });
    if let Some(rule) = &q.not_evaluated {
        out["not_evaluated"] = json!(rows(r, |id| id == rule));
        out["not_evaluated_full"] = json!(whole(r, rule));
        return out;
    }
    let matched: Vec<&Finding> = r.findings.iter().filter(|f| q.matches(f)).collect();
    if q.filters() {
        let count = |s: Severity| matched.iter().filter(|f| f.severity == s).count();
        out["matching"] = json!({
            "findings": matched.len(),
            "errors": count(Severity::Error),
            "warnings": count(Severity::Warning),
        });
        if q.introduced_since.is_some() {
            let unknown = r.findings.iter().filter(|f| {
                let t = &f.trace;
                t.introduced_at_revision.is_none() && t.introduced_after_revision.is_none()
            });
            out["matching"]["origin_unknown"] = json!(unknown.count());
        }
    }
    let mut per_cause: BTreeMap<&str, usize> = BTreeMap::new();
    for f in &matched {
        *per_cause
            .entry(f.trace.cause.as_deref().unwrap_or(""))
            .or_default() += 1;
    }
    let causes: Vec<&Cause> = r
        .causes
        .iter()
        .filter(|c| !q.filters() || per_cause.contains_key(c.id.as_str()))
        .collect();
    let limit = if q.full { causes.len() } else { CAUSES };
    out["causes"] = causes
        .iter()
        .take(limit)
        .map(|c| {
            let mut v = json!(c);
            if q.filters() {
                v["matching"] = json!(per_cause.get(c.id.as_str()));
            }
            v
        })
        .collect();
    let rest = causes.get(limit..).unwrap_or(&[]);
    if !rest.is_empty() {
        out["causes_left_out"] = json!({
            "causes": rest.len(),
            "findings": rest.iter().map(|c| c.findings).sum::<usize>(),
            "errors": rest.iter().map(|c| c.errors).sum::<usize>(),
        });
    }
    let all = q.full || q.cause.is_some() || matched.len() <= INLINE;
    let shown: Vec<&Finding> = if all {
        matched
    } else {
        let mut left: BTreeMap<&str, usize> = causes
            .iter()
            .take(CAUSES)
            .enumerate()
            .map(|(i, c)| (c.id.as_str(), if i < LEADING { PER_CAUSE } else { 1 }))
            .collect();
        matched
            .into_iter()
            .filter(|f| {
                let cause = f.trace.cause.as_deref().unwrap_or("");
                match left.get_mut(cause) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        true
                    }
                    _ => false,
                }
            })
            .collect()
    };
    out["findings_shown"] = json!(shown.len());
    out["findings"] = json!(shown);
    if !all {
        let call = match r.coverage {
            Some(_) => "the same call with \"cause\":\"<id>\"".to_string(),
            None => format!(
                "run_check {{\"check\":\"{}\",\"cause\":\"<id>\"}}",
                r.check.to_lowercase()
            ),
        };
        out["more"] = json!(format!(
            "the first findings of each cause are shown: {call} lists all of one cause, \"full\":true lists everything"
        ));
    }
    out["not_evaluated"] = json!(rows(r, |_| true));
    out["not_implemented"] = json!(r.not_implemented);
    out["limitations"] = json!(r.limitations);
    if q.full {
        out["rule_results"] = json!(r.rule_results);
        out["full_lists"] = json!(r.full_lists);
    }
    out
}

/// The rules that could not be judged; a row whose list was cut says how to get it whole.
fn rows(r: &Report, keep: impl Fn(&str) -> bool) -> Vec<Value> {
    let kept = r.not_evaluated.iter().filter(|n| keep(&n.rule_id));
    kept.map(|n| {
        let mut v = json!(n);
        if n.count > 0 {
            let check = match r.coverage {
                Some(_) => "drc".to_string(),
                None => r.check.to_lowercase(),
            };
            v["full_list"] = json!(format!(
                "run_check {{\"check\":\"{check}\",\"not_evaluated\":\"{}\"}}",
                n.rule_id
            ));
        }
        v
    })
    .collect()
}

/// Everything `rule` could not judge, unshortened: its reasons and the limitations that name it.
fn whole(r: &Report, rule: &str) -> Vec<String> {
    let full = r.full_lists.iter();
    let mut out: Vec<String> = full
        .filter(|t| t.rule_id == rule || (t.rule_id.is_empty() && t.text.contains(rule)))
        .map(|t| t.text.clone())
        .collect();
    let short = r.not_evaluated.iter();
    let short = short.filter(|n| n.rule_id == rule && n.count == 0);
    out.extend(short.map(|n| n.reason.clone()));
    let cut: Vec<String> = r.full_lists.iter().map(|t| shortened(&t.text)).collect();
    let limits = r.limitations.iter();
    out.extend(
        limits
            .filter(|l| l.contains(rule) && !cut.contains(l))
            .cloned(),
    );
    out
}
