//! `eak agent` and the `agent_*` tools (ADR-0129): start coding agents in the desktop app's
//! terminal, message them, wait for them and read them. This is a client of the app's terminal
//! control API and of nothing else: the same token file, the same loopback port, no new listener.
//! The app owns the registry; without the app these calls say so and do nothing.

use crate::context::CallContext;
use crate::proposal::ApplyMode;
use crate::tools::{props, str_schema, ErrorCode, Fail};
use eak_terminal::api::{default_api_file, request, NOT_RUNNING};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Set in every EAK terminal session.
pub const ENV_API_FILE: &str = "EAK_TERMINAL_API_FILE";
pub const WAIT: &str = "agent_wait";
pub const READ: &str = "agent_read";
/// Largest hook event read from a tool.
const LARGEST_EVENT: u64 = 4 * 1024 * 1024;
/// Characters of a tool's message passed on.
const LONGEST_MESSAGE: usize = 8_000;

/// Name, description and schema of every `agent_*` tool.
pub(crate) fn tools() -> Vec<(&'static str, &'static str, Value)> {
    let name = || str_schema("the agent's name");
    let seconds =
        |d: &str| json!({"type": "integer", "minimum": 1, "maximum": 600, "description": d});
    let count = |d: &str| json!({"type": "integer", "minimum": 0, "description": d});
    let flag = |d: &str| json!({"type": "boolean", "description": d});
    vec![
        (
            "agent_launch",
            "Start a coding agent in the EAK app's terminal under one name. Returns when the tool runs, or fails with the reason and leaves nothing behind. The name is its identity in the terminal, the journal and WEFT. Its edits are proposals unless apply is true. dry_run shows what would start and creates nothing. Needs the desktop app; agent_list names the installed tools.",
            props(json!({
                "name": str_schema("1 to 40 of a-z, 0-9, - and _, starting with a letter, e.g. layout"),
                "tool": str_schema("tool id from agent_list, e.g. claude or codex"),
                "model": str_schema("model name the tool accepts (default: the tool's own)"),
                "brief": str_schema("its first message: the task"),
                "brief_file": str_schema("absolute path of a text file holding the brief, instead of brief"),
                "scope": str_schema("what it is for, comma separated, e.g. schematic, review; shown to other agents"),
                "cwd": str_schema("absolute working folder (default: the project folder)"),
                "apply": flag("true: its edits change the project at once. A session in propose mode cannot give this"),
                "timeout_s": json!({"type": "integer", "minimum": 5, "maximum": 300, "description": "how long to wait for the tool to start (default 60)"}),
                "dry_run": flag("check everything and create nothing")
            }), &["name", "tool"]),
        ),
        (
            "agent_list",
            "Every agent launched from EAK and every tool that can be launched. Per agent: state (starting, working, idle, needs_input, blocked, exited), state_source (process or hook are facts; guess is read off the screen and may be wrong), last message, last EAK call, session id, queued messages.",
            props(json!({"name": str_schema("only this agent")}), &[]),
        ),
        (
            "agent_send",
            "Send a message to an agent and submit it, in one call. status: delivered (confirmed_by says how EAK knows), queued (it is working; the message follows when its turn ends) or typed (not confirmed).",
            props(json!({"name": name(), "text": str_schema("the message; several lines are fine"), "now": flag("type it whatever the agent is doing; this answers an open question")}), &["name", "text"]),
        ),
        (
            READ,
            "What an agent's screen showed, as clean text without the frames it drew over, and a cursor. Pass the cursor as since to get only what is new.",
            props(json!({"name": name(), "since": count("cursor of the last read"), "lines": count("only the last lines")}), &["name"]),
        ),
        (
            WAIT,
            "Wait for an agent instead of polling. until: idle (its turn is over and nothing is queued), done (it ended) or needs_input. Returns early with met false when it needs a person.",
            props(json!({"name": name(), "until": {"type": "string", "enum": ["idle", "done", "needs_input"]}, "timeout_s": seconds("default 60")}), &["name"]),
        ),
        (
            "agent_stop",
            "End an agent and close its terminal tab.",
            props(json!({"name": name()}), &["name"]),
        ),
    ]
}

fn api_file() -> Result<PathBuf, Fail> {
    std::env::var_os(ENV_API_FILE)
        .map(PathBuf::from)
        .or_else(default_api_file)
        .ok_or_else(|| failed(format!("{NOT_RUNNING}: its data folder is not known")))
}

/// A refusal of the terminal API as a harness error with the call to make next.
fn failed(message: String) -> Fail {
    let (code, next) = if message.starts_with(NOT_RUNNING) {
        (
            ErrorCode::AppUnreachable,
            "ask the person to open the EAK desktop app: agents run in its terminal, and nothing was started",
        )
    } else if message.starts_with("unknown method") {
        (
            ErrorCode::Precondition,
            "the running EAK app is older than this command: ask the person to update and restart it",
        )
    } else if message.starts_with("no agent named") {
        (ErrorCode::NotFound, "agent_list {}")
    } else {
        (ErrorCode::Precondition, "agent_list {}")
    };
    Fail(code, message, json!({ "next": next }))
}

fn invalid(message: impl Into<String>) -> Fail {
    Fail(ErrorCode::InvalidArguments, message.into(), Value::Null)
}

fn absolute(args: &Value, key: &str) -> Result<Option<PathBuf>, Fail> {
    let Some(p) = args.get(key).and_then(Value::as_str).map(PathBuf::from) else {
        return Ok(None);
    };
    match p.is_absolute() {
        true => Ok(Some(p)),
        false => Err(invalid(format!("{key} must be an absolute path"))),
    }
}

fn brief(args: &Value) -> Result<Option<String>, Fail> {
    let text = args.get("brief").and_then(Value::as_str);
    let text = match (text, absolute(args, "brief_file")?) {
        (Some(_), Some(_)) => return Err(invalid("give brief or brief_file, not both")),
        (Some(t), None) => t.to_string(),
        (None, Some(f)) => std::fs::read_to_string(&f)
            .map_err(|e| invalid(format!("brief_file {}: {e}", f.display())))?,
        (None, None) => return Ok(None),
    };
    match text.trim() {
        "" => Err(invalid("the brief is empty")),
        t => Ok(Some(t.to_string())),
    }
}

fn milliseconds(args: &Value) -> Option<u64> {
    let s = args.get("timeout_s").and_then(Value::as_u64)?;
    Some(s.saturating_mul(1000))
}

/// Run one `agent_*` tool. `args` passed the tool's schema.
pub(crate) fn dispatch(ctx: &CallContext, tool: &str, args: &Value) -> Result<Value, Fail> {
    let file = api_file()?;
    call(&file, ctx, tool, args)
}

fn call(file: &Path, ctx: &CallContext, tool: &str, args: &Value) -> Result<Value, Fail> {
    let ask = |method: &str, params: Value| request(file, method, params).map_err(failed);
    let name = &args["name"];
    match tool {
        "agent_launch" => {
            let apply = args["apply"] == json!(true);
            if apply && ctx.apply_mode == ApplyMode::Propose {
                return Err(Fail(
                    ErrorCode::ApprovalRequired,
                    "this session makes proposals only, so the agents it starts do too".into(),
                    json!({"next": "send the same call without apply"}),
                ));
            }
            ask(
                "agent.launch",
                json!({
                    "name": name, "tool": args["tool"], "model": args["model"],
                    "brief": brief(args)?, "scope": args["scope"],
                    "project_dir": ctx.project.dir, "cwd": absolute(args, "cwd")?,
                    "apply": apply, "dry_run": args["dry_run"] == json!(true),
                    "timeout_ms": milliseconds(args),
                }),
            )
        }
        "agent_list" => {
            let mut out = ask("agent.list", json!({ "name": name }))?;
            if name.is_null() {
                out["tools"] = ask("agent.tools", json!({}))?["tools"].clone();
            }
            Ok(out)
        }
        "agent_send" => ask(
            "agent.send",
            json!({"name": name, "text": args["text"], "now": args["now"] == json!(true)}),
        ),
        READ => ask(
            "agent.read",
            json!({"name": name, "since": args["since"], "lines": args["lines"]}),
        ),
        WAIT => ask(
            "agent.wait",
            json!({"name": name, "until": args["until"], "timeout_ms": milliseconds(args)}),
        ),
        "agent_stop" => ask("agent.stop", json!({ "name": name })),
        _ => Err(Fail(
            ErrorCode::UnknownTool,
            format!("unknown agent tool {tool}"),
            Value::Null,
        )),
    }
}

const HOW: &str =
    "agent <tools|launch|list|send|read|wait|stop>; `eak --help` shows their arguments";

/// `eak agent ...` as a tool call.
pub(crate) fn parse(words: &[String]) -> Result<(String, Value), String> {
    let Some((sub, rest)) = words.split_first() else {
        return Err(HOW.into());
    };
    // Flags with a value, flags without one, and the positional arguments.
    let (valued, plain, places): (&[&str], &[&str], &[&str]) = match sub.as_str() {
        "launch" => (
            &["name", "tool", "model", "brief", "scope", "cwd", "timeout"],
            &["apply", "dry-run"],
            &["name"],
        ),
        "tools" => (&[], &[], &[]),
        "list" => (&[], &[], &["name"]),
        "send" => (&[], &["now"], &["name", "text"]),
        "read" => (&["since", "lines"], &[], &["name"]),
        "wait" => (&["until", "timeout"], &[], &["name"]),
        "stop" => (&[], &[], &["name"]),
        "describe" => return Ok(("describe_tool".into(), json!({"tool": "agent_launch"}))),
        other => return Err(format!("unknown agent command {other}: {HOW}")),
    };
    let mut args = json!({});
    let mut given: Vec<&str> = vec![];
    let mut it = rest.iter();
    while let Some(word) = it.next() {
        let Some(flag) = word.strip_prefix("--").filter(|f| !f.is_empty()) else {
            given.push(word);
            continue;
        };
        if plain.contains(&flag) {
            args[flag.replace('-', "_")] = json!(true);
        } else if valued.contains(&flag) {
            let v = it.next().ok_or_else(|| format!("--{flag} needs a value"))?;
            match flag {
                "timeout" => args["timeout_s"] = number(flag, v)?,
                "since" | "lines" => args[flag] = number(flag, v)?,
                "brief" if v == "-" => {
                    let mut t = String::new();
                    std::io::stdin()
                        .read_to_string(&mut t)
                        .map_err(|e| format!("--brief -: {e}"))?;
                    args["brief"] = json!(t);
                }
                // A file as the running app must see it: its working folder is another one.
                "brief" => args["brief_file"] = full_path(v),
                "cwd" => args["cwd"] = full_path(v),
                _ => args[flag] = json!(v),
            }
        } else {
            let all: Vec<String> = valued
                .iter()
                .chain(plain)
                .map(|f| format!("--{f}"))
                .collect();
            return Err(format!(
                "agent {sub}: unknown option --{flag}; it takes: {}",
                if all.is_empty() {
                    "none".into()
                } else {
                    all.join(" ")
                }
            ));
        }
    }
    // A message may come without quotes; every other word has its place.
    if sub == "send" && given.len() > 2 {
        args["text"] = json!(given[1..].join(" "));
        given.truncate(1);
    }
    if given.len() > places.len() {
        return Err(format!("agent {sub}: unexpected `{}`", given[places.len()]));
    }
    for (place, word) in places.iter().zip(given) {
        args[*place] = json!(word);
    }
    let tool = if sub == "tools" { "list" } else { sub.as_str() };
    Ok((format!("agent_{tool}"), args))
}

fn number(flag: &str, v: &str) -> Result<Value, String> {
    v.parse::<u64>()
        .map(|n| json!(n))
        .map_err(|_| format!("--{flag} needs a whole number, got {v}"))
}

fn full_path(p: &str) -> Value {
    json!(std::path::absolute(p).unwrap_or_else(|_| PathBuf::from(p)))
}

/// What one hook event of Claude Code says, for `agent.hook`: the event, its kind and its text.
/// Only these fields are used; a tool's input and the transcript are never passed on.
fn event(v: &Value) -> Option<Value> {
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("");
    let event = text("hook_event_name");
    if event.is_empty() {
        return None;
    }
    let (kind, message) = match event {
        "SessionStart" => (text("source"), String::new()),
        "Notification" => (text("notification_type"), text("message").to_string()),
        "PermissionRequest" => ("", format!("wants to use {}", text("tool_name"))),
        "Stop" => ("", text("last_assistant_message").to_string()),
        "StopFailure" => {
            let error = text("error");
            (error, format!("{error} {}", text("error_details")))
        }
        _ => ("", String::new()),
    };
    let message: String = message.trim().chars().take(LONGEST_MESSAGE).collect();
    Some(json!({"event": event, "kind": kind, "message": message}))
}

/// `eak agent hook`: run by the hooks EAK gives a launched tool. It reads the event on stdin and
/// tells the app. It prints nothing on stdout (some tools give that to the model) and always
/// succeeds, because a failing hook would get in the agent's way; why it failed goes to stderr.
pub(crate) fn hook() {
    let mut text = String::new();
    let read = std::io::stdin()
        .take(LARGEST_EVENT)
        .read_to_string(&mut text);
    let session = std::env::var(crate::context::ENV_SESSION_ID)
        .ok()
        .and_then(|s| s.parse::<u64>().ok());
    let file = std::env::var_os(ENV_API_FILE).map(PathBuf::from);
    let (Ok(_), Some(id), Some(file)) = (read, session, file) else {
        eprintln!("eak agent hook: not in a session of the EAK app");
        return;
    };
    // PowerShell may put a byte order mark before what it pipes.
    let said = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')).ok();
    let Some(mut params) = said.as_ref().and_then(event) else {
        eprintln!("eak agent hook: no event on stdin");
        return;
    };
    params["id"] = json!(id);
    if let Err(e) = request(&file, "agent.hook", params) {
        eprintln!("eak agent hook: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn the_command_line_becomes_a_tool_call() {
        let (tool, args) = parse(&words(
            "launch --name layout --tool claude --model opus --dry-run",
        ))
        .unwrap();
        assert_eq!(tool, "agent_launch");
        let want = json!({"name": "layout", "tool": "claude", "model": "opus", "dry_run": true});
        assert_eq!(args, want);
        let (tool, args) = parse(&words("send layout place the input part")).unwrap();
        assert_eq!(tool, "agent_send");
        assert_eq!(
            args,
            json!({"name": "layout", "text": "place the input part"})
        );
        let (tool, args) = parse(&words("wait layout --until idle --timeout 90")).unwrap();
        assert_eq!(tool, WAIT);
        assert_eq!(
            args,
            json!({"name": "layout", "until": "idle", "timeout_s": 90})
        );
        assert_eq!(parse(&words("tools")).unwrap().0, "agent_list");
    }

    #[test]
    fn a_wrong_command_line_says_what_is_valid() {
        let e = parse(&words("launch --nme x")).unwrap_err();
        assert!(e.contains("--name") && e.contains("--dry-run"), "{e}");
        assert!(parse(&words("wait a --timeout soon"))
            .unwrap_err()
            .contains("whole number"));
        assert!(parse(&words("stop a b")).unwrap_err().contains("`b`"));
        assert!(parse(&words("start a")).unwrap_err().contains("launch"));
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn a_hook_event_keeps_its_text_and_drops_the_tool_input() {
        let v = json!({"hook_event_name": "PermissionRequest", "tool_name": "Bash",
            "tool_input": {"command": "secret"}, "transcript_path": "/home/x/t.jsonl"});
        let e = event(&v).unwrap();
        assert_eq!(e["message"], "wants to use Bash");
        assert!(!e.to_string().contains("secret") && !e.to_string().contains("jsonl"));
        let v = json!({"hook_event_name": "Stop", "last_assistant_message": "done"});
        assert_eq!(event(&v).unwrap()["message"], "done");
        let v = json!({"hook_event_name": "Notification", "notification_type": "idle_prompt", "message": "m"});
        assert_eq!(event(&v).unwrap()["kind"], "idle_prompt");
        assert!(event(&json!({"other": 1})).is_none());
    }

    #[test]
    fn without_the_app_the_answer_says_so() {
        let nowhere = std::env::temp_dir().join("eak-no-app-here/terminal-api.json");
        let ctx = CallContext::from_env();
        let Fail(code, message, details) = call(&nowhere, &ctx, "agent_list", &json!({}))
            .err()
            .unwrap();
        assert_eq!(code, ErrorCode::AppUnreachable);
        assert!(message.starts_with(NOT_RUNNING), "{message}");
        assert!(details["next"].as_str().unwrap().contains("desktop app"));
    }

    #[test]
    fn a_propose_session_cannot_start_one_that_applies() {
        let mut ctx = CallContext::from_env();
        ctx.apply_mode = ApplyMode::Propose;
        let args = json!({"name": "a", "tool": "claude", "apply": true});
        let r = call(Path::new("/nowhere"), &ctx, "agent_launch", &args);
        assert_eq!(r.err().unwrap().0, ErrorCode::ApprovalRequired);
    }
}
