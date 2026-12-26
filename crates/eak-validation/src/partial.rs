//! A DRC run over part of the rules or part of the board (ADR-0123). It answers the question asked
//! and nothing else: the report has a check name of its own, `DRC-PARTIAL`, says what ran, and
//! holds every rule that did not run, or ran only here or there, as UNKNOWN. So no gate can take
//! it for a DRC, and its verdict is never better than UNKNOWN.

use crate::drc;
use crate::fast::{self, Focus, State};
use crate::report::{finding_id, Finding, Outcome, Report};
use crate::state::CheckState;
use eak_core::{Id, Project, Rect};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The check name of a partial report.
pub const CHECK: &str = "DRC-PARTIAL";

/// What to check. Every argument narrows the run further.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Scope {
    /// Only the rules of the fast tier ([`fast::RULES`]).
    pub fast: bool,
    /// Only these rules.
    pub rules: Vec<String>,
    /// Only findings placed in this rectangle, and those without a place.
    pub region: Option<Rect>,
    /// Only findings on objects of these nets, parts with a pad on them included.
    pub nets: Vec<String>,
    /// Only findings that name one of these objects.
    pub objects: Vec<Id>,
}

impl Scope {
    /// Whether this asks for the whole DRC.
    pub fn is_full(&self) -> bool {
        *self == Scope::default()
    }
}

/// What a partial run covered.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Coverage {
    pub rules_run: Vec<String>,
    pub rules_not_run: Vec<String>,
    /// In words: what was looked at, and that nothing else was.
    pub statement: String,
}

/// The objects with copper of `nets`.
fn objects_of(p: &Project, nets: &[String]) -> BTreeSet<Id> {
    let on = |net: &String| nets.contains(net);
    let pcb = &p.pcb;
    let tracks = pcb.tracks.values().filter(|t| on(&t.net)).map(|t| &t.id);
    let vias = pcb.vias.values().filter(|v| on(&v.net)).map(|v| &v.id);
    let zones = pcb.zones.values().filter(|z| on(&z.net)).map(|z| &z.id);
    let parts = pcb.footprints.values();
    let parts = parts.filter(|x| x.pad_nets.values().any(on)).map(|x| &x.id);
    tracks
        .chain(vias)
        .chain(zones)
        .chain(parts)
        .cloned()
        .collect()
}

/// The findings of DRC-004 for `nets`, which name no object.
fn open_nets<'a>(nets: impl Iterator<Item = &'a String>) -> BTreeSet<String> {
    nets.map(|n| finding_id("DRC-004", &[], &format!("net:{n}")))
        .collect()
}

fn refuse_unknown(
    what: &str,
    asked: &[String],
    known: impl Fn(&str) -> bool,
) -> Result<(), String> {
    match asked.iter().find(|x| !known(x)) {
        None => Ok(()),
        Some(x) => Err(format!("no {what} {x} on this board")),
    }
}

/// Runs `scope` on `p`. With `since`, an earlier state of the project and its revision, only what
/// that state did not have yet is reported. The error says which argument means nothing here.
pub fn run(p: &Project, scope: &Scope, since: Option<(&Project, u64)>) -> Result<Report, String> {
    let table = drc::rule_table(p);
    let known: Vec<&str> = table.iter().map(|r| r.id.as_str()).collect();
    let quick = |id: &str| fast::RULES.contains(&id);
    if let Some(id) = scope.rules.iter().find(|r| !known.contains(&r.as_str())) {
        return Err(format!("no rule {id}; the rules are {}", known.join(", ")));
    }
    if let Some(id) = scope.rules.iter().find(|r| scope.fast && !quick(r)) {
        return Err(format!(
            "{id} is not in the fast tier ({}); leave tier out to run it",
            fast::RULES.join(", ")
        ));
    }
    let wanted: Vec<&str> = known
        .iter()
        .copied()
        .filter(|r| scope.rules.is_empty() || scope.rules.iter().any(|x| x == r))
        .filter(|r| !scope.fast || quick(r))
        .collect();
    let nets: BTreeSet<&String> = p
        .pcb
        .footprints
        .values()
        .flat_map(|x| x.pad_nets.values())
        .chain(p.pcb.tracks.values().map(|t| &t.net))
        .chain(p.pcb.vias.values().map(|v| &v.net))
        .chain(p.pcb.zones.values().map(|z| &z.net))
        .collect();
    refuse_unknown("net", &scope.nets, |n| nets.iter().any(|x| *x == n))?;
    refuse_unknown("object", &scope.objects, |id| {
        p.pcb.footprints.contains_key(id)
            || p.pcb.tracks.contains_key(id)
            || p.pcb.vias.contains_key(id)
            || p.pcb.zones.contains_key(id)
            || p.pcb.cutouts.contains_key(id)
            || p.pcb.regions.contains_key(id)
            || p.pcb.texts.contains_key(id)
    })?;

    let on_nets = objects_of(p, &scope.nets);
    let on_nets_open = open_nets(scope.nets.iter());
    // The rules judge a pair when one of the two is asked for.
    let focus = match (scope.nets.is_empty(), scope.objects.is_empty()) {
        (false, _) => Focus::on(on_nets.clone()),
        (_, false)
            if scope
                .objects
                .iter()
                .all(|id| !p.pcb.cutouts.contains_key(id)) =>
        {
            Focus::on(scope.objects.iter().cloned().collect())
        }
        _ => Focus::all(),
    };
    let keep = |f: &Finding| {
        let named = |ids: &dyn Fn(&Id) -> bool| f.objects.iter().any(ids);
        (scope.nets.is_empty() || named(&|id| on_nets.contains(id)) || on_nets_open.contains(&f.id))
            && (scope.objects.is_empty() || named(&|id| scope.objects.contains(id)))
            && scope
                .region
                .is_none_or(|r| f.location.is_none_or(|at| r.contains(at)))
    };

    let mut degraded: Vec<(String, String)> = vec![];
    let mut findings = if wanted.iter().all(|r| quick(r)) {
        let state = State::new(p);
        let found = state.check(&focus, &wanted);
        for why in drc::clearance_doubts(p, &state, found.open) {
            degraded.push(("DRC-002".into(), why));
        }
        match since {
            Some((before, _)) => fast::changes(&State::new(before), &state, &wanted, None).new,
            None => found.findings,
        }
    } else {
        // The project's rule configuration is applied once, by the report below.
        let mut q = p.clone();
        q.constraints.rules.clear();
        let full = drc::run(&q);
        let open = |r: &&crate::state::RuleResult| r.state == CheckState::Unknown;
        for r in full.rule_results.iter().filter(open) {
            degraded.push((r.rule_id.clone(), r.reason.clone()));
        }
        let mut found = full.findings;
        if let Some((before, _)) = since {
            let mut b = before.clone();
            b.constraints.rules.clear();
            let old: BTreeSet<String> = drc::run(&b).findings.into_iter().map(|f| f.id).collect();
            found.retain(|f| !old.contains(&f.id));
        }
        found
    };
    findings.retain(|f| wanted.contains(&f.rule_id.as_str()) && keep(f));

    let left_out: Vec<String> = known
        .iter()
        .filter(|r| !wanted.contains(*r))
        .map(|r| r.to_string())
        .collect();
    let mut only = vec![];
    if let Some(r) = scope.region {
        let mm = eak_core::geom::to_mm;
        only.push(format!(
            "findings placed in {:.2},{:.2} to {:.2},{:.2} mm",
            mm(r.min.x),
            mm(r.min.y),
            mm(r.max.x),
            mm(r.max.y)
        ));
    }
    if !scope.nets.is_empty() {
        only.push(format!("objects of the nets {}", scope.nets.join(", ")));
    }
    if !scope.objects.is_empty() {
        only.push(format!("{} named object(s)", scope.objects.len()));
    }
    if let Some((_, revision)) = since {
        only.push(format!("findings that revision {revision} did not have"));
    }
    let mut statement = format!("{} of {} DRC rules ran", wanted.len(), known.len());
    if !only.is_empty() {
        statement += &format!(", only for {}", only.join(" and "));
    }
    if !left_out.is_empty() {
        statement += &format!("; the other {} were NOT RUN", left_out.len());
    }
    statement += ". This is not a DRC result: run_check {\"check\":\"drc\"} is";

    let ran: Vec<String> = wanted.iter().map(|r| r.to_string()).collect();
    let limits = vec![statement.clone()];
    let mut report = Report::new(CHECK, p, table, findings, vec![], limits);
    for rule in &left_out {
        report = report.degrade(rule, CheckState::Unknown, "not run");
    }
    for (rule, why) in degraded {
        report = report.degrade(&rule, CheckState::Unknown, &why);
    }
    if !only.is_empty() {
        let why = format!("ran only for {}", only.join(" and "));
        for rule in &ran {
            report = report.degrade(rule, CheckState::Unknown, &why);
        }
    }
    if report.errors == 0 {
        report.outcome = Outcome::Incomplete;
    }
    report.coverage = Some(Coverage {
        rules_run: ran,
        rules_not_run: left_out,
        statement,
    });
    Ok(report)
}
