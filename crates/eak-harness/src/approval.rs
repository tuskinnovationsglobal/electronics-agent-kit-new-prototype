//! Who may delete (ADR-0104). A destructive command from an agent runs when it removes only what
//! that agent drew itself and nobody touched since, or while a person's permission is active. A
//! person gives it with `eak allow-destructive`, in an interactive terminal; no flag, environment
//! variable or tool grants it, because an agent can set those itself.

use crate::context::CallContext;
use crate::design::{append_jsonl, read_jsonl, FLOW_DIR};
use crate::tools::Fail;
use eak_runtime::store::{self, EntryKind, EntryState, LockState};
use eak_runtime::{command, delta, Actor, Command, CommandRequest, Engine, OperationClass};
use serde_json::json;
use std::collections::BTreeSet;
use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

/// Permissions, one JSON object per line, in the project's `design-flow` folder.
const GRANTS: &str = "destructive-grants.jsonl";
/// Calls without a session (`cli-<pid>`) count as one agent at work for this long.
const SAME_WORK_MS: u128 = 12 * 3_600_000;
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

/// The highest class `command` may run at for this caller.
pub(crate) fn class(engine: &Engine, ctx: &CallContext, command: &Command) -> OperationClass {
    let ordinary = ctx.max_class.min(OperationClass::EngineeringImpacting);
    if command.class() <= ordinary {
        return ordinary;
    }
    if granted(engine.dir(), &engine.project().id) || deletes_only_own(engine, ctx, command) {
        return OperationClass::Destructive;
    }
    ordinary
}

/// Whether the journal label `actor` is the calling agent.
fn is_caller(ctx: &CallContext, actor: &str, age_ms: u128) -> bool {
    let me = Actor::agent_in_session(&ctx.agent, &ctx.session_id).label();
    if actor == me {
        return true;
    }
    // Without a session every CLI call has a session id of its own.
    let nameless = |label: &str| {
        let (who, session) = label.rsplit_once('@')?;
        session.starts_with("cli-").then(|| who.to_string())
    };
    age_ms < SAME_WORK_MS && nameless(actor).is_some() && nameless(actor) == nameless(&me)
}

/// `command` on a copy removes only objects the caller created, unchanged by anybody else, and
/// touches no record that has no object of its own (requirements, constraints).
fn deletes_only_own(engine: &Engine, ctx: &CallContext, command: &Command) -> bool {
    let Some(dir) = engine.dir() else {
        return false;
    };
    let mut copy = engine.project().clone();
    if command::apply(&mut copy, command).is_err() {
        return false;
    }
    let changes = delta::diff(engine.project(), &copy);
    if changes.iter().any(|c| c.path[0] == "requirement_set") {
        return false;
    }
    let journal = store::read_journal(dir);
    let committed: BTreeSet<&str> = journal
        .iter()
        .filter(|e| e.state == EntryState::Committed)
        .map(|e| e.op_id.as_str())
        .collect();
    let now = store::now_ms();
    let mut own: BTreeSet<(&[String], &str)> = BTreeSet::new();
    let done = |op: &str| committed.contains(op);
    for e in &journal {
        if e.state != EntryState::Pending || !done(&e.op_id) {
            continue;
        }
        let mine = is_caller(ctx, &e.actor, now.saturating_sub(e.timestamp_ms));
        for c in &e.changes {
            let Some(key) = c.key.as_deref() else {
                continue;
            };
            let id = (c.path.as_slice(), key);
            if !mine {
                own.remove(&id);
            } else if c.before.is_none() && e.kind == EntryKind::Do {
                own.insert(id);
            }
        }
    }
    changes
        .iter()
        .filter(|c| c.after.is_none())
        .all(|c| match c.key.as_deref() {
            Some(key) => own.contains(&(c.path.as_slice(), key)),
            None => false,
        })
}

/// Ask the person at the terminal to type `phrase`. `Err` holds the process exit code.
fn confirmed(command: &str, phrase: &str) -> Result<String, i32> {
    if !std::io::stdin().is_terminal() {
        eprintln!("eak {command}: needs an interactive terminal; this is a person's decision and is not available to agents, MCP or `eak call`");
        return Err(1);
    }
    print!("Type '{phrase}' to go ahead: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    if std::io::stdin().lock().read_line(&mut line).is_err() || line.trim() != phrase {
        eprintln!("nothing changed");
        return Err(1);
    }
    let who = std::env::var("USER").or_else(|_| std::env::var("USERNAME"));
    Ok(format!(
        "human:{}",
        who.unwrap_or_else(|_| "unknown".into())
    ))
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
    let mut symbols = engine.project().schematic.symbols.values();
    let Some(symbol_id) = symbols.find(|s| s.refdes == refdes).map(|s| s.id.clone()) else {
        eprintln!("eak converter-output: there is no part {refdes}");
        return 1;
    };
    let net = Some(net.to_string()).filter(|n| n != "none");
    match &net {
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
        command: Command::SetConverterOutput { symbol_id, net },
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
    use crate::tools::handle;
    use serde_json::Value;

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
        // Somebody else edited it since: it is no longer only the agent's.
        let id = place(&mut e, &a);
        let value = json!({"symbol_id": id, "value": "22k"});
        let r = call(&mut e, &b, "SetSymbolValue", value);
        assert_eq!(r["ok"], true, "{r}");
        let r = call(&mut e, &a, "DeleteSymbol", json!({"symbol_id": id}));
        assert_eq!(r["error"]["code"], "approval_required", "{r}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn calls_without_a_session_are_one_agent() {
        let me = agent("claude", "cli-10");
        assert!(is_caller(&me, "agent:claude@cli-9", 1000));
        assert!(!is_caller(&me, "agent:codex@cli-9", 1000));
        assert!(!is_caller(&me, "agent:claude@s1", 1000));
        assert!(!is_caller(&me, "agent:claude@cli-9", SAME_WORK_MS));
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
