//! Conversational agent orchestration IPC (Phase 1-4).
//!
//! Connects the desktop Agents workspace to `eak_harness::conversation` (persistence,
//! task planning, dependency/write-scope scheduling, restart reconciliation) and
//! `eak_intelligence::Agent::run_streaming` (streaming multi-turn loop over EAK's typed tools).

use crate::ai::{AiProposal, AiState, AGENT_NAME};
use crate::models::ModelSettings;
use crate::Session;
use eak_core::Project;
use eak_harness::conversation::{
    classify_request_domain, plan_tasks, ready_task_indices, Conversation, ConversationMessage,
    ConversationStore, ConversationSummary, MessageRole, OrchestratedTask, OrchestratedTaskStatus,
    TaskRunRecord, TaskRunStatus, ToolCallRecord,
};
use eak_harness::memory::{ProjectMemory, ProjectMemoryStore};
use eak_intelligence::{
    Agent, AgentConfig, AgentEvent, AgentMode, AgentOutcome, AgentStreamEvent, CancelToken,
    DenyAll, Provider, StreamEvent,
};
use eak_runtime::{Actor, Approval, Engine, OperationClass};
use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

pub const CHAT_EVENT: &str = "eak://chat-event";

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_id(prefix: &str) -> String {
    format!(
        "{prefix}_{}_{}",
        now_ms(),
        NEXT_ID.fetch_add(1, Ordering::Relaxed)
    )
}

pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

pub struct ChatState {
    pub store: ConversationStore,
    pub memory: Option<ProjectMemoryStore>,
    cancellations: Mutex<HashMap<String, CancelToken>>,
}

impl ChatState {
    pub fn system(dir: Option<PathBuf>) -> Result<Self, String> {
        let memory = match dir.as_deref() {
            Some(d) => Some(ProjectMemoryStore::open(d)?),
            None => None,
        };
        Ok(Self {
            store: ConversationStore::open(dir)?,
            memory,
            cancellations: Mutex::new(HashMap::new()),
        })
    }

    pub fn in_memory() -> Self {
        Self {
            store: ConversationStore::in_memory(),
            memory: None,
            cancellations: Mutex::new(HashMap::new()),
        }
    }

    pub(crate) fn register_cancel(&self, conversation_id: &str) -> CancelToken {
        let tok = CancelToken::new();
        if let Ok(mut map) = self.cancellations.lock() {
            map.insert(conversation_id.to_string(), tok.clone());
        }
        tok
    }

    pub(crate) fn clear_cancel(&self, conversation_id: &str) {
        if let Ok(mut map) = self.cancellations.lock() {
            map.remove(conversation_id);
        }
    }

    pub fn cancel(&self, conversation_id: &str) -> bool {
        if let Ok(map) = self.cancellations.lock() {
            if let Some(tok) = map.get(conversation_id) {
                tok.cancel();
                return true;
            }
        }
        false
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatEventKind {
    RunStarted {
        domain: String,
        tasks: Vec<OrchestratedTask>,
    },
    TaskUpdated {
        task: OrchestratedTask,
    },
    TextDelta {
        text: String,
    },
    ThinkingDelta {
        text: String,
    },
    ToolCallStarted {
        id: String,
        name: String,
    },
    ToolCallInput {
        call_id: String,
        name: String,
        input_preview: String,
    },
    ToolCallOutput {
        call_id: String,
        name: String,
        is_error: bool,
        summary: String,
    },
    ToolExecuted {
        call_id: String,
        name: String,
        is_error: bool,
    },
    PlanStepRecorded {
        step: usize,
        command: String,
    },
    RevisionApplied {
        revision_before: u64,
        revision_after: u64,
    },
    ProposalCreated {
        proposal: AiProposal,
    },
    RunCompleted {
        message: Box<ConversationMessage>,
        conversation: Box<Conversation>,
    },
    RunFailed {
        error: String,
        conversation: Box<Conversation>,
    },
    RunCancelled {
        conversation: Box<Conversation>,
    },
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatEventPayload {
    pub conversation_id: String,
    pub run_id: String,
    pub project_id: Option<String>,
    pub event: ChatEventKind,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChatSendResult {
    pub conversation: Conversation,
    pub message: ConversationMessage,
    pub proposal: Option<AiProposal>,
    pub run: TaskRunRecord,
    /// Set when a CLI's key or sign-in was refused.
    pub auth_failure: Option<crate::cli_chat::AuthFailure>,
}

pub fn send_message_with_provider(
    s: &Session,
    ai: &AiState,
    chat: &ChatState,
    conversation_id: &str,
    prompt: &str,
    provider: Box<dyn Provider>,
    provider_id: Option<String>,
    model: Option<String>,
    mode: AgentMode,
    mut emit: impl FnMut(ChatEventPayload),
) -> Result<ChatSendResult, String> {
    if prompt.trim().is_empty() {
        return Err("empty message".into());
    }
    let existing = chat.store.get(conversation_id)?;
    let (project_id, project_name, project_dir, revision_before, mut engine_copy) = match s
        .with_engine(|e| {
            let p = e.project();
            (
                Some(p.id.clone()),
                Some(p.name.clone()),
                e.dir().map(|d| d.display().to_string()),
                p.revision,
                Engine::in_memory(p.clone()),
            )
        }) {
        Ok(tuple) => tuple,
        Err(_) => (
            None,
            None,
            None,
            0,
            Engine::in_memory(Project::new("No project open")),
        ),
    };
    if existing.summary.project_id.is_none() && project_id.is_some() {
        let _ = chat.store.bind_project(
            conversation_id,
            project_id.clone(),
            project_name,
            project_dir.clone(),
        );
    }
    if provider_id.is_some() || model.is_some() {
        let _ = chat
            .store
            .set_model(conversation_id, provider_id.clone(), model.clone());
    }
    let _ = chat.store.pop_failed_turn(conversation_id, prompt);
    let prior_transcript = existing.transcript.clone();

    let user_msg = ConversationMessage {
        id: next_id("msg"),
        role: MessageRole::User,
        text: prompt.trim().to_string(),
        timestamp_ms: now_ms(),
        provider_id: provider_id.clone(),
        model: model.clone(),
        agent_role: Some("engineer".into()),
        tool_calls: vec![],
        proposal_ids: vec![],
        agent_proposals: vec![],
        outcome: None,
        error: None,
        revision_before: Some(revision_before),
        revision_after: Some(revision_before),
    };
    chat.store
        .append_message(conversation_id, user_msg, None, Some(revision_before))?;

    let run_id = next_id("run");
    let domain = classify_request_domain(prompt).to_string();
    let mut tasks = plan_tasks(prompt, revision_before, model.as_deref());
    let mut run_rec = TaskRunRecord {
        run_id: run_id.clone(),
        conversation_id: conversation_id.to_string(),
        project_id: project_id.clone(),
        base_revision: revision_before,
        status: TaskRunStatus::Running,
        domain: domain.clone(),
        tasks: tasks.clone(),
        started_at_ms: now_ms(),
        finished_at_ms: None,
        error: None,
    };
    chat.store.upsert_run(conversation_id, run_rec.clone())?;

    let mut send_ev = |kind: ChatEventKind| {
        emit(ChatEventPayload {
            conversation_id: conversation_id.to_string(),
            run_id: run_id.clone(),
            project_id: project_id.clone(),
            event: kind,
        });
    };

    send_ev(ChatEventKind::RunStarted {
        domain: domain.clone(),
        tasks: tasks.clone(),
    });

    // Mark initial ready task(s) as Running in the task plan.
    for idx in ready_task_indices(&tasks, 1) {
        tasks[idx].status = OrchestratedTaskStatus::Running;
        send_ev(ChatEventKind::TaskUpdated {
            task: tasks[idx].clone(),
        });
    }
    run_rec.tasks = tasks.clone();
    let _ = chat.store.upsert_run(conversation_id, run_rec.clone());

    let cancel = chat.register_cancel(conversation_id);
    let mut suffix_parts: Vec<String> = Vec::new();
    if project_id.is_none() {
        suffix_parts.push("Note: No EAK project is currently open. Answer general electronics engineering questions honestly and inform the user when a command requires opening a project first.".to_string());
    } else if tasks.len() > 1 {
        let plan_lines: Vec<String> = tasks
            .iter()
            .map(|t| format!("- [{}] {} ({:?})", t.id, t.title, t.role))
            .collect();
        suffix_parts.push(format!(
            "Orchestrated task plan (domain: {domain}):\n{}\nExecute the required read/check/proposal steps in order.",
            plan_lines.join("\n")
        ));
    }
    if let (Some(pid), Some(mem_store)) = (project_id.as_deref(), chat.memory.as_ref()) {
        if let Ok(mem) = mem_store.get(pid) {
            let formatted = mem.format_for_prompt();
            if !formatted.is_empty() {
                suffix_parts.push(formatted);
            }
        }
    }
    if let Some(dir) = project_dir.as_deref() {
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut names: Vec<String> = rd
                .flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_string_lossy().to_string();
                    if matches!(n.as_str(), ".git" | "target" | "node_modules") {
                        None
                    } else if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        Some(format!("{n}/"))
                    } else {
                        Some(n)
                    }
                })
                .take(40)
                .collect();
            names.sort();
            if !names.is_empty() {
                suffix_parts.push(format!(
                    "Project workspace files (use list_project_files / read_project_file to inspect): {}",
                    names.join(", ")
                ));
            }
        }
    }
    let system_suffix = (!suffix_parts.is_empty()).then(|| suffix_parts.join("\n\n"));

    let pre_authorization = (mode == AgentMode::Autonomous).then(|| Approval {
        approved_by: Actor::human().label(),
        max_class: OperationClass::EngineeringImpacting,
        note: "Scoped autonomous mode in Agents workspace (non-destructive)".into(),
    });
    let max_turns = if mode == AgentMode::Autonomous {
        96
    } else {
        32
    };

    let mut agent = Agent::with_transcript(
        provider,
        AgentConfig {
            name: AGENT_NAME.into(),
            mode,
            pre_authorization,
            max_turns,
            system_suffix,
            project_root: project_dir.as_deref().map(PathBuf::from),
            ..AgentConfig::default()
        },
        existing.transcript,
    );

    let mut tool_records: Vec<ToolCallRecord> = Vec::new();
    let mut tool_inputs: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut tool_summaries: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let mut last_live_rev = revision_before;
    let mut handle_stream = |ev: AgentStreamEvent| match ev {
        AgentStreamEvent::Stream(StreamEvent::TextDelta { text }) => {
            send_ev(ChatEventKind::TextDelta { text });
        }
        AgentStreamEvent::Stream(StreamEvent::ThinkingDelta { text }) => {
            send_ev(ChatEventKind::ThinkingDelta { text });
        }
        AgentStreamEvent::Stream(StreamEvent::ToolCallStarted { id, name }) => {
            send_ev(ChatEventKind::ToolCallStarted { id, name });
        }
        AgentStreamEvent::Lifecycle(AgentEvent::ToolStarting {
            call_id,
            name,
            input_preview,
        }) => {
            tool_inputs.insert(call_id.clone(), input_preview.clone());
            send_ev(ChatEventKind::ToolCallInput {
                call_id,
                name,
                input_preview,
            });
        }
        AgentStreamEvent::Lifecycle(AgentEvent::ToolOutput {
            call_id,
            name,
            is_error,
            summary,
        }) => {
            tool_summaries.insert(call_id.clone(), summary.clone());
            send_ev(ChatEventKind::ToolCallOutput {
                call_id,
                name,
                is_error,
                summary,
            });
        }
        AgentStreamEvent::Lifecycle(AgentEvent::ToolExecuted {
            call_id,
            name,
            is_error,
        }) => {
            let input_preview = tool_inputs.remove(&call_id).unwrap_or_default();
            let summary = tool_summaries.remove(&call_id).unwrap_or_default();
            tool_records.push(ToolCallRecord {
                id: call_id.clone(),
                name: name.clone(),
                is_error,
                input_preview,
                summary,
            });
            send_ev(ChatEventKind::ToolExecuted {
                call_id,
                name,
                is_error,
            });
        }
        AgentStreamEvent::Lifecycle(AgentEvent::PlanStepRecorded { step, command }) => {
            send_ev(ChatEventKind::PlanStepRecorded { step, command });
        }
        AgentStreamEvent::Lifecycle(AgentEvent::CommandApplied { revision_after, .. }) => {
            if mode == AgentMode::Autonomous && revision_after > last_live_rev {
                send_ev(ChatEventKind::RevisionApplied {
                    revision_before: last_live_rev,
                    revision_after,
                });
                last_live_rev = revision_after;
            }
        }
        AgentStreamEvent::Lifecycle(_) => {}
    };
    let run = if mode == AgentMode::Autonomous && project_id.is_some() {
        s.with_engine(|live| {
            agent.run_streaming(live, prompt, &mut DenyAll, &cancel, &mut handle_stream)
        })?
    } else {
        agent.run_streaming(
            &mut engine_copy,
            prompt,
            &mut DenyAll,
            &cancel,
            &mut handle_stream,
        )
    };
    chat.clear_cancel(conversation_id);

    let proposal = if !run.plan.is_empty() {
        let p = ai.record_plan(
            run.provider.clone(),
            run.outcome.clone(),
            run.final_text.clone(),
            revision_before,
            run.plan.clone(),
        )?;
        send_ev(ChatEventKind::ProposalCreated {
            proposal: p.clone(),
        });
        Some(p)
    } else {
        None
    };

    let (run_status, outcome_label, error_text) = match &run.outcome {
        AgentOutcome::Completed => (TaskRunStatus::Completed, "completed", None),
        AgentOutcome::TurnLimitReached => (
            TaskRunStatus::Completed,
            "turn_limit_reached",
            Some("turn limit reached".into()),
        ),
        AgentOutcome::Cancelled => (
            TaskRunStatus::Cancelled,
            "cancelled",
            Some("stopped by user".into()),
        ),
        AgentOutcome::Refused => (
            TaskRunStatus::Failed,
            "refused",
            Some("provider refused the request".into()),
        ),
        AgentOutcome::ProviderFailed(err) => {
            let msg = if err.contains("HTTP 404") {
                format!(
                    "{err} (check that the selected model is supported by the selected provider)"
                )
            } else {
                err.clone()
            };
            (TaskRunStatus::Failed, "failed", Some(msg))
        }
    };

    let final_task_status = match run_status {
        TaskRunStatus::Completed => OrchestratedTaskStatus::Completed,
        TaskRunStatus::Cancelled => OrchestratedTaskStatus::Cancelled,
        _ => OrchestratedTaskStatus::Failed,
    };
    for t in &mut tasks {
        t.status = final_task_status;
        t.revision_after = Some(run.revision_after);
        if let Some(ref e) = error_text {
            t.error = Some(e.clone());
        }
        send_ev(ChatEventKind::TaskUpdated { task: t.clone() });
    }

    run_rec.status = run_status;
    run_rec.tasks = tasks;
    run_rec.finished_at_ms = Some(now_ms());
    run_rec.error = error_text.clone();
    chat.store.upsert_run(conversation_id, run_rec.clone())?;

    let assistant_text = if !run.final_text.trim().is_empty() {
        run.final_text.clone()
    } else if let Some(ref err) = error_text {
        err.clone()
    } else {
        "(no response text)".into()
    };

    let assistant_msg = ConversationMessage {
        id: next_id("msg"),
        role: MessageRole::Assistant,
        text: assistant_text,
        timestamp_ms: now_ms(),
        provider_id,
        model,
        agent_role: Some(existing.summary.lead_agent.clone()),
        tool_calls: tool_records,
        proposal_ids: proposal.iter().map(|p| p.id).collect(),
        agent_proposals: vec![],
        outcome: Some(outcome_label.into()),
        error: error_text.clone(),
        revision_before: Some(revision_before),
        revision_after: Some(run.revision_after),
    };

    let next_transcript = match run_status {
        TaskRunStatus::Completed => agent.transcript().to_vec(),
        _ if !assistant_msg.tool_calls.is_empty() || run.revision_after > revision_before => {
            let mut t = prior_transcript;
            t.push(eak_intelligence::message::ChatMessage::User {
                text: prompt.trim().to_string(),
            });
            let steps_summary: Vec<String> = assistant_msg
                .tool_calls
                .iter()
                .take(24)
                .map(|r| {
                    let status = if r.is_error { "error" } else { "ok" };
                    format!("{} ({}): {}", r.name, status, r.summary)
                })
                .collect();
            let mut summary_text = format!(
                "Interrupted turn ({outcome_label}: {}). Revision moved r{revision_before} -> r{}. Executed {} tool call(s):\n- {}",
                error_text.as_deref().unwrap_or("stopped"),
                run.revision_after,
                assistant_msg.tool_calls.len(),
                steps_summary.join("\n- ")
            );
            if !run.final_text.trim().is_empty() {
                summary_text.push_str("\n\nPartial response:\n");
                summary_text.push_str(run.final_text.trim());
            }
            t.push(eak_intelligence::message::ChatMessage::Assistant {
                text: summary_text,
                tool_calls: vec![],
                raw: None,
            });
            t
        }
        _ => prior_transcript,
    };
    let updated_conv = chat.store.append_message(
        conversation_id,
        assistant_msg.clone(),
        Some(next_transcript),
        Some(run.revision_after),
    )?;

    if matches!(run.outcome, AgentOutcome::Completed) {
        if let (Some(pid), Some(mem_store)) = (project_id.as_deref(), chat.memory.as_ref()) {
            if run.revision_after > revision_before {
                let _ = mem_store.record_progress(
                    pid,
                    &format!(
                        "Applied changes r{revision_before} -> r{}",
                        run.revision_after
                    ),
                );
            } else if let Some(ref p) = proposal {
                let _ = mem_store.record_progress(
                    pid,
                    &format!(
                        "Proposed {} step(s) (#{}, r{revision_before})",
                        p.steps.len(),
                        p.id
                    ),
                );
            }
        }
    }

    match run_status {
        TaskRunStatus::Completed => {
            send_ev(ChatEventKind::RunCompleted {
                message: Box::new(assistant_msg.clone()),
                conversation: Box::new(updated_conv.clone()),
            });
        }
        TaskRunStatus::Cancelled => {
            send_ev(ChatEventKind::RunCancelled {
                conversation: Box::new(updated_conv.clone()),
            });
        }
        _ => {
            send_ev(ChatEventKind::RunFailed {
                error: error_text.unwrap_or_else(|| "run failed".into()),
                conversation: Box::new(updated_conv.clone()),
            });
        }
    }

    Ok(ChatSendResult {
        conversation: updated_conv,
        message: assistant_msg,
        proposal,
        run: run_rec,
        auth_failure: None,
    })
}

pub mod cmd {
    use super::*;
    use crate::agents::AgentsState;
    use crate::cli_chat::{cli_tool, send_message_with_cli, CliMessage};
    use tauri::{AppHandle, Emitter, State};

    type R<T> = Result<T, String>;

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_list_conversations(
        chat: State<'_, ChatState>,
        project_id: Option<String>,
        query: Option<String>,
    ) -> R<Vec<ConversationSummary>> {
        chat.store.list(project_id.as_deref(), query.as_deref())
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_create_conversation(
        chat: State<'_, ChatState>,
        session: State<'_, Session>,
        models: State<'_, ModelSettings>,
        title: Option<String>,
        provider_id: Option<String>,
        model: Option<String>,
    ) -> R<Conversation> {
        let (pid, pname, pdir) = session
            .with_engine(|e| {
                let p = e.project();
                (
                    Some(p.id.clone()),
                    Some(p.name.clone()),
                    e.dir().map(|d| d.display().to_string()),
                )
            })
            .unwrap_or((None, None, None));
        let (resolved_pid, resolved_model) = if provider_id.is_some() {
            (provider_id, model)
        } else if let Ok(list) = models.list() {
            if let Some(def) = list.iter().find(|p| p.is_default).or_else(|| list.first()) {
                (
                    Some(def.profile.id.clone()),
                    model.or_else(|| {
                        def.profile
                            .model
                            .as_deref()
                            .map(str::trim)
                            .filter(|m| !m.is_empty())
                            .map(str::to_string)
                    }),
                )
            } else {
                (None, model)
            }
        } else {
            (None, model)
        };
        chat.store.create(
            title.as_deref(),
            pid,
            pname,
            pdir,
            resolved_pid,
            resolved_model,
        )
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_get_conversation(chat: State<'_, ChatState>, id: String) -> R<Conversation> {
        chat.store.get(&id)
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_rename_conversation(
        chat: State<'_, ChatState>,
        id: String,
        title: String,
    ) -> R<ConversationSummary> {
        chat.store.rename(&id, &title)
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_delete_conversation(chat: State<'_, ChatState>, id: String) -> R<()> {
        chat.store.delete(&id)
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_set_model(
        chat: State<'_, ChatState>,
        id: String,
        provider_id: Option<String>,
        model: Option<String>,
    ) -> R<ConversationSummary> {
        chat.store.set_model(&id, provider_id, model)
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_set_mode(
        chat: State<'_, ChatState>,
        id: String,
        mode: AgentMode,
    ) -> R<ConversationSummary> {
        chat.store.set_mode(&id, mode)
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_set_lead_agent(
        chat: State<'_, ChatState>,
        id: String,
        lead_agent: String,
    ) -> R<ConversationSummary> {
        chat.store.set_lead_agent(&id, &lead_agent)
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_send_message(
        app: AppHandle,
        session: State<'_, Session>,
        ai: State<'_, AiState>,
        models: State<'_, ModelSettings>,
        agents: State<'_, AgentsState>,
        chat: State<'_, ChatState>,
        conversation_id: String,
        prompt: String,
        provider_id: Option<String>,
        model: Option<String>,
        mode: Option<AgentMode>,
        connect_tools: Option<bool>,
        without_tools: Option<bool>,
        own_sign_in: Option<bool>,
    ) -> R<ChatSendResult> {
        let conv = chat.store.get(&conversation_id)?;
        // A model belongs to its provider: the stored one applies only when neither is named.
        let (eff_provider_id, eff_model) = match provider_id {
            Some(p) => (Some(p), model),
            None => (conv.summary.provider_id, model.or(conv.summary.model)),
        };
        if let Some(tool) = cli_tool(eff_provider_id.as_deref()) {
            let msg = CliMessage {
                conversation_id: &conversation_id,
                prompt: &prompt,
                tool,
                model: eff_model.as_deref(),
                connect: connect_tools.unwrap_or(false),
                no_tools: without_tools.unwrap_or(false),
                own_sign_in: own_sign_in.unwrap_or(false),
            };
            return send_message_with_cli(&session, &agents, &chat, &msg, |payload| {
                let _ = app.emit(CHAT_EVENT, &payload);
            });
        }
        let eff_mode = mode.unwrap_or(conv.summary.agent_mode);
        let provider = models
            .resolve(eff_provider_id.as_deref(), eff_model.as_deref())
            .map_err(|e| {
                format!("Model provider is not ready: {e}. Open Model settings to configure it.")
            })?;
        let project_dir_for_sync = session
            .with_engine(|e| e.dir().map(|p| p.display().to_string()))
            .ok()
            .flatten();
        let res = super::send_message_with_provider(
            &session,
            &ai,
            &chat,
            &conversation_id,
            &prompt,
            provider,
            eff_provider_id,
            eff_model,
            eff_mode,
            |payload| {
                if let ChatEventKind::RevisionApplied {
                    revision_before,
                    revision_after,
                } = payload.event
                {
                    if let Some(pid) = payload.project_id.clone() {
                        let ch = crate::sync::RevisionChange {
                            project_id: pid,
                            dir: project_dir_for_sync.clone(),
                            revision_before,
                            revision_after,
                            source: "agent".into(),
                            session_id: None,
                            areas: vec![],
                        };
                        let _ = app.emit(crate::sync::REVISION_EVENT, &ch);
                    }
                    return;
                }
                let _ = app.emit(CHAT_EVENT, &payload);
            },
        )?;
        if res.run.tasks.iter().any(|t| {
            t.revision_after
                .is_some_and(|after| after > res.run.base_revision)
        }) {
            if let Ok(Some(ch)) = session.with_engine(|e| {
                crate::sync::revision_change(e, res.run.base_revision, "agent", None)
            }) {
                let _ = app.emit(crate::sync::REVISION_EVENT, &ch);
            }
        }
        Ok(res)
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn chat_stop_generation(chat: State<'_, ChatState>, conversation_id: String) -> R<bool> {
        Ok(chat.cancel(&conversation_id))
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn project_memory_get(chat: State<'_, ChatState>, project_id: String) -> R<ProjectMemory> {
        match chat.memory.as_ref() {
            Some(store) => store.get(&project_id),
            None => Ok(ProjectMemory::empty(project_id)),
        }
    }

    #[tauri::command(async, rename_all = "snake_case")]
    pub fn project_memory_save(
        chat: State<'_, ChatState>,
        memory: ProjectMemory,
    ) -> R<ProjectMemory> {
        match chat.memory.as_ref() {
            Some(store) => store.save(memory),
            None => Ok(memory),
        }
    }
}

pub const CHAT_COMMANDS: [&str; 10] = [
    "chat_list_conversations",
    "chat_create_conversation",
    "chat_get_conversation",
    "chat_rename_conversation",
    "chat_delete_conversation",
    "chat_set_model",
    "chat_set_mode",
    "chat_set_lead_agent",
    "chat_send_message",
    "chat_stop_generation",
];
