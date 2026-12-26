//! Agents panel messages answered by a signed-in coding-agent CLI (ADR-0075): Claude Code or
//! Codex runs one turn in the open project's folder (`eak_agents::chat`), works through EAK's MCP
//! server, and its text and tool calls stream into the same conversation, events and history as
//! a model provider's.
//!
//! The agent never edits the project: its session is in propose mode, so its design changes are
//! proposals a person reviews (ADR-0051). EAK's engine is not locked while it works, because
//! its tool calls come back through the app's harness endpoint.
//!
//! Everything that can stop a message (signed out, no saved project, EAK's tools not
//! registered) is checked before the message is stored, so the composer keeps the draft.

use crate::agents::{binary, AgentsState};
use crate::conversations::{
    next_id, now_ms, ChatEventKind, ChatEventPayload, ChatSendResult, ChatState,
};
use crate::readiness::CLI_PREFIX;
use crate::Session;
use eak_agents::chat::{run_turn, ChatEvent, ChatOutcome, ChatTurn};
use eak_agents::AgentTool;
use eak_harness::conversation::{
    classify_request_domain, AgentSession, Conversation, ConversationMessage, MessageRole,
    TaskRunRecord, TaskRunStatus, ToolCallRecord,
};
use eak_harness::proposal;
use eak_intelligence::ChatMessage;
use std::path::Path;

/// Most characters of earlier messages repeated to a session that does not know them.
const MAX_HISTORY: usize = 24_000;

/// One message to a CLI.
pub struct CliMessage<'a> {
    pub conversation_id: &'a str,
    pub prompt: &'a str,
    /// `claude`, `codex`.
    pub tool: &'a str,
    /// `None` = the CLI's own default model.
    pub model: Option<&'a str>,
    /// The person has read what connecting does and agreed to it: EAK may register its MCP
    /// server with the CLI when it is not registered for this project yet.
    pub connect: bool,
    /// Send without EAK's tools: nothing is registered, and the CLI sees only the conversation.
    pub no_tools: bool,
    /// Start the CLI without its key variables, so it uses its own sign-in.
    pub own_sign_in: bool,
}

/// The CLI's key or sign-in was refused: what the panel needs to offer a way on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct AuthFailure {
    pub tool: String,
    pub label: String,
    /// Names of the set variables that the CLI uses instead of its sign-in.
    pub key_variables: Vec<String>,
    /// They were already left out of this turn.
    pub own_sign_in: bool,
}

/// The CLI a backend id (`cli:claude`) names, if it names one.
pub fn cli_tool(backend: Option<&str>) -> Option<&str> {
    backend?.strip_prefix(CLI_PREFIX)
}

/// Make sure `tool` is signed in and has EAK's tools for `dir`, registering them when allowed.
fn prepare(
    agents: &AgentsState,
    tool: &dyn AgentTool,
    bin: &Path,
    dir: &Path,
    msg: &CliMessage,
) -> Result<(), String> {
    let (connect, no_tools) = (msg.connect, msg.no_tools);
    let label = tool.label();
    let without = if msg.own_sign_in {
        tool.key_variables()
    } else {
        &[]
    };
    if tool.auth(bin, without).signed_in == Some(false) {
        return Err(format!(
            "{label} is signed out. Sign in, then send your message again."
        ));
    }
    if no_tools {
        return Ok(());
    }
    let now = tool.registration(bin, dir);
    // A registration left by another EAK install starts that one's server, or none once it is gone.
    let elsewhere = match (&now.server, &agents.server) {
        (Some(registered), Some(ours)) => Path::new(registered) != ours.as_path(),
        _ => false,
    };
    if now.connected == Some(true) && !(elsewhere && connect) {
        return Ok(());
    }
    if !connect {
        return Err(format!(
            "{label} does not have EAK's tools for this project yet, so nothing was sent. Agree to connect them first."
        ));
    }
    let not_connected = |why: &str| {
        format!(
            "Nothing was sent: EAK could not give {label} its tools ({why}). Open Settings › AI tools and choose Connect for {label}, then send again."
        )
    };
    let server = agents
        .server
        .as_deref()
        .ok_or_else(|| not_connected("eak-mcp was not found beside the app or on PATH"))?;
    tool.connect(bin, dir, server)
        .map_err(|e| not_connected(&e))?;
    let r = tool.registration(bin, dir);
    if r.connected == Some(true) {
        Ok(())
    } else {
        Err(not_connected(
            r.detail
                .as_deref()
                .unwrap_or("it did not confirm the registration"),
        ))
    }
}

/// Earlier messages as text, newest kept when they are too long.
fn history(messages: &[ConversationMessage]) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut left = MAX_HISTORY;
    for m in messages.iter().rev() {
        let who = match m.role {
            MessageRole::User => "Engineer",
            MessageRole::Assistant => "Assistant",
            MessageRole::System => "Note",
        };
        let part = format!("{who}: {}", m.text.trim());
        let n = part.chars().count();
        if n > left {
            parts.push("(earlier messages left out)".into());
            break;
        }
        left -= n;
        parts.push(part);
    }
    parts.reverse();
    parts.join("\n\n")
}

/// What is sent: who the agent is and how it works here (first turn only), the messages it has
/// not seen, and the request.
fn compose(
    role: &str,
    memory: &str,
    revision: u64,
    unseen: &[ConversationMessage],
    prompt: &str,
    first: bool,
    no_tools: bool,
) -> String {
    let mut out = Vec::new();
    if no_tools {
        out.push(format!(
            "You are the {role} agent of EAK, an electronics design application. The engineer did \
             not connect EAK's tools, so you cannot see or change the design: answer from this \
             conversation only, and say so when the answer needs the design."
        ));
    } else if first {
        out.push(format!(
            "You are working inside EAK, an electronics design application, as its {role} agent. \
             The open project is the current folder. Read and change the design only with the \
             tools of the MCP server named `eak`; never edit the project's files. Every design \
             change you make with them is recorded as a proposal that the engineer reviews and \
             applies: say what you proposed, never that it is applied. Report a check as passed \
             only when a tool said so, and say plainly what is unknown."
        ));
    }
    if (first || no_tools) && !memory.is_empty() {
        out.push(memory.to_string());
    }
    if !unseen.is_empty() {
        let earlier = history(unseen);
        out.push(format!("Earlier in this conversation:\n\n{earlier}"));
    }
    out.push(format!("The project is at revision {revision}."));
    out.push(prompt.trim().to_string());
    out.join("\n\n")
}

/// Send one message to a CLI and stream its answer. `Err` = nothing was sent or stored.
pub fn send_message_with_cli(
    s: &Session,
    agents: &AgentsState,
    chat: &ChatState,
    msg: &CliMessage,
    mut emit: impl FnMut(ChatEventPayload),
) -> Result<ChatSendResult, String> {
    let id = msg.conversation_id;
    let prompt = msg.prompt.trim();
    if prompt.is_empty() {
        return Err("empty message".into());
    }
    let tool = eak_agents::find_tool(&agents.tools, msg.tool)?;
    let label = tool.label();
    if tool.chat_parser().is_none() {
        return Err(format!(
            "EAK can only open {label} in a terminal; choose another agent to chat here."
        ));
    }
    let bin = binary(agents, tool)?;
    let need_project =
        || format!("Open a saved project first: {label} works on the project's folder.");
    let (project_id, project_name, dir, revision) = s
        .with_engine(|e| {
            let p = e.project();
            let dir = e.dir().map(Path::to_path_buf);
            (p.id.clone(), p.name.clone(), dir, p.revision)
        })
        .map_err(|_| need_project())?;
    let dir = dir.ok_or_else(need_project)?;
    let bound = chat.store.get(id)?.summary.project_id;
    if bound.is_some_and(|b| b != project_id) {
        return Err("This conversation belongs to another project. Start a new one here.".into());
    }
    prepare(agents, tool, &bin, &dir, msg)?;

    let backend = Some(format!("{CLI_PREFIX}{}", tool.id()));
    let model = msg.model.map(String::from);
    let dir_text = dir.display().to_string();
    chat.store.bind_project(
        id,
        Some(project_id.clone()),
        Some(project_name),
        Some(dir_text),
    )?;
    chat.store.set_model(id, backend.clone(), model.clone())?;
    chat.store.pop_failed_turn(id, prompt)?;
    let before: Conversation = chat.store.get(id)?;
    let session = before
        .agent_session
        .clone()
        .filter(|a| a.tool == tool.id() && a.messages <= before.messages.len())
        // A session belongs to one way of working: the ones with tools are kept for later.
        .filter(|_| !msg.no_tools);
    let role = before.summary.lead_agent.clone();
    let message = |role_in: MessageRole, text: String| ConversationMessage {
        id: next_id("msg"),
        role: role_in,
        text,
        timestamp_ms: now_ms(),
        provider_id: backend.clone(),
        model: model.clone(),
        agent_role: Some("engineer".into()),
        tool_calls: vec![],
        proposal_ids: vec![],
        agent_proposals: vec![],
        outcome: None,
        error: None,
        revision_before: Some(revision),
        revision_after: Some(revision),
    };
    let user = message(MessageRole::User, prompt.to_string());
    chat.store.append_message(id, user, None, Some(revision))?;

    let run_id = next_id("run");
    let domain = classify_request_domain(prompt).to_string();
    // The CLI plans its own work; EAK shows its tool calls, not an invented task list.
    let mut run = TaskRunRecord {
        run_id: run_id.clone(),
        conversation_id: id.to_string(),
        project_id: Some(project_id.clone()),
        base_revision: revision,
        status: TaskRunStatus::Running,
        domain: domain.clone(),
        tasks: vec![],
        started_at_ms: now_ms(),
        finished_at_ms: None,
        error: None,
    };
    chat.store.upsert_run(id, run.clone())?;
    let mut send = |event: ChatEventKind| {
        emit(ChatEventPayload {
            conversation_id: id.to_string(),
            run_id: run_id.clone(),
            project_id: Some(project_id.clone()),
            event,
        });
    };
    send(ChatEventKind::RunStarted {
        domain,
        tasks: vec![],
    });

    let memory = chat
        .memory
        .as_ref()
        .and_then(|m| m.get(&project_id).ok())
        .map(|m| m.format_for_prompt())
        .unwrap_or_default();
    let cancel = chat.register_cancel(id);
    let mut calls: Vec<ToolCallRecord> = Vec::new();
    let mut run_with = |resume: Option<&AgentSession>| {
        let known = resume.map_or(0, |r| r.messages);
        let text = compose(
            &role,
            &memory,
            revision,
            &before.messages[known..],
            prompt,
            resume.is_none(),
            msg.no_tools,
        );
        let turn = ChatTurn {
            bin: &bin,
            project: &dir,
            turn_id: &run_id,
            model: msg.model,
            resume: resume.map(|r| r.session_id.as_str()),
            message: &text,
            no_tools: msg.no_tools,
            own_sign_in: msg.own_sign_in,
        };
        run_turn(tool, &turn, &|| cancel.is_cancelled(), &mut |ev| {
            for kind in to_events(ev, &mut calls) {
                send(kind);
            }
        })
    };
    let mut result = run_with(session.as_ref());
    if session.is_some() && result.as_ref().is_ok_and(|o| o.session_lost) {
        // The CLI no longer has the session: a new one is told the whole conversation.
        result = run_with(None);
    }
    chat.clear_cancel(id);
    let out = result.unwrap_or_else(|e| ChatOutcome {
        error: Some(e),
        ..Default::default()
    });

    let proposals: Vec<String> = proposal::list(&dir)
        .into_iter()
        .filter(|p| p.session_id == run_id && p.status.reviewable())
        .map(|p| p.id)
        .collect();
    let (status, outcome, error) = if out.cancelled {
        let why = Some("stopped by user".to_string());
        (TaskRunStatus::Cancelled, "cancelled", why)
    } else if let Some(e) = &out.error {
        (TaskRunStatus::Failed, "failed", Some(e.clone()))
    } else {
        (TaskRunStatus::Completed, "completed", None)
    };
    run.status = status;
    run.finished_at_ms = Some(now_ms());
    run.error = error.clone();
    chat.store.upsert_run(id, run.clone())?;

    let mut text = out.text.trim().to_string();
    if text.is_empty() {
        text = error.clone().unwrap_or("(no response text)".into());
    } else if out.tools_unconfirmed {
        text.push_str("\n\n(EAK's tools were still starting when this reply began, and none was used: it may not reflect the open project.)");
    }
    let answer = ConversationMessage {
        agent_role: Some(role.clone()),
        tool_calls: calls,
        agent_proposals: proposals.clone(),
        outcome: Some(outcome.into()),
        error: error.clone(),
        ..message(MessageRole::Assistant, text.clone())
    };
    // The provider-neutral transcript keeps this turn, so another model can carry on from here.
    let mut transcript = before.transcript.clone();
    if status == TaskRunStatus::Completed || !out.text.trim().is_empty() {
        transcript.push(ChatMessage::User {
            text: prompt.to_string(),
        });
        transcript.push(ChatMessage::Assistant {
            text,
            tool_calls: vec![],
            raw: None,
        });
    }
    let stored = chat
        .store
        .append_message(id, answer.clone(), Some(transcript), Some(revision))?;
    if let Some(session_id) = out.session_id.filter(|_| !msg.no_tools) {
        let next = AgentSession {
            tool: tool.id().into(),
            session_id,
            messages: stored.messages.len(),
        };
        chat.store.set_agent_session(id, Some(next))?;
    }
    if let (Some(m), false) = (chat.memory.as_ref(), proposals.is_empty()) {
        let line = format!("{label} proposed changes for review (r{revision})");
        let _ = m.record_progress(&project_id, &line);
    }

    let conversation = Box::new(stored.clone());
    send(match (status, error) {
        (TaskRunStatus::Completed, _) => ChatEventKind::RunCompleted {
            message: Box::new(answer.clone()),
            conversation,
        },
        (TaskRunStatus::Cancelled, _) => ChatEventKind::RunCancelled { conversation },
        (_, error) => ChatEventKind::RunFailed {
            error: error.unwrap_or_else(|| "run failed".into()),
            conversation,
        },
    });
    Ok(ChatSendResult {
        conversation: stored,
        message: answer,
        proposal: None,
        run,
        auth_failure: out.auth_failed.then(|| AuthFailure {
            tool: tool.id().into(),
            label: label.into(),
            key_variables: eak_agents::set_key_variables(tool),
            own_sign_in: msg.own_sign_in,
        }),
    })
}

/// The panel's events for one CLI event, keeping the record of its tool calls.
fn to_events(ev: &ChatEvent, calls: &mut Vec<ToolCallRecord>) -> Vec<ChatEventKind> {
    match ev {
        ChatEvent::TextDelta(t) => vec![ChatEventKind::TextDelta { text: t.clone() }],
        ChatEvent::ThinkingDelta(t) => vec![ChatEventKind::ThinkingDelta { text: t.clone() }],
        ChatEvent::ToolStarted { id, name, input } => {
            calls.push(ToolCallRecord {
                id: id.clone(),
                name: name.clone(),
                is_error: false,
                input_preview: input.clone(),
                summary: String::new(),
            });
            vec![
                ChatEventKind::ToolCallStarted {
                    id: id.clone(),
                    name: name.clone(),
                },
                ChatEventKind::ToolCallInput {
                    call_id: id.clone(),
                    name: name.clone(),
                    input_preview: input.clone(),
                },
            ]
        }
        ChatEvent::ToolFinished {
            id,
            is_error,
            summary,
        } => {
            let Some(call) = calls.iter_mut().rev().find(|c| c.id == *id) else {
                return vec![];
            };
            call.is_error = *is_error;
            call.summary = summary.clone();
            vec![
                ChatEventKind::ToolCallOutput {
                    call_id: id.clone(),
                    name: call.name.clone(),
                    is_error: *is_error,
                    summary: summary.clone(),
                },
                ChatEventKind::ToolExecuted {
                    call_id: id.clone(),
                    name: call.name.clone(),
                    is_error: *is_error,
                },
            ]
        }
        _ => vec![],
    }
}
