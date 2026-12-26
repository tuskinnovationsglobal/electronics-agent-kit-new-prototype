//! Codex CLI. Commands confirmed with `codex --help` of codex-cli 0.148:
//! - `codex --version` → `codex-cli 0.148.0`;
//! - `codex login status` → exit 0 when signed in, exit 1 and "Not logged in" when not (EAK
//!   reads only the exit code and whether the line names ChatGPT or an API key);
//! - `codex login` → the tool's own sign-in;
//! - `codex mcp add <name> -- <command>...`, `codex mcp get <name> --json`, `codex mcp remove
//!   <name>`. Codex keeps MCP servers in its user config (`~/.codex/config.toml`), not per
//!   project, so EAK's registration names one project folder at a time;
//! - headless: `codex exec --json <prompt>`, one JSON event per line;
//! - chat (ADR-0075; read from the open-source `codex-rs/exec` argument and event definitions and
//!   the Codex documentation, not run by EAK): `codex exec --json --sandbox read-only -` with the
//!   message on stdin and `resume <thread id>` for the next turn.

use super::check_prompt;
use crate::chat::{content_text, preview, ChatEvent, ChatOptions, ChatParser};
use crate::playbook::BRIEF;
use crate::probe::{self, Output, CHANGE_TIMEOUT, PROBE_TIMEOUT};
use crate::{
    clip, identity_env, server_command, AgentEvent, AgentTool, Auth, Parser, Registration, Surface,
    APPLY_MODE_ENV, MCP_SERVER_NAME,
};
use serde_json::Value;
use std::path::Path;

pub struct Codex;

impl AgentTool for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }
    fn label(&self) -> &'static str {
        "Codex"
    }
    fn program(&self) -> &'static str {
        "codex"
    }
    fn model_args(&self, model: &str) -> Result<Vec<String>, String> {
        Ok(vec!["--model".into(), model.into()])
    }
    fn install_url(&self) -> &'static str {
        "https://learn.chatgpt.com/docs/codex/cli"
    }

    fn key_variables(&self) -> &'static [&'static str] {
        &["OPENAI_API_KEY", "CODEX_API_KEY"]
    }

    /// https://github.com/openai/codex (README, "Installing and running Codex CLI")
    fn install_command(&self) -> Option<&'static str> {
        Some(if cfg!(windows) {
            r#"powershell -ExecutionPolicy ByPass -c "irm https://chatgpt.com/codex/install.ps1 | iex""#
        } else {
            "curl -fsSL https://chatgpt.com/codex/install.sh | sh"
        })
    }
    fn sign_in_note(&self) -> Option<&'static str> {
        Some("Works with a ChatGPT account.")
    }
    fn reports_sign_in(&self) -> bool {
        true
    }

    fn auth(&self, bin: &Path, without: &[&str]) -> Auth {
        match probe::run_without(bin, &["login", "status"], None, PROBE_TIMEOUT, without) {
            Ok(o) => parse_auth(&o),
            Err(e) => Auth {
                signed_in: None,
                detail: Some(e),
            },
        }
    }

    fn connect_scope(&self) -> Option<&'static str> {
        Some("Codex user config (~/.codex/config.toml): one EAK project at a time for every Codex session on this computer")
    }

    fn registration(&self, bin: &Path, project: &Path) -> Registration {
        match probe::run(
            bin,
            &["mcp", "get", MCP_SERVER_NAME, "--json"],
            None,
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
        // One entry per name: remove first so the registration is exactly EAK's for this project.
        let _ = probe::run(
            bin,
            &["mcp", "remove", MCP_SERVER_NAME],
            None,
            CHANGE_TIMEOUT,
        );
        let mut args: Vec<String> = ["mcp", "add", MCP_SERVER_NAME]
            .iter()
            .map(|s| s.to_string())
            .collect();
        for kv in identity_env(self) {
            args.push("--env".into());
            args.push(kv);
        }
        args.push("--".into());
        args.extend(server_command(server, project, self.agent_name()));
        let a: Vec<&str> = args.iter().map(String::as_str).collect();
        let o = probe::run(bin, &a, Some(project), CHANGE_TIMEOUT)?;
        if o.ok() {
            Ok(())
        } else {
            Err(format!("codex mcp add failed: {}", o.message()))
        }
    }

    fn disconnect(&self, bin: &Path, project: &Path) -> Result<(), String> {
        // Codex's registration is shared by every project: only remove it when it is ours.
        let r = self.registration(bin, project);
        if r.connected != Some(true) {
            return Err(r
                .detail
                .unwrap_or_else(|| "EAK is not registered with Codex for this project".into()));
        }
        let o = probe::run(
            bin,
            &["mcp", "remove", MCP_SERVER_NAME],
            None,
            CHANGE_TIMEOUT,
        )?;
        if o.ok() {
            Ok(())
        } else {
            Err(format!("codex mcp remove failed: {}", o.message()))
        }
    }

    fn login_args(&self) -> Option<Vec<String>> {
        Some(vec!["login".into()])
    }

    /// Codex gives an MCP server only its configured env; `env_vars` names variables to pass on
    /// from Codex's own environment. `developer_instructions` is the documented key for extra
    /// instructions; it takes the place of the user's own value, if any. Both are set for this
    /// run only (`codex -c key=value`).
    fn session_args(&self) -> Vec<String> {
        vec![
            "-c".into(),
            format!(
                "mcp_servers.{MCP_SERVER_NAME}.env_vars=[\"EAK_SESSION_ID\",\"{APPLY_MODE_ENV}\",\"EAK_SESSION_AGENT\",\"EAK_AGENT_MODEL\",\"EAK_AGENT_CAPABILITIES\",\"EAK_TERMINAL_API_FILE\"]"
            ),
            "-c".into(),
            format!("developer_instructions=\"{BRIEF}\""),
        ]
    }

    fn surfaces(&self) -> Vec<Surface> {
        vec![Surface::Terminal, Surface::Headless]
    }

    fn launch_args(&self, surface: Surface, prompt: Option<&str>) -> Result<Vec<String>, String> {
        if let Some(p) = prompt {
            check_prompt(p)?;
        }
        match surface {
            Surface::Terminal => Ok(prompt.map(|p| vec![p.to_string()]).unwrap_or_default()),
            Surface::Headless => {
                let p = prompt.ok_or("a headless session needs a first message")?;
                Ok(vec![
                    "exec".into(),
                    "--json".into(),
                    "--skip-git-repo-check".into(),
                    p.to_string(),
                ])
            }
        }
    }

    fn progress_parser(&self) -> Option<Parser> {
        Some(parse_exec_json)
    }

    /// The sandbox is read-only, so shell commands cannot change files; `required` makes Codex
    /// stop when EAK's server does not start; EAK's tools run without a question nobody could
    /// answer (the harness is in propose mode). `-` = read the message from stdin.
    fn chat_args(&self, o: &ChatOptions) -> Option<Vec<String>> {
        if o.no_tools {
            return None; // No documented way to leave the user's own MCP servers out of one run.
        }
        let mut a = self.session_args();
        let eak = format!("mcp_servers.{MCP_SERVER_NAME}");
        a.extend(["-c".into(), format!("{eak}.required=true")]);
        a.extend([
            "-c".into(),
            format!("{eak}.default_tools_approval_mode=\"approve\""),
        ]);
        a.extend(["exec", "--json", "--skip-git-repo-check"].map(String::from));
        a.extend(["--sandbox", "read-only"].map(String::from));
        if let Some(m) = o.model {
            a.extend(["--model", m].map(String::from));
        }
        if let Some(r) = o.resume {
            a.extend(["resume", r].map(String::from));
        }
        a.push("-".into());
        Some(a)
    }
    fn chat_parser(&self) -> Option<ChatParser> {
        Some(parse_chat)
    }
}

/// One line of `codex exec --json` as chat events. Codex sends whole messages, not deltas.
pub fn parse_chat(line: &str) -> Vec<ChatEvent> {
    let Ok(v) = serde_json::from_str::<Value>(line.trim()) else {
        return vec![];
    };
    let s = |p: &str| v.pointer(p).and_then(Value::as_str);
    let text = |p: &str| s(p).unwrap_or_default().to_string();
    let id = || text("/item/id");
    match (s("/type"), s("/item/type")) {
        (Some("thread.started"), _) => s("/thread_id")
            .map(|id| ChatEvent::Session { id: id.into() })
            .into_iter()
            .collect(),
        (Some("item.started"), Some("mcp_tool_call")) => {
            let server = s("/item/server").unwrap_or("mcp");
            let tool = s("/item/tool").unwrap_or("?");
            vec![ChatEvent::ToolStarted {
                id: id(),
                name: if server == MCP_SERVER_NAME {
                    tool.into()
                } else {
                    format!("{server}.{tool}")
                },
                input: preview(v.pointer("/item/arguments")),
            }]
        }
        (Some("item.started"), Some("command_execution")) => vec![ChatEvent::ToolStarted {
            id: id(),
            name: "shell".into(),
            input: clip(s("/item/command").unwrap_or(""), 400),
        }],
        (Some("item.completed"), Some("mcp_tool_call")) => {
            let error = s("/item/error/message");
            vec![ChatEvent::ToolFinished {
                id: id(),
                is_error: error.is_some() || s("/item/status") == Some("failed"),
                summary: match error {
                    Some(e) => clip(e, 400),
                    None => content_text(v.pointer("/item/result/content")),
                },
            }]
        }
        (Some("item.completed"), Some("command_execution")) => {
            let code = v.pointer("/item/exit_code").and_then(Value::as_i64);
            vec![ChatEvent::ToolFinished {
                id: id(),
                is_error: code.is_some_and(|c| c != 0),
                summary: clip(s("/item/aggregated_output").unwrap_or(""), 400),
            }]
        }
        (Some("item.completed"), Some("agent_message")) => {
            vec![ChatEvent::Text(text("/item/text"))]
        }
        (Some("item.completed"), Some("reasoning")) => {
            vec![ChatEvent::ThinkingDelta(text("/item/text") + "\n")]
        }
        (Some("turn.completed"), _) => vec![ChatEvent::Finished {
            ok: true,
            text: String::new(),
        }],
        (Some("turn.failed"), _) => vec![ChatEvent::Finished {
            ok: false,
            text: text("/error/message"),
        }],
        (Some("error"), _) => vec![ChatEvent::Error(text("/message"))],
        _ => vec![],
    }
}

/// `codex login status`: the exit code, plus which kind of sign-in the line names.
pub fn parse_auth(o: &Output) -> Auth {
    let text = format!("{}\n{}", o.stdout, o.stderr);
    if o.ok() {
        let how = if text.contains("ChatGPT") {
            "signed in with a ChatGPT account"
        } else if text.contains("API key") {
            "signed in with an OpenAI API key"
        } else {
            "signed in"
        };
        return Auth {
            signed_in: Some(true),
            detail: Some(how.into()),
        };
    }
    if text.to_ascii_lowercase().contains("not logged in") {
        return Auth {
            signed_in: Some(false),
            detail: Some("not signed in: use Sign in (codex login)".into()),
        };
    }
    Auth {
        signed_in: None,
        detail: Some(format!(
            "`codex login status` gave no answer EAK can read: {}",
            clip(&o.message(), 160)
        )),
    }
}

/// `codex mcp get eak --json`: connected when its arguments name this project folder.
pub fn parse_registration(o: &Output, project: &Path) -> Registration {
    if !o.ok() {
        return Registration {
            server: None,
            connected: Some(false),
            detail: Some("EAK is not registered with Codex".into()),
        };
    }
    let Ok(v) = serde_json::from_str::<Value>(o.stdout.trim()) else {
        return Registration {
            server: None,
            connected: None,
            detail: Some("`codex mcp get --json` gave no JSON EAK can read".into()),
        };
    };
    let args: Vec<&str> = v
        .pointer("/transport/args")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let dir = project.display().to_string();
    if args.contains(&dir.as_str()) {
        return Registration {
            server: v
                .pointer("/transport/command")
                .and_then(Value::as_str)
                .map(String::from),
            connected: Some(true),
            detail: Some("registered in Codex's user config for this project".into()),
        };
    }
    let detail = match args
        .iter()
        .position(|a| *a == "--project")
        .and_then(|i| args.get(i + 1))
    {
        Some(d) => format!(
            "Codex's `{MCP_SERVER_NAME}` server points at another project ({d}); Connect moves it to this one"
        ),
        None => format!(
            "an `{MCP_SERVER_NAME}` server is registered in Codex but not for this project; Connect replaces it"
        ),
    };
    Registration {
        server: None,
        connected: Some(false),
        detail: Some(detail),
    }
}

/// One line of `codex exec --json`.
pub fn parse_exec_json(line: &str) -> Option<AgentEvent> {
    let v: Value = serde_json::from_str(line.trim()).ok()?;
    let s = |p: &str| v.pointer(p).and_then(Value::as_str);
    match s("/type")? {
        "thread.started" => Some(AgentEvent::Started {
            detail: "session started".into(),
        }),
        "item.started" => match s("/item/type")? {
            "mcp_tool_call" => Some(AgentEvent::ToolCall {
                name: format!(
                    "{}.{}",
                    s("/item/server").unwrap_or("mcp"),
                    s("/item/tool").unwrap_or("?")
                ),
            }),
            "command_execution" => Some(AgentEvent::ToolCall {
                name: format!("shell: {}", clip(s("/item/command").unwrap_or(""), 80)),
            }),
            _ => None,
        },
        "item.completed" => match s("/item/type")? {
            "agent_message" => Some(AgentEvent::Message {
                text: clip(s("/item/text").unwrap_or(""), 300),
            }),
            _ => None,
        },
        "turn.completed" => Some(AgentEvent::Finished {
            ok: true,
            summary: "turn completed".into(),
        }),
        "turn.failed" => Some(AgentEvent::Finished {
            ok: false,
            summary: clip(s("/error/message").unwrap_or("turn failed"), 300),
        }),
        "error" => Some(AgentEvent::Error {
            message: clip(s("/message").unwrap_or("error"), 300),
        }),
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
    fn login_status_exit_code_decides() {
        let a = parse_auth(&out(0, "Logged in using ChatGPT"));
        assert_eq!(a.signed_in, Some(true));
        assert!(a.detail.unwrap().contains("ChatGPT"));
        // The masked key Codex prints is never copied into EAK.
        let k = parse_auth(&out(0, "Logged in using an API key - sk-proj-***ABCD"));
        assert!(!k.detail.unwrap().contains("sk-"));
        assert_eq!(parse_auth(&out(1, "Not logged in")).signed_in, Some(false));
        assert_eq!(parse_auth(&out(2, "unexpected")).signed_in, None);
        // Codex prints its status on stderr (codex-rs/cli/src/login.rs).
        for (code, line, signed_in) in [
            (0, "Logged in using ChatGPT", Some(true)),
            (0, "Logged in using access token", Some(true)),
            (0, "API key configured - sk-proj-***ABCD", Some(true)),
            (1, "Not logged in", Some(false)),
            (1, "Error checking login status: denied", None),
        ] {
            let o = Output {
                code: Some(code),
                stdout: String::new(),
                stderr: line.into(),
            };
            let a = parse_auth(&o);
            assert_eq!(a.signed_in, signed_in, "{line}");
            assert!(!a.detail.unwrap_or_default().contains("sk-"), "{line}");
        }
    }

    #[test]
    fn registration_names_the_project_it_points_at() {
        let p = Path::new("/work/board");
        let get = r#"{"name":"eak","transport":{"type":"stdio","command":"/opt/eak/eak-mcp","args":["--project","/work/board","--agent","codex"]}}"#;
        assert_eq!(parse_registration(&out(0, get), p).connected, Some(true));
        let other = parse_registration(&out(0, &get.replace("/work/board", "/work/x")), p);
        assert_eq!(other.connected, Some(false));
        assert!(other.detail.unwrap().contains("/work/x"));
        assert_eq!(
            parse_registration(&out(1, "No MCP server named 'eak' found."), p).connected,
            Some(false)
        );
    }

    #[test]
    fn exec_json_lines_become_events() {
        assert_eq!(
            parse_exec_json(
                r#"{"type":"item.started","item":{"id":"1","type":"mcp_tool_call","server":"eak","tool":"design_report","status":"in_progress"}}"#
            ),
            Some(AgentEvent::ToolCall {
                name: "eak.design_report".into()
            })
        );
        assert_eq!(
            parse_exec_json(
                r#"{"type":"item.completed","item":{"id":"2","type":"agent_message","text":"Added U1."}}"#
            ),
            Some(AgentEvent::Message {
                text: "Added U1.".into()
            })
        );
        assert!(matches!(
            parse_exec_json(r#"{"type":"turn.failed","error":{"message":"quota"}}"#),
            Some(AgentEvent::Finished { ok: false, .. })
        ));
        assert_eq!(parse_exec_json(r#"{"type":"turn.started"}"#), None);
    }

    #[test]
    fn chat_turns_are_read_only_need_eak_and_resume_by_id() {
        let a = Codex
            .chat_args(&ChatOptions {
                model: Some("gpt-5"),
                resume: Some("t-1"),
                partial: true,
                no_tools: false,
            })
            .unwrap();
        let line = a.join(" ");
        assert!(line.contains("mcp_servers.eak.required=true"), "{line}");
        assert!(line.contains("EAK_SESSION_ID"), "{line}");
        // `--sandbox` is an option of `exec`, so it goes before `resume`.
        assert!(
            line.ends_with(
                "exec --json --skip-git-repo-check --sandbox read-only --model gpt-5 resume t-1 -"
            ),
            "{line}"
        );
    }

    #[test]
    fn chat_lines_become_text_tools_and_a_result() {
        assert_eq!(
            parse_chat(r#"{"type":"thread.started","thread_id":"t-1"}"#),
            vec![ChatEvent::Session { id: "t-1".into() }]
        );
        assert_eq!(
            parse_chat(
                r#"{"type":"item.started","item":{"id":"i1","type":"mcp_tool_call","server":"eak","tool":"run_erc","arguments":{"a":1},"status":"in_progress"}}"#
            ),
            vec![ChatEvent::ToolStarted {
                id: "i1".into(),
                name: "run_erc".into(),
                input: r#"{"a":1}"#.into()
            }]
        );
        assert_eq!(
            parse_chat(
                r#"{"type":"item.completed","item":{"id":"i1","type":"mcp_tool_call","server":"eak","tool":"run_erc","error":{"message":"no project"},"status":"failed"}}"#
            ),
            vec![ChatEvent::ToolFinished {
                id: "i1".into(),
                is_error: true,
                summary: "no project".into()
            }]
        );
        assert_eq!(
            parse_chat(
                r#"{"type":"item.completed","item":{"id":"i2","type":"agent_message","text":"Done."}}"#
            ),
            vec![ChatEvent::Text("Done.".into())]
        );
        assert_eq!(
            parse_chat(r#"{"type":"turn.failed","error":{"message":"quota"}}"#),
            vec![ChatEvent::Finished {
                ok: false,
                text: "quota".into()
            }]
        );
        // Codex reports a reconnect as an error and goes on: it does not end the turn.
        assert_eq!(
            parse_chat(r#"{"type":"error","message":"Reconnecting"}"#),
            vec![ChatEvent::Error("Reconnecting".into())]
        );
        assert!(parse_chat(r#"{"type":"turn.started"}"#).is_empty());
    }
}
