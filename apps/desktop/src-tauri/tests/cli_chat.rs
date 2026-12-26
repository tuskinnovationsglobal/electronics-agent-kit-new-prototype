//! Agents panel messages answered by a CLI (ADR-0075), against a fake `claude`: EAK's tools are
//! registered before anything is sent and only with the person's agreement, the next message
//! resumes the session, and a message that cannot be sent is not stored.
//!
//! One test function on purpose (see `eak-agents/tests/chat_fake.rs`), on Unix because the fake
//! is a shell script.
#![cfg(unix)]

use eak_agents::sessions::Sessions;
use eak_agents::{builtin_tools, Locator};
use eak_desktop::agents::AgentsState;
use eak_desktop::cli_chat::{cli_tool, send_message_with_cli, CliMessage};
use eak_desktop::conversations::{ChatEventKind, ChatSendResult, ChatState};
use eak_desktop::{close_project, create_project, current_project, Session};
use eak_harness::conversation::TaskRunStatus;
use eak_runtime::index::Index;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

const CLAUDE: &str = r#"
case "$1 $2" in
  "auth status") if [ -f "$D/out" ]; then echo '{"loggedIn":false}'; exit 1; else echo '{"loggedIn":true}'; fi; exit 0 ;;
  "mcp get") [ -f "$D/reg" ] && { echo "Command: $(sed 's/.* -- //; s/ .*//' "$D/reg")"; echo "Args: $(cat "$D/reg")"; exit 0; }; echo 'No MCP server named "eak".' >&2; exit 1 ;;
  "mcp remove") rm -f "$D/reg"; exit 0 ;;
  "mcp add") echo "$*" > "$D/reg"; exit 0 ;;
esac
cat > "$D/stdin"
if [ -n "$ANTHROPIC_API_KEY" ]; then
  echo '{"type":"system","subtype":"init","session_id":"s-9","mcp_servers":[{"name":"eak","status":"connected"}]}'
  echo '{"type":"assistant","error":"authentication_failed","message":{"content":[{"type":"text","text":"Refused"}]}}'
  echo '{"type":"result","subtype":"success","is_error":true,"result":"Refused"}'
  exit 1
fi
echo "$*" > "$D/args"
if [ -f "$D/lost" ]; then case "$*" in *--resume*) echo "No conversation found" >&2; exit 1 ;; esac; fi
echo '{"type":"system","subtype":"init","session_id":"s-1","mcp_servers":[{"name":"eak","status":"connected"}]}'
echo '{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"mcp__eak__design_report","input":{}}]}}'
echo '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","content":"empty design"}]}}'
echo '{"type":"assistant","message":{"content":[{"type":"text","text":"The design is empty."}]}}'
echo '{"type":"result","subtype":"success","is_error":false,"result":"The design is empty."}'
"#;

fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("eak-cli-chat-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn a_message_connects_eak_answers_and_resumes() {
    assert_eq!(cli_tool(Some("cli:claude")), Some("claude"));
    assert_eq!(cli_tool(Some("prov-1")), None);

    let bin = tmpdir("bin");
    let project = tmpdir("project");
    let fake = bin.join("claude");
    std::fs::write(&fake, format!("#!/bin/sh\nD=$(dirname \"$0\")\n{CLAUDE}")).unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut agents = AgentsState {
        tools: builtin_tools(),
        locator: Locator::only(vec![bin.clone()]),
        sessions: Sessions::new(None),
        server: None,
    };
    let read = |name: &str| std::fs::read_to_string(bin.join(name)).unwrap();
    let s = Session::new(Index::in_memory());
    let chat = ChatState::in_memory();
    let conv = chat
        .store
        .create(None, None, None, None, None, None)
        .unwrap();
    let id = conv.summary.id;
    let mut events: Vec<ChatEventKind> = Vec::new();
    let mut send = |agents: &AgentsState, prompt: &str, connect: bool| {
        let msg = CliMessage {
            conversation_id: &id,
            prompt,
            tool: "claude",
            model: None,
            connect,
            no_tools: false,
            own_sign_in: false,
        };
        send_message_with_cli(&s, agents, &chat, &msg, |e| events.push(e.event))
    };
    let stored = || chat.store.get(&id).unwrap().messages.len();
    let error = |r: Result<ChatSendResult, String>| r.err().unwrap();

    // No project, no agreement, no server, signed out: each says why and stores nothing.
    let e = error(send(&agents, "hello", true));
    assert!(e.contains("Open a saved project"), "{e}");
    create_project(&s, &project.display().to_string(), "Board").unwrap();
    let e = error(send(&agents, "hello", false));
    assert!(e.contains("Agree to connect"), "{e}");
    let e = error(send(&agents, "hello", true));
    assert!(e.contains("eak-mcp was not found"), "{e}");
    agents.server = Some(PathBuf::from("/opt/eak/eak-mcp"));
    std::fs::write(bin.join("out"), "").unwrap();
    let e = error(send(&agents, "hello", true));
    assert!(e.contains("signed out"), "{e}");
    std::fs::remove_file(bin.join("out")).unwrap();
    assert_eq!(stored(), 0);
    assert!(!bin.join("args").exists(), "the agent never ran");

    // Without agreement it can still be sent without EAK's tools, and nothing is registered.
    let other = chat
        .store
        .create(None, None, None, None, None, None)
        .unwrap();
    let msg = CliMessage {
        conversation_id: &other.summary.id,
        prompt: "What is a via?",
        tool: "claude",
        model: None,
        connect: false,
        no_tools: true,
        own_sign_in: false,
    };
    let r = send_message_with_cli(&s, &agents, &chat, &msg, |_| {}).unwrap();
    assert_eq!(r.run.status, TaskRunStatus::Completed);
    assert!(!bin.join("reg").exists());
    assert!(read("args").contains("--strict-mcp-config"));
    assert!(read("stdin").contains("cannot see or change the design"));
    assert!(r.conversation.agent_session.is_none());

    // With agreement EAK registers its server for this project, then sends.
    let r = send(&agents, "What is in the design?", true).unwrap();
    assert!(read("reg").contains("/opt/eak/eak-mcp"));
    assert_eq!(r.run.status, TaskRunStatus::Completed);
    assert_eq!(r.message.text, "The design is empty.");
    assert_eq!(r.message.provider_id.as_deref(), Some("cli:claude"));
    assert_eq!(r.message.tool_calls[0].name, "design_report");
    assert_eq!(r.message.tool_calls[0].summary, "empty design");
    assert_eq!(r.conversation.transcript.len(), 2);
    let first = read("stdin");
    assert!(first.contains("MCP server named `eak`"), "{first}");
    assert!(first.ends_with("What is in the design?"), "{first}");
    assert!(!read("args").contains("--resume"));

    // The next message resumes, without repeating the instructions or the history.
    let r = send(&agents, "And now?", false).unwrap();
    assert_eq!(r.conversation.messages.len(), 4);
    assert!(read("args").contains("--resume s-1"));
    let next = read("stdin");
    assert!(!next.contains("MCP server named"), "{next}");
    assert!(!next.contains("What is in the design?"), "{next}");

    // A session the CLI lost starts again with the conversation so far.
    std::fs::write(bin.join("lost"), "").unwrap();
    let r = send(&agents, "Still there?", false).unwrap();
    assert_eq!(r.run.status, TaskRunStatus::Completed);
    let again = read("stdin");
    assert!(
        again.contains("Engineer: What is in the design?"),
        "{again}"
    );

    // A registration that starts another install's server is replaced by this app's.
    agents.server = Some(PathBuf::from("/opt/eak-new/eak-mcp"));
    send(&agents, "Once more", true).unwrap();
    assert!(read("reg").contains("/opt/eak-new/eak-mcp"));

    // A key variable overrides the sign-in: named by the probe, and the refusal is typed. Only
    // this test runs in this process, so setting a variable disturbs nothing.
    std::env::set_var("ANTHROPIC_API_KEY", "not-a-key");
    let claude = eak_agents::find_tool(&agents.tools, "claude").unwrap();
    let st = eak_agents::probe(claude, &agents.locator, None);
    assert_eq!(st.key_variables, ["ANTHROPIC_API_KEY"]);
    assert_eq!((st.signed_in, st.own_sign_in), (Some(true), Some(true)));
    let r = send(&agents, "With the key", false).unwrap();
    assert_eq!(r.run.status, TaskRunStatus::Failed);
    let refused = r.auth_failure.unwrap();
    assert_eq!(refused.key_variables, ["ANTHROPIC_API_KEY"]);
    assert!(!refused.own_sign_in);
    // The same message with the CLI's own sign-in: the variable is left out for the CLI only.
    let msg = CliMessage {
        conversation_id: &id,
        prompt: "With the key",
        tool: "claude",
        model: None,
        connect: false,
        no_tools: false,
        own_sign_in: true,
    };
    let r = send_message_with_cli(&s, &agents, &chat, &msg, |_| {}).unwrap();
    assert_eq!(r.run.status, TaskRunStatus::Completed);
    assert!(r.auth_failure.is_none());
    assert!(std::env::var_os("ANTHROPIC_API_KEY").is_some());
    std::env::remove_var("ANTHROPIC_API_KEY");

    // Nothing here changed the project.
    assert_eq!(current_project(&s).unwrap().project.revision, 0);
    assert!(events
        .iter()
        .any(|e| matches!(e, ChatEventKind::TextDelta { text } if text.contains("empty"))));
    assert!(events.iter().any(|e| matches!(
        e,
        ChatEventKind::ToolExecuted {
            is_error: false,
            ..
        }
    )));
    close_project(&s).unwrap();
    let _ = std::fs::remove_dir_all(&project);
    let _ = std::fs::remove_dir_all(&bin);
}
