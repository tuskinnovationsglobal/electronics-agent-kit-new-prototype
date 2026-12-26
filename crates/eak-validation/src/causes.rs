//! Causes first (ADR-0128): the findings of a report grouped by what one fix can settle.
//!
//! The groups come from structure, not from the wording of a message: the part or the copper that
//! many findings share, the journal revision that brought them, the net they are on, the rule.
//! Grouping never changes a finding, its severity or a count; it only says which findings belong
//! together, so a gate that reads the findings sees exactly what it saw before.

use crate::gates::blocked_by;
use crate::report::{finding_id, Finding, NotEvaluated, RuleInfo, Severity};
use crate::state::{CheckState, RuleResult};
use eak_core::geom::point_in_polygon;
use eak_core::{FootprintInstance, Id, Point, Project, Rect, Side};
use eak_engineering::{courtyards, netlist};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet};

/// Findings that share a part, a net or an edit before the share is called their cause.
const SHARED: usize = 3;
/// Names quoted in a title.
const NAMED: usize = 6;

/// What kind of work removes a cause.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FixKind {
    /// A library part is wrong or incomplete.
    Library,
    /// A value only the designer knows is missing or contradicts the design.
    Declaration,
    Schematic,
    /// The board does not follow the schematic yet.
    Sync,
    BoardSetup,
    Placement,
    Routing,
    /// Copper was poured and not stitched yet: a normal state in the middle of the work.
    StitchingPending,
    Pour,
    Silkscreen,
    /// One edit brought the findings: correct or take back that edit.
    Edit,
}

/// One thing to do, and the findings it explains.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cause {
    /// The same cause has the same id in every report and at every revision.
    pub id: String,
    pub title: String,
    pub findings: usize,
    pub errors: usize,
    pub warnings: usize,
    pub rules: Vec<String>,
    /// Rules that could not be judged for this reason; such a cause has no finding.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unknown_rules: Vec<String>,
    /// Gates that stay shut while the cause stands.
    pub blocks: Vec<String>,
    pub fix_kind: FixKind,
    pub fix: String,
    /// The call that settles it, when one call does: `{"tool", "arguments"}`. An argument in
    /// `<...>` is for the designer to fill in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub net: Option<String>,
    /// The offending object, or the first few of them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<Id>,
    /// Findings by the actor who owns the offending object, where the journal says so.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub owners: BTreeMap<String, usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced_at_revision: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub introduced_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    /// A rule and the key it gave its findings itself.
    Key(String, String),
    Stitching,
    Unplaced,
    Pin1(&'static str),
    Legend(&'static str),
    /// A part, track, via or zone that many findings share.
    Object(Id),
    /// The journal revision that brought them.
    Edit(u64),
    Net(String, String),
    Rule(String),
}

impl Kind {
    fn id(&self) -> String {
        let key = match self {
            Kind::Key(rule, key) => format!("key|{rule}|{key}"),
            Kind::Stitching => "stitching".into(),
            Kind::Unplaced => "unplaced".into(),
            Kind::Pin1(side) => format!("pin1|{side}"),
            Kind::Legend(side) => format!("legend|{side}"),
            Kind::Object(id) => format!("object|{id}"),
            Kind::Edit(revision) => format!("edit|{revision}"),
            Kind::Net(rule, net) => format!("net|{rule}|{net}"),
            Kind::Rule(rule) => format!("rule|{rule}"),
        };
        cause_id(&key)
    }
}

fn cause_id(key: &str) -> String {
    let hex = format!("{:x}", Sha256::digest(key.as_bytes()));
    format!("C-{}", &hex[..8])
}

/// Rules whose findings are a pair of parts too close to one another.
const PART_PAIRS: [&str; 2] = ["DRC-007", "MECH-002"];
/// Rules whose findings one careless edit of copper brings.
const COPPER: [&str; 8] = [
    "DRC-002", "DRC-003", "DRC-018", "DRC-021", "DRC-029", "DRC-032", "DRC-034", "DRC-036",
];
/// Rules that say nothing useful about a part that has not been placed yet.
const NEEDS_PLACE: [&str; 5] = ["DRC-005", "DRC-007", "DRC-038", "MECH-002", "MECH-005"];
/// Rules with one finding for each net: the net is no cause, the open work is.
const ONE_PER_NET: [&str; 2] = ["DRC-004", "ERC-034"];

// ---- where a finding belongs

/// Checks whose findings have a place on the board; those of the others lie on a sheet.
const ON_BOARD: [&str; 3] = ["DRC-", "DFM-", "MECH-"];

/// The floorplan zone a finding lies in: by its place, else by the part, via or track it names.
fn floor_zone_of(p: &Project, f: &Finding) -> Option<String> {
    if p.pcb.floor_zones.is_empty() || !ON_BOARD.iter().any(|c| f.rule_id.starts_with(c)) {
        return None;
    }
    let named = |at: Point| p.floor_zone_at(at).map(|z| z.name.clone());
    let place = |id: &Id| {
        let part = p.pcb.footprints.get(id).map(|x| x.position);
        let via = || p.pcb.vias.get(id).map(|v| v.position);
        let track = || p.pcb.tracks.get(id).map(|t| t.a);
        part.or_else(via).or_else(track)
    };
    match f.location {
        Some(at) => named(at),
        None => f.objects.iter().filter_map(place).find_map(named),
    }
}

/// Fills in the net, the sheet and the floorplan zone of each finding from the project.
pub(crate) fn locate(p: &Project, findings: &mut [Finding]) {
    let by_key = LazyCell::new(|| open_nets(p));
    let nl = LazyCell::new(|| netlist::build(p));
    for f in findings {
        if f.trace.zone.is_none() {
            f.trace.zone = f.objects.iter().find_map(|id| sheet_of(p, id));
        }
        if f.trace.floor_zone.is_none() {
            f.trace.floor_zone = floor_zone_of(p, f);
        }
        if f.trace.net.is_some() {
            continue;
        }
        let mut nets: Vec<String> = vec![];
        let mut add = |net: Option<&String>| {
            if let Some(n) = net.filter(|n| !n.is_empty() && !nets.contains(*n)) {
                nets.push(n.clone());
            }
        };
        if f.objects.is_empty() {
            add(by_key.get(f.id.as_str()));
        }
        for id in &f.objects {
            add(p.pcb.tracks.get(id).map(|t| &t.net));
            add(p.pcb.vias.get(id).map(|v| &v.net));
            add(p.pcb.zones.get(id).map(|z| &z.net));
            add(p.schematic.labels.get(id).map(|l| &l.name));
        }
        // A pad has no id of its own: it is the pad of the part where the finding is.
        let of_parts = !PART_PAIRS.contains(&f.rule_id.as_str()) && f.rule_id != "DRC-010";
        if let Some(at) = f.location.filter(|_| of_parts) {
            for id in &f.objects {
                if let Some(fp) = p.pcb.footprints.get(id) {
                    add(pad_net(p, fp, at, &f.message));
                }
                if let Some(s) = p.schematic.symbols.get(id) {
                    let def = p.library.get(&s.component_id);
                    let pin = def
                        .iter()
                        .flat_map(|d| &d.symbol.pins)
                        .find(|q| p.pin_position(s, &q.number) == Some(at));
                    let key = pin.map(|q| (s.id.clone(), q.number.clone()));
                    add(key.and_then(|k| nl.pin_net.get(&k)));
                }
            }
        }
        let mut nets = nets.into_iter();
        f.trace.net = nets.next();
        f.trace.other_net = nets.next();
    }
}

/// The id of the unrouted-net finding of every net: its key is the net, and it has no object.
fn open_nets(p: &Project) -> BTreeMap<String, String> {
    let pads = p.pcb.footprints.values().flat_map(|f| f.pad_nets.values());
    let tracks = p.pcb.tracks.values().map(|t| &t.net);
    let nets: BTreeSet<&String> = pads
        .chain(tracks)
        .chain(p.pcb.vias.values().map(|v| &v.net))
        .chain(p.pcb.zones.values().map(|z| &z.net))
        .collect();
    nets.into_iter()
        .map(|n| (finding_id("DRC-004", &[], &format!("net:{n}")), n.clone()))
        .collect()
}

fn sheet_of(p: &Project, id: &str) -> Option<String> {
    let s = &p.schematic;
    let symbol = |id: &str| s.symbols.get(id).map(|x| &x.sheet_id);
    let part = p.pcb.footprints.get(id);
    let sheet = part
        .and_then(|f| symbol(&f.symbol_id))
        .or_else(|| symbol(id))
        .or_else(|| s.wires.get(id).map(|w| &w.sheet_id))
        .or_else(|| s.labels.get(id).map(|l| &l.sheet_id))?;
    s.sheets.get(sheet).map(|x| x.name.clone())
}

/// The net of the pad of `fp` nearest to `at`. A message that names nets in brackets, as the
/// clearance rules do, narrows it to those.
fn pad_net<'a>(
    p: &Project,
    fp: &'a FootprintInstance,
    at: Point,
    message: &str,
) -> Option<&'a String> {
    let def = p.library.get(&fp.component_id)?;
    let gap = |pad: &eak_core::PadDef| {
        let (w, h) = fp.rotation.apply_size(pad.size_x, pad.size_y);
        let r = Rect::centered(p.pad_position(fp, pad), w, h);
        let dx = (r.min.x - at.x).max(at.x - r.max.x).max(0) as f64;
        let dy = (r.min.y - at.y).max(at.y - r.max.y).max(0) as f64;
        dx.hypot(dy)
    };
    let mut pads: Vec<(f64, &String)> = def
        .footprint
        .pads
        .iter()
        .filter_map(|pad| Some((gap(pad), fp.pad_nets.get(&pad.number)?)))
        .collect();
    if pads
        .iter()
        .any(|(_, n)| message.contains(&format!("({n})")))
    {
        pads.retain(|(_, n)| message.contains(&format!("({n})")));
    }
    let best = pads.into_iter().min_by(|a, b| a.0.total_cmp(&b.0));
    best.map(|(_, net)| net)
}

// ---- grouping

/// Gives every finding its cause and returns the causes, most errors first.
pub(crate) fn assign(
    p: &Project,
    rules: &[RuleInfo],
    results: &[RuleResult],
    findings: &mut [Finding],
    stitching_pending: bool,
) -> Vec<Cause> {
    let mut kinds: Vec<Option<Kind>> = vec![None; findings.len()];
    let off = unplaced(p);
    for (f, kind) in findings.iter().zip(&mut kinds) {
        *kind = own_kind(p, f, &off, stitching_pending);
    }
    shared_object(p, findings, &mut kinds, &PART_PAIRS);
    let edit = |f: &Finding| {
        let revision = f.trace.introduced_at_revision;
        let copper = COPPER.contains(&f.rule_id.as_str()) && f.severity == Severity::Error;
        revision.filter(|_| copper).map(Kind::Edit)
    };
    shared_kind(findings, &mut kinds, edit);
    shared_object(p, findings, &mut kinds, &COPPER);
    shared_kind(findings, &mut kinds, |f| {
        let net = f.trace.net.clone();
        let net = net.filter(|_| !ONE_PER_NET.contains(&f.rule_id.as_str()));
        net.map(|n| Kind::Net(f.rule_id.clone(), n))
    });
    let mut groups: BTreeMap<Kind, Vec<usize>> = BTreeMap::new();
    for (i, kind) in kinds.into_iter().enumerate() {
        let kind = kind.unwrap_or_else(|| Kind::Rule(findings[i].rule_id.clone()));
        groups.entry(kind).or_default().push(i);
    }
    let mut out: Vec<Cause> = vec![];
    for (kind, members) in groups {
        let id = kind.id();
        for &i in &members {
            findings[i].trace.cause = Some(id.clone());
        }
        let group: Vec<&Finding> = members.iter().map(|&i| &findings[i]).collect();
        out.push(describe(p, rules, results, &kind, id, &group));
    }
    order(&mut out);
    out
}

/// Most errors first, then most findings; causes without a finding last.
pub(crate) fn order(causes: &mut [Cause]) {
    causes.sort_by(|a, b| {
        (b.errors, b.findings)
            .cmp(&(a.errors, a.findings))
            .then(a.id.cmp(&b.id))
    });
}

/// Parts whose centre is not on the board.
fn unplaced(p: &Project) -> BTreeSet<&str> {
    let outline = p.pcb.board.outline_path();
    if outline.len() < 3 {
        return BTreeSet::new();
    }
    let parts = p.pcb.footprints.values();
    parts
        .filter(|f| !point_in_polygon(f.position, &outline))
        .map(|f| f.id.as_str())
        .collect()
}

/// The cause a finding has by itself, whatever else the report holds.
fn own_kind(
    p: &Project,
    f: &Finding,
    off: &BTreeSet<&str>,
    stitching_pending: bool,
) -> Option<Kind> {
    if let Some(key) = &f.trace.cause_key {
        return Some(Kind::Key(f.rule_id.clone(), key.clone()));
    }
    let rule = f.rule_id.as_str();
    if stitching_pending && rule == "DRC-042" {
        return Some(Kind::Stitching);
    }
    if NEEDS_PLACE.contains(&rule) {
        let mut parts = f
            .objects
            .iter()
            .filter(|id| p.pcb.footprints.contains_key(*id))
            .peekable();
        if parts.peek().is_some() && parts.all(|id| off.contains(id.as_str())) {
            return Some(Kind::Unplaced);
        }
    }
    if rule == "DRC-038" {
        let object = f.objects.first()?;
        let part = p.pcb.footprints.get(object).map(|x| x.side);
        let text = p.pcb.texts.get(object);
        let side = part.or_else(|| text.and_then(|t| t.layer.silk_side()));
        let side = match side? {
            Side::Top => "top",
            Side::Bottom => "bottom",
        };
        // The rule keys its pin-1 findings; the id follows from the key.
        let is = |key: &str| f.id == finding_id(rule, &f.objects, key);
        return Some(match is("pin1") || is("pin1-inside") {
            true => Kind::Pin1(side),
            false => Kind::Legend(side),
        });
    }
    None
}

/// Gives a kind to the findings without one that share it with at least [`SHARED`] in all.
fn shared_kind(
    findings: &[Finding],
    kinds: &mut [Option<Kind>],
    of: impl Fn(&Finding) -> Option<Kind>,
) {
    let mut groups: BTreeMap<Kind, Vec<usize>> = BTreeMap::new();
    for (i, f) in findings
        .iter()
        .enumerate()
        .filter(|(i, _)| kinds[*i].is_none())
    {
        if let Some(kind) = of(f) {
            groups.entry(kind).or_default().push(i);
        }
    }
    for (kind, members) in groups.into_iter().filter(|(_, m)| m.len() >= SHARED) {
        for i in members {
            kinds[i] = Some(kind.clone());
        }
    }
}

/// Finds the objects that many findings of `rules` have in common, the most frequent one first:
/// one frame around sixty parts, one track across nine vias.
fn shared_object(p: &Project, findings: &[Finding], kinds: &mut [Option<Kind>], rules: &[&str]) {
    let open = |(i, f): &(usize, &Finding)| {
        kinds[*i].is_none() && rules.contains(&f.rule_id.as_str()) && f.objects.len() > 1
    };
    let mut open: Vec<(usize, &Finding)> = findings.iter().enumerate().filter(open).collect();
    // Of two objects in the same number of findings the larger part is the one that reaches out.
    let area = |id: &str| {
        let court = p.pcb.footprints.get(id).and_then(|f| courtyard(p, f));
        court.map_or(0, |r| i128::from(r.width()) * i128::from(r.height()))
    };
    while open.len() >= SHARED {
        let mut count: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, f) in &open {
            for id in &f.objects {
                *count.entry(id).or_default() += 1;
            }
        }
        let most = count.into_iter().max_by(|a, b| {
            let size = |x: &(&str, usize)| (x.1, area(x.0));
            size(a).cmp(&size(b)).then(b.0.cmp(a.0))
        });
        let Some((id, _)) = most.filter(|(_, n)| *n >= SHARED) else {
            break;
        };
        let id = id.to_string();
        open.retain(|(i, f)| {
            let hit = f.objects.contains(&id);
            if hit {
                kinds[*i] = Some(Kind::Object(id.clone()));
            }
            !hit
        });
    }
}

fn courtyard(p: &Project, fp: &FootprintInstance) -> Option<Rect> {
    let def = &p.library.get(&fp.component_id)?.footprint;
    let (w, h) = fp
        .rotation
        .apply_size(def.courtyard_half_w * 2, def.courtyard_half_h * 2);
    Some(Rect::centered(fp.position, w, h))
}

// ---- words

fn listed(names: impl IntoIterator<Item = String>) -> String {
    let names: BTreeSet<String> = names.into_iter().collect();
    let shown: Vec<&str> = names.iter().take(NAMED).map(String::as_str).collect();
    match names.len().saturating_sub(NAMED) {
        0 => shown.join(", "),
        more => format!("{} and {more} more", shown.join(", ")),
    }
}

/// The name a person knows an object by.
fn name(p: &Project, id: &str) -> String {
    let pcb = &p.pcb;
    if let Some(f) = pcb.footprints.get(id) {
        return f.refdes.clone();
    }
    let track = pcb.tracks.get(id).map(|t| ("track", &t.net));
    let via = || pcb.vias.get(id).map(|v| ("via", &v.net));
    let zone = || pcb.zones.get(id).map(|z| ("zone", &z.net));
    match track.or_else(via).or_else(zone) {
        Some((what, net)) => format!("{what} {id} ({net})"),
        None => id.to_string(),
    }
}

/// What kind of work the findings of a rule ask for.
fn kind_of(rule: &str) -> FixKind {
    use FixKind::*;
    match rule {
        "DRC-005" | "DRC-007" | "DRC-044" | "MECH-001" | "MECH-002" | "MECH-004" | "MECH-005" => {
            Placement
        }
        "DRC-006" | "DRC-009" | "DRC-016" | "DRC-017" | "DRC-033" => BoardSetup,
        "DRC-010" | "DRC-011" => Sync,
        "DRC-013" | "DRC-014" | "DRC-032" | "DRC-041" | "DRC-042" | "DRC-043" | "DRC-045"
        | "DRC-047" => Pour,
        "DRC-015" | "DRC-020" | "DRC-023" | "DRC-038" | "DRC-046" => Silkscreen,
        "DRC-030" | "DRC-031" | "ERC-033" | "ERC-036" => Declaration,
        "DRC-035" | "DRC-048" | "MECH-003" => Library,
        _ if rule.starts_with("DRC-") => Routing,
        _ if rule.starts_with("DFM-") => BoardSetup,
        _ if rule.starts_with("SRC-") => Library,
        _ => Schematic,
    }
}

/// The call that settles every finding of a rule, when there is one.
fn call_of(rule: &str, nets: &BTreeSet<&String>) -> Option<Value> {
    let call = |tool: &str| Some(json!({"tool": tool, "arguments": {}}));
    match rule {
        "ERC-006" | "ERC-007" => call("Annotate"),
        "DRC-004" => call("AutoRoute"),
        "DRC-010" | "DRC-011" => call("SyncSchematicToPcb"),
        "DRC-013" => call("StitchZones"),
        "ERC-033" if !nets.is_empty() => {
            let commands: Vec<Value> = nets
                .iter()
                .map(|n| json!({"type": "SetNetCurrent", "net": n, "amps": "<amps>"}))
                .collect();
            let args = json!({"commands": commands, "label": "Declare currents"});
            Some(json!({"tool": "Batch", "arguments": args}))
        }
        _ if rule.starts_with("SCH-") => call("LayoutSchematic"),
        _ => None,
    }
}

fn describe(
    p: &Project,
    rules: &[RuleInfo],
    results: &[RuleResult],
    kind: &Kind,
    id: String,
    group: &[&Finding],
) -> Cause {
    let n = group.len();
    let count = |s: Severity| group.iter().filter(|f| f.severity == s).count();
    let ids: BTreeSet<&str> = group.iter().map(|f| f.rule_id.as_str()).collect();
    let rule_ids: Vec<String> = ids.iter().map(|r| r.to_string()).collect();
    // A gate reads a rule at its default severity, whatever the project shows it as (ADR-0046).
    let fails = |rule: &str| {
        let result = results.iter().find(|r| r.rule_id == rule);
        result.is_some_and(|r| r.default_state == Some(CheckState::Fail))
    };
    let mut blocks: Vec<String> = vec![];
    for f in group {
        let severity = match fails(&f.rule_id) {
            true => Severity::Error,
            false => f.severity,
        };
        for gate in blocked_by(&f.rule_id, severity) {
            if !blocks.iter().any(|b| b == gate) {
                blocks.push(gate.into());
            }
        }
    }
    let mut owners: BTreeMap<String, usize> = BTreeMap::new();
    for owner in group.iter().filter_map(|f| f.trace.owner.clone()) {
        *owners.entry(owner).or_default() += 1;
    }
    let mut objects: Vec<Id> = vec![];
    for object in group.iter().filter_map(|f| f.objects.first()) {
        if objects.len() < NAMED && !objects.contains(object) {
            objects.push(object.clone());
        }
    }
    let first = group[0];
    let nets: BTreeSet<&String> = group.iter().filter_map(|f| f.trace.net.as_ref()).collect();
    let mut c = Cause {
        id,
        title: String::new(),
        findings: n,
        errors: count(Severity::Error),
        warnings: count(Severity::Warning),
        unknown_rules: vec![],
        blocks,
        fix_kind: kind_of(&first.rule_id),
        fix: first
            .suggested_fix
            .clone()
            .unwrap_or_else(|| "Read the findings of this cause.".into()),
        run: None,
        net: nets
            .first()
            .filter(|_| nets.len() == 1)
            .map(|n| n.to_string()),
        objects,
        owners,
        introduced_at_revision: first.trace.introduced_at_revision.filter(|_| n == 1),
        introduced_by: first.trace.introduced_by.clone().filter(|_| n == 1),
        rules: rule_ids,
    };
    let what = |rule: &str| {
        let info = rules.iter().find(|r| r.id == rule);
        info.map_or(rule.to_string(), |r| format!("{} ({rule})", r.description))
    };
    let parts = || {
        let ids = group.iter().flat_map(|f| &f.objects);
        listed(
            ids.filter(|x| p.pcb.footprints.contains_key(*x))
                .map(|x| name(p, x)),
        )
    };
    match kind {
        Kind::Stitching => {
            c.title = format!("Stitching pending: copper was poured and StitchZones has not run since; {n} part(s) have no short way to their plane yet");
            c.fix_kind = FixKind::StitchingPending;
            c.fix = "Run StitchZones once the pours are in place, then run the DRC again: what is left then needs a look.".into();
            c.run = Some(json!({"tool": "StitchZones", "arguments": {}}));
        }
        Kind::Unplaced => {
            c.title = format!("Parts that are not on the board yet: {}", parts());
            c.fix_kind = FixKind::Placement;
            c.fix = "Place them. Their other findings mean nothing before that.".into();
            c.run = Some(json!({"tool": "AutoPlace", "arguments": {"only_unplaced": true}}));
        }
        Kind::Pin1(side) => {
            c.title = format!(
                "{n} part(s) without a visible pin-1 mark on the {side} silkscreen: {}",
                parts()
            );
            c.fix = "These parts can be soldered the wrong way round: leave about 0.6 mm free beside pad 1 of each.".into();
        }
        Kind::Legend(side) => {
            c.title = format!(
                "{n} designator(s) or text(s) do not print cleanly on the {side} silkscreen: {}",
                parts()
            );
            c.fix = "A dense board cannot print every designator. Move or shrink board texts, give important parts (connectors, switches, test points) room, and hand the assembler a placement drawing for the rest.".into();
        }
        Kind::Object(id) => shared_words(p, id, group, &mut c),
        Kind::Edit(revision) => {
            let by = first.trace.introduced_by.clone();
            let who = by.clone().map_or(String::new(), |b| format!(" by {b}"));
            let rules = listed(ids.iter().map(|r| what(r)));
            // Without an earlier report the last edit of the copper is all that is known.
            c.title = match group.iter().any(|f| f.trace.introduced_estimated) {
                true => format!("Copper last edited at revision {revision}{who} is too close to other copper: {rules}"),
                false => format!("The edit at revision {revision}{who} put copper too close to other copper: {rules}"),
            };
            c.fix_kind = FixKind::Edit;
            c.fix = format!("Correct what revision {revision} drew: it was planned against a board that looked different, or without the clearances.");
            // Not a call to run: `Undo` takes back the latest change of whoever calls it (ADR-0125).
            if let Some(by) = by.as_ref().filter(|_| *revision == p.revision) {
                c.fix += &format!(" {by} can take it back with Undo.");
            }
            c.introduced_at_revision = Some(*revision);
            c.introduced_by = by;
        }
        Kind::Key(rule, _) | Kind::Net(rule, _) => {
            let net = c
                .net
                .clone()
                .unwrap_or_else(|| listed(nets.iter().map(|n| n.to_string())));
            c.title = format!("{net}: {}, {n} place(s)", what(rule));
            if ["DRC-008", "DRC-027"].contains(&rule.as_str()) {
                let amps = p.constraints.net_currents_a.get(&net);
                let amps = amps.map_or(String::new(), |a| format!(" for {a} A"));
                c.title = format!("{net}: {n} piece(s) of copper too small{amps} ({rule})");
                c.fix = format!("Pour {net} over the pads of its power parts (AddZone) or widen the copper. If this copper does not carry that current, correct what its loads draw (SetPinCurrent) or the net carries (SetNetCurrent).");
            }
            c.run = call_of(rule, &nets);
        }
        Kind::Rule(rule) if n == 1 => {
            c.title = first.message.clone();
            c.run = first.trace.run.clone().or_else(|| call_of(rule, &nets));
        }
        Kind::Rule(rule) => {
            c.title = match rule.as_str() {
                "DRC-004" => format!(
                    "{n} net(s) are not completely routed: {}",
                    listed(nets.iter().map(|n| n.to_string()))
                ),
                _ => format!("{}, {n} place(s)", what(rule)),
            };
            c.run = call_of(rule, &nets);
        }
    }
    c
}

/// Title and fix of an object that many findings share.
fn shared_words(p: &Project, id: &str, group: &[&Finding], c: &mut Cause) {
    let who = name(p, id);
    c.objects = vec![id.into()];
    let others = group.iter().flat_map(|f| &f.objects).filter(|x| *x != id);
    let others: BTreeSet<&Id> = others.collect();
    let names = listed(others.iter().map(|x| name(p, x)));
    let Some(fp) = p.pcb.footprints.get(id) else {
        c.title = format!(
            "{who} is in the way of {} other object(s): {names}",
            others.len()
        );
        c.fix = format!("Move or reroute {who} first: it is what these findings have in common.");
        return;
    };
    let inside = courtyard(p, fp).map_or(0, |r| {
        let parts = others.iter().filter_map(|x| p.pcb.footprints.get(*x));
        parts.filter(|x| r.contains(x.position)).count()
    });
    let hollow = p.library.get(&fp.component_id);
    if hollow.is_some_and(|d| d.footprint.cavity().is_some()) {
        c.title = format!(
            "{} part(s) do not fit in or beside the hollow part {who}: {names}",
            others.len()
        );
        c.fix_kind = FixKind::Placement;
        c.fix = format!("Move these parts off the wall of {who} or out of it, or choose lower parts or a higher shield. Each finding names what is wrong with its part.");
        return;
    }
    if inside >= SHARED && inside * 2 >= others.len() {
        let frames = courtyards::filled_frames(&courtyards::courtyards(p));
        if let Some(n) = frames.get(id) {
            c.title = format!("{n} part(s) stand inside the outline of {who}, which the library draws as a filled body: {names}");
            c.fix_kind = FixKind::Library;
            c.fix = courtyards::filled_frame_hint(p, &fp.id, *n);
            return;
        }
    }
    c.title = format!("{who} is too close to {} part(s): {names}", others.len());
    c.fix_kind = FixKind::Placement;
    c.fix = format!("Move or rotate {who} first: it is what these findings have in common.");
}

/// One cause for each reason that kept rules from being judged. They have no finding.
pub(crate) fn unevaluated(rows: &[NotEvaluated]) -> Vec<Cause> {
    let mut by_reason: Vec<(&NotEvaluated, Vec<String>)> = vec![];
    for row in rows {
        match by_reason.iter_mut().find(|(r, _)| r.reason == row.reason) {
            Some((_, rules)) if !rules.contains(&row.rule_id) => rules.push(row.rule_id.clone()),
            Some(_) => {}
            None => by_reason.push((row, vec![row.rule_id.clone()])),
        }
    }
    let cause = |(row, rules): (&NotEvaluated, Vec<String>)| Cause {
        id: cause_id(&format!("unknown|{}|{}", rules.join("+"), row.reason)),
        title: format!("Not judged ({}): {}", rules.join(", "), row.reason),
        findings: 0,
        errors: 0,
        warnings: 0,
        rules: vec![],
        blocks: match row.rule_id.starts_with("SCH-") {
            true => vec![],
            false => vec!["release".into()],
        },
        unknown_rules: rules,
        fix_kind: FixKind::Declaration,
        fix:
            "Supply what the reason names. design_stage lists the calls under gates.release.supply."
                .into(),
        run: None,
        net: None,
        objects: vec![],
        owners: BTreeMap::new(),
        introduced_at_revision: None,
        introduced_by: None,
    };
    by_reason.into_iter().map(cause).collect()
}
