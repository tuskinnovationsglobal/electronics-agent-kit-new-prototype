//! Claude Code. Commands confirmed with `claude --help` of Claude Code 2.1:
//! - `claude --version` → `2.1.332 (Claude Code)`;
//! - `claude auth status --json` → `{"loggedIn": true, "authMethod": "claude.ai", ...}` (EAK reads
//!   only `loggedIn` and `authMethod`; account fields are never read into EAK);
//! - `claude auth login` → the tool's own sign-in;
//! - `claude mcp add -s local <name> -- <command> [args...]`, `claude mcp get <name>`,
//!   `claude mcp remove <name> -s local`; local scope is keyed to the folder the command runs in
//!   and kept in the user's Claude config, so nothing is written into the project folder;
//! - `claude --append-system-prompt <prompt>` adds to the default system prompt, in both surfaces;
//! - headless: `claude -p <prompt> --output-format stream-json --verbose`, one JSON event per line;
//! - chat (ADR-0075, `claude --help` of 2.1.358 and code.claude.com/docs/en/headless): `claude -p`
//!   with the message on stdin, `--include-partial-messages` for text as it is written,
//!   `--resume <session id>` for the next turn, `--tools` and `--permission-mode dontAsk` to keep
//!   the shell and file writes off. The init event lists the MCP servers and their status;
//! - hooks (ADR-0129, code.claude.com/docs/en/hooks and cli-reference): `--settings <file>` adds
//!   settings for one session and its hooks merge with the person's own; with `args` a hook
//!   program is started directly, without a shell. `Interrupt` is left out on purpose: versions
//!   before 2.1.335 greet an event they do not know with a warning dialog.

use super::{check_prompt, line_value};
use crate::chat::{
    content_text, preview, tool_name, ChatEvent, ChatOptions, ChatParser, ToolsState,
};
use crate::playbook::BRIEF;
use crate::probe::{self, Output, CHANGE_TIMEOUT, PROBE_TIMEOUT};
use crate::{
    clip, identity_env, server_command, AgentEvent, AgentTool, Auth, Parser, Registration, Surface,
    MCP_SERVER_NAME,
};
use serde_json::{json, Value};
use std::path::Path;

pub struct Claude;

/// The events that say what the session is doing.
const HOOK_EVENTS: [&str; 8] = [
    "SessionStart",
    "UserPromptSubmit",
    "PostToolUse",
    "PostToolUseFailure",
    "PermissionRequest",
    "Notification",
    "Stop",
    "StopFailure",
];
/// Seconds a hook may take before Claude Code goes on without it.
const HOOK_TIMEOUT: u32 = 10;

impl AgentTool for Claude {
    fn id(&self) -> &'static str {
        "claude"
    }
    fn label(&self) -> &'static str {
        "Claude Code"
    }
    fn agent_name(&self) -> &'static str {
        "claude-code"
    }
    fn program(&self) -> &'static str {
        "claude"
    }
    fn model_args(&self, model: &str) -> Result<Vec<String>, String> {
        Ok(vec!["--model".into(), model.into()])
    }
    fn hook_settings(&self, cli: &Path) -> Option<Value> {
        let run = json!([{"hooks": [{
            "type": "command", "command": cli.display().to_string(),
            "args": ["agent", "hook"], "timeout": HOOK_TIMEOUT,
        }]}]);
        let events = HOOK_EVENTS.iter().map(|e| (e.to_string(), run.clone()));
        Some(json!({"hooks": events.collect::<serde_json::Map<_, _>>()}))
    }
    fn install_url(&self) -> &'static str {
        "https://code.claude.com/docs/en/setup"
    }

    /// Claude Code prefers these over its own sign-in when it runs without a terminal.
    fn key_variables(&self) -> &'static [&'static str] {
        &[
            "ANTHROPIC_API_KEY",
            "ANTHROPIC_AUTH_TOKEN",
            "CLAUDE_CODE_USE_BEDROCK",
            "CLAUDE_CODE_USE_VERTEX",
        ]
    }

    /// https://code.claude.com/docs/en/setup
    fn install_command(&self) -> Option<&'static str> {
        Some(if cfg!(windows) {
            "irm https://claude.ai/install.ps1 | iex"
        } else {
            "curl -fsSL https://claude.ai/install.sh | bash"
        })
    }
    fn sign_in_note(&self) -> Option<&'static str> {
        Some("Works with a paid Claude plan or a Claude Console account.")
    }
    fn reports_sign_in(&self) -> bool {
        true
    }

    fn auth(&self, bin: &Path, without: &[&str]) -> Auth {
        match probe::run_without(
            bin,
            &["auth", "status", "--json"],
            None,
            PROBE_TIMEOUT,
            without,
        ) {
            Ok(o) => parse_auth(&o),
            Err(e) => Auth {
                signed_in: None,
                detail: Some(e),
            },
        }
    }

    fn connect_scope(&self) -> Option<&'static str> {
        Some("Claude Code local scope: this project folder, private to you")
    }

    fn registration(&self, bin: &Path, project: &Path) -> Registration {
        match probe::run(
            bin,
            &["mcp", "get", MCP_SERVER_NAME],
            Some(project),
            PROBE_TIMEOUT,
        ) {
            Ok(o) => parse_registration(&o, project),
            Err(e) => Registration {
                server: None,
                connected: None,
                detail: Some(e),
            },
        }
    }

    fn connect(&self, bin: &Path, project: &Path, server: &Path) -> Result<(), String> {
        // Replace an earlier local registration so it always points at this app's server.
        let _ = probe::run(
            bin,
            &["mcp", "remove", MCP_SERVER_NAME, "-s", "local"],
            Some(project),
            CHANGE_TIMEOUT,
        );
        // `-e` takes several values, so it goes after the name and ends at `--` (claude mcp add --help).
        let mut args: Vec<String> = ["mcp", "add", MCP_SERVER_NAME, "-s", "local"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        for kv in identity_env(self) {
            args.push("-e".into());
            args.push(kv);
        }
        args.push("--".into());
        args.extend(server_command(server, project, self.agent_name()));
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let o = probe::run(bin, &a, Some(project), CHANGE_TIMEOUT)?;
        if o.ok() {
            Ok(())
        } else {
            Err(format!("claude mcp add failed: {}", o.message()))
        }
    }

    fn disconnect(&self, bin: &Path, project: &Path) -> Result<(), String> {
        let o = probe::run(
            bin,
            &["mcp", "remove", MCP_SERVER_NAME, "-s", "local"],
            Some(project),
            CHANGE_TIMEOUT,
        )?;
        if o.ok() {
            Ok(())
        } else {
            Err(format!("claude mcp remove failed: {}", o.message()))
        }
    }

    fn login_args(&self) -> Option<Vec<String>> {
        Some(vec!["auth".into(), "login".into()])
    }

    fn surfaces(&self) -> Vec<Surface> {
        vec![Surface::Terminal, Surface::Headless]
    }

    fn launch_args(&self, surface: Surface, prompt: Option<&str>) -> Result<Vec<String>, String> {
        if let Some(p) = prompt {
            check_prompt(p)?;
        }
        match surface {
            Surface::Terminal => {
                let mut args = vec!["--append-system-prompt".to_string(), BRIEF.into()];
                args.extend(prompt.map(String::from));
                Ok(args)
            }
            Surface::Headless => {
                let p = prompt.ok_or("a headless session needs a first message")?;
                // EAK's own MCP tools are allowed without a prompt (nobody can answer one in a
                // headless run); the harness still bounds them (standing approval, no
                // destructive change, every design change through `Engine::execute`).
                Ok(vec![
                    "--allowedTools".into(),
                    format!("mcp__{MCP_SERVER_NAME}"),
                    "--output-format".into(),
                    "stream-json".into(),
                    "--verbose".into(),
                    "--append-system-prompt".into(),
                    BRIEF.into(),
                    "-p".into(),
                    p.to_string(),
                ])
            }
        }
    }

    fn progress_parser(&self) -> Option<Parser> {
        Some(parse_stream_json)
    }

    /// Built-in tools are limited to reading files, so the shell and file writes are off; EAK's
    /// tools are allowed; anything else that would ask for permission is refused (`dontAsk`),
    /// because nobody can answer a question in this mode.
    fn chat_args(&self, o: &ChatOptions) -> Option<Vec<String>> {
        let allowed = format!("mcp__{MCP_SERVER_NAME}");
        let mut a = vec!["--print", "--output-format", "stream-json", "--verbose"];
        if o.no_tools {
            // No built-in tool and no MCP server: it can only answer from the message.
            a.extend(["--tools", "", "--strict-mcp-config"]);
        } else {
            a.extend(["--tools", "Read,Glob,Grep,ToolSearch"]);
            a.extend(["--allowedTools", &allowed]);
            a.extend(["--append-system-prompt", BRIEF]);
        }
        a.extend(["--permission-mode", "dontAsk"]);
        if o.partial {
            a.push("--include-partial-messages");
        }
        if let Some(m) = o.model {
            a.extend(["--model", m]);
        }
        if let Some(r) = o.resume {
            a.extend(["--resume", r]);
        }
        Some(a.into_iter().map(String::from).collect())
    }
    fn chat_parser(&self) -> Option<ChatParser> {
        Some(parse_chat)
    }
    fn chat_models(&self) -> &'static [&'static str] {
        &["fable", "opus", "sonnet", "haiku"]
    }
}

/// One line of `claude -p --output-format stream-json --verbose --include-partial-messages`.
pub fn parse_chat(line: &str) -> Vec<ChatEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
        return vec![];
    };
    // A sub-agent's own messages belong to the tool call that started it.
    if v.get("parent_tool_use_id").is_some_and(|p| !p.is_null()) {
        return vec![];
    }
    let mut out = chat_events(&v);
    if sign_in_refused(&v) {
        out.push(ChatEvent::AuthFailed);
    }
    out
}

fn chat_events(v: &Value) -> Vec<ChatEvent> {
    let s = |p: &str| v.pointer(p).and_then(Value::as_str);
    let blocks = || {
        v.pointer("/message/content")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    match s("/type") {
        Some("system") if s("/subtype") == Some("init") => {
            let mut out = Vec::new();
            if let Some(id) = s("/session_id") {
                out.push(ChatEvent::Session { id: id.into() });
            }
            out.push(ChatEvent::Tools(eak_server(v)));
            out
        }
        Some("stream_event") => {
            let text = |p: &str| s(p).unwrap_or_default().to_string();
            match s("/event/delta/type") {
                Some("text_delta") => vec![ChatEvent::TextDelta(text("/event/delta/text"))],
                Some("thinking_delta") => {
                    vec![ChatEvent::ThinkingDelta(text("/event/delta/thinking"))]
                }
                _ => vec![],
            }
        }
        Some("assistant") => blocks()
            .iter()
            .filter_map(|b| {
                let f = |k: &str| b.get(k).and_then(Value::as_str);
                match f("type")? {
                    "text" => Some(ChatEvent::Text(f("text")?.into())),
                    "tool_use" => Some(ChatEvent::ToolStarted {
                        id: f("id")?.into(),
                        name: tool_name(f("name")?),
                        input: preview(b.get("input")),
                    }),
                    _ => None,
                }
            })
            .collect(),
        Some("user") => blocks()
            .iter()
            .filter(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            .filter_map(|b| {
                Some(ChatEvent::ToolFinished {
                    id: b.get("tool_use_id")?.as_str()?.into(),
                    is_error: b.get("is_error").and_then(Value::as_bool).unwrap_or(false),
                    summary: content_text(b.get("content")),
                })
            })
            .collect(),
        Some("result") => {
            let failed = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            let subtype = s("/subtype").unwrap_or("");
            let text = s("/result")
                .or_else(|| s("/errors/0"))
                .unwrap_or(subtype)
                .to_string();
            vec![ChatEvent::Finished {
                ok: !failed && subtype == "success",
                text,
            }]
        }
        _ => vec![],
    }
}

/// The typed fields that say the key or sign-in was refused, on an answer or on the result.
fn sign_in_refused(v: &Value) -> bool {
    v.get("error").and_then(Value::as_str) == Some("authentication_failed")
        || v.get("api_error_status").and_then(Value::as_i64) == Some(401)
}

/// EAK's entry in the `mcp_servers` list of the init event.
fn eak_server(init: &Value) -> ToolsState {
    let status = init
        .get("mcp_servers")
        .and_then(Value::as_array)
        .and_then(|a| {
            a.iter()
                .find(|s| s.get("name").and_then(Value::as_str) == Some(MCP_SERVER_NAME))
        })
        .map(|s| s.get("status").and_then(Value::as_str).unwrap_or("unknown"));
    match status {
        Some("connected") => ToolsState::Connected,
        Some("pending") => ToolsState::Pending,
        Some(other) => ToolsState::Missing(format!("its connection is \"{other}\"")),
        None => ToolsState::Missing("they are not registered for this folder".into()),
    }
}

/// `claude auth status --json`. Only `loggedIn` and `authMethod` are read.
pub fn parse_auth(o: &Output) -> Auth {
    let v: Option<Value> = serde_json::from_str(o.stdout.trim()).ok();
    let logged_in = v
        .as_ref()
        .and_then(|v| v.get("loggedIn"))
        .and_then(Value::as_bool);
    match logged_in {
        Some(true) => Auth {
            signed_in: Some(true),
            detail: v
                .as_ref()
                .and_then(|v| v.get("authMethod"))
                .and_then(Value::as_str)
                .map(method_label),
        },
        Some(false) => Auth {
            signed_in: Some(false),
            detail: Some("not signed in: use Sign in (claude auth login)".into()),
        },
        None => Auth {
            signed_in: None,
            detail: Some(format!(
                "`claude auth status` gave no answer EAK can read: {}",
                clip(&o.message(), 160)
            )),
        },
    }
}

fn method_label(m: &str) -> String {
    let plain = m.len() <= 32
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c));
    match m {
        "claude.ai" => "signed in with a claude.ai account".into(),
        "api_key" | "apiKey" | "console" => "signed in with an Anthropic API key".into(),
        other if plain => format!("signed in ({other})"),
        _ => "signed in".into(),
    }
}

/// `claude mcp get eak`, run in the project folder.
pub fn parse_registration(o: &Output, project: &Path) -> Registration {
    if !o.ok() {
        let text = format!("{}{}", o.stdout, o.stderr);
        return if text.contains("No MCP server named") {
            Registration {
                server: None,
                connected: Some(false),
                detail: Some("EAK is not registered with Claude Code for this project".into()),
            }
        } else {
            Registration {
                server: None,
                connected: None,
                detail: Some(format!(
                    "`claude mcp get` failed: {}",
                    clip(&o.message(), 160)
                )),
            }
        };
    }
    let scope = line_value(&o.stdout, "Scope:").unwrap_or("scope not shown");
    let args = line_value(&o.stdout, "Args:").unwrap_or_default();
    if args.contains(&project.display().to_string()) {
        Registration {
            server: line_value(&o.stdout, "Command:").map(String::from),
            connected: Some(true),
            detail: Some(format!("registered: {scope}")),
        }
    } else {
        Registration {
            server: None,
            connected: Some(false),
            detail: Some(format!(
                "an `{MCP_SERVER_NAME}` server is registered ({scope}) but not for this project folder; Connect adds one for this project"
            )),
        }
    }
}

/// One line of `--output-format stream-json`.
pub fn parse_stream_json(line: &str) -> Option<AgentEvent> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    match v.get("type")?.as_str()? {
        "system" => Some(AgentEvent::Started {
            detail: v
                .get("model")
                .and_then(Value::as_str)
                .map(|m| format!("session started (model {m})"))
                .unwrap_or_else(|| "session started".into()),
        }),
        "assistant" => {
            let content = v.pointer("/message/content")?.as_array()?;
            if let Some(tool) = content
                .iter()
                .find(|c| c.get("type").and_then(Value::as_str) == Some("tool_use"))
            {
                return Some(AgentEvent::ToolCall {
                    name: tool.get("name")?.as_str()?.to_string(),
                });
            }
            let text = content
                .iter()
                .filter(|c| c.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|c| c.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" ");
            if text.trim().is_empty() {
                None
            } else {
                Some(AgentEvent::Message {
                    text: clip(&text, 300),
                })
            }
        }
        "result" => {
            let is_error = v.get("is_error").and_then(Value::as_bool).unwrap_or(false);
            let subtype = v.get("subtype").and_then(Value::as_str).unwrap_or("");
            let summary = v.get("result").and_then(Value::as_str).unwrap_or(subtype);
            Some(AgentEvent::Finished {
                ok: !is_error && subtype == "success",
                summary: clip(summary, 300),
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn out(code: i32, stdout: &str) -> Output {
        Output {
            code: Some(code),
            stdout: stdout.into(),
            stderr: String::new(),
        }
    }

    #[test]
    fn auth_reads_logged_in_and_method_only() {
        let a = parse_auth(&out(
            0,
            r#"{"loggedIn":true,"authMethod":"claude.ai","email":"someone@example.com"}"#,
        ));
        assert_eq!(a.signed_in, Some(true));
        let d = a.detail.unwrap();
        assert!(d.contains("claude.ai"));
        assert!(!d.contains("example.com"), "no account data in EAK: {d}");
        assert_eq!(
            parse_auth(&out(1, r#"{"loggedIn":false}"#)).signed_in,
            Some(false)
        );
        // The documented methods (code.claude.com/docs/en/cli-reference): the flag decides.
        for (code, signed_in, method) in [
            (1, false, "none"),
            (0, true, "oauth_token"),
            (0, true, "api_key"),
            (0, true, "api_key_helper"),
            (0, true, "third_party"),
        ] {
            let text = format!(r#"{{"loggedIn":{signed_in},"authMethod":"{method}"}}"#);
            assert_eq!(
                parse_auth(&out(code, &text)).signed_in,
                Some(signed_in),
                "{method}"
            );
        }
        // An old Claude Code without `auth status`: unknown, never "yes".
        assert_eq!(
            parse_auth(&out(1, "error: unknown command 'auth'")).signed_in,
            None
        );
    }

    #[test]
    fn registration_must_name_this_project() {
        let p = Path::new("/work/board");
        let get = "eak:\n  Scope: Local config (private to you in this project)\n  Command: /opt/eak/eak-mcp\n  Args: --project /work/board --agent claude-code\n";
        assert_eq!(parse_registration(&out(0, get), p).connected, Some(true));
        let other = get.replace("/work/board", "/work/other");
        assert_eq!(
            parse_registration(&out(0, &other), p).connected,
            Some(false)
        );
        let missing = out(1, "No MCP server named \"eak\". Configured servers: x");
        assert_eq!(parse_registration(&missing, p).connected, Some(false));
        assert_eq!(parse_registration(&out(2, "boom"), p).connected, None);
    }

    #[test]
    fn stream_json_lines_become_events() {
        assert!(matches!(
            parse_stream_json(r#"{"type":"system","subtype":"init","model":"m"}"#),
            Some(AgentEvent::Started { .. })
        ));
        assert_eq!(
            parse_stream_json(
                r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"mcp__eak__design_report","input":{}}]}}"#
            ),
            Some(AgentEvent::ToolCall {
                name: "mcp__eak__design_report".into()
            })
        );
        assert_eq!(
            parse_stream_json(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done."}]}}"#
            ),
            Some(AgentEvent::Message {
                text: "Done.".into()
            })
        );
        assert_eq!(
            parse_stream_json(
                r#"{"type":"result","subtype":"success","is_error":false,"result":"ok"}"#
            ),
            Some(AgentEvent::Finished {
                ok: true,
                summary: "ok".into()
            })
        );
        assert_eq!(parse_stream_json("not json"), None);
    }

    #[test]
    fn headless_launch_uses_print_mode_and_refuses_option_like_prompts() {
        let a = Claude
            .launch_args(Surface::Headless, Some("add a USB-C input"))
            .unwrap();
        assert_eq!(a.last().map(String::as_str), Some("add a USB-C input"));
        assert!(a.contains(&"stream-json".to_string()));
        assert!(a.contains(&BRIEF.to_string()));
        assert!(Claude.launch_args(Surface::Headless, None).is_err());
        assert!(Claude
            .launch_args(Surface::Terminal, Some("--dangerous"))
            .is_err());
    }

    #[test]
    fn chat_turns_keep_the_shell_off_and_resume_by_id() {
        let first = Claude.chat_args(&ChatOptions::default()).unwrap();
        let has = |a: &[String], k: &str, v: &str| a.windows(2).any(|w| w[0] == k && w[1] == v);
        assert!(has(&first, "--tools", "Read,Glob,Grep,ToolSearch"));
        assert!(has(&first, "--append-system-prompt", BRIEF));
        assert!(has(&first, "--allowedTools", "mcp__eak"));
        assert!(has(&first, "--permission-mode", "dontAsk"));
        assert!(!first.iter().any(|a| a == "--resume" || a == "--model"));
        let next = Claude
            .chat_args(&ChatOptions {
                model: Some("opus"),
                resume: Some("s-1"),
                partial: true,
                no_tools: false,
            })
            .unwrap();
        assert!(has(&next, "--model", "opus") && has(&next, "--resume", "s-1"));
        assert!(next.iter().any(|a| a == "--include-partial-messages"));
        let bare = Claude
            .chat_args(&ChatOptions {
                no_tools: true,
                ..Default::default()
            })
            .unwrap();
        assert!(has(&bare, "--tools", "") && bare.iter().any(|a| a == "--strict-mcp-config"));
        assert!(!bare.iter().any(|a| a.contains("eak")), "{bare:?}");
    }

    #[test]
    fn a_refused_sign_in_is_read_from_the_typed_fields() {
        let refused = |line: &str| parse_chat(line).contains(&ChatEvent::AuthFailed);
        let answer = r#"{"type":"assistant","error":"authentication_failed"}"#;
        let result = r#"{"type":"result","is_error":true,"api_error_status":401}"#;
        assert!(refused(answer) && refused(result));
        let limited = r#"{"type":"assistant","error":"rate_limit"}"#;
        let busy = r#"{"type":"result","is_error":true,"api_error_status":429}"#;
        assert!(!refused(limited) && !refused(busy));
    }

    #[test]
    fn the_init_event_must_list_eak_as_connected() {
        let init = |servers: &str| {
            parse_chat(&format!(
                r#"{{"type":"system","subtype":"init","session_id":"s-1","mcp_servers":{servers}}}"#
            ))
        };
        assert_eq!(
            init(r#"[{"name":"eak","status":"connected"}]"#),
            vec![
                ChatEvent::Session { id: "s-1".into() },
                ChatEvent::Tools(ToolsState::Connected)
            ]
        );
        assert!(matches!(
            &init(r#"[{"name":"eak","status":"failed"}]"#)[1],
            ChatEvent::Tools(ToolsState::Missing(_))
        ));
        assert!(matches!(
            &init(r#"[{"name":"other","status":"connected"}]"#)[1],
            ChatEvent::Tools(ToolsState::Missing(_))
        ));
        assert_eq!(
            init(r#"[{"name":"eak","status":"pending"}]"#)[1],
            ChatEvent::Tools(ToolsState::Pending)
        );
    }

    #[test]
    fn chat_lines_become_text_tools_and_a_result() {
        assert_eq!(
            parse_chat(
                r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"Hi"}}}"#
            ),
            vec![ChatEvent::TextDelta("Hi".into())]
        );
        assert_eq!(
            parse_chat(
                r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Hi"},{"type":"tool_use","id":"t1","name":"mcp__eak__run_erc","input":{"a":1}}]}}"#
            ),
            vec![
                ChatEvent::Text("Hi".into()),
                ChatEvent::ToolStarted {
                    id: "t1".into(),
                    name: "run_erc".into(),
                    input: r#"{"a":1}"#.into()
                }
            ]
        );
        assert_eq!(
            parse_chat(
                r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":[{"type":"text","text":"no sheet"}]}]}}"#
            ),
            vec![ChatEvent::ToolFinished {
                id: "t1".into(),
                is_error: true,
                summary: "no sheet".into()
            }]
        );
        // A sub-agent's text is not the reply.
        assert!(parse_chat(
            r#"{"type":"assistant","parent_tool_use_id":"t1","message":{"content":[{"type":"text","text":"x"}]}}"#
        )
        .is_empty());
        assert_eq!(
            parse_chat(
                r#"{"type":"result","subtype":"success","is_error":true,"result":"Not logged in"}"#
            ),
            vec![ChatEvent::Finished {
                ok: false,
                text: "Not logged in".into()
            }]
        );
        assert!(parse_chat("not json").is_empty());
    }
}
