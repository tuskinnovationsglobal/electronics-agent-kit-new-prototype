//! Who may delete (ADR-0104, ADR-0131). An agent deletes what is its own (`ownership`). For the
//! rest it needs a person: an approval of exactly this operation, given in the EAK app
//! (`approval_request`), or the permission for a time that a person gives with
//! `eak allow-destructive` in an interactive terminal. No flag, environment variable or tool gives
//! either, because an agent can set those itself.
//!
//! Tracks, vias, wires and net labels are worked on together, so another agent's may go without a
//! person in two cases, and its owner is told each time: the same command replaces them (new copper
//! on the net and no connection lost; a new wire or label and every pin still on its net), or they
//! are few, at most [`FREE`] of one owner in an hour.

use crate::approval_request::{self, Asked, Item};
use crate::context::CallContext;
use crate::design::{append_jsonl, fingerprint, read_jsonl, FLOW_DIR};
use crate::ownership::{is_caller, Owners, Whose};
use crate::person::confirmed;
use crate::tools::{command_error, Fail};
use eak_core::Project;
use eak_engineering::{copper, netlist};
use eak_runtime::store::{self, LockState};
use eak_runtime::{
    command, delta, Actor, Command, CommandRequest, CommandResponse, Engine, OperationClass,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Permissions, one JSON object per line, in the project's `design-flow` folder.
const GRANTS: &str = "destructive-grants.jsonl";
/// Another agent's tracks, vias, wires and labels one agent may remove without replacing them, per
/// owner and hour.
pub(crate) const FREE: usize = 5;
const FREE_MS: u64 = 3_600_000;
/// What agents deleted of each other's, for the owner and the activity view.
pub(crate) const NOTICES: &str = "deletion-notices.jsonl";
const DEFAULT_MINUTES: u64 = 30;
const MAX_MINUTES: u64 = 480;

/// Whether a person's permission to delete is active for this project.
pub(crate) fn granted(dir: Option<&Path>, project_id: &str) -> bool {
    let Some(dir) = dir else { return false };
    let now = store::now_ms() as u64;
    read_jsonl(&dir.join(FLOW_DIR).join(GRANTS))
        .iter()
        .any(|g| {
            g["project_id"] == json!(project_id)
                && g["expires_ms"].as_u64().is_some_and(|t| t > now)
                && g["approved_by"]
                    .as_str()
                    .is_some_and(|by| by.starts_with("human:"))
        })
}

/// What lets a command run, to be settled once it did.
pub(crate) struct Admission {
    pub(crate) max_class: OperationClass,
    /// The person's approval that was taken for it, and who gave it.
    approval: Option<(String, String)>,
    /// Other agents' objects it removes, by owner.
    taken: BTreeMap<String, Taken>,
    /// A person allowed it, so it does not count against [`FREE`].
    by_person: bool,
}

#[derive(Default)]
struct Taken {
    items: Vec<Item>,
    unreplaced: usize,
}

impl Admission {
    fn ordinary(ctx: &CallContext) -> Admission {
        Admission {
            max_class: ctx.max_class.min(OperationClass::EngineeringImpacting),
            approval: None,
            taken: BTreeMap::new(),
            by_person: false,
        }
    }

    /// Who approved, for the command's record.
    pub(crate) fn approved_by(&self, ctx: &CallContext) -> String {
        match &self.approval {
            Some((_, by)) => by.clone(),
            None => format!("harness-session:{}", ctx.session_id),
        }
    }

    /// Record the outcome: an approval is used up, or free again when nothing ran, and the owners
    /// of what went are told. Returns what to add to the answer.
    pub(crate) fn settle(
        self,
        engine: &Engine,
        ctx: &CallContext,
        resp: &CommandResponse,
    ) -> Value {
        let mut out = json!({});
        let Some(dir) = engine.dir() else { return out };
        let ran = resp.accepted;
        if let Some((id, _)) = &self.approval {
            let how = ran.then_some((resp.op_id.as_str(), resp.revision_after));
            if let Err(f) = approval_request::settle(dir, id, how) {
                eprintln!("eak: the approval record was not updated: {}", f.1);
            }
            out["approval_request"] = json!({"id": id, "used": ran});
        }
        if !ran || self.taken.is_empty() {
            return out;
        }
        let by = crate::weft::agent_id(ctx);
        for (owner, t) in &self.taken {
            let notice = json!({
                "event": "deleted", "ts_ms": store::now_ms() as u64, "id": format!("{}:{owner}", resp.op_id),
                "op_id": resp.op_id, "revision": resp.revision_after, "by": by, "owner": owner,
                "count": t.items.len(), "unreplaced": t.unreplaced, "by_person": self.by_person,
                "objects": t.items.iter().take(20).collect::<Vec<_>>(),
            });
            if let Err(f) = append_jsonl(&dir.join(FLOW_DIR).join(NOTICES), &notice) {
                eprintln!("eak: the notice to {owner} was not saved: {}", f.1);
            }
        }
        let told: Vec<Value> = self
            .taken
            .iter()
            .map(|(owner, t)| json!({"owner": owner, "count": t.items.len(), "unreplaced": t.unreplaced}))
            .collect();
        out["removed_of_others"] = json!({"told": told,
            "note": format!("other agents' work; each owner is told. Without a replacement in the same command at most {FREE} of one owner an hour go without a person's approval")});
        out
    }
}

/// Deletions other agents made of the caller's objects, for the answer to whatever it calls next.
pub(crate) fn untold(dir: &Path, ctx: &CallContext) -> Vec<Value> {
    let file = dir.join(FLOW_DIR).join(NOTICES);
    let all = read_jsonl(&file);
    let told: BTreeSet<&str> = all
        .iter()
        .filter(|n| n["event"] == "told")
        .filter_map(|n| n["id"].as_str())
        .collect();
    let now = store::now_ms() as u64;
    let mut out = vec![];
    for n in all.iter().filter(|n| n["event"] == "deleted") {
        let (id, owner) = (
            n["id"].as_str().unwrap_or(""),
            n["owner"].as_str().unwrap_or(""),
        );
        let age = now.saturating_sub(n["ts_ms"].as_u64().unwrap_or(0));
        if told.contains(id) || !is_caller(ctx, owner, u128::from(age)) {
            continue;
        }
        if append_jsonl(&file, &json!({"event": "told", "id": id})).is_ok() {
            out.push(json!({"deleted_by": n["by"], "revision": n["revision"], "count": n["count"],
                "unreplaced": n["unreplaced"], "allowed_by_a_person": n["by_person"], "objects": n["objects"],
                "next": "read the nets concerned before you go on; settle it with that agent through weft_send"}));
        }
    }
    out
}

/// Another agent's objects the caller removed without a replacement in the last hour, by owner.
fn lately(dir: &Path, ctx: &CallContext) -> BTreeMap<String, usize> {
    let now = store::now_ms() as u64;
    let mut out = BTreeMap::new();
    for n in read_jsonl(&dir.join(FLOW_DIR).join(NOTICES)) {
        let age = now.saturating_sub(n["ts_ms"].as_u64().unwrap_or(0));
        let by = n["by"].as_str().unwrap_or("");
        let counts = n["event"] == "deleted" && n["by_person"] != json!(true);
        if !counts || age > FREE_MS || !is_caller(ctx, by, u128::from(age)) {
            continue;
        }
        let gone = n["unreplaced"].as_u64().unwrap_or(0) as usize;
        *out.entry(n["owner"].as_str().unwrap_or("").to_string())
            .or_insert(0) += gone;
    }
    out
}

/// The tracks, vias, wires and labels a command names to delete.
fn named(command: &Command, out: &mut BTreeSet<(String, String)>) {
    let (path, id) = match command {
        Command::DeleteTrack { track_id } => ("pcb.tracks", track_id),
        Command::DeleteVia { via_id } => ("pcb.vias", via_id),
        Command::DeleteWire { wire_id } => ("schematic.wires", wire_id),
        Command::DeleteNetLabel { label_id } => ("schematic.labels", label_id),
        Command::Batch { commands, .. } => {
            commands.iter().for_each(|c| named(c, out));
            return;
        }
        _ => return,
    };
    out.insert((path.into(), id.clone()));
}

/// An object that goes, and whose it is.
struct Gone {
    path: String,
    id: Option<String>,
    value: Value,
    whose: Whose,
}

/// What `command` removes that is not the caller's, split into what always needs a person and
/// other agents' tracks, vias, wires and labels that the command names.
struct Judged {
    after: Project,
    hard: Vec<Gone>,
    lines: Vec<Gone>,
}

fn judge(
    engine: &Engine,
    ctx: &CallContext,
    command: &Command,
    dir: &Path,
) -> Result<Option<Judged>, Fail> {
    let mut lines = BTreeSet::new();
    named(command, &mut lines);
    let destructive = command.class() == OperationClass::Destructive;
    if !destructive && lines.is_empty() {
        return Ok(None);
    }
    let owners = Owners::read(dir);
    let before = engine.project();
    let design = serde_json::to_value(before).unwrap_or(Value::Null);
    let at =
        |path: &str, id: &str| -> Value { path.split('.').fold(&design, |v, k| &v[k])[id].clone() };
    if !destructive {
        // Trying the command out can take as long as running it: only when there is a reason to.
        let foreign = lines
            .iter()
            .map(|(path, id)| (path, id, at(path, id)))
            .any(|(path, id, v)| !v.is_null() && owners.whose(ctx, path, id, &v) != Whose::Mine);
        if !foreign {
            return Ok(None);
        }
    }
    let mut after = before.clone();
    command::apply(&mut after, command).map_err(|e| command_error(&e))?;
    let mut judged = Judged {
        after,
        hard: vec![],
        lines: vec![],
    };
    for c in delta::diff(before, &judged.after) {
        let path = c.path.join(".");
        let whose = match &c.key {
            // The requirement record has no object of its own to belong to anybody.
            None if destructive && path == "requirement_set" => Whose::Unknown,
            Some(id) if c.after.is_none() => {
                if !destructive && !lines.contains(&(path.clone(), id.clone())) {
                    continue;
                }
                let value = c.before.as_ref().unwrap_or(&Value::Null);
                owners.whose(ctx, &path, id, value)
            }
            _ => continue,
        };
        if whose == Whose::Mine {
            continue;
        }
        let line = c
            .key
            .as_ref()
            .is_some_and(|id| lines.contains(&(path.clone(), id.clone())));
        let list = match (&whose, line) {
            (Whose::Agent(_), true) => &mut judged.lines,
            _ => &mut judged.hard,
        };
        list.push(Gone {
            path,
            id: c.key,
            value: c.before.unwrap_or(Value::Null),
            whose,
        });
    }
    Ok(Some(judged))
}

/// Pads of each net joined by tracks and vias alone: the number of separate groups. Pours are left
/// out: filling them takes seconds on a large board, and without them the answer errs towards
/// asking.
fn groups(p: &Project, nets: &BTreeSet<&str>) -> BTreeMap<String, usize> {
    let mut items = copper::items(p);
    items.retain(|i| nets.contains(i.net.as_str()));
    copper::analyse_with(&items, &[]).net_groups
}

/// For each of `gone`, whether the same command put something in its place.
fn replaced(before: &Project, after: &Project, gone: &[Gone]) -> Vec<bool> {
    let nets: BTreeSet<&str> = gone
        .iter()
        .filter(|g| g.path.starts_with("pcb."))
        .filter_map(|g| g.value["net"].as_str())
        .filter(|n| !n.is_empty())
        .collect();
    let (old, new) = match nets.is_empty() {
        true => Default::default(),
        false => (groups(before, &nets), groups(after, &nets)),
    };
    let fresh_copper: BTreeSet<&str> = after
        .pcb
        .tracks
        .values()
        .filter(|t| !before.pcb.tracks.contains_key(&t.id))
        .map(|t| t.net.as_str())
        .chain(
            after
                .pcb
                .vias
                .values()
                .filter(|v| !before.pcb.vias.contains_key(&v.id))
                .map(|v| v.net.as_str()),
        )
        .collect();
    let drawn = gone.iter().any(|g| g.path.starts_with("schematic."));
    let nl = drawn.then(|| (netlist::build(before), netlist::build(after)));
    let (sch, now) = (&before.schematic, &after.schematic);
    let fresh_sheets: BTreeSet<&str> = now
        .wires
        .values()
        .filter(|w| !sch.wires.contains_key(&w.id))
        .map(|w| w.sheet_id.as_str())
        .chain(
            now.labels
                .values()
                .filter(|l| !sch.labels.contains_key(&l.id))
                .map(|l| l.sheet_id.as_str()),
        )
        .collect();
    gone.iter()
        .map(|g| {
            if g.path.starts_with("pcb.") {
                let net = g.value["net"].as_str().unwrap_or("");
                return fresh_copper.contains(net) && new.get(net) <= old.get(net);
            }
            let sheet = g.value["sheet_id"].as_str().unwrap_or("");
            let (Some(id), Some((was, is))) = (g.id.as_ref(), nl.as_ref()) else {
                return false;
            };
            fresh_sheets.contains(sheet)
                && was
                    .nets
                    .values()
                    .filter(|n| n.wire_ids.contains(id) || n.label_ids.contains(id))
                    .all(|n| kept(n, is, after))
        })
        .collect()
}

/// Whether the pins of `net` are still on one net, with every name it had.
fn kept(net: &netlist::Net, now: &netlist::Netlist, after: &Project) -> bool {
    let mut names = net
        .pins
        .iter()
        .filter(|p| after.schematic.symbols.contains_key(&p.symbol_id))
        .map(|p| now.pin_net.get(&(p.symbol_id.clone(), p.pin.clone())));
    let Some(first) = names.next() else {
        return true;
    };
    let Some(there) = first.and_then(|n| now.nets.get(n)) else {
        return false;
    };
    names.all(|n| n == first)
        && net
            .label_names
            .iter()
            .all(|l| there.label_names.contains(l))
}

/// One removed object in words.
fn item(g: &Gone) -> Item {
    let text = |k: &str| match &g.value[k] {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    let point = |k: &str| match (g.value[k]["x"].as_i64(), g.value[k]["y"].as_i64()) {
        (Some(x), Some(y)) => format!("({:.2}, {:.2}) mm", x as f64 / 1e6, y as f64 / 1e6),
        _ => String::new(),
    };
    let (kind, name, detail) = match g.path.as_str() {
        "schematic.symbols" => (
            "symbol",
            text("refdes"),
            format!("{} {}", text("component_id"), text("value")),
        ),
        "pcb.footprints" => (
            "footprint",
            text("refdes"),
            format!("{} at {}", text("component_id"), point("position")),
        ),
        "pcb.tracks" => (
            "track",
            text("net"),
            format!("{} {} to {}", text("layer"), point("a"), point("b")),
        ),
        "pcb.vias" => ("via", text("net"), format!("at {}", point("position"))),
        "pcb.zones" => ("pour", text("net"), text("layer")),
        "schematic.wires" => (
            "wire",
            g.id.clone().unwrap_or_default(),
            format!("{} to {}", point("a"), point("b")),
        ),
        "schematic.labels" => ("label", text("name"), format!("at {}", point("position"))),
        "schematic.sheets" => ("sheet", text("name"), String::new()),
        "requirement_set" => ("requirement record", String::new(), String::new()),
        other => (
            other.rsplit('.').next().unwrap_or(other),
            g.id.clone().unwrap_or_default(),
            String::new(),
        ),
    };
    Item {
        kind: kind.replace('_', " "),
        id: g.id.clone().unwrap_or_default(),
        name,
        detail: detail.trim().to_string(),
        owner: g.whose.label(),
    }
}

/// "delete 4 footprints, 2 tracks: C1, C2, …"
fn title(command: &Command, items: &[Item]) -> String {
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for i in items {
        *kinds.entry(&i.kind).or_default() += 1;
    }
    let kinds: Vec<String> = kinds
        .iter()
        .map(|(k, n)| format!("{n} {k}{}", if *n == 1 { "" } else { "s" }))
        .collect();
    let names: BTreeSet<&str> = items
        .iter()
        .map(|i| i.name.as_str())
        .filter(|n| !n.is_empty())
        .collect();
    let shown: Vec<&str> = names.iter().take(8).copied().collect();
    let more = if names.len() > shown.len() {
        ", …"
    } else {
        ""
    };
    let label = match command {
        Command::Batch {
            label: Some(label), ..
        } => format!(" (batch \"{label}\")"),
        _ => String::new(),
    };
    format!(
        "Delete {}: {}{more}{label}",
        kinds.join(", "),
        shown.join(", ")
    )
}

/// Whether `command` may run for this caller, and at which class. A refusal opens an approval
/// request, or joins the one the same operation already has.
pub(crate) fn admit(
    engine: &Engine,
    ctx: &CallContext,
    command: &Command,
) -> Result<Admission, Fail> {
    let mut admission = Admission::ordinary(ctx);
    // A project without a folder has no journal, so nothing in it belongs to anybody.
    let Some(dir) = engine.dir() else {
        return Ok(admission);
    };
    let Some(Judged { after, hard, lines }) = judge(engine, ctx, command, dir)? else {
        return Ok(admission);
    };
    let covered = replaced(engine.project(), &after, &lines);
    let mut unreplaced: BTreeMap<String, usize> = BTreeMap::new();
    for (g, covered) in lines.iter().zip(&covered) {
        let t = admission.taken.entry(g.whose.label()).or_default();
        t.items.push(item(g));
        if !covered {
            t.unreplaced += 1;
            *unreplaced.entry(g.whose.label()).or_default() += 1;
        }
    }
    for g in hard.iter().filter(|g| matches!(g.whose, Whose::Agent(_))) {
        let t = admission.taken.entry(g.whose.label()).or_default();
        t.items.push(item(g));
    }
    let destructive = command.class() == OperationClass::Destructive;
    if granted(Some(dir), &engine.project().id) {
        admission.max_class = OperationClass::Destructive;
        admission.by_person = true;
        return Ok(admission);
    }
    let before = lately(dir, ctx);
    let over = |owner: &str| {
        let n = unreplaced.get(owner).copied().unwrap_or(0);
        n > 0 && n + before.get(owner).copied().unwrap_or(0) > FREE
    };
    let asked: Vec<&Gone> = hard
        .iter()
        .chain(
            lines
                .iter()
                .zip(&covered)
                .filter(|(g, covered)| !**covered && over(&g.whose.label()))
                .map(|(g, _)| g),
        )
        .collect();
    if asked.is_empty() {
        if destructive {
            admission.max_class = OperationClass::Destructive;
        }
        return Ok(admission);
    }
    let objects: Vec<Item> = asked.iter().map(|g| item(g)).collect();
    let keys: Vec<(String, Option<String>)> = asked
        .iter()
        .map(|g| (g.path.clone(), g.id.clone()))
        .collect();
    let asked = Asked {
        command: command.name(),
        title: title(command, &objects),
        objects,
        operation: fingerprint(&json!(command)),
        content: approval_request::content(engine.project(), &keys),
        keys,
    };
    match approval_request::claim(dir, engine.project(), ctx, &asked)? {
        Some(by) => {
            admission.max_class = OperationClass::Destructive;
            admission.approval = Some(by);
            admission.by_person = true;
            Ok(admission)
        }
        None => Err(approval_request::refuse(dir, engine.project(), ctx, asked)),
    }
}

/// The highest class a proposed `command` may have (ADR-0051): a proposal asks the person for the
/// edit as a whole, and still names only the agent's own objects for deletion.
pub(crate) fn proposable(engine: &Engine, ctx: &CallContext, command: &Command) -> OperationClass {
    let ordinary = ctx.max_class.min(OperationClass::EngineeringImpacting);
    let Some(dir) = engine.dir() else {
        return ordinary;
    };
    if command.class() <= ordinary {
        return ordinary;
    }
    let own = || matches!(judge(engine, ctx, command, dir), Ok(Some(j)) if j.hard.is_empty());
    if granted(Some(dir), &engine.project().id) || own() {
        return OperationClass::Destructive;
    }
    ordinary
}

/// `eak allow-destructive [MINUTES]`.
pub(crate) fn allow_cli(ctx: &CallContext, minutes: Option<&str>) -> i32 {
    let minutes = match minutes.map(str::parse::<u64>) {
        None => DEFAULT_MINUTES,
        Some(Ok(m)) if (1..=MAX_MINUTES).contains(&m) => m,
        Some(_) => {
            eprintln!("eak allow-destructive: MINUTES is 1 to {MAX_MINUTES}");
            return 2;
        }
    };
    let env = crate::route::invoke(ctx, "project_info", &json!({}));
    let (Some(dir), Some(id)) = (ctx.project.dir.as_ref(), env["project"]["id"].as_str()) else {
        let why = env["error"]["message"].as_str().unwrap_or("no project");
        eprintln!("eak allow-destructive: {why}");
        return 1;
    };
    println!(
        "For {minutes} minutes agents may delete parts, sheets, pours and routing in {} that they did not draw. Every deletion can be undone.",
        env["project"]["name"].as_str().unwrap_or(id)
    );
    let who = match confirmed("allow-destructive", "allow deleting") {
        Ok(who) => who,
        Err(code) => return code,
    };
    let now = store::now_ms() as u64;
    let grant = json!({
        "ts_ms": now,
        "project_id": id,
        "expires_ms": now + minutes * 60_000,
        "approved_by": who,
        "via": "eak allow-destructive (interactive terminal)",
    });
    match append_jsonl(&dir.join(FLOW_DIR).join(GRANTS), &grant) {
        Ok(()) => {
            println!("allowed for {minutes} minutes");
            0
        }
        Err(Fail(_, m, _)) => {
            eprintln!("eak allow-destructive: {m}");
            1
        }
    }
}

/// The command the arguments of `eak converter-output` stand for.
fn converter_output(p: &Project, refdes: &str, net: &str) -> Result<Command, String> {
    let mut symbols = p.schematic.symbols.values();
    let symbol = symbols.find(|s| s.refdes == refdes);
    let symbol = symbol.ok_or_else(|| format!("there is no part {refdes}"))?;
    Ok(Command::SetConverterOutput {
        symbol_id: symbol.id.clone(),
        net: Some(net.to_string()).filter(|n| n != "none"),
    })
}

/// `eak converter-output <REFDES> <NET|none>`: a person names the output net of a converter that
/// ERC-031 does not recognise (ADR-0130). The rule then checks that net.
pub(crate) fn converter_output_cli(ctx: &CallContext, refdes: &str, net: &str) -> i32 {
    let Some(dir) = ctx.project.dir.as_ref() else {
        eprintln!("eak converter-output: no project (pass --project)");
        return 2;
    };
    let mut engine = match Engine::open(dir, true) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("eak converter-output: {e}; close the project in EAK first");
            return 1;
        }
    };
    let command = match converter_output(engine.project(), refdes, net) {
        Ok(command) => command,
        Err(e) => {
            eprintln!("eak converter-output: {e}");
            return 1;
        }
    };
    match Some(net).filter(|n| *n != "none") {
        Some(n) => println!(
            "This records YOUR statement that {n} is the output of {refdes}. ERC-031 then checks the capacitors of that net."
        ),
        None => println!("This forgets the declared output of {refdes}."),
    }
    let phrase = format!("output {refdes}");
    let who = match confirmed("converter-output", &phrase) {
        Ok(who) => who,
        Err(code) => return code,
    };
    let mut actor = Actor::human();
    actor.name = who.trim_start_matches("human:").into();
    let done = engine.execute(CommandRequest {
        expected_revision: engine.project().revision,
        actor,
        command,
        approval: None,
    });
    match done.error {
        None => {
            println!("recorded at revision {}", done.revision_after);
            0
        }
        Some(e) => {
            eprintln!("eak converter-output: {e}");
            1
        }
    }
}

/// `eak recover`: say who holds the project, release the lock of a process that is gone, reconcile
/// the journal, and let a person accept an edit whose outcome is unknown.
pub(crate) fn recover_cli(ctx: &CallContext) -> i32 {
    let Some(dir) = ctx.project.dir.as_ref() else {
        eprintln!("eak recover: no project (pass --project)");
        return 2;
    };
    match store::inspect_lock(dir) {
        LockState::OpenElsewhere { .. } => {
            eprintln!("eak recover: a running EAK process has this project open. A long call (AutoRoute) keeps it until it ends; wait for it, or close that process, and run this again");
            return 1;
        }
        LockState::Unavailable { reason } => {
            eprintln!("eak recover: {reason}");
            return 1;
        }
        LockState::Unverifiable { reason } => {
            println!("Whether the project is still open cannot be told: {reason}.");
            println!(
                "Remove the lock only when no EAK is running on this folder, on any computer."
            );
            if let Err(code) = confirmed("recover", "remove the lock") {
                return code;
            }
            if let Err(e) = std::fs::remove_file(dir.join(".lock")) {
                eprintln!("eak recover: the lock cannot be removed: {e}");
                return 1;
            }
        }
        LockState::Interrupted { .. } => {
            println!("The process that had the project open is gone; its lock is released.");
        }
        LockState::Unlocked => println!("The project is not locked."),
    }
    let mut engine = match Engine::open(dir, true) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("eak recover: {e}");
            return 1;
        }
    };
    for (op, state) in &engine.recovery.reconciled {
        println!("interrupted edit {op}: {state:?}");
    }
    println!("The project is at revision {}.", engine.project().revision);
    let Some(why) = engine.blocked_reason().map(String::from) else {
        println!("It is ready to edit.");
        return 0;
    };
    println!("Editing is blocked: {why}.");
    if let Err(code) = confirmed("recover", "accept this state") {
        return code;
    }
    match engine.acknowledge_recovery() {
        Ok(()) => {
            println!("It is ready to edit.");
            0
        }
        Err(e) => {
            eprintln!("eak recover: {e}");
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proposal::ApplyMode;
    use crate::tools::{handle, ErrorCode};
    use eak_runtime::{Actor, Approval, CommandRequest};

    fn agent(name: &str, session: &str) -> CallContext {
        let mut ctx = CallContext::from_env();
        ctx.project = Default::default();
        ctx.apply_mode = ApplyMode::Apply;
        ctx.agent = name.into();
        ctx.session_id = session.into();
        ctx
    }

    fn call(e: &mut Engine, ctx: &CallContext, tool: &str, mut args: Value) -> Value {
        args["expected_revision"] = json!(e.project().revision);
        handle(e, ctx, "direct", tool, &args)
    }

    fn place(e: &mut Engine, ctx: &CallContext) -> String {
        let at = json!({"x": 101_600_000, "y": 101_600_000});
        let r = call(
            e,
            ctx,
            "PlaceSymbol",
            json!({"component_id": "R_0603", "position": at}),
        );
        r["result"]["created"][0].as_str().expect("placed").into()
    }

    /// What the arguments of `eak converter-output` record; who may is `person::confirmed`.
    #[test]
    fn the_arguments_of_converter_output_name_a_part_and_its_net() {
        let mut e = Engine::in_memory(Project::new("converter"));
        let run = |e: &mut Engine, command: Command| {
            e.execute(CommandRequest {
                expected_revision: e.project().revision,
                actor: Actor::human(),
                command,
                approval: None,
            })
        };
        for (part, x, pins) in [
            (
                "LMR33630_HSOIC-8",
                50_800_000,
                vec![("2", "VIN"), ("8", "SW"), ("1", "GND")],
            ),
            ("L_SRP1038A", 127_000_000, vec![("1", "SW"), ("2", "VOUT")]),
        ] {
            let place = json!({"type": "PlaceSymbol", "component_id": part,
                               "position": {"x": x, "y": 101_600_000}});
            let r = run(&mut e, serde_json::from_value(place).unwrap());
            assert!(r.accepted, "{:?}", r.error);
            for (pin, net) in pins {
                let label =
                    json!({"type": "LabelPin", "symbol_id": r.created[0], "pin": pin, "name": net});
                let r = run(&mut e, serde_json::from_value(label).unwrap());
                assert!(r.accepted, "{:?}", r.error);
            }
        }
        let recorded = |e: &Engine| {
            let mut all = e.project().schematic.symbols.values();
            all.find(|s| s.refdes == "U1")
                .unwrap()
                .converter_output
                .clone()
        };
        for (net, after) in [("VOUT", Some("VOUT")), ("none", None)] {
            let command = converter_output(e.project(), "U1", net).unwrap();
            let r = run(&mut e, command);
            assert!(r.accepted, "{net}: {:?}", r.error);
            assert_eq!(recorded(&e).as_deref(), after);
        }
        // The input is no output, and the engine says so.
        let command = converter_output(e.project(), "U1", "VIN").unwrap();
        assert!(run(&mut e, command).error.is_some());
        let why = converter_output(e.project(), "U9", "VOUT").unwrap_err();
        assert!(why.contains("no part U9"), "{why}");
    }

    #[test]
    fn an_agent_deletes_what_it_drew_and_nothing_else() {
        let root = std::env::temp_dir().join(format!("eak-own-{}", uuid::Uuid::new_v4().simple()));
        let mut e = Engine::create(&root.join("p.eak"), "Own").unwrap();
        let (a, b) = (agent("a", "s1"), agent("b", "s2"));
        let id = place(&mut e, &a);
        let gone = json!({"symbol_id": id});
        let r = call(&mut e, &b, "DeleteSymbol", gone.clone());
        assert_eq!(r["error"]["code"], "approval_required", "{r}");
        // The class an agent claims for itself does not count.
        let mut bold = b.clone();
        bold.max_class = OperationClass::Destructive;
        let r = call(&mut e, &bold, "DeleteSymbol", gone.clone());
        assert_eq!(r["error"]["code"], "approval_required", "{r}");
        let r = call(&mut e, &a, "DeleteSymbol", gone);
        assert_eq!(r["ok"], true, "{r}");
        // Somebody else changed its value since: it is no longer only the agent's.
        let id = place(&mut e, &a);
        let value = json!({"symbol_id": id, "value": "22k"});
        let r = call(&mut e, &b, "SetSymbolValue", value);
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&mut e, &a, "DeleteSymbol", json!({"symbol_id": id}));
        assert_eq!(r["error"]["code"], "approval_required", "{r}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// What `design` does with a command, without the check of names in `intake`.
    fn run(e: &mut Engine, ctx: &CallContext, command: Command) -> Result<Value, Fail> {
        let admission = admit(e, ctx, &command)?;
        let resp = e.execute(CommandRequest {
            expected_revision: e.project().revision,
            actor: Actor::agent_in_session(&ctx.agent, &ctx.session_id),
            command,
            approval: Some(Approval {
                approved_by: admission.approved_by(ctx),
                max_class: admission.max_class,
                note: String::new(),
            }),
        });
        let mut v = admission.settle(e, ctx, &resp);
        if let Some(err) = &resp.error {
            return Err(command_error(err));
        }
        v["created"] = json!(resp.created);
        Ok(v)
    }

    fn new(tag: &str) -> (std::path::PathBuf, Engine) {
        let id = uuid::Uuid::new_v4().simple();
        let root = std::env::temp_dir().join(format!("eak-{tag}-{id}"));
        let e = Engine::create(&root.join("p.eak"), "Own").unwrap();
        (root, e)
    }

    fn track(net: &str, k: i64) -> Command {
        Command::AddTrack {
            layer: eak_core::CopperLayer::Top,
            a: eak_core::Point::mm(0.0, k as f64),
            b: eak_core::Point::mm(9.0, k as f64),
            width: Some(200_000),
            net: net.into(),
            arc_deg: None,
        }
    }

    fn batch(commands: Vec<Command>) -> Command {
        Command::Batch {
            commands,
            label: None,
            reject_if_new: Vec::new(),
        }
    }

    fn tracks(e: &mut Engine, ctx: &CallContext, net: &str, n: i64) -> Vec<String> {
        let made = run(e, ctx, batch((0..n).map(|k| track(net, k)).collect()))
            .unwrap_or_else(|f| panic!("{}", f.1));
        serde_json::from_value(made["created"].clone()).unwrap()
    }

    fn delete(ids: &[String]) -> Vec<Command> {
        let one = |id: &String| Command::DeleteTrack {
            track_id: id.clone(),
        };
        ids.iter().map(one).collect()
    }

    fn request_id(f: &Fail) -> String {
        assert_eq!(f.0, ErrorCode::ApprovalRequired, "{}", f.1);
        let id = f.2["request"]["id"].as_str();
        id.unwrap_or_else(|| panic!("{} {}", f.1, f.2)).into()
    }

    /// Regression: the parts' author was refused because another agent had run the sync.
    #[test]
    fn the_author_of_a_symbol_deletes_it_with_the_footprint_another_agent_synchronised() {
        let (root, mut e) = new("sync");
        let (a, b) = (agent("a", "s1"), agent("b", "s2"));
        let (one, two) = (place(&mut e, &a), place(&mut e, &a));
        let r = run(&mut e, &b, Command::SyncSchematicToPcb);
        assert!(r.is_ok());
        assert_eq!(e.project().pcb.footprints.len(), 2);
        let of = |e: &Engine, s: &str| {
            let all = &e.project().pcb.footprints;
            all.values().find(|f| f.symbol_id == s).unwrap().id.clone()
        };
        // Who ran the sync may not delete the footprint; who drew the symbol may.
        let gone = json!({"footprint_id": of(&e, &one)});
        let r = call(&mut e, &b, "DeleteFootprint", gone.clone());
        assert_eq!(r["error"]["code"], "approval_required", "{r}");
        let r = call(&mut e, &a, "DeleteFootprint", gone);
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&mut e, &a, "DeleteSymbol", json!({"symbol_id": two}));
        assert_eq!(r["ok"], true, "{r}");
        assert!(e.project().pcb.footprints.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_few_tracks_of_another_agent_go_with_a_notice_and_many_need_a_person() {
        let (root, mut e) = new("tracks");
        let (a, b) = (agent("a", "s1"), agent("b", "s2"));
        let ids = tracks(&mut e, &a, "N", 40);
        // Regression: a batch deleting 40 of another agent's tracks was accepted in silence.
        let f = run(&mut e, &b, batch(delete(&ids))).err().unwrap();
        request_id(&f);
        assert_eq!(f.2["request"]["count"], 40, "{}", f.2);
        assert_eq!(e.project().pcb.tracks.len(), 40);
        // A few are free, and splitting the deletion does not make more of them free.
        let r = run(&mut e, &b, batch(delete(&ids[..3]))).ok().unwrap();
        assert_eq!(r["removed_of_others"]["told"][0]["unreplaced"], 3, "{r}");
        assert!(run(&mut e, &b, batch(delete(&ids[3..5]))).is_ok());
        let f = run(&mut e, &b, batch(delete(&ids[5..6]))).err().unwrap();
        request_id(&f);
        // The owner hears of it once, with whatever it calls next.
        let r = handle(&mut e, &a, "direct", "project_info", &json!({}));
        assert_eq!(r["notices"].as_array().map(Vec::len), Some(2), "{r}");
        assert_eq!(r["notices"][0]["deleted_by"], "agent:b@s2", "{r}");
        let r = handle(&mut e, &a, "direct", "project_info", &json!({}));
        assert!(r["notices"].is_null(), "{r}");
        // Its own tracks an agent deletes freely.
        assert!(run(&mut e, &a, batch(delete(&ids[5..]))).is_ok());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn replacing_copper_of_the_net_is_free_and_losing_a_connection_is_not() {
        let (root, mut e) = new("replace");
        let (a, b) = (agent("a", "s1"), agent("b", "s2"));
        let ids = tracks(&mut e, &a, "N", 20);
        let with = |extra: Command| {
            let mut all = delete(&ids);
            all.push(extra);
            batch(all)
        };
        // Copper on another net replaces nothing.
        let f = run(&mut e, &b, with(track("OTHER", 50))).err().unwrap();
        request_id(&f);
        let r = run(&mut e, &b, with(track("N", 50))).ok().unwrap();
        assert_eq!(r["removed_of_others"]["told"][0]["count"], 20, "{r}");
        assert_eq!(r["removed_of_others"]["told"][0]["unreplaced"], 0, "{r}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_replaced_connection_has_to_connect_again() {
        let (root, mut e) = new("connect");
        let (a, b) = (agent("a", "s1"), agent("b", "s2"));
        // Two parts with pin 1 on net N, joined by a chain of tracks.
        for x in [100.0, 140.0] {
            let at = eak_core::Point::mm(x, 100.0);
            let part = json!({"component_id": "R_0603", "position": at});
            let r = call(&mut e, &a, "PlaceSymbol", part);
            let id = r["result"]["created"][0].as_str().unwrap().to_string();
            let label = json!({"symbol_id": id, "pin": "1", "name": "N"});
            let r = call(&mut e, &a, "LabelPin", label);
            assert_eq!(r["ok"], true, "{r}");
        }
        assert!(run(&mut e, &a, Command::SyncSchematicToPcb).is_ok());
        let pads = |e: &Engine| -> Vec<eak_core::Point> {
            let items = copper::items(e.project());
            let on = items.iter().filter(|i| i.net == "N");
            let mid = |b: eak_core::Rect| {
                eak_core::Point::new((b.min.x + b.max.x) / 2, (b.min.y + b.max.y) / 2)
            };
            on.map(|i| mid(i.shape.bbox())).collect()
        };
        let at = pads(&e);
        assert_eq!(at.len(), 2);
        let (from, to) = (at[0], at[1]);
        let line = |a, b| Command::AddTrack {
            layer: eak_core::CopperLayer::Top,
            a,
            b,
            width: Some(200_000),
            net: "N".into(),
            arc_deg: None,
        };
        let step = |k: i64| {
            let part = |a: i64, b: i64| a + (b - a) * k / 8;
            eak_core::Point::new(part(from.x, to.x), part(from.y, to.y))
        };
        let chain = batch((0..8).map(|k| line(step(k), step(k + 1))).collect());
        let made = run(&mut e, &a, chain).ok().unwrap();
        let ids: Vec<String> = serde_json::from_value(made["created"].clone()).unwrap();
        let with = |extra: Command| {
            let mut all = delete(&ids);
            all.push(extra);
            batch(all)
        };
        // A stub on the net is not a replacement for the connection.
        let f = run(&mut e, &b, with(line(step(0), step(1)))).err().unwrap();
        request_id(&f);
        assert!(run(&mut e, &b, with(line(from, to))).is_ok());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_label_is_replaced_when_every_pin_keeps_its_net() {
        let (root, mut e) = new("labels");
        let (a, b) = (agent("a", "s1"), agent("b", "s2"));
        let id = place(&mut e, &a);
        let label = json!({"symbol_id": id, "pin": "1", "name": "N"});
        let r = call(&mut e, &a, "LabelPin", label);
        assert_eq!(r["ok"], true, "{r}");
        let old = e
            .project()
            .schematic
            .labels
            .values()
            .next()
            .unwrap()
            .clone();
        let again = |name: &str| {
            batch(vec![
                Command::DeleteNetLabel {
                    label_id: old.id.clone(),
                },
                serde_json::from_value(json!({"type": "AddNetLabel", "sheet_id": old.sheet_id,
                    "name": name, "position": old.position, "kind": old.kind}))
                .unwrap(),
            ])
        };
        for (name, unreplaced) in [("M", 1), ("N", 0)] {
            let mut copy = e.project().clone();
            command::apply(&mut copy, &again(name)).unwrap();
            let judged = judge(&e, &b, &again(name), e.dir().unwrap());
            let lines = judged.ok().flatten().unwrap().lines;
            let covered = replaced(e.project(), &copy, &lines);
            let open = covered.iter().filter(|c| !**c).count();
            assert_eq!((lines.len(), open), (1, unreplaced), "{name}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn what_a_person_drew_always_needs_the_person() {
        let (root, mut e) = new("person");
        let resp = e.execute(CommandRequest {
            expected_revision: 0,
            actor: Actor::human(),
            command: track("N", 1),
            approval: None,
        });
        let gone = batch(vec![delete(&resp.created).remove(0), track("N", 2)]);
        let f = run(&mut e, &agent("a", "s1"), gone).err().unwrap();
        request_id(&f);
        assert!(f.1.contains("a person"), "{}", f.1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_request_is_made_once_approved_by_a_person_and_used_once() {
        let (root, mut e) = new("request");
        let (a, b) = (agent("a", "s1"), agent("b", "s2"));
        let id = place(&mut e, &a);
        let gone = json!({"symbol_id": id});
        let r = call(&mut e, &b, "DeleteSymbol", gone.clone());
        let apr = r["error"]["details"]["request"]["id"].as_str().unwrap();
        let apr = apr.to_string();
        assert_eq!(r["error"]["details"]["try"]["tool"], "approval_status");
        // The same attempt joins the request, also after unrelated work by somebody else.
        place(&mut e, &a);
        let r = call(&mut e, &b, "DeleteSymbol", gone.clone());
        assert_eq!(r["error"]["details"]["request"]["id"], apr, "{r}");
        assert_eq!(r["error"]["details"]["request"]["attempts"], 2, "{r}");
        let all = approval_request::list(e.dir().unwrap(), e.project());
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].objects[0].kind, "symbol");
        // The agent says why; another agent does not speak for it.
        let why = json!({"id": apr, "reason": "not in the specification"});
        let r = handle(&mut e, &b, "direct", "approval_status", &why);
        assert_eq!(r["result"]["state"], "pending", "{r}");
        assert_eq!(
            r["result"]["request"]["reason"], "not in the specification",
            "{r}"
        );
        let r = handle(&mut e, &a, "direct", "approval_status", &why);
        assert_eq!(r["ok"], false, "{r}");
        // No agent approves, neither the asking one nor another.
        for who in [&a, &b] {
            let actor = Actor::agent_in_session(&who.agent, &who.session_id);
            assert!(approval_request::decide(&e, &apr, true, "", &actor).is_err());
        }
        let file = e.dir().unwrap().join(FLOW_DIR).join(approval_request::FILE);
        let forged = json!({"event": "approved", "id": apr, "ts_ms": store::now_ms() as u64, "by": "agent:b@s2"});
        assert!(append_jsonl(&file, &forged).is_ok());
        let r = call(&mut e, &b, "DeleteSymbol", gone.clone());
        assert_eq!(r["error"]["code"], "approval_required", "{r}");

        approval_request::decide(&e, &apr, true, "fine", &Actor::human()).unwrap();
        assert!(approval_request::decide(&e, &apr, false, "", &Actor::human()).is_err());
        // The decision reaches the agent with whatever it calls next.
        let r = handle(&mut e, &b, "direct", "project_info", &json!({}));
        assert_eq!(r["notices"][0]["approval_request"], apr, "{r}");
        assert_eq!(r["notices"][0]["note"], "fine", "{r}");
        // It is for the agent that asked, and for this operation.
        let other = agent("c", "s3");
        let r = call(&mut e, &other, "DeleteSymbol", gone.clone());
        assert_eq!(r["error"]["code"], "approval_required", "{r}");
        let r = call(&mut e, &b, "DeleteSymbol", gone);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"]["approval_request"]["used"], true, "{r}");
        assert_eq!(r["result"]["approval"]["approved_by"], "human:user", "{r}");
        // The owner is told what went, and that a person allowed it.
        let r = handle(&mut e, &a, "direct", "project_info", &json!({}));
        assert_eq!(r["notices"][0]["allowed_by_a_person"], true, "{r}");
        // Used up: bringing the object back does not bring the approval back.
        let undone = e.undo(e.project().revision, &Actor::human());
        assert!(undone.accepted);
        let r = call(&mut e, &b, "DeleteSymbol", json!({"symbol_id": id}));
        assert_eq!(r["error"]["code"], "approval_required", "{r}");
        assert_ne!(r["error"]["details"]["request"]["id"], apr, "{r}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_approval_is_void_when_the_objects_changed_and_a_denial_stands() {
        let (root, mut e) = new("void");
        let (a, b) = (agent("a", "s1"), agent("b", "s2"));
        let id = place(&mut e, &a);
        let gone = json!({"symbol_id": id});
        let ask = |e: &mut Engine| {
            let r = call(e, &b, "DeleteSymbol", gone.clone());
            let id = r["error"]["details"]["request"]["id"].as_str();
            (id.unwrap_or_else(|| panic!("{r}")).to_string(), r)
        };
        let (first, _) = ask(&mut e);
        approval_request::decide(&e, &first, true, "", &Actor::human()).unwrap();
        let value = json!({"symbol_id": id, "value": "22k"});
        let r = call(&mut e, &a, "SetSymbolValue", value);
        assert_eq!(r["ok"], true, "{r}");
        let (second, _) = ask(&mut e);
        assert_ne!(first, second);
        let all = approval_request::list(e.dir().unwrap(), e.project());
        assert_eq!(all[0].state, approval_request::State::Void);
        approval_request::decide(&e, &second, false, "keep it", &Actor::human()).unwrap();
        let (third, r) = ask(&mut e);
        assert_eq!(second, third, "a denied operation is not asked again");
        let request = &r["error"]["details"]["request"];
        assert_eq!(request["state"], "denied", "{r}");
        assert_eq!(request["note"], "keep it", "{r}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_persons_permission_ends_and_is_for_one_project() {
        let root =
            std::env::temp_dir().join(format!("eak-grant-{}", uuid::Uuid::new_v4().simple()));
        let file = root.join(FLOW_DIR).join(GRANTS);
        let now = store::now_ms() as u64;
        let add = |by: &str, project: &str, expires: u64| {
            let line = json!({"approved_by": by, "project_id": project, "expires_ms": expires});
            assert!(append_jsonl(&file, &line).is_ok());
        };
        add("human:x", "p1", now - 1);
        add("agent:x", "p1", now + 60_000);
        add("human:x", "p2", now + 60_000);
        assert!(!granted(Some(&root), "p1"));
        assert!(granted(Some(&root), "p2"));
        let _ = std::fs::remove_dir_all(root);
    }
}
