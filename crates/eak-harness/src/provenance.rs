//! Where findings come from (ADR-0128): whose the objects of a finding are, at which revision it
//! appeared, and which edit shorted two nets. Everything is read from the project's
//! own journal and its saved reports; a project without a folder has neither, and then the fields
//! stay empty.
//!
//! Cost: the journal is indexed once per process and afterwards only its new lines are read; the
//! newest earlier report of the check is read once per run. No check is run a second time.

use eak_core::{Pcb, Project};
use eak_engineering::netlist::{self, Netlist};
use eak_runtime::store::{self, EntryKind, EntryState, JournalEntry, JOURNAL_FILE};
use eak_runtime::{delta, Actor, Command, CommandRequest, Engine};
use eak_validation::partial;
use eak_validation::report::project_hash;
use eak_validation::{Finding, Report, Severity};
use serde::de::IgnoredAny;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Schematic edits looked back through for the one that joined two nets.
const LOOK_BACK: usize = 200;
/// Single repairs tried on a copy.
const TRIED: usize = 24;
/// Explained shorts kept, so that asking again at the same state costs nothing.
const KEPT: usize = 64;

// ---- the journal, without the values

#[derive(Deserialize)]
struct SlimChange {
    path: Vec<String>,
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    before: Option<IgnoredAny>,
    #[serde(default)]
    after: Option<IgnoredAny>,
}

#[derive(Deserialize)]
struct SlimEntry {
    op_id: String,
    state: EntryState,
    kind: EntryKind,
    #[serde(default)]
    target_op: Option<String>,
    revision_after: u64,
    actor: String,
    command: String,
    #[serde(default)]
    commands: Vec<String>,
    #[serde(default)]
    changes: Vec<SlimChange>,
}

#[derive(Debug, Clone)]
struct Op {
    revision: u64,
    actor: String,
    objects: BTreeSet<String>,
    /// Objects it made, and objects a person changed by hand: whose they are afterwards.
    made: Vec<String>,
    by_hand: Vec<String>,
    restore: bool,
    /// Adds or reshapes a copper pour.
    pours: bool,
    stitches: bool,
    /// An undo or a redo: it brings findings, but it is nobody's work on the object.
    replay: bool,
    undone: bool,
}

/// The committed operations of one journal, by revision.
#[derive(Debug, Clone, Default)]
struct Index {
    path: PathBuf,
    /// Start of the file, to notice that another journal took its place.
    head: Vec<u8>,
    read: u64,
    pending: BTreeMap<String, Op>,
    targets: BTreeMap<String, String>,
    by_op: BTreeMap<String, u64>,
    ops: BTreeMap<u64, Op>,
    /// The author of each object, by the rules of `ownership` (ADR-0131): who made it, or the
    /// person who changed it since. Undo and redo change nothing here.
    authors: BTreeMap<String, String>,
}

const HEAD: usize = 200;

impl Index {
    /// Reads what was appended since the last time; a torn last line waits for its end.
    fn update(&mut self, path: &Path) -> std::io::Result<()> {
        let mut file = std::fs::File::open(path)?;
        let mut head = vec![];
        (&mut file).take(HEAD as u64).read_to_end(&mut head)?;
        let same = self.path == path
            && file.metadata()?.len() >= self.read
            && head.starts_with(&self.head);
        if !same {
            *self = Index {
                path: path.into(),
                ..Index::default()
            };
        }
        file.seek(SeekFrom::Start(self.read))?;
        let mut new = vec![];
        file.read_to_end(&mut new)?;
        let end = new.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        for line in new[..end].split(|b| *b == b'\n') {
            if let Ok(e) = serde_json::from_slice::<SlimEntry>(line) {
                self.add(e);
            }
        }
        self.read += end as u64;
        if self.head.len() < HEAD {
            self.head = head;
        }
        Ok(())
    }

    fn add(&mut self, e: SlimEntry) {
        match e.state {
            EntryState::Pending => {
                let stitches = |name: &str| name == "StitchZones";
                let own = |c: &&SlimChange| {
                    let last = c.path.last().map(String::as_str);
                    // These are keyed by the symbol they belong to, which has its own author.
                    !matches!(last, Some("serves" | "no_connects")) && c.after.is_some()
                };
                let ids = |made: bool| -> Vec<String> {
                    let own = e.changes.iter().filter(own);
                    let like = own.filter(|c| c.before.is_none() == made);
                    like.filter_map(|c| c.key.clone()).collect()
                };
                let by_hand = e.kind == EntryKind::Do
                    && !e.actor.starts_with("agent:")
                    && e.command != "SyncSchematicToPcb";
                let op = Op {
                    made: ids(true),
                    by_hand: if by_hand { ids(false) } else { vec![] },
                    restore: e.kind == EntryKind::Restore,
                    revision: e.revision_after,
                    actor: e.actor,
                    stitches: stitches(&e.command) || e.commands.iter().any(|c| stitches(c)),
                    pours: e
                        .changes
                        .iter()
                        .any(|c| c.path == ["pcb", "zones"] && c.after.is_some()),
                    objects: e.changes.into_iter().filter_map(|c| c.key).collect(),
                    replay: matches!(e.kind, EntryKind::Undo | EntryKind::Redo),
                    undone: false,
                };
                if let (true, Some(target)) = (op.replay, e.target_op) {
                    self.targets.insert(e.op_id.clone(), target);
                }
                self.pending.insert(e.op_id, op);
            }
            EntryState::Committed => {
                let Some(mut op) = self.pending.remove(&e.op_id) else {
                    return;
                };
                let target = self.targets.remove(&e.op_id);
                let target = target.and_then(|t| self.by_op.get(&t).copied());
                if let Some(t) = target.and_then(|r| self.ops.get_mut(&r)) {
                    t.undone = e.kind == EntryKind::Undo;
                    op.objects = t.objects.clone();
                }
                if !op.replay {
                    for id in &op.made {
                        // A restored checkpoint brings an object back to the author it had.
                        if !(op.restore && self.authors.contains_key(id)) {
                            self.authors.insert(id.clone(), op.actor.clone());
                        }
                    }
                    for id in &op.by_hand {
                        self.authors.insert(id.clone(), op.actor.clone());
                    }
                }
                self.by_op.insert(e.op_id, op.revision);
                self.ops.insert(op.revision, op);
            }
            EntryState::Aborted | EntryState::UnknownOutcome => {
                self.pending.remove(&e.op_id);
                self.targets.remove(&e.op_id);
            }
        }
    }

    /// The operations whose effect stands, newest first.
    fn standing(&self, upto: u64) -> impl Iterator<Item = &Op> {
        let ops = self.ops.range(..=upto).rev().map(|(_, op)| op);
        ops.filter(|op| !op.undone && !op.replay)
    }

    /// Whose the object is. A footprint belongs to the author of its symbol, whoever ran the
    /// synchronisation, unless a person placed it by hand.
    fn author(&self, p: &Project, id: &str) -> Option<&String> {
        let own = self.authors.get(id);
        if own.is_some_and(|a| !a.starts_with("agent:")) {
            return own;
        }
        let part = p.pcb.footprints.get(id);
        part.and_then(|f| self.authors.get(&f.symbol_id)).or(own)
    }

    /// Copper was poured and not stitched since.
    fn stitching_pending(&self, p: &Project) -> bool {
        let last = |is: fn(&Op) -> bool| self.standing(p.revision).find(|op| is(op));
        let poured = last(|op| op.pours).map(|op| op.revision);
        let stitched = last(|op| op.stitches).map(|op| op.revision);
        !p.pcb.zones.is_empty() && poured.is_some() && stitched < poured
    }
}

/// The index of the project's journal; `None` without one.
fn index(dir: &Path) -> Option<Index> {
    static LAST: Mutex<Option<Index>> = Mutex::new(None);
    let path = dir.join(JOURNAL_FILE);
    let mut last = LAST.lock().ok()?;
    let ix = last.get_or_insert_with(Index::default);
    if ix.update(&path).is_err() {
        *last = None;
        return None;
    }
    Some(ix.clone())
}

// ---- the report before

#[derive(Deserialize)]
struct EarlierFinding {
    #[serde(default)]
    id: String,
    #[serde(default)]
    introduced_at_revision: Option<u64>,
    #[serde(default)]
    introduced_by: Option<String>,
    #[serde(default)]
    introduced_estimated: bool,
    #[serde(default)]
    introduced_after_revision: Option<u64>,
}

#[derive(Deserialize)]
struct Earlier {
    project_id: String,
    revision: u64,
    findings: Vec<EarlierFinding>,
}

/// The newest saved report of `check` before `revision`.
fn earlier(dir: &Path, project: &str, check: &str, revision: u64) -> Option<Earlier> {
    let prefix = format!("{}-r", check.to_lowercase());
    let files = std::fs::read_dir(dir.join("evidence")).ok()?;
    let mut found: Vec<(u64, PathBuf)> = files
        .flatten()
        .filter_map(|f| {
            let name = f.file_name().into_string().ok()?;
            let at = name.strip_prefix(&prefix)?.strip_suffix(".json")?;
            Some((at.parse().ok()?, f.path()))
        })
        .filter(|(at, _)| *at < revision)
        .collect();
    found.sort_unstable();
    let (_, path) = found.pop()?;
    let report: Earlier = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    (report.project_id == project).then_some(report)
}

/// Fills in owner and origin of every finding, and groups the findings again with what that adds.
pub fn annotate(dir: Option<&Path>, p: &Project, reports: &mut [Report]) {
    let Some((dir, ix)) = dir.and_then(|d| Some((d, index(d)?))) else {
        return;
    };
    // Newest first: the standing operations that touched each object.
    let mut touched: BTreeMap<&str, Vec<&Op>> = BTreeMap::new();
    for op in ix.standing(p.revision) {
        for id in &op.objects {
            touched.entry(id.as_str()).or_default().push(op);
        }
    }
    let last_edit = |f: &Finding, upto: u64| -> Option<&Op> {
        let ops = f.objects.iter().filter_map(|id| touched.get(id.as_str()));
        ops.filter_map(|ops| ops.iter().find(|op| op.revision <= upto).copied())
            .max_by_key(|op| op.revision)
    };
    for r in reports.iter_mut() {
        // A partial run has no evidence of its own; its findings are those of the DRC.
        let check = match r.check.as_str() {
            partial::CHECK => "drc",
            check => check,
        };
        let before = earlier(dir, &p.id, check, p.revision);
        let known: BTreeMap<&str, &EarlierFinding> = before
            .iter()
            .flat_map(|b| &b.findings)
            .map(|f| (f.id.as_str(), f))
            .collect();
        let since = before.as_ref().map(|b| b.revision);
        // Everything that happened between the two reports, undo and redo included.
        let between: Vec<&Op> = match since {
            Some(s) => ix.ops.range(s + 1..=p.revision).map(|(_, op)| op).collect(),
            None => vec![],
        };
        for f in &mut r.findings {
            // Of several objects the one edited last is the one to look at.
            let latest = f
                .objects
                .iter()
                .filter_map(|id| Some((touched.get(id.as_str())?.first()?.revision, id)))
                .max_by_key(|(revision, _)| *revision);
            let owner = latest.and_then(|(_, id)| ix.author(p, id));
            f.trace.owner = owner.cloned();
            match (known.get(f.id.as_str()), since) {
                (Some(old), _)
                    if old.introduced_at_revision.is_some()
                        || old.introduced_after_revision.is_some() =>
                {
                    f.trace.introduced_at_revision = old.introduced_at_revision;
                    f.trace.introduced_by = old.introduced_by.clone();
                    f.trace.introduced_estimated = old.introduced_estimated;
                    f.trace.introduced_after_revision = old.introduced_after_revision;
                }
                (None, Some(since)) => {
                    let mut on_it = between
                        .iter()
                        .rev()
                        .filter(|op| f.objects.iter().any(|id| op.objects.contains(id)));
                    let (last, another) = (on_it.next(), on_it.next().is_some());
                    match last.or(between.first().filter(|_| between.len() == 1)) {
                        Some(op) => {
                            f.trace.introduced_at_revision = Some(op.revision);
                            f.trace.introduced_by = Some(op.actor.clone());
                            f.trace.introduced_estimated = another;
                        }
                        None => f.trace.introduced_after_revision = Some(since),
                    }
                }
                // In a report from before these fields, or without any earlier report.
                (old, _) => {
                    let upto = match old {
                        Some(_) => since.unwrap_or(p.revision),
                        None => p.revision,
                    };
                    if let Some(op) = last_edit(f, upto) {
                        f.trace.introduced_at_revision = Some(op.revision);
                        f.trace.introduced_by = Some(op.actor.clone());
                        f.trace.introduced_estimated = true;
                    }
                }
            }
            explain_in(dir, p, f);
        }
        r.group(p, ix.stitching_pending(p));
    }
}

// ---- the edit that shorted two nets

/// The edit that joined the nets of an ERC-005 short, and the repair that was tried on a copy.
#[derive(Debug, Clone, PartialEq)]
struct Joined {
    revision: u64,
    by: String,
    fix: String,
    run: Option<Value>,
}

/// Names the edit behind an ERC-005 short in the fix text of `f`; any other finding is left alone.
/// The id and the message stay as they are: a waiver is bound to them.
pub(crate) fn explain(engine: &Engine, f: &mut Finding) {
    if let Some(dir) = engine.dir() {
        explain_in(dir, engine.project(), f);
    }
}

fn explain_in(dir: &Path, p: &Project, f: &mut Finding) {
    if f.rule_id != "ERC-005" || f.severity != Severity::Error {
        return;
    }
    static KNOWN: Mutex<BTreeMap<String, Option<Joined>>> = Mutex::new(BTreeMap::new());
    let key = format!("{}|{}|{}", dir.display(), project_hash(p), f.id);
    let known = KNOWN.lock().ok().and_then(|k| k.get(&key).cloned());
    let joined = known.unwrap_or_else(|| {
        let joined = joining_edit(dir, p, f);
        if let Ok(mut known) = KNOWN.lock() {
            if known.len() >= KEPT {
                known.clear();
            }
            known.insert(key, joined.clone());
        }
        joined
    });
    let Some(j) = joined else { return };
    f.suggested_fix = Some(j.fix);
    f.trace.introduced_at_revision = Some(j.revision);
    f.trace.introduced_by = Some(j.by);
    f.trace.introduced_estimated = false;
    f.trace.introduced_after_revision = None;
    f.trace.run = j.run;
}

/// The names of the net the finding is on that no single net may carry together.
fn names_of(nl: &Netlist, f: &Finding) -> Option<Vec<String>> {
    let on_it = |n: &&netlist::Net| {
        n.label_names.len() > 1
            && f.objects
                .iter()
                .any(|id| n.wire_ids.contains(id) || n.label_ids.contains(id))
    };
    nl.nets.values().find(on_it).map(|n| n.label_names.clone())
}

type Pin = (String, String);

/// The names out of `names` on the net of each pin that has one of them.
fn sides(nl: &Netlist, names: &[String]) -> BTreeMap<Pin, BTreeSet<String>> {
    let mut out = BTreeMap::new();
    for n in nl.nets.values() {
        let on: BTreeSet<String> = n
            .label_names
            .iter()
            .filter(|x| names.contains(x))
            .cloned()
            .collect();
        if !on.is_empty() {
            for q in &n.pins {
                out.insert((q.symbol_id.clone(), q.pin.clone()), on.clone());
            }
        }
    }
    out
}

fn together(nl: &Netlist, names: &[String]) -> bool {
    nl.nets
        .values()
        .any(|n| names.iter().all(|x| n.label_names.contains(x)))
}

fn joining_edit(dir: &Path, p: &Project, f: &Finding) -> Option<Joined> {
    let now = netlist::build(p);
    let names = names_of(&now, f)?;
    let journal = store::read_journal(dir);
    let done: BTreeSet<&str> = journal
        .iter()
        .filter(|e| e.state == EntryState::Committed)
        .map(|e| e.op_id.as_str())
        .collect();
    let edits: Vec<&JournalEntry> = journal
        .iter()
        .filter(|e| e.state == EntryState::Pending && done.contains(e.op_id.as_str()))
        .collect();
    let by_id: BTreeMap<&str, &JournalEntry> =
        edits.iter().map(|e| (e.op_id.as_str(), *e)).collect();
    // The board plays no part in this, and it is the bulk of a project.
    let mut at = p.clone();
    at.pcb = Pcb::default();
    let mut left = LOOK_BACK;
    for e in edits
        .iter()
        .rev()
        .filter(|e| e.revision_after <= p.revision)
    {
        // An undo records no change of its own: it is its target the other way round.
        let (source, back) = match e.kind {
            EntryKind::Do | EntryKind::Restore => (*e, true),
            EntryKind::Undo => (*by_id.get(e.target_op.as_deref()?)?, false),
            EntryKind::Redo => (*by_id.get(e.target_op.as_deref()?)?, true),
        };
        let drawn: Vec<delta::Change> = source
            .changes
            .iter()
            .filter(|c| {
                c.path
                    .first()
                    .is_some_and(|x| x == "schematic" || x == "library")
            })
            .cloned()
            .collect();
        if drawn.is_empty() {
            continue;
        }
        left = left.checked_sub(1)?;
        at = delta::apply(&at, &drawn, back).ok()?;
        let then = netlist::build(&at);
        if together(&then, &names) {
            continue;
        }
        let want = sides(&then, &names);
        let run = repairs(p, &drawn, back)
            .into_iter()
            .take(TRIED)
            .find(|run| settles(p, run, &names, &want));
        let what = format!(
            "The edit at revision {} ({} by {}) joined {}.",
            e.revision_after,
            e.command,
            e.actor,
            names.join(" and ")
        );
        // `Undo` takes back the latest change of whoever calls it (ADR-0125), so it is no call to
        // run for every reader of the report: the fix names who can.
        let last = e.revision_after == p.revision && e.kind != EntryKind::Undo;
        let by = &e.actor;
        let (fix, run) = match run {
            Some(run) => (
                format!("{what} {} {} parts them again and leaves every pin on the net it had. Deleting another wire can part the names too, but leaves pins on the wrong net.", run["tool"].as_str().unwrap_or(""), run["arguments"]),
                Some(run),
            ),
            None if last => (format!("{what} {by} can take it back with Undo."), None),
            None => {
                let ids: Vec<String> = drawn.iter().filter_map(|c| c.key.clone()).take(8).collect();
                (
                    format!("{what} No single deletion puts every pin back on its net: look at what that edit drew or moved ({}) and correct it. Deleting some other wire would only hide the short.", ids.join(", ")),
                    None,
                )
            }
        };
        return Some(Joined {
            revision: e.revision_after,
            by: e.actor.clone(),
            fix,
            run,
        });
    }
    None
}

/// One-step repairs of what an edit did: delete a wire or label it drew, put a part it moved back.
fn repairs(p: &Project, drawn: &[delta::Change], back: bool) -> Vec<Value> {
    let mut out = vec![];
    for c in drawn {
        let Some(id) = &c.key else { continue };
        let before = if back { &c.before } else { &c.after };
        let s = &p.schematic;
        match (c.path.last().map(String::as_str), before) {
            (Some("wires"), None) if s.wires.contains_key(id) => {
                out.push(json!({"tool": "DeleteWire", "arguments": {"wire_id": id}}));
            }
            (Some("labels"), None) if s.labels.contains_key(id) => {
                out.push(json!({"tool": "DeleteNetLabel", "arguments": {"label_id": id}}));
            }
            (Some("symbols"), Some(old)) if s.symbols.contains_key(id) => {
                let args = json!({"symbol_id": id, "position": old["position"]});
                out.push(json!({"tool": "MoveSymbol", "arguments": args}));
            }
            _ => {}
        }
    }
    out
}

/// Whether `run`, made on a copy, parts the names and leaves every pin on the side it had.
fn settles(
    p: &Project,
    run: &Value,
    names: &[String],
    want: &BTreeMap<Pin, BTreeSet<String>>,
) -> bool {
    let mut command = run["arguments"].clone();
    command["type"] = run["tool"].clone();
    let Ok(command) = serde_json::from_value::<Command>(command) else {
        return false;
    };
    let mut copy = Engine::in_memory(p.clone());
    let done = copy.execute(CommandRequest {
        expected_revision: p.revision,
        actor: Actor::human(),
        command,
        approval: None,
    });
    if !done.accepted {
        return false;
    }
    let nl = netlist::build(copy.project());
    let have = sides(&nl, names);
    let there = |pin: &Pin| copy.project().schematic.symbols.contains_key(&pin.0);
    !together(&nl, names)
        && want
            .iter()
            .filter(|(pin, _)| there(pin))
            .all(|(pin, side)| have.get(pin) == Some(side))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::CallContext;
    use crate::proposal::ApplyMode;
    use crate::tools::{find_spec, handle, Category};

    struct Bench {
        root: PathBuf,
        e: Engine,
    }

    impl Bench {
        fn new() -> Bench {
            let id = uuid::Uuid::new_v4().simple();
            let root = std::env::temp_dir().join(format!("eak-origin-{id}"));
            let e = Engine::create(&root.join("o.eak"), "Origin").unwrap();
            Bench { root, e }
        }

        fn try_as(&mut self, agent: &str, tool: &str, mut args: Value) -> Value {
            let mut ctx = CallContext::from_env();
            ctx.project = Default::default();
            ctx.agent = agent.into();
            ctx.session_id = format!("s-{agent}");
            ctx.apply_mode = ApplyMode::Apply;
            if find_spec(tool).is_some_and(|s| s.category == Category::Design) {
                args["expected_revision"] = json!(self.e.project().revision);
            }
            handle(&mut self.e, &ctx, "direct", tool, &args)
        }

        fn ok(&mut self, agent: &str, tool: &str, args: Value) -> Value {
            let r = self.try_as(agent, tool, args);
            assert_eq!(r["ok"], true, "{tool}: {r}");
            r["result"].clone()
        }

        /// A resistor with its pin 1 on `net`; its id and the place of that pin.
        fn resistor(&mut self, agent: &str, y: i64, net: Option<&str>) -> (Value, Value) {
            let at = json!({"x": 101_600_000, "y": y});
            let args = json!({"component_id": "R_0603", "position": at});
            let id = self.ok(agent, "PlaceSymbol", args)["created"][0].clone();
            if let Some(net) = net {
                let args = json!({"symbol_id": id, "pin": "1", "name": net});
                self.ok(agent, "LabelPin", args);
            }
            let p = self.e.project();
            let s = &p.schematic.symbols[id.as_str().unwrap()];
            (id, json!(p.pin_position(s, "1").unwrap()))
        }

        fn erc(&mut self, args: Value) -> Value {
            let mut all = json!({"check": "erc"});
            for (k, v) in args.as_object().unwrap() {
                all[k] = v.clone();
            }
            self.ok("reader", "run_check", all)["reports"][0].clone()
        }
    }

    impl Drop for Bench {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn on<'a>(r: &'a Value, id: &Value) -> Vec<&'a Value> {
        let all = r["findings"].as_array().unwrap().iter();
        all.filter(|f| f["rule_id"] == "ERC-001" && f["objects"][0] == *id)
            .collect()
    }

    #[test]
    fn findings_name_the_agent_and_the_revision_that_brought_them() {
        let mut b = Bench::new();
        let (first, _) = b.resistor("alpha", 76_200_000, None);
        let r = b.erc(json!({}));
        let mine = on(&r, &first);
        assert_eq!(mine.len(), 2, "{r}");
        assert_eq!(mine[0]["owner"], "agent:alpha@s-alpha");
        assert_eq!(mine[0]["introduced_at_revision"], 1);
        assert_eq!(mine[0]["introduced_estimated"], true, "no earlier report");

        let (second, _) = b.resistor("beta", 127_000_000, None);
        let r = b.erc(json!({}));
        for f in on(&r, &second) {
            assert_eq!(f["owner"], "agent:beta@s-beta");
            assert_eq!(f["introduced_at_revision"], 2);
            assert_eq!(f["introduced_by"], "agent:beta@s-beta");
            assert!(f["introduced_estimated"].is_null(), "{f}");
        }
        // Moving a part does not take it from its author (ADR-0131), and brought no finding.
        let to = json!({"x": 101_600_000, "y": 50_800_000});
        b.ok(
            "beta",
            "MoveSymbol",
            json!({"symbol_id": first, "position": to}),
        );
        let r = b.erc(json!({}));
        assert_eq!(on(&r, &first)[0]["owner"], "agent:alpha@s-alpha");
        assert_eq!(on(&r, &first)[0]["introduced_by"], "agent:alpha@s-alpha");

        // Filters choose what is shown; the totals stay those of the report.
        let new = b.erc(json!({"introduced_since": 2, "rules": ["ERC-001"]}));
        assert_eq!(new["matching"]["findings"], 2, "{new}");
        assert_eq!(new["errors"], r["errors"]);
        assert_eq!(new["findings_total"], r["findings_total"]);
        let mine = b.erc(json!({"owner": "alpha", "rules": ["ERC-001"]}));
        assert_eq!(mine["matching"]["findings"], 2, "{mine}");
        let nobody = b.erc(json!({"owner": "gamma"}));
        assert_eq!(nobody["matching"]["findings"], 0, "{nobody}");
        let bad = b.try_as(
            "alpha",
            "run_check",
            json!({"check": "erc", "rules": ["DRC-001"]}),
        );
        assert_eq!(bad["error"]["code"], "invalid_arguments", "{bad}");
    }

    /// The floorplan zone is a field of its own: `zone` stays the schematic sheet.
    #[test]
    fn a_finding_on_the_board_names_its_floorplan_zone() {
        let mut p = eak_runtime::fixtures::parts_on_sheets(2, 1, 40.0, 20.0);
        let mut e = Engine::in_memory(p.clone());
        let r = e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::human(),
            command: Command::SyncSchematicToPcb,
            approval: None,
        });
        assert!(r.accepted, "{:?}", r.error);
        p = e.project().clone();
        let rect = |x0: f64, x1: f64| {
            [(x0, 0.0), (x1, 0.0), (x1, 20.0), (x0, 20.0)]
                .map(|(x, y)| eak_core::Point::mm(x, y))
                .to_vec()
        };
        for (name, x0, x1) in [("LEFT", 0.0, 20.0), ("RIGHT", 20.0, 40.0)] {
            let zone = eak_core::FloorZone {
                id: name.into(),
                name: name.into(),
                outline: rect(x0, x1),
                owner: None,
                sheets: vec![],
            };
            p.pcb.floor_zones.insert(zone.id.clone(), zone);
        }
        for (k, fp) in p.pcb.footprints.values_mut().enumerate() {
            fp.position = eak_core::Point::mm(10.0 + 20.0 * k as f64, 10.0);
        }
        // Foreign copper on a pad of the part on the left.
        let part = p.pcb.footprints.values().next().unwrap();
        let pad = &p.library[&part.component_id].footprint.pads[0];
        let alien = eak_core::Via {
            id: "via_short".into(),
            position: p.pad_position(part, pad),
            drill: 300_000,
            diameter: 600_000,
            net: "ALIEN".into(),
            from: eak_core::CopperLayer::Top,
            to: eak_core::CopperLayer::Bottom,
        };
        p.pcb.vias.insert(alien.id.clone(), alien);
        // A drill that is too small, in each half.
        for (id, x) in [("via_l", 5.0), ("via_r", 35.0)] {
            let via = eak_core::Via {
                id: id.into(),
                position: eak_core::Point::mm(x, 5.0),
                drill: 1_000,
                diameter: 600_000,
                net: String::new(),
                from: eak_core::CopperLayer::Top,
                to: eak_core::CopperLayer::Bottom,
            };
            p.pcb.vias.insert(id.into(), via);
        }
        let sheet = p.schematic.sheets.values().next().unwrap().name.clone();
        let mut b = Bench::new();
        b.e = Engine::in_memory(p);
        let mut ask = |more: Value| {
            let mut args = json!({"check": "drc", "rules": ["DRC-006"]});
            for (k, v) in more.as_object().unwrap() {
                args[k] = v.clone();
            }
            b.ok("alpha", "run_check", args)["reports"][0].clone()
        };
        let r = ask(json!({"floor_zone": "right"}));
        assert_eq!(r["matching"]["findings"], 1, "{r}");
        let f = &r["findings"][0];
        assert_eq!(
            (&f["objects"][0], &f["floor_zone"]),
            (&json!("via_r"), &json!("RIGHT"))
        );
        assert!(f["zone"].is_null(), "a via is on no sheet: {f}");
        assert_eq!(r["errors"], 2, "the totals stay those of the report");
        let r = ask(json!({"floor_zone": "NOWHERE"}));
        assert_eq!(r["matching"]["findings"], 0, "{r}");
        // A part has both, and one does not answer for the other.
        let args = json!({"check": "drc", "zone": sheet, "floor_zone": "LEFT", "full": true});
        let r = b.ok("alpha", "run_check", args)["reports"][0].clone();
        let found = r["findings"].as_array().unwrap();
        assert!(!found.is_empty(), "{r}");
        for f in found {
            assert_eq!(
                (&f["zone"], &f["floor_zone"]),
                (&json!(sheet), &json!("LEFT"))
            );
        }
        let r = b.ok(
            "alpha",
            "run_check",
            json!({"check": "drc", "zone": "LEFT"}),
        );
        assert_eq!(r["reports"][0]["matching"]["findings"], 0, "{r}");
        // A finding of the schematic has a place on a sheet, not on the board.
        let r = b.ok("alpha", "run_check", json!({"check": "erc", "full": true}));
        let erc = r["reports"][0]["findings"].as_array().unwrap();
        assert!(erc.iter().all(|f| f["floor_zone"].is_null()), "{r}");
    }

    #[test]
    fn a_footprint_is_its_symbols_authors_until_a_person_arranges_it() {
        let mut p = Project::new("whose");
        let def = eak_core::builtin::get("R_0603").unwrap();
        let part = eak_core::FootprintInstance {
            id: "f1".into(),
            symbol_id: "s1".into(),
            component_id: def.id,
            refdes: "R1".into(),
            position: eak_core::Point::mm(0.0, 0.0),
            rotation: eak_core::Rotation::R0,
            side: eak_core::Side::Top,
            pad_nets: Default::default(),
            locked: false,
        };
        p.pcb.footprints.insert("f1".into(), part);
        let mut ix = Index::default();
        let steps = [
            ("agent:a", "symbols", "s1", false, "agent:a"),
            ("agent:b", "footprints", "f1", false, "agent:a"),
            ("agent:b", "footprints", "f1", true, "agent:a"),
            ("human:user", "footprints", "f1", true, "human:user"),
        ];
        for (i, (actor, path, id, existed, owner)) in steps.into_iter().enumerate() {
            let before = existed.then(|| json!({"id": id}));
            let change = json!({"path": [path], "key": id, "before": before, "after": {"id": id}});
            let more = json!({"actor": actor, "changes": [change]});
            for e in entry(&format!("op{i}"), i as u64 + 1, "do", "Edit", more) {
                ix.add(e);
            }
            assert_eq!(ix.author(&p, "f1").unwrap(), owner, "step {i}");
        }
    }

    /// Regression: the finding told an agent to delete a wire that belonged to the net, which left
    /// a ground pin on the supply.
    #[test]
    fn a_short_names_the_edit_that_made_it_and_a_repair_that_was_tried() {
        for order in [[0, 1], [1, 0]] {
            let mut b = Bench::new();
            let (_, a) = b.resistor("alpha", 50_800_000, Some("GND"));
            let (_, m) = b.resistor("alpha", 76_200_000, None);
            let (_, c) = b.resistor("alpha", 101_600_000, Some("5V"));
            // One wire belongs to a net, the other one shorts it: both part the names when cut.
            let wires = [(a, m.clone()), (m, c)];
            let mut drawn = vec![];
            for (i, who) in order.into_iter().zip(["alpha", "beta"]) {
                let (from, to) = wires[i].clone();
                let r = b.ok(who, "AddWire", json!({"a": from, "b": to}));
                drawn.push(r["created"][0].clone());
            }
            let revision = b.e.project().revision;
            b.resistor("alpha", 152_400_000, None);
            let r = b.erc(json!({"rules": ["ERC-005"]}));
            let f = &r["findings"][0];
            assert_eq!(f["severity"], "error", "{r}");
            assert_eq!(f["introduced_at_revision"], revision);
            assert_eq!(f["introduced_by"], "agent:beta@s-beta");
            let fix = f["suggested_fix"].as_str().unwrap();
            assert!(fix.contains(drawn[1].as_str().unwrap()), "{fix}");
            assert!(!fix.contains(drawn[0].as_str().unwrap()), "{fix}");
            assert_eq!(f["run"]["arguments"]["wire_id"], drawn[1], "{f}");
            let stage = b.ok("alpha", "design_stage", json!({}));
            let shown = stage["gates"]["pcb_sync"]["findings"].as_array().unwrap();
            let shown = shown.iter().find(|x| x["rule_id"] == "ERC-005").unwrap();
            assert_eq!(shown["suggested_fix"], f["suggested_fix"]);
            // The repair does what it says.
            b.ok("alpha", "DeleteWire", f["run"]["arguments"].clone());
            let r = b.erc(json!({"rules": ["ERC-005"]}));
            assert_eq!(r["findings"], json!([]), "{r}");
        }
    }

    /// Regression: the report offered `Undo` as the call to run. An agent takes back its own latest
    /// change with it, so a reader who had not made the short would have lost other work.
    #[test]
    fn a_short_only_its_author_can_undo_names_the_author_and_offers_no_call() {
        let mut b = Bench::new();
        let mut pins = vec![];
        for (i, net) in ["GND", "5V", "GND", "5V"].into_iter().enumerate() {
            let y = 50_800_000 + i as i64 * 25_400_000;
            pins.push(b.resistor("alpha", y, Some(net)).1);
        }
        // Two wires, each a short: deleting one of them does not part the names.
        let steps = json!([
            {"type": "AddWire", "a": pins[0], "b": pins[1]},
            {"type": "AddWire", "a": pins[2], "b": pins[3]},
        ]);
        b.ok("beta", "Batch", json!({ "commands": steps }));
        let r = b.erc(json!({"rules": ["ERC-005"]}));
        let f = &r["findings"][0];
        assert_eq!(f["introduced_by"], "agent:beta@s-beta", "{r}");
        assert!(f["run"].is_null(), "{f}");
        let fix = f["suggested_fix"].as_str().unwrap();
        let who = "agent:beta@s-beta can take it back with Undo";
        assert!(fix.contains(who), "{fix}");
        b.ok("beta", "Undo", json!({}));
        let r = b.erc(json!({"rules": ["ERC-005"]}));
        assert_eq!(r["findings"], json!([]), "{r}");
    }

    fn entry(op: &str, revision: u64, kind: &str, command: &str, more: Value) -> [SlimEntry; 2] {
        let mut v = json!({"op_id": op, "state": "pending", "kind": kind, "actor": "agent:a",
                           "revision_after": revision, "command": command});
        for (k, x) in more.as_object().unwrap() {
            v[k] = x.clone();
        }
        let pending = serde_json::from_value(v.clone()).unwrap();
        v["state"] = json!("committed");
        v["changes"] = json!([]);
        [pending, serde_json::from_value(v).unwrap()]
    }

    #[test]
    fn stitching_is_pending_from_the_pour_until_stitch_zones() {
        let mut p = Project::new("pour");
        let zone = eak_core::Zone {
            id: "z1".into(),
            layer: eak_core::CopperLayer::Top,
            net: "GND".into(),
            outline: vec![],
            clearance: 0,
        };
        p.pcb.zones.insert("z1".into(), zone);
        p.revision = 9;
        let mut ix = Index::default();
        let add = |ix: &mut Index, e: [SlimEntry; 2]| e.into_iter().for_each(|e| ix.add(e));
        let pour =
            json!({"changes": [{"path": ["pcb", "zones"], "key": "z1", "after": {"id": "z1"}}]});
        assert!(!ix.stitching_pending(&p));
        add(&mut ix, entry("a", 1, "do", "AddZone", pour.clone()));
        assert!(ix.stitching_pending(&p));
        add(&mut ix, entry("b", 2, "do", "StitchZones", json!({})));
        assert!(!ix.stitching_pending(&p));
        // Taking the stitching back leaves the pour without it.
        add(
            &mut ix,
            entry("c", 3, "undo", "Undo", json!({"target_op": "b"})),
        );
        assert!(ix.stitching_pending(&p));
        add(
            &mut ix,
            entry("d", 4, "redo", "Redo", json!({"target_op": "b"})),
        );
        assert!(!ix.stitching_pending(&p));
        let mut both = pour;
        both["commands"] = json!(["AddZone", "StitchZones"]);
        add(&mut ix, entry("e", 5, "do", "Batch", both));
        assert!(!ix.stitching_pending(&p));
    }

    /// Regression: only the first 20 reasons were printed, and a failing gate could be behind them.
    #[test]
    fn every_open_gate_is_listed_with_its_count() {
        let mut b = Bench::new();
        b.resistor("alpha", 76_200_000, None);
        let gates = b.ok("alpha", "run_gates", json!({}));
        let stage = b.ok("alpha", "design_stage", json!({}));
        let release = &stage["gates"]["release"];
        let rows = release["gates"].as_array().unwrap();
        for g in gates["gates"].as_array().unwrap() {
            let row = rows.iter().find(|r| r["gate"] == g["id"]);
            match g["state"].as_str() {
                Some("PASS") => assert!(row.is_none(), "{g}"),
                _ => assert!(row.unwrap()["reasons"].as_u64().unwrap() > 0, "{g}"),
            }
        }
        let full = b.ok("alpha", "design_stage", json!({"full": true}));
        let full = &full["gates"]["release"];
        assert_eq!(
            full["blocked_by"].as_array().unwrap().len() as u64,
            full["blocked_by_total"].as_u64().unwrap()
        );
        assert_eq!(full["fingerprint"], release["fingerprint"]);
    }

    /// What the origin of the findings costs on a long journal.
    #[test]
    fn the_journal_is_read_once() {
        let mut b = Bench::new();
        let (id, _) = b.resistor("alpha", 25_400_000, None);
        for i in 1..60 {
            let to = json!({"x": 101_600_000, "y": 50_800_000 + (i % 2) * 25_400_000});
            b.ok(
                "alpha",
                "MoveSymbol",
                json!({"symbol_id": id, "position": to}),
            );
        }
        let dir = b.e.dir().unwrap().to_path_buf();
        let mut reports = vec![eak_validation::erc::run(b.e.project())];
        let start = std::time::Instant::now();
        annotate(Some(&dir), b.e.project(), &mut reports);
        let cold = start.elapsed();
        let start = std::time::Instant::now();
        annotate(Some(&dir), b.e.project(), &mut reports);
        let again = start.elapsed();
        let line = format!("R8 origin: 60 edits, first {cold:?}, again {again:?}");
        std::io::Write::write_all(&mut std::io::stderr(), format!("{line}\n").as_bytes()).unwrap();
        let of_parts = |f: &&Finding| f.rule_id == "ERC-001";
        let mut found = reports[0].findings.iter().filter(of_parts);
        assert!(found.all(|f| f.trace.introduced_at_revision.is_some()));
    }
}
