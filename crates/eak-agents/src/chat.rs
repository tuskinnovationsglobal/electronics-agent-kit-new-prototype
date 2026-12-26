//! One chat turn with a coding-agent CLI (ADR-0075): the tool runs once in its documented
//! non-interactive mode, reads the message from stdin (so it is never an argument and has no
//! length or quoting limits) and streams JSON events, which EAK shows as they arrive. The tool
//! keeps the session; the next turn resumes it by id.
//!
//! Safety, on every turn:
//! - the harness runs in propose mode, so nothing the agent does changes the design until a
//!   person applies the proposal (ADR-0051);
//! - the tool's own shell and file-writing tools are off (see each adapter's `chat_args`);
//! - a tool that starts without EAK's MCP server is stopped, unless the person chose to send
//!   without EAK's tools (`no_tools`);
//! - a flag the installed version does not know stops the turn with "update the tool". Only the
//!   partial-message flag, which changes nothing but how smoothly text appears, is dropped.

use crate::{clip, session_env, AgentTool, MCP_SERVER_NAME};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

/// Whether the tool has EAK's MCP server in this session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ToolsState {
    Connected,
    /// Still starting when the session began.
    Pending,
    /// Not there, with what the tool said about it.
    Missing(String),
}

/// What one line of a chat turn's output stream says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatEvent {
    /// The tool's session id, used to resume it.
    Session {
        id: String,
    },
    Tools(ToolsState),
    TextDelta(String),
    /// A complete message (repeats the deltas before it when the tool streams them).
    Text(String),
    ThinkingDelta(String),
    ToolStarted {
        id: String,
        name: String,
        input: String,
    },
    ToolFinished {
        id: String,
        is_error: bool,
        summary: String,
    },
    Finished {
        ok: bool,
        text: String,
    },
    /// The provider refused the key or the sign-in the tool used.
    AuthFailed,
    /// A problem the tool reported; it may recover from it (a reconnect).
    Error(String),
}

/// Turns one line of output into the events it carries.
pub type ChatParser = fn(&str) -> Vec<ChatEvent>;

/// What an adapter builds a turn's arguments from.
#[derive(Debug, Clone, Copy, Default)]
pub struct ChatOptions<'a> {
    /// `None` = the tool's own default model.
    pub model: Option<&'a str>,
    /// Session to continue.
    pub resume: Option<&'a str>,
    /// Ask for text while it is being written, where the tool has a flag for it.
    pub partial: bool,
    /// Without EAK's tools or any of its own: the person did not agree to connect them.
    pub no_tools: bool,
}

/// One turn to run.
#[derive(Debug, Clone, Copy)]
pub struct ChatTurn<'a> {
    pub bin: &'a Path,
    pub project: &'a Path,
    /// EAK's id for this turn (`EAK_SESSION_ID`): the harness files proposals under it.
    pub turn_id: &'a str,
    pub model: Option<&'a str>,
    pub resume: Option<&'a str>,
    pub message: &'a str,
    /// See [`ChatOptions::no_tools`].
    pub no_tools: bool,
    /// Leave the tool's key variables out of its environment, so it uses its own sign-in.
    pub own_sign_in: bool,
}

/// How a turn ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChatOutcome {
    /// Everything the agent said, as it was streamed.
    pub text: String,
    pub session_id: Option<String>,
    pub cancelled: bool,
    /// Why the turn failed.
    pub error: Option<String>,
    /// It failed because the key or sign-in the tool used was refused.
    pub auth_failed: bool,
    /// The session to resume no longer exists; run the turn again without it.
    pub session_lost: bool,
    /// EAK's tools were still starting when the session began and none was used.
    pub tools_unconfirmed: bool,
}

/// How long the tool may take to exit once its output ended.
const EXIT_GRACE: Duration = Duration::from_secs(10);

/// Model names and session ids go on the command line: only characters such names use, and never
/// a leading `-` (an option).
fn safe_word(what: &str, s: &str) -> Result<(), String> {
    let ok = !s.is_empty()
        && s.len() <= 128
        && !s.starts_with('-')
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "-._:/@[]".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!("'{}' is not a valid {what}", clip(s, 40)))
    }
}

/// Run one chat turn, calling `on` with each text, thinking and tool event, until the tool is
/// done or `cancelled` says stop. `Err` = it could not be started at all.
pub fn run_turn(
    tool: &dyn AgentTool,
    turn: &ChatTurn,
    cancelled: &dyn Fn() -> bool,
    on: &mut dyn FnMut(&ChatEvent),
) -> Result<ChatOutcome, String> {
    if let Some(m) = turn.model {
        safe_word("model name", m)?;
    }
    if let Some(r) = turn.resume {
        safe_word("session id", r)?;
    }
    let (out, unknown_flag) = run_once(tool, turn, true, cancelled, on)?;
    let Some(flag) = unknown_flag else {
        return Ok(out);
    };
    if flag.contains("--include-partial-messages") {
        let (out, again) = run_once(tool, turn, false, cancelled, on)?;
        return Ok(match again {
            Some(f) => too_old(tool, &f),
            None => out,
        });
    }
    Ok(too_old(tool, &flag))
}

fn too_old(tool: &dyn AgentTool, flag: &str) -> ChatOutcome {
    ChatOutcome {
        error: Some(format!(
            "This version of {} is too old to chat inside EAK. Update it and send again. ({flag})",
            tool.label()
        )),
        ..Default::default()
    }
}

/// The "unknown option" line of an argument parser, if that is why the tool stopped.
fn unknown_flag(stderr: &str) -> Option<String> {
    stderr
        .lines()
        .map(str::trim)
        .find(|l| {
            let l = l.to_ascii_lowercase();
            l.contains("unknown option") || l.contains("unexpected argument")
        })
        .map(|l| clip(l, 200))
}

/// Joins deltas and whole messages into one text without repeating what was already streamed.
#[derive(Default)]
struct TextJoin {
    text: String,
    /// Deltas since the last whole message.
    pending: String,
    /// The next text starts a new message.
    new_message: bool,
}

impl TextJoin {
    fn push(&mut self, piece: &str) -> Option<String> {
        if piece.is_empty() {
            return None;
        }
        let gap = self.new_message && !self.text.is_empty();
        self.new_message = false;
        let out = if gap {
            format!("\n\n{piece}")
        } else {
            piece.to_string()
        };
        self.text.push_str(&out);
        Some(out)
    }
    fn delta(&mut self, d: &str) -> Option<String> {
        self.pending.push_str(d);
        self.push(d)
    }
    /// A whole message: only the part that was not streamed is new.
    fn whole(&mut self, full: &str) -> Option<String> {
        let seen = std::mem::take(&mut self.pending);
        let rest = match full.strip_prefix(seen.as_str()) {
            Some(rest) => rest,
            // The stream and the message differ in white space only, or it was already shown.
            None if !seen.trim().is_empty() => "",
            None => full,
        };
        let out = self.push(rest);
        self.new_message = true;
        out
    }
}

/// One process. The second value is an option the tool did not know.
fn run_once(
    tool: &dyn AgentTool,
    turn: &ChatTurn,
    partial: bool,
    cancelled: &dyn Fn() -> bool,
    on: &mut dyn FnMut(&ChatEvent),
) -> Result<(ChatOutcome, Option<String>), String> {
    let options = ChatOptions {
        model: turn.model,
        resume: turn.resume,
        partial,
        no_tools: turn.no_tools,
    };
    let (Some(args), Some(parse)) = (tool.chat_args(&options), tool.chat_parser()) else {
        return Err(format!(
            "{} cannot chat inside EAK; open it in a terminal",
            tool.label()
        ));
    };
    let mut cmd = Command::new(turn.bin);
    cmd.args(args)
        .current_dir(turn.project)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in session_env(tool, turn.project, turn.turn_id) {
        cmd.env(k, v);
    }
    cmd.env("EAK_SESSION_ID", turn.turn_id);
    if turn.own_sign_in {
        for name in tool.key_variables() {
            cmd.env_remove(name);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW: a chat turn never flashes a terminal.
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0); // Stop ends the tool and everything it started.
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("could not start {}: {e}", tool.label()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let message = turn.message.to_string();
        // Its own thread: a tool that writes before it reads would block both sides otherwise.
        std::thread::spawn(move || {
            let _ = stdin.write_all(message.as_bytes());
        });
    }
    let (tx, rx) = mpsc::channel();
    if let Some(out) = child.stdout.take() {
        std::thread::spawn(move || {
            let mut r = BufReader::new(out);
            let mut buf = Vec::new();
            while r.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) {
                let line = String::from_utf8_lossy(&buf).into_owned();
                if tx.send(line).is_err() {
                    break;
                }
                buf.clear();
            }
        });
    }
    let (err_tx, err_rx) = mpsc::channel();
    if let Some(mut err) = child.stderr.take() {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = err.read_to_end(&mut buf);
            let _ = err_tx.send(String::from_utf8_lossy(&buf).into_owned());
        });
    }

    let mut out = ChatOutcome::default();
    let mut join = TextJoin::default();
    let mut finished: Option<(bool, String)> = None;
    let mut last_error: Option<String> = None;
    let mut pending_tools = false;
    let mut used_tool = false;
    let mut auth_failed = false;
    let mut killed = false;
    loop {
        if cancelled() {
            out.cancelled = true;
            killed = true;
            kill_tree(&mut child);
            break;
        }
        let line = match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(l) => l,
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {
                // Done, but something it started still holds the pipe open.
                if finished.is_some() && matches!(child.try_wait(), Ok(Some(_))) {
                    break;
                }
                continue;
            }
        };
        for ev in parse(&line) {
            match ev {
                ChatEvent::Session { id } => out.session_id = Some(id),
                ChatEvent::Tools(ToolsState::Connected) => {}
                ChatEvent::Tools(_) if turn.no_tools => {}
                ChatEvent::Tools(ToolsState::Pending) => pending_tools = true,
                ChatEvent::Tools(ToolsState::Missing(why)) => {
                    out.error = Some(format!(
                        "{} started without EAK's tools ({why}), so EAK stopped it. Open Settings › AI tools, choose Connect for {}, then send again.",
                        tool.label(),
                        tool.label()
                    ));
                }
                ChatEvent::TextDelta(d) => {
                    if let Some(t) = join.delta(&d) {
                        on(&ChatEvent::TextDelta(t));
                    }
                }
                ChatEvent::Text(full) => {
                    if let Some(t) = join.whole(&full) {
                        on(&ChatEvent::TextDelta(t));
                    }
                }
                ChatEvent::Finished { ok, text } => finished = Some((ok, text)),
                ChatEvent::AuthFailed => auth_failed = true,
                ChatEvent::Error(m) => last_error = Some(m),
                other => {
                    used_tool |= matches!(other, ChatEvent::ToolStarted { .. });
                    on(&other);
                }
            }
        }
        if out.error.is_some() {
            killed = true;
            kill_tree(&mut child);
            break;
        }
    }
    let code = wait_exit(&mut child);
    let stderr = err_rx
        .recv_timeout(Duration::from_secs(2))
        .unwrap_or_default();
    out.text = join.text;
    out.tools_unconfirmed = pending_tools && !used_tool;
    if killed {
        return Ok((out, None));
    }
    match finished {
        Some((true, text)) => {
            if out.text.trim().is_empty() && !text.trim().is_empty() {
                on(&ChatEvent::TextDelta(text.clone()));
                out.text = text;
            }
        }
        Some((false, text)) => {
            out.error = Some(first_text(&[&text, last_error.as_deref().unwrap_or("")]));
        }
        None => {
            if out.session_id.is_none() {
                if let Some(flag) = unknown_flag(&stderr) {
                    return Ok((out, Some(flag)));
                }
            }
            let exit = match code {
                Some(c) => format!("{} stopped (exit code {c})", tool.label()),
                None => format!("{} stopped before it finished", tool.label()),
            };
            out.error = Some(first_text(&[
                last_error.as_deref().unwrap_or(""),
                stderr.trim(),
                &exit,
            ]));
        }
    }
    let said = out.error.as_deref().unwrap_or("");
    out.auth_failed = !said.is_empty() && (auth_failed || reads_unauthorized(said));
    // A session that cannot be resumed fails before it starts.
    out.session_lost = out.error.is_some() && turn.resume.is_some() && out.session_id.is_none();
    Ok((out, None))
}

/// For a tool or version without a typed field for it (Codex reports the HTTP status as text).
fn reads_unauthorized(error: &str) -> bool {
    ["Invalid API key", "401 Unauthorized"]
        .iter()
        .any(|t| error.contains(t))
}

fn first_text(options: &[&str]) -> String {
    options
        .iter()
        .map(|s| s.trim())
        .find(|s| !s.is_empty())
        .map(|s| clip(s, 600))
        .unwrap_or_else(|| "the turn failed and the tool gave no reason".into())
}

/// The exit code, after ending a process that outlives its output.
fn wait_exit(child: &mut Child) -> Option<i32> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.code(),
            Ok(None) if start.elapsed() < EXIT_GRACE => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                kill_tree(child);
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// End the tool and the processes it started (its MCP servers, a node wrapper's child).
fn kill_tree(child: &mut Child) {
    let pid = child.id();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .creation_flags(0x0800_0000)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(unix)]
    {
        // The child leads its own process group (see `run_once`).
        let _ = Command::new("sh")
            .args(["-c", &format!("kill -s KILL -- -{pid}")])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// EAK's own tool names without the tool's MCP prefix (`mcp__eak__design_report`).
pub(crate) fn tool_name(raw: &str) -> String {
    raw.strip_prefix("mcp__")
        .and_then(|r| r.strip_prefix(MCP_SERVER_NAME))
        .and_then(|r| r.strip_prefix("__"))
        .unwrap_or(raw)
        .to_string()
}

/// Tool arguments as one short line.
pub(crate) fn preview(v: Option<&Value>) -> String {
    v.filter(|v| !v.is_null())
        .map(|v| clip(&v.to_string(), 400))
        .unwrap_or_default()
}

/// The text of an MCP or Anthropic content value: a string, or a list of text blocks.
pub(crate) fn content_text(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => clip(s, 400),
        Some(Value::Array(a)) => clip(
            &a.iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(" "),
            400,
        ),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deltas_and_whole_messages_are_shown_once() {
        let mut j = TextJoin::default();
        assert_eq!(j.delta("Hel").as_deref(), Some("Hel"));
        assert_eq!(j.delta("lo").as_deref(), Some("lo"));
        // The whole message repeats what was streamed.
        assert_eq!(j.whole("Hello"), None);
        // A second message starts a new paragraph, streamed or not.
        assert_eq!(j.whole("Again").as_deref(), Some("\n\nAgain"));
        assert_eq!(j.delta("Bye").as_deref(), Some("\n\nBye"));
        assert_eq!(j.whole("Bye now").as_deref(), Some(" now"));
        assert_eq!(j.text, "Hello\n\nAgain\n\nBye now");
    }

    #[test]
    fn model_names_and_session_ids_cannot_be_options() {
        for ok in ["opus", "claude-opus-5-6", "gpt-5.1:high", "org/model"] {
            assert!(safe_word("model name", ok).is_ok(), "{ok}");
        }
        for bad in ["", "--yolo", "a b", "x;y", "\"q\""] {
            assert!(safe_word("model name", bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn unknown_options_are_recognised_in_both_argument_parsers() {
        assert_eq!(
            unknown_flag("error: unknown option '--include-partial-messages'").as_deref(),
            Some("error: unknown option '--include-partial-messages'")
        );
        assert!(unknown_flag("error: unexpected argument '--sandbox' found").is_some());
        assert_eq!(unknown_flag("network error"), None);
    }

    #[test]
    fn eak_tool_names_lose_the_mcp_prefix() {
        assert_eq!(tool_name("mcp__eak__design_report"), "design_report");
        assert_eq!(tool_name("mcp__other__x"), "mcp__other__x");
        assert_eq!(tool_name("Read"), "Read");
    }
}
