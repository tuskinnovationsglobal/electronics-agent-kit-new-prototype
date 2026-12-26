//! Chat turns (ADR-0075) against fake `claude` and `codex` binaries: the message goes in on
//! stdin, text and tool calls stream out once, the session is resumed by id, and a turn without
//! EAK's tools, with an old tool, with a lost session or stopped by the user ends honestly.
//!
//! One test function on purpose, like `fake_tools.rs`: writing and then executing scripts from
//! parallel test threads can fail with "text file busy". The fakes are shell scripts, so this
//! runs on Unix; the parsers are unit-tested on every OS.
#![cfg(unix)]

use eak_agents::chat::{run_turn, ChatEvent, ChatOutcome, ChatTurn};
use eak_agents::{builtin_tools, find_tool, probe, Locator};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// `$D/mode` picks what the fake does; arguments, stdin and environment are recorded.
const CLAUDE: &str = r#"
case "$1" in
  --version) echo "9.1.0 (Claude Code)"; exit 0 ;;
  auth) echo '{"loggedIn":true,"authMethod":"claude.ai"}'; exit 0 ;;
esac
MODE=$(cat "$D/mode")
echo "$*" >> "$D/args"
case "$MODE $*" in
  "old "*--include-partial-messages*) echo "error: unknown option '--include-partial-messages'" >&2; exit 1 ;;
  "ancient "*) echo "error: unknown option '--tools'" >&2; exit 1 ;;
  "lost "*--resume*) echo "No conversation found with session ID: s-1" >&2; exit 1 ;;
esac
cat > "$D/stdin"
echo "$EAK_SESSION_ID $EAK_HARNESS_APPLY_MODE $EAK_AGENT_NAME" > "$D/env"
S=connected; [ "$MODE" = "notools" ] && S=failed
echo '{"type":"system","subtype":"init","session_id":"s-1","mcp_servers":[{"name":"eak","status":"'$S'"}]}'
[ "$MODE" = "notools" ] && sleep 30
[ "$MODE" = "slow" ] && { echo '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"Wor"}}}'; sleep 30; }
echo '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"Check"}}}'
echo '{"type":"stream_event","event":{"delta":{"type":"text_delta","text":"ing."}}}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"Checking."}]}}'
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__eak__run_erc","input":{}}]}}'
echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"0 errors"}]}}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"No errors."}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"No errors."}'
"#;

const CODEX: &str = r#"
echo "$*" > "$D/codex.args"
cat > "$D/codex.stdin"
echo '{"type":"thread.started","thread_id":"t-1"}'
echo '{"type":"turn.started"}'
echo '{"type":"item.completed","item":{"id":"i1","type":"agent_message","text":"Placed U1."}}'
echo '{"type":"turn.completed","usage":{}}'
"#;

fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, format!("#!/bin/sh\nD=$(dirname \"$0\")\n{body}\n")).unwrap();
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    p
}

#[test]
fn chat_turns_stream_resume_and_fail_honestly() {
    let dir = std::env::temp_dir().join(format!("eak-agents-chat-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let bin = script(&dir, "claude", CLAUDE);
    let codex_bin = script(&dir, "codex", CODEX);
    let tools = builtin_tools();
    let claude = find_tool(&tools, "claude").unwrap();
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
    let mode = |m: &str| {
        let _ = std::fs::remove_file(dir.join("args"));
        std::fs::write(dir.join("mode"), m).unwrap();
    };
    let turn = |resume: Option<&str>| -> (ChatOutcome, Vec<ChatEvent>) {
        let mut events = Vec::new();
        let t = ChatTurn {
            bin: &bin,
            project: &dir,
            turn_id: "run_1",
            model: None,
            resume,
            message: "--check the board\nplease",
            no_tools: false,
            own_sign_in: false,
        };
        let out = run_turn(claude, &t, &|| false, &mut |e| events.push(e.clone())).unwrap();
        (out, events)
    };

    // A signed-in Claude Code can take messages, and the capability flags say so.
    let st = probe(claude, &Locator::only(vec![dir.clone()]), None);
    assert!(st.capabilities.can_send_message && st.capabilities.can_resume);

    // Text appears once although it is streamed and then repeated; the tool call is reported.
    mode("ok");
    let (out, events) = turn(None);
    assert_eq!(out.error, None);
    assert_eq!(out.text, "Checking.\n\nNo errors.");
    assert_eq!(out.session_id.as_deref(), Some("s-1"));
    assert!(events.contains(&ChatEvent::ToolStarted {
        id: "t1".into(),
        name: "run_erc".into(),
        input: "{}".into()
    }));
    assert!(events.contains(&ChatEvent::ToolFinished {
        id: "t1".into(),
        is_error: false,
        summary: "0 errors".into()
    }));
    // The message is stdin, whatever it starts with, and the harness is in propose mode.
    assert_eq!(read("stdin"), "--check the board\nplease");
    assert_eq!(read("env").trim(), "run_1 propose claude-code");
    // The next turn resumes the session.
    let (out, _) = turn(Some("s-1"));
    assert_eq!(out.error, None);
    assert!(read("args").contains("--resume s-1"));

    // An older version without partial messages still works.
    mode("old");
    let (out, _) = turn(None);
    assert_eq!(out.error, None);
    assert_eq!(out.text, "Checking.\n\nNo errors.");
    // One without the options that keep the shell off is refused, not run without them.
    mode("ancient");
    let (out, _) = turn(None);
    assert!(out.error.unwrap().contains("Update it"));

    // Without EAK's tools the agent is stopped before it answers.
    mode("notools");
    let started = Instant::now();
    let (out, _) = turn(None);
    assert!(started.elapsed() < Duration::from_secs(20));
    assert_eq!(out.text, "");
    assert!(out.error.unwrap().contains("without EAK's tools"));

    // A session the tool no longer has is reported as lost, so the caller can start again.
    mode("lost");
    let (out, _) = turn(Some("s-1"));
    assert!(out.session_lost, "{out:?}");
    let (out, _) = turn(None);
    assert!(!out.session_lost && out.error.is_none());

    // Stop ends the process and keeps what was said.
    mode("slow");
    let started = Instant::now();
    let t = ChatTurn {
        bin: &bin,
        project: &dir,
        turn_id: "run_2",
        model: None,
        resume: None,
        message: "go",
        no_tools: false,
        own_sign_in: false,
    };
    let seen = std::cell::Cell::new(false);
    let out = run_turn(claude, &t, &|| seen.get(), &mut |_| seen.set(true)).unwrap();
    assert!(out.cancelled && out.error.is_none());
    assert_eq!(out.text, "Wor");
    assert!(started.elapsed() < Duration::from_secs(20));

    // Codex: whole messages, read-only sandbox, message on stdin.
    let codex = find_tool(&tools, "codex").unwrap();
    let t = ChatTurn {
        bin: &codex_bin,
        ..t
    };
    let out = run_turn(codex, &t, &|| false, &mut |_| {}).unwrap();
    assert_eq!((out.text.as_str(), out.error), ("Placed U1.", None));
    assert_eq!(out.session_id.as_deref(), Some("t-1"));
    assert!(read("codex.args").contains("--sandbox read-only -"));
    assert_eq!(read("codex.stdin"), "go");

    // A tool without a verified streaming mode is refused.
    let gemini = find_tool(&tools, "gemini").unwrap();
    assert!(run_turn(gemini, &t, &|| false, &mut |_| {}).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
