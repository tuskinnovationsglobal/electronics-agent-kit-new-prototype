//! The fast DRC tier in the harness (ADR-0123): `run_check` over part of the rules or of the board,
//! and what an edit changed on a board that is too large for every check after every edit.
//!
//! Both say what they covered. A partial run is never stored as evidence and carries a check name
//! of its own, so no gate can take it for a DRC.

use crate::flow;
use crate::tools::{ErrorCode, Fail};
use eak_core::budget::{self, Budget};
use eak_core::{Point, Project, Rect};
use eak_runtime::command::NewFinding;
use eak_runtime::Engine;
use eak_validation::digest::{self, Query};
use eak_validation::fast::{self, State};
use eak_validation::partial::{self, Scope};
use eak_validation::{erc, Finding};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Findings quoted when a batch is refused.
const QUOTED: usize = 20;

/// The arguments of `run_check` that narrow a run; `tools::check_args` adds those that choose what
/// is shown.
pub(crate) fn schema() -> Value {
    let texts = |d: &str| json!({"type": "array", "items": {"type": "string"}, "description": d});
    let corner = json!({"type": "object", "properties": {"x": {"type": "integer"}, "y": {"type": "integer"}},
                        "required": ["x", "y"], "additionalProperties": false});
    json!({
        "check": {"type": "string", "enum": ["erc", "drc", "mech", "dfm", "all"]},
        "tier": {"type": "string", "enum": ["fast", "full"], "description": "drc. fast: shorts, clearance, board edge, holes and connectivity in seconds, the rest reported as not run. Default full"},
        "rules": texts("only these rules; a drc then runs in part"),
        "nets": texts("drc: only on these nets"),
        "objects": texts("drc: only on these object ids"),
        "region": {"type": "object", "properties": {"min": corner.clone(), "max": corner}, "required": ["min", "max"],
                   "additionalProperties": false, "description": "drc: only in this rectangle, nm; also taken as [x0, y0, x1, y1]"},
        "since_revision": {"type": "integer", "minimum": 0, "description": "drc: only what this revision did not have"},
    })
}

fn invalid(message: String, call: Value) -> Fail {
    let call = json!({"tool": "run_check", "arguments": call});
    Fail(ErrorCode::InvalidArguments, message, json!({"try": call}))
}

fn texts(args: &Value, key: &str) -> Vec<String> {
    let all = args[key].as_array().into_iter().flatten();
    all.filter_map(Value::as_str).map(String::from).collect()
}

fn region(args: &Value) -> Result<Option<Rect>, Fail> {
    let r = &args["region"];
    if r.is_null() {
        return Ok(None);
    }
    let corner = |k: &str| Some(Point::new(r[k]["x"].as_i64()?, r[k]["y"].as_i64()?));
    match (corner("min"), corner("max")) {
        (Some(min), Some(max)) if min.x < max.x && min.y < max.y => Ok(Some(Rect { min, max })),
        _ => Err(invalid(
            "region needs min below and left of max, in nm".into(),
            json!({"check": "drc", "tier": "fast",
                   "region": {"min": {"x": 0, "y": 0}, "max": {"x": 10_000_000, "y": 10_000_000}}}),
        )),
    }
}

/// The part of the DRC `args` ask for. `None`: a whole check.
pub(crate) fn partial_check(engine: &Engine, args: &Value) -> Result<Option<Value>, Fail> {
    let check = args["check"].as_str().unwrap_or("");
    let scope = Scope {
        fast: args["tier"] == "fast",
        rules: texts(args, "rules"),
        region: region(args)?,
        nets: texts(args, "nets"),
        objects: texts(args, "objects"),
    };
    let since = args["since_revision"].as_u64();
    // Every other check runs whole, and `rules` chooses what is shown of it.
    let narrowed = Scope {
        rules: vec![],
        ..scope.clone()
    };
    if narrowed.is_full() && since.is_none() && (check != "drc" || scope.rules.is_empty()) {
        return Ok(None);
    }
    if check != "drc" {
        return Err(invalid(
            format!(
                "tier, nets, objects, region and since_revision are for the check drc, not {check}"
            ),
            json!({"check": "drc", "tier": "fast"}),
        ));
    }
    let start = Instant::now();
    let retry = json!({"check": "drc", "tier": "fast"});
    let earlier = match since {
        None => None,
        Some(r) => Some((
            engine
                .project_at(r)
                .map_err(|e| invalid(e, retry.clone()))?,
            r,
        )),
    };
    let earlier = earlier.as_ref().map(|(p, r)| (p, *r));
    let mut query = Query::from_args(args).map_err(|e| invalid(e, retry.clone()))?;
    // The run itself is held to them.
    query.rules.clear();
    let mut reports = [
        partial::run(engine.project(), &scope, earlier).map_err(|e| invalid(e, retry.clone()))?
    ];
    crate::provenance::annotate(engine.dir(), engine.project(), &mut reports);
    crate::tools::known_filters(&reports, &query)?;
    let [mut report] = reports;
    let coverage = report.coverage.clone();
    let coverage = coverage.as_ref();
    let statement = coverage.map_or("", |c| c.statement.as_str());
    let ran = |id: &str| coverage.is_some_and(|c| c.rules_run.iter().any(|r| r == id));
    let mut not_checked = flow::not_checked(&report);
    not_checked.retain(|v| v["rule_id"].as_str().is_some_and(ran));
    let mut out = json!({
        "revision": engine.project().revision,
        "summary": format!("{} error(s), {} warning(s) in a partial run. {statement}", report.errors, report.warnings),
        "partial": true,
        "not_checked": not_checked,
        "errors": report.errors,
        "warnings": report.warnings,
        "seconds": start.elapsed().as_secs_f64(),
        "note": "a partial run is not stored as evidence and no gate accepts it",
    });
    // What did not run is in the coverage, once.
    report.causes.retain(|c| c.findings > 0);
    report.not_evaluated.retain(|n| ran(&n.rule_id));
    let mut r = digest::report(&report, &query);
    r["coverage"] = json!(coverage);
    out["reports"] = json!([r]);
    Ok(Some(out))
}

/// The state of `p`, kept from the edit before when nothing changed since.
pub(crate) fn state(p: &Project) -> Arc<State> {
    static LAST: Mutex<Option<Arc<State>>> = Mutex::new(None);
    if let Ok(last) = LAST.lock() {
        if let Some(s) = last.as_ref().filter(|s| s.project() == p) {
            return s.clone();
        }
    }
    let s = Arc::new(State::new(p));
    if let Ok(mut last) = LAST.lock() {
        *last = Some(s.clone());
    }
    s
}

/// What an edit changed on a large board: the fast rules near what it touched, and ERC when it
/// touched the schematic.
pub(crate) struct Delta {
    pub(crate) new: Vec<Finding>,
    pub(crate) fixed: Vec<Finding>,
    pub(crate) rest: Value,
}

/// A comparison that did not begin.
fn no_time() -> fast::Changes {
    fast::Changes {
        skipped: fast::RULES.to_vec(),
        objects: Some(0),
        ..Default::default()
    }
}

/// The findings `p` has in its schematic and `old` has not, and the other way round.
fn erc_changes(old: &Project, p: &Project) -> (Vec<Finding>, Vec<Finding>) {
    let of = |p: &Project| {
        let mut q = p.clone();
        q.constraints.rules.clear();
        erc::run(&q).findings
    };
    let (mut was, mut is) = (of(old), of(p));
    let ids = |f: &[Finding]| -> BTreeSet<String> { f.iter().map(|x| x.id.clone()).collect() };
    let (had, has) = (ids(&was), ids(&is));
    is.retain(|f| !had.contains(&f.id));
    was.retain(|f| !has.contains(&f.id));
    (is, was)
}

/// Compares `old` with `p` in the time `left`, both states of the board included. What it did not
/// get to is named, and then the answer says that it is incomplete.
pub(crate) fn delta(old: &Project, p: &Project, left: Duration) -> Delta {
    let start = Instant::now();
    let schematic = old.schematic != p.schematic;
    let work = || {
        // The schematic first: when it changed, that is what the edit was about.
        let erc = schematic.then(|| budget::part(|| erc_changes(old, p)));
        let states = budget::part(|| {
            budget::checkpoint();
            (state(old), state(p))
        });
        let c = states
            .as_ref()
            .map(|(before, after)| fast::changes_in_time(before, after, &fast::RULES));
        let c = c.unwrap_or_else(|_| no_time());
        // The connections are counted when the rule about them ran; that is the work.
        let counts = states.ok().map(|(before, after)| {
            let open = c.ran.contains(&"DRC-004");
            let open = open.then(|| json!({"before": before.unrouted(), "now": after.unrouted()}));
            let waiting = json!({"before": before.waiting(), "now": after.waiting()});
            (waiting, open)
        });
        (erc, c, counts)
    };
    // Every part above ends by itself, so there is always an answer.
    let done = budget::run(&Budget::new(Some(left)), work);
    let (erc, c, counts) =
        done.unwrap_or_else(|why| (schematic.then_some(Err(why)), no_time(), None));
    let (mut new, mut fixed) = (c.new, c.fixed);
    let mut skipped = c.skipped;
    match erc {
        Some(Ok((is, was))) => {
            new.extend(is);
            fixed.extend(was);
        }
        Some(Err(_)) => skipped.push("ERC"),
        None => {}
    }
    let looked_at = match c.objects {
        _ if c.ran.is_empty() => "nothing on the board: the time was up".into(),
        Some(n) => {
            format!("the {n} object(s) that changed, zone fills included, and everything near them")
        }
        None => {
            "the whole board: the edit changed rules, layers, the outline or a part in use".into()
        }
    };
    let not_run = match schematic {
        true => "every other DRC rule, DFM and the schematic layout",
        false => "every other DRC rule, DFM and ERC (the schematic did not change)",
    };
    let mut rest = json!({
        "coverage": {
            "tier": "fast",
            "rules_run": c.ran,
            "looked_at": looked_at,
            "not_run": format!("{not_run}: call run_check when the step is finished"),
        },
    });
    if let Some((waiting, open)) = counts {
        rest["not_placed"] = waiting;
        if let Some(open) = open {
            rest["unrouted_connections"] = open;
        }
    }
    if !skipped.is_empty() {
        rest["partial"] = json!(true);
        rest["summary"] = json!(format!(
            "INCOMPLETE: the time was up before {}. No new finding here is not a pass: call run_check",
            skipped.join(", ")
        ));
        rest["coverage"]["rules_not_run_for_time"] = json!(skipped);
    }
    rest["seconds"] = json!(start.elapsed().as_secs_f64());
    Delta { new, fixed, rest }
}

/// The details of a batch refused by `reject_if_new`.
pub(crate) fn refused(findings: &[NewFinding]) -> Value {
    let mut call = json!({"check": "drc", "tier": "fast"});
    if let Some(at) = findings.iter().find_map(|f| f.finding.location) {
        let r = 2_000_000;
        call["region"] =
            json!({"min": {"x": at.x - r, "y": at.y - r}, "max": {"x": at.x + r, "y": at.y + r}});
    }
    let first: Vec<&NewFinding> = findings.iter().take(QUOTED).collect();
    json!({
        "gate": "reject_if_new",
        "findings": first,
        "findings_total": findings.len(),
        "next": "nothing was written. Change the steps that made these findings and send the batch again; the call in `try` shows what is there already",
        "try": {"tool": "run_check", "arguments": call},
    })
}
