//! Route a tool call to the right engine: the running app's engine (through its endpoint) when
//! the app has the project open, otherwise a direct engine opened under the project's exclusive
//! lock for the duration of the call. Two engines never write the same project.

use crate::approval_request;
use crate::context::CallContext;
use crate::endpoint::{self, ClientError};
use crate::tools::{self, envelope_error, Category, ErrorCode, Queued};
use eak_runtime::store::{self, EntryState, LockState};
use eak_runtime::Engine;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// How long a direct call waits for another harness process holding the project lock.
const LOCK_WAIT: Duration = Duration::from_secs(5);

/// How often a waiting call looks whether the WEFT journal has grown.
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// Invoke one tool with an explicit context. Always returns the JSON envelope. A WEFT call with
/// `wait_s` waits here, between calls: neither the project lock nor the app's engine is held.
pub fn invoke(base: &CallContext, tool: &str, args: &Value) -> Value {
    if tool == approval_request::STATUS_TOOL {
        wait_for_a_person(base, args);
    }
    let longest = crate::weft::wants_to_wait(tool, args);
    let (Some(longest), Some(dir)) = (longest, base.with_args(args).project.dir) else {
        return invoke_now(base, tool, args);
    };
    let start = Instant::now();
    loop {
        // Measured before the call: what is written during it ends the next wait at once.
        let seen = crate::weft::journal_bytes(&dir);
        let mut out = invoke_now(base, tool, args);
        if out["ok"] != json!(true) {
            return out;
        }
        let over = crate::weft::wait_is_over(&out);
        while !over && start.elapsed() < longest && crate::weft::journal_bytes(&dir) == seen {
            std::thread::sleep(LOOK_EVERY);
        }
        if over || start.elapsed() >= longest {
            out["result"]["waited_s"] = json!(start.elapsed().as_secs());
            return out;
        }
    }
}

/// `approval_status` with `wait_s`: wait here, in the caller's own process, so that neither the
/// project's lock nor the app's engine is held meanwhile.
fn wait_for_a_person(base: &CallContext, args: &Value) {
    let ctx = base.with_args(args);
    let (Some(dir), Some(id), Some(wait)) = (
        ctx.project.dir.as_ref(),
        args["id"].as_str(),
        args["wait_s"].as_u64().filter(|s| *s > 0),
    ) else {
        return;
    };
    // The reason has to reach the person before the wait, not after it.
    if args["reason"].is_string() {
        let mut first = args.clone();
        first["wait_s"] = json!(0);
        invoke_now(base, approval_request::STATUS_TOOL, &first);
    }
    let end = Instant::now() + Duration::from_secs(wait.min(approval_request::MAX_WAIT_S));
    while Instant::now() < end && approval_request::undecided(dir, id) {
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn invoke_now(base: &CallContext, tool: &str, args: &Value) -> Value {
    if tool == crate::listing::CALL {
        // The inner call is routed, gated, waited for and logged under its own name.
        return match unwrap_call(args) {
            Ok((inner, inner_args)) => invoke(base, &inner, &inner_args),
            Err(e) => envelope_error(tool, base, e.0, &e.1, e.2),
        };
    }
    let ctx = base.with_args(args);
    let Some(spec) = tools::find_spec(tool) else {
        let e = crate::intake::unknown_tool(tool);
        return envelope_error(tool, &ctx, e.0, &e.1, e.2);
    };
    match spec.category {
        Category::Discovery => {
            let checked = crate::intake::checked(&spec, args, None);
            return match checked.and_then(|args| tools::discovery(tool, &args)) {
                Ok(result) => {
                    json!({"ok": true, "tool": tool, "category": spec.category, "result": result})
                }
                Err(e) => envelope_error(tool, &ctx, e.0, &e.1, e.2),
            };
        }
        Category::Project => {
            return match crate::intake::checked(&spec, args, None) {
                Ok(args) => create_project(&ctx, &args),
                Err(e) => envelope_error(tool, &ctx, e.0, &e.1, e.2),
            }
        }
        Category::Agent => {
            let checked = crate::intake::checked(&spec, args, None);
            return match checked.and_then(|args| crate::agents::dispatch(&ctx, tool, &args)) {
                Ok(result) => {
                    json!({"ok": true, "tool": tool, "category": spec.category, "route": "app",
                        "session": {"id": ctx.session_id, "agent": ctx.agent}, "result": result})
                }
                Err(e) => envelope_error(tool, &ctx, e.0, &e.1, e.2),
            };
        }
        _ => {}
    }
    let Some(dir) = ctx.project.dir.clone() else {
        return envelope_error(tool, &ctx, ErrorCode::NoProject, "no project: pass project_dir (or --project), or run inside an EAK terminal session that exports EAK_PROJECT_DIR", Value::Null);
    };
    if !dir.is_absolute() {
        return envelope_error(
            tool,
            &ctx,
            ErrorCode::InvalidArguments,
            "project_dir must be an absolute path",
            Value::Null,
        );
    }
    if !dir.join(store::PROJECT_FILE).exists() {
        return envelope_error(
            tool,
            &ctx,
            ErrorCode::ProjectNotFound,
            &format!("{} holds no EAK project", dir.display()),
            Value::Null,
        );
    }
    if let Some(wait) = args.get("wait_s").filter(|v| !v.is_null()) {
        if tools::can_be_job(tool) {
            let Some(wait) = wait.as_u64().filter(|s| *s <= crate::jobs::MAX_WAIT) else {
                let why = format!("wait_s must be 0 to {} seconds", crate::jobs::MAX_WAIT);
                let code = ErrorCode::InvalidArguments;
                return envelope_error(tool, &ctx, code, &why, Value::Null);
            };
            let mut args = args.clone();
            if let Some(m) = args.as_object_mut() {
                m.remove("wait_s");
            }
            return crate::jobs::start(&ctx, tool, &args, wait);
        }
    }
    // 1. The app has this project open: go through its engine.
    if let Some(rec) = endpoint::read_record(&dir) {
        match endpoint::call(&rec.endpoint, &rec.token_file, tool, args, &ctx) {
            Ok(v) => return v,
            Err(ClientError::Unreachable(_)) => {} // stale record: the app is gone, fall through
            Err(e) => {
                return envelope_error(
                    tool,
                    &ctx,
                    ErrorCode::AppUnreachable,
                    &format!(
                        "the EAK app has this project open but its harness endpoint failed: {e:?}"
                    ),
                    json!({"endpoint": rec.endpoint}),
                );
            }
        }
    }
    // 2. Reads, checks, analysis and dry runs work on the last saved revision without the lock: they
    // wait for nobody and keep nobody out (ADR-0104, ADR-0124).
    if tools::lock_free(&spec, args) {
        return match Engine::snapshot(&dir) {
            Ok(mut engine) => {
                let mut v = tools::handle(&mut engine, &ctx, "direct", tool, args);
                if matches!(store::inspect_lock(&dir), LockState::OpenElsewhere { .. }) {
                    v["busy"] = json!("another EAK process is working on this project; this is the last saved revision, and edits wait until that process ends");
                }
                v
            }
            Err(e) => envelope_error(tool, &ctx, ErrorCode::Storage, &e, Value::Null),
        };
    }
    // 3. Direct engine under the project lock.
    let start = Instant::now();
    let mut queued = Queued {
        depth: Some(0),
        ..Default::default()
    };
    loop {
        // A lock whose holder is provably gone is taken over (ADR-0104); every other lock holds.
        let abandoned = matches!(store::inspect_lock(&dir), LockState::Interrupted { .. });
        match Engine::open(&dir, abandoned) {
            Ok(mut engine) => {
                let note = abandoned.then(|| recovered(&engine));
                if queued.blocked_by.is_some() {
                    queued.waited = start.elapsed();
                }
                engine.describe_work(&format!("{tool} by {}", ctx.agent));
                let mut v = tools::handle_queued(&mut engine, &ctx, "direct", tool, args, &queued);
                if let Some(note) = note {
                    v["recovered"] = note;
                }
                return v;
            }
            Err(e) if e.contains("locked") => {
                if queued.blocked_by.is_none() {
                    let holder = store::lock_work(&dir);
                    queued.blocked_by = holder.or(Some("another EAK process".into()));
                    queued.depth = None;
                }
                if start.elapsed() > LOCK_WAIT {
                    return envelope_error(
                        tool,
                        &ctx,
                        ErrorCode::ProjectLocked,
                        &e,
                        json!({"blocked_by": queued.blocked_by, "queued_ms": start.elapsed().as_millis() as u64, "next": "another EAK process is working on this project, probably a long call (AutoRoute): wait, then call design_stage {}. If nothing is running, a person runs `eak recover` in a terminal"}),
                    );
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => return envelope_error(tool, &ctx, ErrorCode::Storage, &e, Value::Null),
        }
    }
}

/// What an abandoned lock meant for the caller.
fn recovered(engine: &Engine) -> Value {
    let edits = &engine.recovery.reconciled;
    let saved = edits.iter().any(|(_, s)| *s == EntryState::Committed);
    json!({
        "message": match saved {
            true => "the previous EAK process ended without closing the project. Its last edit was saved; read the design before you repeat it",
            false => "the previous EAK process ended without closing the project. The call it was running saved nothing: send it again if you still need it",
        },
        "interrupted_edits": edits,
        "blocked": engine.blocked_reason(),
    })
}

/// The tool and arguments inside a `call_tool` call, checked like any other call.
fn unwrap_call(args: &Value) -> Result<(String, Value), tools::Fail> {
    if let Some(e) = crate::intake::unwrapped_arguments(args) {
        return Err(e);
    }
    let checked = match tools::find_spec(crate::listing::CALL) {
        Some(spec) => crate::intake::checked(&spec, args, None)?,
        None => args.clone(),
    };
    crate::listing::unwrap_call(&checked).map_err(|e| tools::fail(ErrorCode::InvalidArguments, e))
}

fn create_project(ctx: &CallContext, args: &Value) -> Value {
    let (Some(dir), Some(name)) = (
        args.get("dir").and_then(Value::as_str),
        args.get("name").and_then(Value::as_str),
    ) else {
        return envelope_error(
            "create_project",
            ctx,
            ErrorCode::InvalidArguments,
            "dir and name are required",
            Value::Null,
        );
    };
    let dir = std::path::PathBuf::from(dir);
    if !dir.is_absolute() || name.trim().is_empty() {
        return envelope_error(
            "create_project",
            ctx,
            ErrorCode::InvalidArguments,
            "dir must be absolute and name non-empty",
            Value::Null,
        );
    }
    match Engine::create(&dir, name.trim()) {
        Ok(engine) => {
            if let Err(e) = crate::agent_files::ensure(&dir) {
                eprintln!("eak: {e}");
            }
            let mut v = json!({"ok": true, "tool": "create_project", "category": "project", "route": "direct",
                "session": {"id": ctx.session_id, "agent": ctx.agent}});
            let p = engine.project();
            v["project"] =
                json!({"id": p.id, "name": p.name, "dir": engine.dir(), "revision": p.revision});
            v["result"] = v["project"].clone();
            v
        }
        Err(e) => {
            let code = if e.contains("already contains") {
                ErrorCode::ProjectExists
            } else {
                ErrorCode::Storage
            };
            envelope_error("create_project", ctx, code, &e, Value::Null)
        }
    }
}
