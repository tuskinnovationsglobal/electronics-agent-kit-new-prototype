//! What every call passes before its tool runs (ADR-0101): the tool must exist, its arguments must
//! match the published schema exactly, the revision must be current, and names of existing objects
//! must exist. A refusal says what was wrong, what the valid form is and which call to make next;
//! when there is one sensible reading, `details.try` holds that call ready to send. The only values
//! filled in are a designator, sheet name or pin name given where its id belongs, and the result
//! names each one under `resolved`.

use crate::context::CallContext;
use crate::proposal::ApplyMode;
use crate::tools::{
    command_error, fail, is_dry_run, takes_plan, tool_specs, Category, ErrorCode, Fail, ToolSpec,
    CALL_LOG, PLANNED_AT, TURNS_BACK,
};
use eak_core::{Point, Project};
use eak_engineering::netlist;
use eak_intelligence::tools::arguments::{alike, check, nearest, one_region};
use eak_runtime::store::{self, EntryState};
use eak_runtime::{same_actor, Actor, Engine, Plan};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};

/// A ready-to-send call longer than this is left out of a refusal.
const LONGEST_TRY: usize = 6_000;
/// Names listed in a refusal.
const LISTED: usize = 30;
const MM: i64 = 1_000_000;

pub(crate) fn unknown_tool(name: &str) -> Fail {
    let specs = tool_specs();
    let meant = nearest(name, specs.iter().map(|t| t.name.as_str()));
    let hint = meant.map_or(String::new(), |m| format!("; did you mean {m}?"));
    let next = match meant {
        Some(m) => format!("describe_tool {{\"tool\":\"{m}\"}}"),
        None => "find_tools {\"query\":\"<what you want to do>\"}".into(),
    };
    Fail(
        ErrorCode::UnknownTool,
        format!("no tool named {name}{hint}; search with find_tools"),
        json!({"did_you_mean": meant, "next": next}),
    )
}

/// The arguments a tool runs with. `revision` is the project's, when there is a project.
pub(crate) fn checked(spec: &ToolSpec, args: &Value, revision: Option<u64>) -> Result<Value, Fail> {
    let mut args = match args {
        Value::Null => json!({}),
        given => given.clone(),
    };
    one_region(&spec.name, &mut args);
    let mut schema = spec.input_schema.clone();
    let mut missing = false;
    if let Some(props) = schema["properties"].as_object_mut() {
        for key in ["project_dir", "project_id"] {
            props.entry(key).or_insert(json!({"type": "string"}));
        }
        if let Some(sent) = args.as_object_mut() {
            if !props.contains_key("expected_revision") {
                // Reads take the project as it is: a revision sent along changes nothing.
                sent.remove("expected_revision");
            } else if let Some(now) = revision {
                let needed = spec.input_schema["required"]
                    .as_array()
                    .is_some_and(|r| r.contains(&json!("expected_revision")));
                let given = sent.get("expected_revision").is_some_and(|v| !v.is_null());
                if needed && !given {
                    sent.insert("expected_revision".into(), json!(now));
                    // A call that says what it was planned on is compared with that.
                    missing = !sent.contains_key(PLANNED_AT);
                }
            }
        }
    }
    let describe = format!("describe_tool {{\"tool\":\"{}\"}}", spec.name);
    match check(&schema, &args, true) {
        Ok(used) if missing => {
            let now = revision.unwrap_or(0);
            let mut details = json!({"current_revision": now, "next": "send the call in `try`"});
            offer(&mut details, &spec.name, Some(used));
            Err(Fail(
                ErrorCode::MissingExpectedRevision,
                format!("{} needs expected_revision: the project is at revision {now}, so send \"expected_revision\": {now} with the same arguments", spec.name),
                details,
            ))
        }
        Ok(used) => Ok(used),
        Err(r) => {
            // A list of thousands may have the same mistake in every entry.
            let first = &r.problems[..r.problems.len().min(LISTED)];
            let mut details = json!({"problems": first, "next": describe});
            if r.problems.len() > LISTED {
                details["problems_total"] = json!(r.problems.len());
            }
            if let Some(now) = revision {
                details["current_revision"] = json!(now);
            }
            if offer(&mut details, &spec.name, r.corrected.clone()) {
                details["next"] =
                    json!("check the call in `try` and send it if it is what you meant");
            }
            Err(Fail(
                ErrorCode::InvalidArguments,
                r.message(&spec.name),
                details,
            ))
        }
    }
}

/// Put a ready-to-send call into a refusal, unless it is too long to repeat.
fn offer(details: &mut Value, tool: &str, args: Option<Value>) -> bool {
    let Some(args) = args.filter(|a| a.to_string().len() <= LONGEST_TRY) else {
        return false;
    };
    details["try"] = json!({"tool": tool, "arguments": args});
    true
}

/// Check a call against the project it works on; returns the arguments to use and what was filled in.
pub(crate) fn admit(
    engine: &Engine,
    ctx: &CallContext,
    spec: &ToolSpec,
    args: &Value,
) -> Result<(Value, Vec<Value>), Fail> {
    let sent = args;
    let mut args = checked(spec, args, Some(engine.project().revision))?;
    if spec.category == Category::Design {
        planned(engine, ctx, spec, sent, &mut args)?;
    }
    if !matches!(spec.category, Category::Design | Category::Read) {
        return Ok((args, vec![]));
    }
    // In propose mode the call is about the copy with the session's own steps applied.
    let view = match ctx.apply_mode {
        ApplyMode::Propose => crate::proposal::session_view(engine, ctx),
        ApplyMode::Apply => None,
    };
    let p = view.as_ref().map_or(engine.project(), |(e, _)| e.project());
    let mut names = Names::new(p);
    names.command(&spec.name, &mut args, "")?;
    Ok((args, names.resolved))
}

/// Where `admit` leaves the plan of a call for the tool that runs it.
pub(crate) const PLAN: &str = "_plan";
/// How much of the call log is searched for an earlier refusal of the same call.
const LOG_TAIL: u64 = 512 * 1024;

/// The plan `admit` compared a call with.
pub(crate) fn plan_of(args: &Value) -> Option<Plan> {
    let revision = |k: &str| args[PLAN][k].as_u64();
    Some(Plan {
        made_at: revision("made_at")?,
        read_at: revision("read_at")?,
    })
}

/// The revision a call says it was planned at.
pub(crate) fn planned_at(args: &Value) -> Option<u64> {
    let revision = |k: &str| args.get(k).and_then(Value::as_u64);
    revision(PLANNED_AT).or_else(|| revision("expected_revision"))
}

/// The same for two calls that ask for the same thing, whatever revisions they name. `None` for a
/// call without arguments: the engine works those out on the project as it is.
pub(crate) fn fingerprint(tool: &str, args: &Value) -> Option<String> {
    planned_at(args)?;
    let mut asked = args.as_object()?.clone();
    for k in ["expected_revision", PLANNED_AT, "project_dir", "project_id"] {
        asked.remove(k);
    }
    if asked.is_empty() {
        return None;
    }
    Some(crate::design::fingerprint(&json!([tool, asked])))
}

/// The revision this very call was planned at, when it was refused because the project had moved on
/// and has not been accepted since. Putting the current revision into a refused call makes it no
/// newer: without this, a track planned before somebody's via would be laid across it.
fn refused_before(engine: &Engine, ctx: &CallContext, tool: &str, sent: &Value) -> Option<u64> {
    let print = fingerprint(tool, sent)?;
    let mut file = std::fs::File::open(engine.dir()?.join(CALL_LOG)).ok()?;
    let start = file.metadata().ok()?.len().saturating_sub(LOG_TAIL);
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut tail = vec![];
    file.read_to_end(&mut tail).ok()?;
    let me = Actor::agent_in_session(&ctx.agent, &ctx.session_id).label();
    let now = store::now_ms();
    let mut first: Option<u64> = None;
    for line in String::from_utf8_lossy(&tail).lines() {
        if !line.contains(&print) {
            continue;
        }
        let Ok(c) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let text = |k: &str| c[k].as_str().unwrap_or("");
        let who = Actor::agent_in_session(text("agent"), text("session")).label();
        let age = now.saturating_sub(c["ts_ms"].as_u64().unwrap_or(0) as u128);
        if text("call_sha256") != print || !same_actor(&who, &me, age) {
            continue;
        }
        if c["ok"] == true {
            first = None;
        } else if ["stale_revision", "conflict"].contains(&text("error")) {
            let at = c["planned_at"].as_u64();
            first = first.into_iter().chain(at).min();
        }
    }
    first.filter(|r| engine.reaches(*r))
}

/// Whether a call only adds library parts; the engine merges those (ADR-0125).
fn adds_parts(tool: &str, args: &Value) -> bool {
    const PARTS: [&str; 4] = [
        crate::parts::IMPORT,
        crate::make_part::MAKE,
        "ImportLibraryComponent",
        "UpsertComponentDefinition",
    ];
    let steps = args["commands"].as_array().filter(|_| tool == "Batch");
    PARTS.contains(&tool)
        || steps.is_some_and(|s| {
            let part = |s: &Value| s["type"].as_str().is_some_and(|t| PARTS.contains(&t));
            !s.is_empty() && s.iter().all(part)
        })
}

/// Work out which revision a design call was planned on. A call planned on an older one goes on
/// when it says so and nothing it names changed since; the engine then compares its result too.
fn planned(
    engine: &Engine,
    ctx: &CallContext,
    spec: &ToolSpec,
    sent: &Value,
    args: &mut Value,
) -> Result<(), Fail> {
    let now = engine.project().revision;
    if is_dry_run(&spec.name, args) {
        // It changes nothing and answers for the board as it is.
        args["expected_revision"] = json!(now);
        return Ok(());
    }
    let expected = args["expected_revision"].as_u64().unwrap_or(now);
    let given = args[PLANNED_AT].as_u64();
    if ctx.apply_mode == ApplyMode::Propose {
        // A proposal has one base revision for all its steps.
        let base = given.map_or(expected, |g| g.min(expected));
        return if base == now {
            Ok(())
        } else {
            Err(stale(engine, ctx, spec, args, base))
        };
    }
    if TURNS_BACK.contains(&spec.name.as_str()) {
        // The engine compares with the change that is turned back.
        return Ok(());
    }
    if expected != now && given.is_none() && !adds_parts(&spec.name, args) {
        return Err(stale(engine, ctx, spec, args, expected));
    }
    let before = refused_before(engine, ctx, &spec.name, sent);
    let read_at = given.or(before).unwrap_or(expected);
    let made_at = before.map_or(read_at, |b| b.min(read_at));
    if made_at == now {
        return Ok(());
    }
    let actor = Actor::agent_in_session(&ctx.agent, &ctx.session_id);
    engine
        .check_plan(read_at, &actor, args)
        .map_err(|e| command_error(&e))?;
    args[PLAN] = json!({"made_at": made_at, "read_at": read_at});
    Ok(())
}

/// The refusal of a call that was planned on revision `sent` and does not ask to be compared.
fn stale(engine: &Engine, ctx: &CallContext, spec: &ToolSpec, args: &Value, sent: u64) -> Fail {
    let now = engine.project().revision;
    let journal = engine.dir().map(store::read_journal).unwrap_or_default();
    let committed: BTreeSet<&str> = journal
        .iter()
        .filter(|e| e.state == EntryState::Committed)
        .map(|e| e.op_id.as_str())
        .collect();
    let since: Vec<_> = journal
        .iter()
        .filter(|e| e.state == EntryState::Pending && e.revision_after > sent)
        .filter(|e| committed.contains(e.op_id.as_str()))
        .collect();
    let mine = format!("agent:{}@", ctx.agent);
    let own = !since.is_empty() && since.iter().all(|e| e.actor.starts_with(&mine));
    let repeated = since.iter().any(|e| e.command == spec.name);
    let shown = since.iter().rev().take(10).rev();
    let changes: Vec<Value> = shown
        .map(|e| json!({"revision": e.revision_after, "command": e.command, "actor": e.actor}))
        .collect();
    let mut details = json!({
        "expected_revision": sent, "current_revision": now, "changes_since": changes,
    });
    let compared = ctx.apply_mode == ApplyMode::Apply && takes_plan(spec) && sent < now;
    // Every way to send the call again keeps the plan's revision, so that it is compared.
    let send = match compared {
        true => format!("expected_revision {now} and {PLANNED_AT} {sent}"),
        false => format!("expected_revision {now}"),
    };
    let advice = if own && repeated {
        details["next"] = json!("project_info {}");
        format!("you have run {} since, so this may be a repeat; if you still need it, send it with {send}", spec.name)
    } else if compared {
        let mut again = args.clone();
        again["expected_revision"] = json!(now);
        again[PLANNED_AT] = json!(sent);
        details["next"] = if offer(&mut details, &spec.name, Some(again)) {
            json!("send the call in `try`")
        } else {
            json!(format!("send the same call with {send}"))
        };
        let who = match own {
            true => "only you changed it since",
            false => "others changed it since",
        };
        format!("{who}; send the same call with {send}: it is accepted unless something it touches changed, and the refusal then names what did")
    } else {
        details["next"] = json!(format!("get_history {{\"since_revision\":{sent}}}"));
        format!("read the project again, check that the call still fits, then send it with {send}")
    };
    details["hint"] = json!(advice);
    Fail(
        ErrorCode::StaleRevision,
        format!(
            "stale revision: you sent expected_revision {sent}, the project is at {now}; {advice}"
        ),
        details,
    )
}

/// Steps that can make a net a later step of the same batch names.
const MAKES_NETS: &[&str] = &[
    "PlaceSymbol",
    "AddCircuitBlock",
    "LabelPin",
    "AddNetLabel",
    "RenameNetLabel",
    "SetNetLabelScope",
    "ConnectPins",
    "AddWire",
    "RenameSheet",
    "SyncSchematicToPcb",
];

/// What to say about names like the one sent: the one it must be, or the few it may be.
fn hint(near: Option<&str>, like: &[&str]) -> String {
    match near {
        Some(n) => format!("; did you mean {n}?"),
        None if like.is_empty() => String::new(),
        None => format!("; the nearest are {}", like.join(", ")),
    }
}

/// The names a call may refer to, and what was filled in.
struct Names<'a> {
    p: &'a Project,
    nets: Option<BTreeSet<String>>,
    /// Inside a batch that draws or outlines: its nets or outline do not exist yet.
    nets_open: bool,
    outline_open: bool,
    resolved: Vec<Value>,
}

impl<'a> Names<'a> {
    fn new(p: &'a Project) -> Names<'a> {
        Names {
            p,
            nets: None,
            nets_open: false,
            outline_open: false,
            resolved: vec![],
        }
    }

    fn command(&mut self, tool: &str, args: &mut Value, path: &str) -> Result<(), Fail> {
        if tool == "Batch" {
            let steps = args["commands"].as_array().cloned().unwrap_or_default();
            let any = |names: &[&str]| {
                let mut types = steps.iter().filter_map(|s| s["type"].as_str());
                types.any(|t| names.contains(&t))
            };
            self.nets_open = any(MAKES_NETS);
            self.outline_open = any(&["SetBoardOutline"]);
            for (i, step) in args["commands"]
                .as_array_mut()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let ty = step["type"].as_str().unwrap_or("").to_string();
                self.command(&ty, step, &format!("commands[{i}]."))?;
            }
            return Ok(());
        }
        for (symbol, pin) in [
            ("symbol_id", "pin"),
            ("a_symbol", "a_pin"),
            ("b_symbol", "b_pin"),
        ] {
            self.symbol(args, symbol, path)?;
            self.pin(args, symbol, pin, path)?;
        }
        if tool == "LayoutSchematic" {
            for key in ["keep", "only"] {
                self.symbols(args, key, path)?;
            }
        }
        self.footprint(args, path)?;
        self.sheet(args, path)?;
        self.component(tool, args, path)?;
        self.net_fields(tool, args, path)?;
        // Each entry of the bulk forms is checked like a call of the single form (ADR-0133).
        let list = match tool {
            "AddTracks" => "tracks",
            "AddVias" => "vias",
            _ => return self.on_board(tool, args, path),
        };
        let entries = args.get_mut(list).and_then(Value::as_array_mut);
        for (i, entry) in entries.into_iter().flatten().enumerate() {
            let at = format!("{path}{list}[{i}].");
            self.net_fields(tool, entry, &at)?;
            self.on_board(tool, entry, &at)?;
        }
        self.resolved
            .dedup_by(|b, a| a["sent"] == b["sent"] && a["used"] == b["used"]);
        Ok(())
    }

    /// The id for `sent`: itself, or the only object with that name.
    fn id(
        &mut self,
        args: &mut Value,
        key: &str,
        path: &str,
        kind: &str,
        known: &[(String, String)],
        list: &str,
    ) -> Result<(), Fail> {
        let Some(sent) = args.get(key).and_then(Value::as_str).map(String::from) else {
            return Ok(());
        };
        if known.iter().any(|(id, _)| *id == sent) {
            return Ok(());
        }
        let named: Vec<&(String, String)> = known
            .iter()
            .filter(|(_, name)| name.eq_ignore_ascii_case(&sent))
            .collect();
        if let [(id, _)] = named[..] {
            args[key] = json!(id);
            self.resolved
                .push(json!({"field": format!("{path}{key}"), "sent": sent, "used": id}));
            return Ok(());
        }
        let some: Vec<Value> = known
            .iter()
            .take(LISTED)
            .map(|(id, name)| json!({"id": id, "name": name}))
            .collect();
        let near = nearest(&sent, known.iter().map(|(_, name)| name.as_str()));
        let hint = near.map_or(String::new(), |n| format!("; did you mean {n}?"));
        let why = match named.len() {
            0 => format!("no {kind} \"{sent}\"{hint}"),
            n => format!("{n} {kind}s are named \"{sent}\": send the id of one"),
        };
        Err(Fail(
            ErrorCode::NotFound,
            format!("not found: {path}{key}: {why} ({list} lists them with their ids)"),
            json!({"field": format!("{path}{key}"), "known": some, "known_total": known.len(),
                   "next": format!("{list} {{}}")}),
        ))
    }

    fn symbol(&mut self, args: &mut Value, key: &str, path: &str) -> Result<(), Fail> {
        if args.get(key).is_none() {
            return Ok(());
        }
        let all = self.p.schematic.symbols.values();
        let known: Vec<_> = all.map(|s| (s.id.clone(), s.refdes.clone())).collect();
        self.id(args, key, path, "symbol", &known, "list_symbols")
    }

    /// Each entry of a list of symbols.
    fn symbols(&mut self, args: &mut Value, key: &str, path: &str) -> Result<(), Fail> {
        let Some(list) = args.get_mut(key).and_then(Value::as_array_mut) else {
            return Ok(());
        };
        for (i, item) in list.iter_mut().enumerate() {
            let mut one = json!({"": item.take()});
            let done = self.symbol(&mut one, "", &format!("{path}{key}[{i}]"));
            *item = one[""].take();
            done?;
        }
        Ok(())
    }

    fn footprint(&mut self, args: &mut Value, path: &str) -> Result<(), Fail> {
        if args.get("footprint_id").is_none() {
            return Ok(());
        }
        let all = self.p.pcb.footprints.values();
        let known: Vec<_> = all.map(|f| (f.id.clone(), f.refdes.clone())).collect();
        self.id(
            args,
            "footprint_id",
            path,
            "footprint",
            &known,
            "list_footprints",
        )
    }

    fn sheet(&mut self, args: &mut Value, path: &str) -> Result<(), Fail> {
        if args.get("sheet_id").is_none() {
            return Ok(());
        }
        let all = self.p.sheets_in_order();
        let known: Vec<_> = all.iter().map(|s| (s.id.clone(), s.name.clone())).collect();
        self.id(args, "sheet_id", path, "sheet", &known, "project_info")
    }

    fn component(&mut self, tool: &str, args: &mut Value, path: &str) -> Result<(), Fail> {
        let used = [
            "PlaceSymbol",
            "ImportLibraryComponent",
            "get_component",
            "describe_part",
        ];
        if !used.contains(&tool) || args.get("component_id").is_none() {
            return Ok(());
        }
        let builtin = eak_core::builtin::components();
        let own = self.p.library.keys().cloned();
        let ids: BTreeSet<String> = own.chain(builtin.into_iter().map(|c| c.id)).collect();
        let sent = args["component_id"].as_str().unwrap_or("").to_string();
        if ids.contains(&sent) {
            return Ok(());
        }
        let near = nearest(&sent, ids.iter().map(String::as_str));
        let like = alike(&sent, ids.iter().map(String::as_str), 5);
        let hint = hint(near, &like);
        let word = sent.split(['_', '-', ' ']).next().unwrap_or("");
        Err(Fail(
            ErrorCode::NotFound,
            format!("not found: component {sent}{hint} (not in the project or the built-in library; call search_parts, and never invent a part)"),
            json!({"field": format!("{path}component_id"), "did_you_mean": near, "nearest": like,
                   "next": format!("search_parts {{\"query\":{}}}", json!(word))}),
        ))
    }

    /// A pin name where the number belongs is the number when one pin has that name.
    fn pin(&mut self, args: &mut Value, symbol: &str, key: &str, path: &str) -> Result<(), Fail> {
        let text = |k: &str| args.get(k).and_then(Value::as_str).map(String::from);
        let (Some(id), Some(sent)) = (text(symbol), text(key)) else {
            return Ok(());
        };
        let placed = self.p.schematic.symbols.get(&id);
        let Some((s, def)) = placed.and_then(|s| Some((s, self.p.library.get(&s.component_id)?)))
        else {
            return Ok(());
        };
        let pins = &def.symbol.pins;
        if pins.iter().any(|x| x.number == sent) {
            return Ok(());
        }
        let named: Vec<&str> = pins
            .iter()
            .filter(|x| x.name.eq_ignore_ascii_case(&sent))
            .map(|x| x.number.as_str())
            .collect();
        if let [number] = named[..] {
            args[key] = json!(number);
            self.resolved
                .push(json!({"field": format!("{path}{key}"), "sent": sent, "used": number}));
            return Ok(());
        }
        let list: Vec<String> = pins
            .iter()
            .take(LISTED)
            .map(|x| format!("{} ({})", x.number, x.name))
            .collect();
        let why = if named.is_empty() {
            format!("{} has no pin {sent}", s.refdes)
        } else {
            format!(
                "{} has {} pins named {sent}: {}",
                s.refdes,
                named.len(),
                named.join(", ")
            )
        };
        Err(Fail(
            ErrorCode::NotFound,
            format!(
                "not found: {path}{key}: {why}; send a pin number. Pins: {}",
                list.join(", ")
            ),
            json!({"field": format!("{path}{key}"), "pins": list, "pins_total": pins.len(),
                   "next": format!("get_component {{\"component_id\":\"{}\"}}", s.component_id)}),
        ))
    }

    fn known_nets(&mut self) -> &BTreeSet<String> {
        let p = self.p;
        self.nets.get_or_insert_with(|| {
            let mut nets: BTreeSet<String> = netlist::build(p).nets.into_keys().collect();
            let pads = p.pcb.footprints.values();
            nets.extend(pads.flat_map(|f| f.pad_nets.values().cloned()));
            nets.extend(p.pcb.tracks.values().map(|t| t.net.clone()));
            nets.extend(p.pcb.vias.values().map(|v| v.net.clone()));
            nets.extend(p.pcb.zones.values().map(|z| z.net.clone()));
            nets
        })
    }

    fn net(&mut self, v: &mut Value, at: String) -> Result<(), Fail> {
        let Some(sent) = v.as_str().map(String::from) else {
            return Ok(());
        };
        let nets = self.known_nets();
        // Nothing to compare with: a board drawn without a schematic.
        if nets.is_empty() || nets.contains(&sent) {
            return Ok(());
        }
        let same: Vec<&String> = nets
            .iter()
            .filter(|n| n.eq_ignore_ascii_case(&sent))
            .collect();
        if let [n] = same[..] {
            let used = n.clone();
            *v = json!(used);
            self.resolved
                .push(json!({"field": at, "sent": sent, "used": used}));
            return Ok(());
        }
        let near = nearest(&sent, nets.iter().map(String::as_str));
        let like = alike(&sent, nets.iter().map(String::as_str), 5);
        let hint = hint(near, &like);
        let some: Vec<&String> = nets.iter().take(LISTED).collect();
        Err(Fail(
            ErrorCode::NotFound,
            format!("not found: {at}: the design has no net \"{sent}\"{hint}; a net exists once a pin is wired or labelled with it (LabelPin)"),
            json!({"field": at, "did_you_mean": near, "nearest": like, "nets": some, "nets_total": nets.len(),
                   "next": "get_netlist {}"}),
        ))
    }

    fn net_fields(&mut self, tool: &str, args: &mut Value, path: &str) -> Result<(), Fail> {
        // Clearing a declaration may name a net that is gone.
        let clears = match tool {
            "SetNetCurrent" => args.get("amps").is_none_or_null(),
            "SetNetVoltage" => args.get("volts").is_none_or_null(),
            "SetNetPairClearance" => args.get("clearance").is_none_or_null(),
            "DeleteDiffPair" | "ClearRouting" => true,
            _ => false,
        };
        if self.nets_open || clears {
            return Ok(());
        }
        for key in ["net", "net_a", "net_b"] {
            if let Some(v) = args.get_mut(key) {
                self.net(v, format!("{path}{key}"))?;
            }
        }
        for key in ["positive", "negative"] {
            if let Some(v) = args.get_mut("rule").and_then(|r| r.get_mut(key)) {
                self.net(v, format!("{path}rule.{key}"))?;
            }
        }
        if let Some(v) = args.pointer_mut("/domain/ground") {
            self.net(v, format!("{path}domain.ground"))?;
        }
        for at in ["/nets", "/class/nets", "/domain/nets"] {
            let list = args.pointer_mut(at).and_then(Value::as_array_mut);
            for (i, v) in list.into_iter().flatten().enumerate() {
                let name = at[1..].replace('/', ".");
                self.net(v, format!("{path}{name}[{i}]"))?;
            }
        }
        Ok(())
    }

    /// Copper off the board can never be right; a part may be parked beside it.
    fn on_board(&self, tool: &str, args: &Value, path: &str) -> Result<(), Fail> {
        let (keys, margin): (&[&str], i64) = match tool {
            "AddTrack" => (&["a", "b"], 0),
            "AddTracks" => (&["points"], 0),
            "AddVia" | "AddVias" | "MoveVia" => (&["position"], 0),
            "AddZone" => (&["outline"], 20 * MM),
            "MoveFootprint" => (&["position"], 200 * MM),
            _ => return Ok(()),
        };
        let edge = self.p.pcb.board.outline_path();
        if edge.len() < 3 || self.outline_open {
            return Ok(());
        }
        let x = || edge.iter().map(|q| q.x);
        let y = || edge.iter().map(|q| q.y);
        let low = (x().min().unwrap_or(0), y().min().unwrap_or(0));
        let high = (x().max().unwrap_or(0), y().max().unwrap_or(0));
        for key in keys {
            let one = args.get(*key).cloned().unwrap_or_default();
            let points = one.as_array().cloned().unwrap_or_else(|| vec![one]);
            for q in points {
                let Ok(q) = serde_json::from_value::<Point>(q) else {
                    continue;
                };
                let inside = q.x >= low.0 - margin
                    && q.x <= high.0 + margin
                    && q.y >= low.1 - margin
                    && q.y <= high.1 + margin;
                if !inside {
                    return Err(Fail(
                        ErrorCode::InvalidArguments,
                        format!(
                            "{path}{key}: ({}, {}) nm is off the board, which spans x {} to {} and y {} to {} nm",
                            q.x, q.y, low.0, high.0, low.1, high.1
                        ),
                        json!({"field": format!("{path}{key}"),
                               "board": {"min": {"x": low.0, "y": low.1}, "max": {"x": high.0, "y": high.1}},
                               "next": "get_board {}"}),
                    ));
                }
            }
        }
        Ok(())
    }
}

trait NoneOrNull {
    fn is_none_or_null(&self) -> bool;
}

impl NoneOrNull for Option<&Value> {
    fn is_none_or_null(&self) -> bool {
        self.is_none_or(Value::is_null)
    }
}

/// The call to make after a refusal whose own code did not say.
pub(crate) fn next_call(code: ErrorCode, tool: &str, message: &str) -> String {
    let fixed = match code {
        ErrorCode::UnknownTool => "find_tools {\"query\":\"<what you want to do>\"}",
        ErrorCode::NoProject | ErrorCode::ProjectNotFound => {
            "create_project {\"dir\":\"<absolute folder>\",\"name\":\"<name>\"}, or pass project_dir"
        }
        ErrorCode::ProjectExists => "project_info with project_dir set to that folder",
        ErrorCode::ProjectMismatch => "project_info without project_id, to read which project it is",
        ErrorCode::StaleRevision | ErrorCode::MissingExpectedRevision | ErrorCode::Conflict => {
            "project_info {}"
        }
        ErrorCode::ProjectLocked | ErrorCode::AppUnreachable => "wait a few seconds and send the same call",
        ErrorCode::ApprovalRequired => "ask the person; do not look for a way round",
        ErrorCode::Precondition if message.contains("board outline") => {
            "SetBoardOutline {\"points\":[{\"x\":0,\"y\":0},{\"x\":60000000,\"y\":0},{\"x\":60000000,\"y\":40000000},{\"x\":0,\"y\":40000000}]} with your board size"
        }
        ErrorCode::Precondition if message.contains("already used") => {
            "send the call without refdes: the next free designator is assigned"
        }
        ErrorCode::Precondition | ErrorCode::NothingToDo => "design_stage {}",
        ErrorCode::NotFound => "get_design_summary {}",
        ErrorCode::InvalidArguments => return format!("describe_tool {{\"tool\":\"{tool}\"}}"),
        _ => "design_stage {}; report the error if it returns",
    };
    fixed.to_string()
}

/// Ids quoted from a long list, so that one AutoRoute does not fill the caller's context.
const IDS: usize = 40;

/// Shorten the id lists of a design response; `<key>_total` gives the full count.
pub(crate) fn shorten(v: &mut Value) {
    for key in ["affected", "created"] {
        let total = v[key].as_array().map_or(0, Vec::len);
        if total > IDS {
            if let Some(a) = v[key].as_array_mut() {
                a.truncate(IDS / 2);
            }
            v[format!("{key}_total")] = json!(total);
        }
    }
}

/// `call_tool` arguments with the inner arguments beside `tool` instead of inside `arguments`.
pub(crate) fn unwrapped_arguments(args: &Value) -> Option<Fail> {
    let m = args.as_object()?;
    let envelope = ["tool", "arguments", "project_dir", "project_id"];
    let other = ["args", "params", "parameters", "input", "name"];
    let loose: BTreeMap<&String, &Value> = m
        .iter()
        .filter(|(k, _)| !envelope.contains(&k.as_str()))
        .collect();
    let mixed = loose.keys().any(|k| other.contains(&k.as_str()));
    if loose.is_empty() || mixed || m.contains_key("arguments") || !m.contains_key("tool") {
        return None;
    }
    let names: Vec<&str> = loose.keys().map(|k| k.as_str()).collect();
    let mut f = fail(
        ErrorCode::InvalidArguments,
        format!(
            "call_tool takes the inner tool's arguments inside \"arguments\"; {} belong there",
            names.join(", ")
        ),
    );
    f.2 = json!({"next": "send the call in `try`",
                 "try": {"tool": "call_tool", "arguments": {"tool": m["tool"], "arguments": loose}}});
    Some(f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tools::handle;

    fn project() -> (std::path::PathBuf, Engine, CallContext) {
        let id = uuid::Uuid::new_v4().simple();
        let root = std::env::temp_dir().join(format!("eak-intake-{id}"));
        let mut e = Engine::create(&root.join("p.eak"), "Intake").unwrap();
        let mut ctx = CallContext::from_env();
        ctx.project = Default::default();
        ctx.agent = "weak".into();
        ctx.apply_mode = ApplyMode::Apply;
        for x in [50_800_000, 101_600_000] {
            let at = json!({"x": x, "y": 101_600_000});
            let args = json!({"component_id": "R_0603", "position": at});
            ok(&mut e, &ctx, "PlaceSymbol", args);
        }
        (root, e, ctx)
    }

    fn call(e: &mut Engine, ctx: &CallContext, tool: &str, mut args: Value) -> Value {
        if args.get("expected_revision").is_none() {
            args["expected_revision"] = json!(e.project().revision);
        }
        handle(e, ctx, "direct", tool, &args)
    }

    fn ok(e: &mut Engine, ctx: &CallContext, tool: &str, args: Value) -> Value {
        let r = call(e, ctx, tool, args);
        assert_eq!(r["ok"], true, "{r}");
        r
    }

    fn refused(e: &mut Engine, ctx: &CallContext, tool: &str, args: Value) -> (String, Value) {
        let before = e.project().revision;
        let r = call(e, ctx, tool, args);
        assert_eq!(r["ok"], false, "{r}");
        assert_eq!(e.project().revision, before);
        assert!(r["error"]["details"]["next"].is_string(), "{r}");
        let m = r["error"]["message"].as_str().unwrap().to_string();
        (m, r["error"].clone())
    }

    #[test]
    fn every_refusal_names_the_next_call_and_a_correctable_one_can_be_sent_as_it_is() {
        let (root, mut e, ctx) = project();
        let at = json!({"x": 150, "y": 100});
        let args = json!({"component": "R_0603", "position": at, "value": 10});
        let (_, err) = refused(&mut e, &ctx, "PlaceSymbol", args);
        assert_eq!(err["code"], "invalid_arguments");
        assert_eq!(
            err["details"]["problems"].as_array().unwrap().len(),
            3,
            "{err}"
        );
        let again = err["details"]["try"].clone();
        let tool = again["tool"].as_str().unwrap().to_string();
        let r = ok(&mut e, &ctx, &tool, again["arguments"].clone());
        assert_eq!(r["result"]["revision_after"], 3);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_missing_or_stale_revision_says_what_to_send() {
        let (root, mut e, ctx) = project();
        let r = handle(&mut e, &ctx, "direct", "Annotate", &json!({}));
        assert_eq!(r["error"]["code"], "missing_expected_revision", "{r}");
        assert_eq!(
            r["error"]["details"]["try"]["arguments"]["expected_revision"],
            2
        );
        let args = json!({"expected_revision": 1, "name": "Power"});
        let (m, err) = refused(&mut e, &ctx, "AddSheet", args);
        assert_eq!(
            m,
            "stale revision: you sent expected_revision 1, the project is at 2; only you changed it since; send the same call with expected_revision 2 and planned_at_revision 1: it is accepted unless something it touches changed, and the refusal then names what did"
        );
        assert_eq!(err["details"]["try"]["arguments"]["expected_revision"], 2);
        // The same command again may be a repeat after a lost answer: no ready call for it.
        let at = json!({"x": 101_600_000, "y": 101_600_000});
        let args = json!({"expected_revision": 1, "component_id": "R_0603", "position": at});
        let (m, err) = refused(&mut e, &ctx, "PlaceSymbol", args);
        assert!(m.contains("this may be a repeat"), "{m}");
        assert!(err["details"]["try"].is_null(), "{err}");
        let mut other = ctx.clone();
        other.agent = "second".into();
        let args = json!({"expected_revision": 1, "name": "Power"});
        let (m, _) = refused(&mut e, &other, "AddSheet", args);
        assert!(m.contains("others changed it since; send"), "{m}");
        let _ = std::fs::remove_dir_all(root);
    }

    /// Two agents on one board: A plans a track, B adds a via on its path, A sends the track again.
    #[test]
    fn a_refused_call_with_a_new_revision_is_still_compared_with_its_plan() {
        let (root, mut e, a) = project();
        let mut b = a.clone();
        b.agent = "second".into();
        let at = |x: i64, y: i64| json!({"x": x * MM, "y": y * MM});
        let corners = [at(0, 0), at(60, 0), at(60, 40), at(0, 40)];
        ok(&mut e, &b, "SetBoardOutline", json!({ "points": corners }));
        for (id, net) in [("R1", "SIG"), ("R2", "GND")] {
            let args = json!({"symbol_id": id, "pin": "1", "name": net});
            ok(&mut e, &b, "LabelPin", args);
        }
        let planned = e.project().revision;
        let line = |y: i64| json!({"layer": "top", "net": "SIG", "a": at(5, y), "b": at(30, y)});
        let with = |mut args: Value, expected: u64, plan: Option<u64>| {
            args["expected_revision"] = json!(expected);
            if let Some(p) = plan {
                args[PLANNED_AT] = json!(p);
            }
            args
        };
        ok(
            &mut e,
            &b,
            "AddVia",
            json!({"net": "GND", "position": at(20, 10)}),
        );
        let now = planned + 1;
        let (_, err) = refused(&mut e, &a, "AddTrack", with(line(10), planned, None));
        assert_eq!(err["code"], "stale_revision", "{err}");
        let again = err["details"]["try"]["arguments"].clone();
        assert_eq!(again[PLANNED_AT], planned);
        // As offered, with only the new revision, and with a claim to have planned it anew.
        let claims = [
            again,
            with(line(10), now, None),
            with(line(10), now, Some(now)),
        ];
        for args in claims {
            let (m, err) = refused(&mut e, &a, "AddTrack", args);
            assert_eq!(err["code"], "conflict", "{err}");
            assert!(m.contains("short between SIG and GND"), "{m}");
            let hit = &err["details"]["conflicts"][0];
            assert_eq!(hit["kind"], "via");
            assert!(hit["actor"].as_str().unwrap().contains("second"), "{hit}");
        }
        // Beside the via the older plan is fine, and the revision may be left out.
        let mut args = line(20);
        args[PLANNED_AT] = json!(planned);
        let r = handle(&mut e, &a, "direct", "AddTrack", &args);
        assert_eq!(r["ok"], true, "{r}");
        assert_eq!(r["result"][PLANNED_AT], planned);
        // Undo takes back the caller's own change, not the latest one.
        ok(
            &mut e,
            &b,
            "AddVia",
            json!({"net": "GND", "position": at(40, 10)}),
        );
        ok(&mut e, &a, "Undo", json!({}));
        assert_eq!(
            (e.project().pcb.tracks.len(), e.project().pcb.vias.len()),
            (0, 2)
        );
        let _ = std::fs::remove_dir_all(root);
    }

    /// Regression: only the caller had changed the board, so its old batch was offered again with
    /// the new revision and laid over its own newer copper.
    #[test]
    fn an_old_batch_is_compared_with_the_callers_own_newer_edit() {
        let (root, mut e, a) = project();
        let at = |x: i64, y: i64| json!({"x": x * MM, "y": y * MM});
        let corners = [at(0, 0), at(60, 0), at(60, 40), at(0, 40)];
        ok(&mut e, &a, "SetBoardOutline", json!({ "points": corners }));
        for (id, net) in [("R1", "SIG"), ("R2", "GND")] {
            let args = json!({"symbol_id": id, "pin": "1", "name": net});
            ok(&mut e, &a, "LabelPin", args);
        }
        let planned = e.project().revision;
        let batch = |to: i64, y: i64, expected: u64| {
            let track = json!({"type": "AddTrack", "layer": "top", "net": "SIG",
                               "a": at(5, y), "b": at(to, y)});
            json!({"commands": [track], "expected_revision": expected})
        };
        let via = json!({"net": "GND", "position": at(20, 10)});
        ok(&mut e, &a, "AddVia", via);
        // The call offered says what it was planned on: over the via it is refused, beside it not.
        for (y, fits) in [(10, false), (20, true)] {
            let (m, err) = refused(&mut e, &a, "Batch", batch(30, y, planned));
            assert!(m.contains("only you changed it since"), "{m}");
            let again = err["details"]["try"]["arguments"].clone();
            assert_eq!(again[PLANNED_AT], planned, "{err}");
            if fits {
                ok(&mut e, &a, "Batch", again);
            } else {
                let (_, err) = refused(&mut e, &a, "Batch", again);
                assert_eq!(err["code"], "conflict", "{err}");
                assert_eq!(err["details"]["conflicts"][0]["kind"], "via", "{err}");
            }
        }
        // After a newer batch no call is offered, and the new revision alone does not help.
        let (m, err) = refused(&mut e, &a, "Batch", batch(31, 10, planned));
        assert!(m.contains("this may be a repeat"), "{m}");
        let send = format!("{PLANNED_AT} {planned}");
        assert!(m.contains(&send), "{m}");
        assert!(err["details"]["try"].is_null(), "{err}");
        let now = e.project().revision;
        let (_, err) = refused(&mut e, &a, "Batch", batch(31, 10, now));
        assert_eq!(err["code"], "conflict", "{err}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_designator_or_pin_name_stands_for_its_id_and_the_answer_says_so() {
        let (root, mut e, ctx) = project();
        let args = json!({"symbol_id": "r1", "pin": "1", "name": "VIN"});
        let r = ok(&mut e, &ctx, "LabelPin", args);
        assert_eq!(r["result"]["resolved"][0]["sent"], "r1", "{r}");
        let args = json!({"keep": ["R1", "R7"]});
        let (m, _) = refused(&mut e, &ctx, "LayoutSchematic", args);
        assert!(m.contains("keep[1]: no symbol \"R7\""), "{m}");
        let args = json!({"only": ["R2"]});
        let r = ok(&mut e, &ctx, "LayoutSchematic", args);
        assert_eq!(r["result"]["resolved"][0]["field"], "only[0]", "{r}");
        let args = json!({"symbol_id": "R7", "pin": "1", "name": "VIN"});
        let (m, err) = refused(&mut e, &ctx, "LabelPin", args);
        assert!(m.contains("no symbol \"R7\""), "{m}");
        assert_eq!(err["code"], "not_found");
        assert_eq!(
            err["details"]["known"][0]["name"].as_str().map(str::len),
            Some(2)
        );
        let args = json!({"symbol_id": "R2", "pin": "9", "name": "VIN"});
        let (m, _) = refused(&mut e, &ctx, "LabelPin", args);
        assert!(
            m.contains("R2 has no pin 9; send a pin number. Pins: 1 ("),
            "{m}"
        );
        let args = json!({"component_id": "R_0604", "position": {"x": 0, "y": 0}});
        let (m, _) = refused(&mut e, &ctx, "PlaceSymbol", args);
        assert!(m.contains("never invent a part"), "{m}");
        for tool in ["describe_part", "get_component"] {
            let args = json!({"component_id": "LM358_SO8"});
            let (m, err) = refused(&mut e, &ctx, tool, args);
            assert!(m.contains("LM358_SOIC-8"), "{m}");
            assert_eq!(err["details"]["nearest"][0], "LM358_SOIC-8", "{err}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_net_shows_its_declared_voltage_or_one_marked_inferred() {
        let (root, mut e, ctx) = project();
        let args = json!({"symbol_id": "R1", "pin": "1", "name": "VIN"});
        ok(&mut e, &ctx, "LabelPin", args);
        let args = json!({"net": "VIN", "volts": 5.0});
        ok(&mut e, &ctx, "SetNetVoltage", args);
        let r = ok(&mut e, &ctx, "get_netlist", json!({}));
        let nets = r["result"]["nets"].as_array().unwrap();
        let net = |name: &str| nets.iter().find(|n| n["name"] == name).unwrap().clone();
        assert_eq!(net("VIN")["voltage_v"], 5.0, "{r}");
        assert!(net("VIN")["inferred_voltage"].is_null(), "{r}");
        let behind = net("N_R1_2");
        assert!(behind["voltage_v"].is_null(), "{r}");
        let bound = json!({"low_v": 0.0, "high_v": 5.0, "from": "VIN"});
        assert_eq!(behind["inferred_voltage"], bound, "{r}");
        assert!(net("N_R2_1")["inferred_voltage"].is_null(), "{r}");
        // Reading stores nothing.
        assert_eq!(e.project().constraints.net_voltages_v.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn nets_that_do_not_exist_and_copper_off_the_board_are_refused() {
        let (root, mut e, ctx) = project();
        for name in ["R1", "R2"] {
            let args = json!({"symbol_id": name, "pin": "1", "name": "VBUS"});
            ok(&mut e, &ctx, "LabelPin", args);
        }
        let (m, err) = refused(
            &mut e,
            &ctx,
            "SetNetCurrent",
            json!({"net": "NOPE", "amps": 3}),
        );
        assert!(m.contains("the design has no net \"NOPE\""), "{m}");
        assert!(err["details"]["nets"]
            .as_array()
            .unwrap()
            .contains(&json!("VBUS")));
        let r = ok(
            &mut e,
            &ctx,
            "SetNetCurrent",
            json!({"net": "vbus", "amps": 3}),
        );
        assert_eq!(r["result"]["resolved"][0]["used"], "VBUS");
        let domain = |net: &str| json!({"domain": {"name": "HOT", "nets": [net], "working_v_rms": 48.0, "ovc": 1}});
        let (m, _) = refused(&mut e, &ctx, "SetIsolationDomain", domain("NOPE"));
        assert!(m.contains("domain.nets[0]"), "{m}");
        ok(&mut e, &ctx, "SetIsolationDomain", domain("vbus"));
        let corners = [(0, 0), (60, 0), (60, 40), (0, 40)];
        let points: Vec<Value> = corners
            .map(|(x, y)| json!({"x": x * MM, "y": y * MM}))
            .into();
        ok(&mut e, &ctx, "SetBoardOutline", json!({ "points": points }));
        let args = json!({"net": "VBUS", "position": {"x": 900 * MM, "y": 0}});
        let (m, _) = refused(&mut e, &ctx, "AddVia", args);
        assert!(
            m.contains("is off the board, which spans x 0 to 60000000"),
            "{m}"
        );
        // A net the same batch draws is not an unknown net.
        let steps = json!([
            {"type": "LabelPin", "symbol_id": "R1", "pin": "2", "name": "NEW"},
            {"type": "SetNetVoltage", "net": "NEW", "volts": 5}
        ]);
        ok(&mut e, &ctx, "Batch", json!({ "commands": steps }));
        let _ = std::fs::remove_dir_all(root);
    }

    /// Regression (stress test p06): `export_manufacturing {"profile":"release"}` answered ok and
    /// made a draft.
    #[test]
    fn every_tool_refuses_a_field_it_does_not_have() {
        for spec in tool_specs() {
            let sent = json!({"nonsense_arg": 1});
            assert!(checked(&spec, &sent, Some(0)).is_err(), "{}", spec.name);
        }
        let (root, mut e, ctx) = project();
        for args in [json!({"profile": "release"}), json!({"nonsense_arg": 1})] {
            let (_, v) = refused(&mut e, &ctx, "export_manufacturing", args);
            assert_eq!(v["code"], "invalid_arguments", "{v}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_unknown_tool_and_a_flat_call_tool_say_what_was_meant() {
        let f = unknown_tool("placesymbol");
        assert_eq!(
            f.1,
            "no tool named placesymbol; did you mean PlaceSymbol?; search with find_tools"
        );
        let f = unwrapped_arguments(&json!({"tool": "Annotate", "expected_revision": 3})).unwrap();
        assert_eq!(f.2["try"]["arguments"]["arguments"]["expected_revision"], 3);
        assert!(unwrapped_arguments(&json!({"tool": "Annotate"})).is_none());
    }

    #[test]
    fn long_id_lists_are_shortened_with_their_total() {
        let ids: Vec<String> = (0..100).map(|i| i.to_string()).collect();
        let mut v = json!({"created": ids, "affected": ["a"]});
        shorten(&mut v);
        assert_eq!(v["created"].as_array().unwrap().len(), 20);
        assert_eq!(v["created_total"], 100);
        assert!(v["affected_total"].is_null());
    }
}
