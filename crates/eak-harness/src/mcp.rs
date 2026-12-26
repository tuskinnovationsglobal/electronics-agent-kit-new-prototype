//! Model Context Protocol server over stdio (JSON-RPC 2.0, one message per line). Exposes the
//! same tools as the CLI; each `tools/call` returns the harness envelope as text and as
//! `structuredContent`, with `isError` set when the envelope is not ok.

use crate::context::CallContext;
use crate::listing::{Listing, DESCRIBE};
use crate::route;
use eak_intelligence::playbook::PLAYBOOK;
use serde_json::{json, Value};
use std::io::{BufRead, Write};

const PROTOCOL: &str = "2025-06-18";

/// Handle one JSON-RPC message; `None` for notifications.
pub fn handle_message(ctx: &CallContext, listing: &mut Listing, msg: &Value) -> Option<Value> {
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let result = match method {
        "initialize" => {
            let v = msg
                .pointer("/params/protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL);
            Ok(json!({
                "protocolVersion": v,
                "capabilities": {"tools": {"listChanged": true}},
                "serverInfo": {"name": "eak-harness", "version": eak_core::version::SEMVER},
                "instructions": PLAYBOOK,
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": listing.tools()})),
        "tools/call" => {
            let name = msg
                .pointer("/params/name")
                .and_then(Value::as_str)
                .unwrap_or("");
            let args = msg
                .pointer("/params/arguments")
                .cloned()
                .unwrap_or(json!({}));
            let env = route::invoke(ctx, name, &args);
            if name == DESCRIBE && env["ok"] == json!(true) {
                listing.reveal(env["result"]["name"].as_str().unwrap_or(""));
            }
            Ok(call_result(env))
        }
        m if m.starts_with("notifications/") => return None,
        _ => Err(json!({"code": -32601, "message": format!("method not found: {method}")})),
    };
    id.as_ref()?;
    Some(match result {
        Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
        Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": e}),
    })
}

fn call_result(env: Value) -> Value {
    json!({
        "content": [{"type": "text", "text": env.to_string()}],
        "isError": env["ok"] != json!(true),
        "structuredContent": env,
    })
}

/// The tool and arguments of a call that may take minutes and changes nothing: it is answered when
/// it is done, and the calls after it do not wait for it (ADR-0124).
fn long_read(msg: &Value) -> Option<(String, Value)> {
    msg.get("id")?;
    if msg["method"] != json!("tools/call") {
        return None;
    }
    let name = msg.pointer("/params/name")?.as_str()?;
    let args = msg.pointer("/params/arguments");
    let args = args.cloned().unwrap_or(json!({}));
    let inner = match name == crate::listing::CALL {
        true => args.get("tool")?.as_str()?,
        false => name,
    };
    crate::tools::can_stop(inner).then(|| (name.to_string(), args.clone()))
}

/// One message, whole: answers come from several threads.
fn send(msg: &Value) -> std::io::Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{msg}")?;
    out.flush()
}

/// Launch registration (ADR-0053): when the launcher set `EAK_AGENT_TOOL`, register the session
/// on the WEFT bus through the same `weft_register` tool path as any call. Tried after
/// `initialize` and, while it has not succeeded (for example the project does not exist yet),
/// after every tool call. Returns whether it is still pending.
fn try_register(ctx: &CallContext, pending: &Option<Value>) -> bool {
    let Some(args) = pending else {
        return false;
    };
    let env = route::invoke(ctx, "weft_register", args);
    if env["ok"] == json!(true) {
        eprintln!(
            "eak-mcp: registered on the WEFT bus as {}",
            env["result"]["agent"]["id"].as_str().unwrap_or("?")
        );
        false
    } else {
        true
    }
}

/// Serve MCP on stdin/stdout until EOF, showing the tools of `listing`.
pub fn serve(ctx: &CallContext, mut listing: Listing) -> std::io::Result<()> {
    crate::jobs::this_process_lives_on();
    std::thread::scope(|threads| serve_in(threads, ctx, &mut listing))
}

fn serve_in<'s, 'e: 's>(
    threads: &'s std::thread::Scope<'s, 'e>,
    ctx: &'e CallContext,
    listing: &mut Listing,
) -> std::io::Result<()> {
    let stdin = std::io::stdin();
    let mut launch = crate::weft::launch_registration(|k| std::env::var(k).ok());
    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let reply = match serde_json::from_str::<Value>(&line) {
            Ok(msg) => {
                if let (None, Some((tool, args))) = (&launch, long_read(&msg)) {
                    threads.spawn(move || {
                        let result = call_result(route::invoke(ctx, &tool, &args));
                        let reply = json!({"jsonrpc": "2.0", "id": msg["id"], "result": result});
                        // A client that is gone needs no answer.
                        let _ = send(&reply);
                    });
                    continue;
                }
                let reply = handle_message(ctx, listing, &msg);
                let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                if launch.is_some()
                    && matches!(method, "initialize" | "tools/call")
                    && !try_register(ctx, &launch)
                {
                    launch = None;
                }
                reply
            }
            Err(e) => Some(
                json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}}),
            ),
        };
        if let Some(r) = reply {
            send(&r)?;
            if listing.take_changed() {
                let method = "notifications/tools/list_changed";
                send(&json!({"jsonrpc": "2.0", "method": method}))?;
            }
        }
    }
    Ok(())
}
