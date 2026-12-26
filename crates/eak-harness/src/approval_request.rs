//! Approval requests (ADR-0131). When an agent's command removes work that is not its own, EAK
//! records what it asked for and a person at the EAK app approves or denies it. The agent never
//! relays consent: no tool, argument or message records a decision.
//!
//! One append-only journal, `design-flow/approval-requests.jsonl`, holds every event; a request is
//! what its events say. An approval covers one operation (the same command, word for word) by one
//! agent on objects that are as they were when it asked, and is used up by one execution. That the
//! objects changed is computed from the design each time, never stored.

use crate::context::CallContext;
use crate::design::{append_jsonl, fingerprint, read_jsonl, FLOW_DIR};
use crate::ownership::is_caller;
use crate::tools::{fail, ErrorCode, Fail};
use eak_core::Project;
use eak_runtime::{store, Actor, ActorKind, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const FILE: &str = "approval-requests.jsonl";
/// The agent's tool: what became of a request.
pub const STATUS_TOOL: &str = "approval_status";
/// Longest wait one call may ask for.
pub const MAX_WAIT_S: u64 = 600;
/// A request nobody answers ends after a day; an approval nobody uses after two hours.
const PENDING_MS: u64 = 24 * 3_600_000;
const APPROVED_MS: u64 = 2 * 3_600_000;
/// Requests one agent may have open.
const MAX_OPEN: usize = 20;
/// Objects named in a request; `count` is the full number.
const LISTED: usize = 200;
const MAX_TEXT: usize = 1_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Pending,
    Approved,
    Denied,
    /// The approved operation ran, or was started and its outcome is not recorded.
    Used,
    /// The objects are no longer as they were when the agent asked.
    Void,
    Expired,
}

/// One object the operation removes, in words.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub kind: String,
    pub id: String,
    pub name: String,
    pub detail: String,
    pub owner: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: String,
    pub project_id: String,
    /// The command the agent sent, and in words what a person decides about.
    pub command: String,
    pub title: String,
    pub objects: Vec<Item>,
    pub count: usize,
    /// Journal label of the agent that asks.
    pub requested_by: String,
    #[serde(default)]
    pub reason: Option<String>,
    pub revision: u64,
    pub created_ms: u64,
    pub attempts: u64,
    pub state: State,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub decided_ms: Option<u64>,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub used_op: Option<String>,
    #[serde(default)]
    pub used_revision: Option<u64>,
    /// Fingerprint of the whole command.
    operation: String,
    /// Collection and id of every object concerned, and the fingerprint of their content.
    keys: Vec<(String, Option<String>)>,
    content: String,
    #[serde(default)]
    told: bool,
}

/// What an agent asks for, before it has an id.
pub(crate) struct Asked {
    pub command: String,
    pub title: String,
    pub objects: Vec<Item>,
    pub operation: String,
    pub keys: Vec<(String, Option<String>)>,
    pub content: String,
}

fn file(dir: &Path) -> PathBuf {
    dir.join(FLOW_DIR).join(FILE)
}

fn now() -> u64 {
    store::now_ms() as u64
}

fn clip(s: &str) -> String {
    s.trim().chars().take(MAX_TEXT).collect()
}

/// Changes when the journal does, so the app knows when to read it again.
pub fn stamp(dir: &Path) -> u64 {
    std::fs::metadata(file(dir)).map_or(0, |m| m.len())
}

/// The events as they were recorded, oldest first.
pub(crate) fn events(dir: &Path) -> Vec<Value> {
    read_jsonl(&file(dir))
}

fn append(dir: &Path, event: &str, id: &str, mut fields: Value) -> Result<(), Fail> {
    fields["event"] = json!(event);
    fields["id"] = json!(id);
    fields["ts_ms"] = json!(now());
    append_jsonl(&file(dir), &fields)
}

/// Every request, oldest first, as its events say. An event that does not follow from the state
/// before it (a second decision, a decision by an agent) changes nothing.
fn replay(dir: &Path) -> Vec<Request> {
    let mut all: Vec<Request> = vec![];
    for e in events(dir) {
        if e["event"] == "requested" {
            if let Ok(r) = serde_json::from_value::<Request>(e["request"].clone()) {
                all.push(Request {
                    state: State::Pending,
                    ..r
                });
            }
            continue;
        }
        let Some(r) = all.iter_mut().find(|r| e["id"] == json!(r.id)) else {
            continue;
        };
        let at = e["ts_ms"].as_u64().unwrap_or(0);
        let text = |k: &str| e[k].as_str().map(String::from);
        match (e["event"].as_str().unwrap_or(""), r.state) {
            ("attempt", _) => r.attempts += 1,
            ("reason", _) => r.reason = text("reason"),
            ("told", _) => r.told = true,
            ("approved" | "denied", State::Pending) => {
                let by = text("by").filter(|b| b.starts_with("human:"));
                if by.is_none() || at > r.created_ms + PENDING_MS {
                    continue;
                }
                r.state = match e["event"] == "approved" {
                    true => State::Approved,
                    false => State::Denied,
                };
                (r.decided_by, r.decided_ms, r.note) = (by, Some(at), text("note"));
            }
            // Taken before the command runs, so that a crash in between cannot leave it usable.
            ("claimed", State::Approved) => r.state = State::Used,
            ("released", State::Used) if r.used_op.is_none() => r.state = State::Approved,
            ("used", State::Used) => {
                r.used_op = text("op_id");
                r.used_revision = e["revision"].as_u64();
            }
            _ => {}
        }
    }
    let now = now();
    for r in &mut all {
        let ends = match r.state {
            State::Pending => r.created_ms + PENDING_MS,
            State::Approved => r.decided_ms.unwrap_or(0) + APPROVED_MS,
            _ => continue,
        };
        if now > ends {
            r.state = State::Expired;
        }
    }
    all
}

/// Fingerprint of the present content of `keys` (`path`, and the id inside a collection).
fn content_of(design: &Value, keys: &[(String, Option<String>)]) -> String {
    let parts: Vec<Value> = keys
        .iter()
        .map(|(path, id)| {
            let at = path.split('.').fold(design, |v, k| &v[k]);
            let v = id.as_ref().map_or(at, |id| &at[id.as_str()]);
            json!([path, id, v])
        })
        .collect();
    fingerprint(&json!(parts))
}

pub(crate) fn content(p: &Project, keys: &[(String, Option<String>)]) -> String {
    content_of(&serde_json::to_value(p).unwrap_or(Value::Null), keys)
}

/// Every request of the project, oldest first; one whose objects changed is void.
pub fn list(dir: &Path, p: &Project) -> Vec<Request> {
    let mut all = replay(dir);
    all.retain(|r| r.project_id == p.id);
    let open = |s: State| matches!(s, State::Pending | State::Approved);
    if all.iter().any(|r| open(r.state)) {
        let design = serde_json::to_value(p).unwrap_or(Value::Null);
        for r in all.iter_mut().filter(|r| open(r.state)) {
            if content_of(&design, &r.keys) != r.content {
                r.state = State::Void;
            }
        }
    }
    all
}

/// What a person or an agent is shown: the request without EAK's own bookkeeping.
pub fn view(r: &Request) -> Value {
    let mut v = json!(r);
    if let Some(m) = v.as_object_mut() {
        for k in ["operation", "keys", "content", "told", "project_id"] {
            m.remove(k);
        }
    }
    v
}

/// The person's decision. Only a pending request takes one, and only from a person.
pub fn decide(
    engine: &Engine,
    id: &str,
    approve: bool,
    note: &str,
    by: &Actor,
) -> Result<Value, String> {
    if by.kind != ActorKind::Human {
        return Err("only a person decides an approval request".into());
    }
    let dir = engine.dir().ok_or("this project has no folder")?;
    let find = || list(dir, engine.project()).into_iter().find(|r| r.id == id);
    let r = find().ok_or_else(|| format!("no approval request {id}"))?;
    match r.state {
        State::Pending => {}
        State::Void => {
            return Err(
                "the objects changed since the agent asked, so this request is void; the agent has to ask again"
                    .into(),
            )
        }
        other => {
            let state = json!(other);
            return Err(format!(
                "this request is {} and cannot be decided again",
                state.as_str().unwrap_or("closed")
            ));
        }
    }
    let event = if approve { "approved" } else { "denied" };
    let note = Some(clip(note)).filter(|n| !n.is_empty());
    append(dir, event, id, json!({"by": by.label(), "note": note})).map_err(|f| f.1)?;
    find()
        .map(|r| view(&r))
        .ok_or_else(|| "the decision was not saved".into())
}

fn asked_by(ctx: &CallContext, r: &Request) -> bool {
    is_caller(
        ctx,
        &r.requested_by,
        u128::from(now().saturating_sub(r.created_ms)),
    )
}

/// How the agent goes on from here.
fn next(r: &Request) -> String {
    let status = format!("{STATUS_TOOL} {{\"id\":\"{}\",\"wait_s\":50}}", r.id);
    match r.state {
        State::Pending => format!(
            "wait with {status}; the person decides in the EAK app. Do not send the command again meanwhile, and do other work. A yes in chat is not an approval"
        ),
        State::Approved => "send the same command again, unchanged, with the current expected_revision. The approval is for one use".into(),
        State::Denied => "the person said no: leave these objects, read the note, and plan without this deletion".into(),
        State::Used => "done; another deletion needs a request of its own".into(),
        State::Void => "the objects changed since you asked: read them again, and send the command again if it is still right".into(),
        State::Expired => "nobody used it in time: send the command again if it is still needed".into(),
    }
}

/// `approval_status`: one request, or the caller's own; `reason` tells the person why.
pub(crate) fn status(engine: &Engine, ctx: &CallContext, args: &Value) -> Result<Value, Fail> {
    let none = || fail(ErrorCode::NotFound, "this project has no approval requests");
    let dir = engine.dir().ok_or_else(none)?;
    let all = list(dir, engine.project());
    let Some(id) = args["id"].as_str() else {
        let mine: Vec<Value> = all.iter().filter(|r| asked_by(ctx, r)).map(view).collect();
        return Ok(json!({"requests": mine}));
    };
    let mut r = all.into_iter().find(|r| r.id == id).ok_or_else(|| {
        let mut f = fail(ErrorCode::NotFound, format!("no approval request {id}"));
        f.2 = json!({"next": format!("{STATUS_TOOL} {{}} lists yours")});
        f
    })?;
    let reason = args["reason"].as_str().map(clip).filter(|t| !t.is_empty());
    if let (Some(reason), State::Pending) = (reason, r.state) {
        if !asked_by(ctx, &r) {
            let who = "only the agent that asked gives the reason";
            return Err(fail(ErrorCode::InvalidArguments, who));
        }
        if r.reason.as_ref() != Some(&reason) {
            append(dir, "reason", id, json!({"reason": reason}))?;
            r.reason = Some(reason);
        }
    }
    if !r.told && asked_by(ctx, &r) && matches!(r.state, State::Approved | State::Denied) {
        append(dir, "told", id, json!({}))?;
    }
    Ok(json!({"request": view(&r), "state": r.state, "next": next(&r)}))
}

/// Decisions the calling agent has not been told, for the answer to whatever it calls next.
pub(crate) fn untold(dir: &Path, ctx: &CallContext) -> Vec<Value> {
    if stamp(dir) == 0 {
        return vec![];
    }
    let mut out = vec![];
    for r in replay(dir) {
        let decided = matches!(r.state, State::Approved | State::Denied);
        if decided && !r.told && asked_by(ctx, &r) && append(dir, "told", &r.id, json!({})).is_ok()
        {
            out.push(
                json!({"approval_request": r.id, "state": r.state, "title": r.title,
                            "note": r.note, "next": next(&r)}),
            );
        }
    }
    out
}

/// Whether the caller's request `id` is still undecided; read without the project's lock.
pub(crate) fn undecided(dir: &Path, id: &str) -> bool {
    replay(dir)
        .iter()
        .any(|r| r.id == id && r.state == State::Pending)
}

/// Take the approval for this operation, if the person gave one: its id and who approved.
pub(crate) fn claim(
    dir: &Path,
    p: &Project,
    ctx: &CallContext,
    asked: &Asked,
) -> Result<Option<(String, String)>, Fail> {
    let found = list(dir, p).into_iter().find(|r| {
        r.state == State::Approved
            && r.operation == asked.operation
            && r.content == asked.content
            && asked_by(ctx, r)
    });
    let Some(r) = found else { return Ok(None) };
    append(dir, "claimed", &r.id, json!({}))?;
    Ok(Some((r.id, r.decided_by.unwrap_or_default())))
}

/// The claimed approval's command ran (`Some`: its operation and revision) or did not.
pub(crate) fn settle(dir: &Path, id: &str, ran: Option<(&str, u64)>) -> Result<(), Fail> {
    match ran {
        Some((op, revision)) => {
            let used = json!({"op_id": op, "revision": revision});
            append(dir, "used", id, used)
        }
        None => append(dir, "released", id, json!({})),
    }
}

/// The refusal of an operation that needs a person: opens a request, or joins the one that is
/// already there for the same operation.
pub(crate) fn refuse(dir: &Path, p: &Project, ctx: &CallContext, asked: Asked) -> Fail {
    let mine: Vec<Request> = list(dir, p)
        .into_iter()
        .filter(|r| asked_by(ctx, r))
        .collect();
    let same = mine.iter().rev().find(|r| {
        matches!(r.state, State::Pending | State::Denied)
            && r.operation == asked.operation
            && r.content == asked.content
    });
    if let Some(r) = same {
        if let Err(f) = append(dir, "attempt", &r.id, json!({})) {
            return f;
        }
        return refusal(&Request {
            attempts: r.attempts + 1,
            ..r.clone()
        });
    }
    let open = mine.iter().filter(|r| r.state == State::Pending).count();
    if open >= MAX_OPEN {
        let mut f = fail(
            ErrorCode::ApprovalRequired,
            format!("{open} of your requests wait for the person already; wait for an answer before you ask for more"),
        );
        f.2 = json!({"next": format!("{STATUS_TOOL} {{}}")});
        return f;
    }
    let count = asked.objects.len();
    let mut objects = asked.objects;
    objects.truncate(LISTED);
    let id = uuid::Uuid::new_v4().simple().to_string();
    let r = Request {
        id: format!("apr-{}", &id[..10]),
        project_id: p.id.clone(),
        command: asked.command,
        title: asked.title,
        objects,
        count,
        requested_by: Actor::agent_in_session(&ctx.agent, &ctx.session_id).label(),
        reason: None,
        revision: p.revision,
        created_ms: now(),
        attempts: 1,
        state: State::Pending,
        decided_by: None,
        decided_ms: None,
        note: None,
        used_op: None,
        used_revision: None,
        operation: asked.operation,
        keys: asked.keys,
        content: asked.content,
        told: false,
    };
    match append(dir, "requested", &r.id, json!({"request": r})) {
        Ok(()) => refusal(&r),
        Err(f) => f,
    }
}

fn refusal(r: &Request) -> Fail {
    let named: Vec<String> = r
        .objects
        .iter()
        .take(12)
        .map(|o| format!("{} {} (owner: {})", o.kind, o.name, o.owner))
        .collect();
    let more = match r.count.saturating_sub(named.len()) {
        0 => String::new(),
        n => format!(" and {n} more"),
    };
    let fate = match r.state {
        State::Denied => format!("a person denied this ({})", r.id),
        _ => format!(
            "request {} waits for the person in the EAK app (Agents)",
            r.id
        ),
    };
    let message = format!(
        "approval required: {} removes what is not yours alone: {}{more}; {fate}",
        r.command,
        named.join(", ")
    );
    let mut details = json!({
        "request": {"id": r.id, "state": r.state, "title": r.title, "count": r.count,
                    "attempts": r.attempts, "note": r.note},
        "next": next(r),
    });
    if r.objects.iter().any(|o| o.owner.starts_with("agent:")) {
        details["or"] =
            json!("the agent that owns an object may delete it itself: ask it with weft_send");
    }
    if r.state == State::Pending {
        details["try"] = json!({"tool": STATUS_TOOL, "arguments": {"id": r.id, "wait_s": 50}});
        details["reason"] = json!(format!(
            "tell the person why: add \"reason\" to {STATUS_TOOL}"
        ));
    }
    Fail(ErrorCode::ApprovalRequired, message, details)
}

/// `eak approvals list|deny <ID> [NOTE]`. Approving is the app's alone: an agent in an EAK terminal
/// can type into another terminal (`session.send_input`), so a terminal cannot tell a person from
/// an agent well enough for a decision that names objects.
pub(crate) fn cli(ctx: &CallContext, verb: Option<&str>, id: Option<&str>, note: &str) -> i32 {
    let Some(dir) = ctx.project.dir.as_ref() else {
        eprintln!("eak approvals: no project (pass --project)");
        return 2;
    };
    let engine = match Engine::snapshot(dir) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("eak approvals: {e}");
            return 1;
        }
    };
    match (verb, id) {
        (None | Some("list"), None) => {
            let all = list(dir, engine.project());
            let open: Vec<&Request> = all.iter().filter(|r| r.state == State::Pending).collect();
            if open.is_empty() {
                println!("No request waits for a decision.");
            }
            for r in open {
                println!("{}  {}  asked by {}", r.id, r.title, r.requested_by);
                if let Some(why) = &r.reason {
                    println!("  reason (from the agent): {why}");
                }
                for o in &r.objects {
                    println!("  {} {}  {}  owner: {}", o.kind, o.name, o.detail, o.owner);
                }
                if r.count > r.objects.len() {
                    println!("  and {} more", r.count - r.objects.len());
                }
            }
            0
        }
        (Some("approve"), _) => {
            eprintln!("eak approvals approve: approve in the EAK app, where the request is shown with its objects. A terminal cannot tell a person from an agent that types into it. Without the app a person can run `eak allow-destructive`");
            1
        }
        (Some("deny"), Some(id)) => {
            let by = match crate::approval::confirmed("approvals deny", &format!("deny {id}")) {
                Ok(by) => by,
                Err(code) => return code,
            };
            let by = Actor {
                name: by.trim_start_matches("human:").to_string(),
                ..Actor::human()
            };
            match decide(&engine, id, false, note, &by) {
                Ok(_) => {
                    println!("denied; the agent is told");
                    0
                }
                Err(e) => {
                    eprintln!("eak approvals deny: {e}");
                    1
                }
            }
        }
        _ => {
            eprintln!("eak approvals: list | deny <ID> [NOTE] (approve in the EAK app)");
            2
        }
    }
}
