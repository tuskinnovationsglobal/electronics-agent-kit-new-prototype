//! Persistent conversational orchestration & task supervision (ADR-0053, ADR-0058).
//!
//! Stores user conversations, multi-turn `eak-intelligence` transcripts, task runs,
//! tool-call records and proposal references in `<app_data>/conversations/` (never inside
//! authoritative project folders and never storing API keys).

use crate::task_graph::{Role, WriteScope};
use eak_intelligence::{AgentMode, ChatMessage};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageRole {
    User,
    Assistant,
    System,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolCallRecord {
    pub id: String,
    pub name: String,
    pub is_error: bool,
    #[serde(default)]
    pub input_preview: String,
    #[serde(default)]
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationMessage {
    pub id: String,
    pub role: MessageRole,
    pub text: String,
    pub timestamp_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_role: Option<String>,
    #[serde(default)]
    pub tool_calls: Vec<ToolCallRecord>,
    #[serde(default)]
    pub proposal_ids: Vec<u64>,
    /// Ids of the harness proposals (`<project>/proposals/`) a coding-agent CLI made in this turn.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_proposals: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outcome: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_after: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskRunStatus {
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Stale,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OrchestratedTaskStatus {
    Pending,
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Invalidated,
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OrchestratedTask {
    pub id: String,
    pub title: String,
    pub role: Role,
    pub write_scope: WriteScope,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub status: OrchestratedTaskStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assigned_model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_before: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision_after: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRunRecord {
    pub run_id: String,
    pub conversation_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub base_revision: u64,
    pub status: TaskRunStatus,
    pub domain: String,
    #[serde(default)]
    pub tasks: Vec<OrchestratedTask>,
    pub started_at_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConversationSummary {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_dir: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub agent_mode: AgentMode,
    pub lead_agent: String,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
    pub message_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_run_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_revision: Option<u64>,
}

/// The session a coding-agent CLI keeps for a conversation, to resume it on the next turn (ADR-0075).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSession {
    /// EAK's id of the tool (`claude`, `codex`).
    pub tool: String,
    pub session_id: String,
    /// How many of the conversation's messages the session knows; later ones came from another
    /// agent or model and are repeated to it.
    pub messages: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Conversation {
    pub summary: ConversationSummary,
    #[serde(default)]
    pub messages: Vec<ConversationMessage>,
    /// Multi-turn provider-neutral transcript used by `eak_intelligence::Agent`.
    #[serde(default)]
    pub transcript: Vec<ChatMessage>,
    #[serde(default)]
    pub runs: Vec<TaskRunRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_session: Option<AgentSession>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ConversationIndex {
    conversations: Vec<ConversationSummary>,
}

fn atomic_write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("could not create directory {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension(format!("tmp.{}", Uuid::new_v4()));
    let json = serde_json::to_vec_pretty(value)
        .map_err(|e| format!("could not serialize {}: {e}", path.display()))?;
    {
        let mut f = fs::File::create(&tmp)
            .map_err(|e| format!("could not create {}: {e}", tmp.display()))?;
        f.write_all(&json)
            .and_then(|_| f.sync_all())
            .map_err(|e| format!("could not write {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, path).map_err(|e| format!("could not save {}: {e}", path.display()))
}

fn validate_id(id: &str) -> Result<(), String> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("invalid conversation id '{id}'"));
    }
    Ok(())
}

/// Thread-safe persistent store for conversations and task runs.
pub struct ConversationStore {
    root: Option<PathBuf>,
    guard: Mutex<BTreeMap<String, Conversation>>,
}

impl ConversationStore {
    /// Open or create the store at `root`, reconciling any interrupted runs from a prior crash/close.
    pub fn open(root: Option<PathBuf>) -> Result<Self, String> {
        let mut map = BTreeMap::new();
        if let Some(ref dir) = root {
            fs::create_dir_all(dir)
                .map_err(|e| format!("could not create conversation dir {}: {e}", dir.display()))?;
            let index_path = dir.join("index.json");
            if index_path.exists() {
                let raw = fs::read_to_string(&index_path)
                    .map_err(|e| format!("could not read {}: {e}", index_path.display()))?;
                let index: ConversationIndex = serde_json::from_str(&raw)
                    .map_err(|e| format!("corrupt conversation index: {e}"))?;
                for summary in index.conversations {
                    let conv_path = dir.join(format!("{}.json", summary.id));
                    if conv_path.exists() {
                        if let Ok(craw) = fs::read_to_string(&conv_path) {
                            if let Ok(mut conv) = serde_json::from_str::<Conversation>(&craw) {
                                reconcile_conversation(&mut conv);
                                let _ = atomic_write_json(&conv_path, &conv);
                                map.insert(conv.summary.id.clone(), conv);
                            }
                        }
                    }
                }
            }
        }
        let store = Self {
            root,
            guard: Mutex::new(map),
        };
        store.write_index()?;
        Ok(store)
    }

    pub fn in_memory() -> Self {
        Self {
            root: None,
            guard: Mutex::new(BTreeMap::new()),
        }
    }

    fn persist_one(&self, conv: &Conversation) -> Result<(), String> {
        if let Some(ref dir) = self.root {
            let path = dir.join(format!("{}.json", conv.summary.id));
            atomic_write_json(&path, conv)?;
        }
        Ok(())
    }

    fn write_index(&self) -> Result<(), String> {
        let Some(ref dir) = self.root else {
            return Ok(());
        };
        let map = self
            .guard
            .lock()
            .map_err(|_| "conversation store poisoned".to_string())?;
        let mut summaries: Vec<ConversationSummary> =
            map.values().map(|c| c.summary.clone()).collect();
        summaries.sort_by_key(|s| std::cmp::Reverse(s.updated_at_ms));
        atomic_write_json(
            &dir.join("index.json"),
            &ConversationIndex {
                conversations: summaries,
            },
        )
    }

    pub fn create(
        &self,
        title: Option<&str>,
        project_id: Option<String>,
        project_name: Option<String>,
        project_dir: Option<String>,
        provider_id: Option<String>,
        model: Option<String>,
    ) -> Result<Conversation, String> {
        let now = now_ms();
        let id = format!("conv_{}", Uuid::new_v4().simple());
        let clean_title = title
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .unwrap_or("New engineering conversation")
            .to_string();
        let conv = Conversation {
            summary: ConversationSummary {
                id: id.clone(),
                title: clean_title,
                project_id,
                project_name,
                project_dir,
                provider_id,
                model,
                agent_mode: AgentMode::Manual,
                lead_agent: "lead".to_string(),
                created_at_ms: now,
                updated_at_ms: now,
                message_count: 0,
                active_run_id: None,
                last_revision: None,
            },
            messages: vec![],
            transcript: vec![],
            runs: vec![],
            agent_session: None,
        };
        {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            self.persist_one(&conv)?;
            map.insert(id, conv.clone());
        }
        self.write_index()?;
        Ok(conv)
    }

    pub fn list(
        &self,
        project_id: Option<&str>,
        query: Option<&str>,
    ) -> Result<Vec<ConversationSummary>, String> {
        let map = self
            .guard
            .lock()
            .map_err(|_| "conversation store poisoned".to_string())?;
        let q = query
            .map(|s| s.trim().to_ascii_lowercase())
            .unwrap_or_default();
        let mut out: Vec<ConversationSummary> = map
            .values()
            .filter(|c| match project_id {
                Some(pid) => c.summary.project_id.as_deref() == Some(pid),
                None => true,
            })
            .filter(|c| {
                if q.is_empty() {
                    return true;
                }
                c.summary.title.to_ascii_lowercase().contains(&q)
                    || c.messages
                        .iter()
                        .any(|m| m.text.to_ascii_lowercase().contains(&q))
            })
            .map(|c| c.summary.clone())
            .collect();
        out.sort_by_key(|s| std::cmp::Reverse(s.updated_at_ms));
        Ok(out)
    }

    pub fn get(&self, id: &str) -> Result<Conversation, String> {
        validate_id(id)?;
        let map = self
            .guard
            .lock()
            .map_err(|_| "conversation store poisoned".to_string())?;
        map.get(id)
            .cloned()
            .ok_or_else(|| format!("conversation '{id}' not found"))
    }

    pub fn rename(&self, id: &str, title: &str) -> Result<ConversationSummary, String> {
        validate_id(id)?;
        let clean = title.trim();
        if clean.is_empty() {
            return Err("conversation title cannot be empty".into());
        }
        let summary = {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            let conv = map
                .get_mut(id)
                .ok_or_else(|| format!("conversation '{id}' not found"))?;
            conv.summary.title = clean.to_string();
            conv.summary.updated_at_ms = now_ms();
            self.persist_one(conv)?;
            conv.summary.clone()
        };
        self.write_index()?;
        Ok(summary)
    }

    pub fn delete(&self, id: &str) -> Result<(), String> {
        validate_id(id)?;
        {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            if map.remove(id).is_none() {
                return Err(format!("conversation '{id}' not found"));
            }
            if let Some(ref dir) = self.root {
                let p = dir.join(format!("{id}.json"));
                if p.exists() {
                    fs::remove_file(&p)
                        .map_err(|e| format!("could not delete {}: {e}", p.display()))?;
                }
            }
        }
        self.write_index()?;
        Ok(())
    }

    pub fn set_model(
        &self,
        id: &str,
        provider_id: Option<String>,
        model: Option<String>,
    ) -> Result<ConversationSummary, String> {
        validate_id(id)?;
        let summary = {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            let conv = map
                .get_mut(id)
                .ok_or_else(|| format!("conversation '{id}' not found"))?;
            conv.summary.provider_id = provider_id;
            conv.summary.model = model;
            conv.summary.updated_at_ms = now_ms();
            self.persist_one(conv)?;
            conv.summary.clone()
        };
        self.write_index()?;
        Ok(summary)
    }

    pub fn bind_project(
        &self,
        id: &str,
        project_id: Option<String>,
        project_name: Option<String>,
        project_dir: Option<String>,
    ) -> Result<ConversationSummary, String> {
        validate_id(id)?;
        let summary = {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            let conv = map
                .get_mut(id)
                .ok_or_else(|| format!("conversation '{id}' not found"))?;
            if conv.summary.project_id.is_none() && project_id.is_some() {
                conv.summary.project_id = project_id;
                conv.summary.project_name = project_name;
                conv.summary.project_dir = project_dir;
                conv.summary.updated_at_ms = now_ms();
                self.persist_one(conv)?;
            }
            conv.summary.clone()
        };
        self.write_index()?;
        Ok(summary)
    }

    /// If the last turn ended with a failed assistant reply for `prompt`, remove that failed
    /// assistant + duplicate user message so retrying does not duplicate messages.
    pub fn pop_failed_turn(&self, id: &str, prompt: &str) -> Result<bool, String> {
        validate_id(id)?;
        let popped = {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            let conv = map
                .get_mut(id)
                .ok_or_else(|| format!("conversation '{id}' not found"))?;
            let len = conv.messages.len();
            let last_assistant = len.checked_sub(1).and_then(|i| conv.messages.get(i));
            let had_progress = last_assistant.is_some_and(|m| {
                !m.tool_calls.is_empty()
                    || m.revision_after
                        .zip(m.revision_before)
                        .is_some_and(|(after, before)| after > before)
            });
            let should_pop = len >= 2
                && !had_progress
                && conv.messages[len - 1].role == MessageRole::Assistant
                && conv.messages[len - 1].outcome.as_deref() == Some("failed")
                && conv.messages[len - 2].role == MessageRole::User
                && conv.messages[len - 2].text.trim() == prompt.trim();
            if should_pop {
                conv.messages.truncate(len - 2);
                conv.summary.message_count = conv.messages.len();
                conv.summary.updated_at_ms = now_ms();
                self.persist_one(conv)?;
            }
            should_pop
        };
        if popped {
            self.write_index()?;
        }
        Ok(popped)
    }

    pub fn set_mode(&self, id: &str, mode: AgentMode) -> Result<ConversationSummary, String> {
        validate_id(id)?;
        let summary = {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            let conv = map
                .get_mut(id)
                .ok_or_else(|| format!("conversation '{id}' not found"))?;
            conv.summary.agent_mode = mode;
            conv.summary.updated_at_ms = now_ms();
            self.persist_one(conv)?;
            conv.summary.clone()
        };
        self.write_index()?;
        Ok(summary)
    }

    pub fn set_lead_agent(
        &self,
        id: &str,
        lead_agent: &str,
    ) -> Result<ConversationSummary, String> {
        validate_id(id)?;
        let summary = {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            let conv = map
                .get_mut(id)
                .ok_or_else(|| format!("conversation '{id}' not found"))?;
            conv.summary.lead_agent = lead_agent.trim().to_string();
            conv.summary.updated_at_ms = now_ms();
            self.persist_one(conv)?;
            conv.summary.clone()
        };
        self.write_index()?;
        Ok(summary)
    }

    /// Remember (or forget) the CLI session that continues this conversation.
    pub fn set_agent_session(&self, id: &str, session: Option<AgentSession>) -> Result<(), String> {
        validate_id(id)?;
        let mut map = self
            .guard
            .lock()
            .map_err(|_| "conversation store poisoned".to_string())?;
        let conv = map
            .get_mut(id)
            .ok_or_else(|| format!("conversation '{id}' not found"))?;
        conv.agent_session = session;
        self.persist_one(conv)
    }

    pub fn append_message(
        &self,
        id: &str,
        message: ConversationMessage,
        transcript_update: Option<Vec<ChatMessage>>,
        last_revision: Option<u64>,
    ) -> Result<Conversation, String> {
        validate_id(id)?;
        let conv = {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            let conv = map
                .get_mut(id)
                .ok_or_else(|| format!("conversation '{id}' not found"))?;
            if conv.messages.is_empty()
                && message.role == MessageRole::User
                && conv.summary.title == "New engineering conversation"
            {
                let snippet: String = message.text.trim().chars().take(56).collect();
                if !snippet.is_empty() {
                    conv.summary.title = snippet;
                }
            }
            conv.messages.push(message);
            if let Some(t) = transcript_update {
                conv.transcript = t;
            }
            if let Some(rev) = last_revision {
                conv.summary.last_revision = Some(rev);
            }
            conv.summary.message_count = conv.messages.len();
            conv.summary.updated_at_ms = now_ms();
            self.persist_one(conv)?;
            conv.clone()
        };
        self.write_index()?;
        Ok(conv)
    }

    pub fn upsert_run(&self, id: &str, run: TaskRunRecord) -> Result<Conversation, String> {
        validate_id(id)?;
        let conv = {
            let mut map = self
                .guard
                .lock()
                .map_err(|_| "conversation store poisoned".to_string())?;
            let conv = map
                .get_mut(id)
                .ok_or_else(|| format!("conversation '{id}' not found"))?;
            if run.status == TaskRunStatus::Running {
                conv.summary.active_run_id = Some(run.run_id.clone());
            } else if conv.summary.active_run_id.as_deref() == Some(&run.run_id) {
                conv.summary.active_run_id = None;
            }
            if let Some(existing) = conv.runs.iter_mut().find(|r| r.run_id == run.run_id) {
                *existing = run;
            } else {
                conv.runs.push(run);
            }
            conv.summary.updated_at_ms = now_ms();
            self.persist_one(conv)?;
            conv.clone()
        };
        self.write_index()?;
        Ok(conv)
    }
}

fn reconcile_conversation(conv: &mut Conversation) {
    conv.summary.active_run_id = None;
    for run in &mut conv.runs {
        if run.status == TaskRunStatus::Running {
            run.status = TaskRunStatus::Interrupted;
            run.finished_at_ms = Some(now_ms());
            run.error = Some(
                "EAK closed while this run was in progress; restart or retry to continue.".into(),
            );
            for t in &mut run.tasks {
                if t.status == OrchestratedTaskStatus::Running
                    || t.status == OrchestratedTaskStatus::Pending
                {
                    t.status = OrchestratedTaskStatus::Interrupted;
                }
            }
        }
    }
}

/// Classify the engineering domain of a natural-language request.
pub fn classify_request_domain(prompt: &str) -> &'static str {
    let p = prompt.to_ascii_lowercase();
    if p.contains("erc") || p.contains("electrical rule") {
        "erc_review"
    } else if p.contains("drc") || p.contains("clearance") || p.contains("voltage drop") {
        "drc_review"
    } else if p.contains("gerber")
        || p.contains("bom")
        || p.contains("manufactur")
        || p.contains("export")
    {
        "manufacturing"
    } else if p.contains("route")
        || p.contains("trace")
        || p.contains("via")
        || p.contains("pour")
        || p.contains("zone")
    {
        "routing"
    } else if p.contains("pcb")
        || p.contains("footprint")
        || p.contains("place")
        || p.contains("move ")
        || p.contains("board")
    {
        "pcb_layout"
    } else if p.contains("schematic")
        || p.contains("resistor")
        || p.contains("capacitor")
        || p.contains("net")
        || p.contains("pin")
        || p.contains("pull-up")
    {
        "schematic"
    } else if p.contains("alternative")
        || p.contains("component")
        || p.contains("part")
        || p.contains("datasheet")
    {
        "component_research"
    } else if p.contains("requirement") || p.contains("spec") || p.contains("constraint") {
        "requirements"
    } else {
        "general_engineering"
    }
}

/// Returns `true` when the prompt is a short greeting or casual check-in that should not
/// spawn a heavyweight task-graph card.
pub fn is_conversational_greeting(prompt: &str) -> bool {
    let cleaned: String = prompt
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
        .collect();
    let words: Vec<&str> = cleaned.split_whitespace().collect();
    if words.is_empty() || words.len() > 4 {
        return false;
    }
    const GREETINGS: &[&str] = &[
        "hi",
        "hey",
        "hello",
        "yo",
        "sup",
        "morning",
        "afternoon",
        "evening",
        "thanks",
        "thank",
        "you",
        "ok",
        "okay",
        "good",
        "how",
        "are",
        "there",
        "eak",
        "bye",
    ];
    words.iter().all(|w| GREETINGS.contains(w))
}

/// Build a dependency-validated task plan for the request.
///
/// - Greetings and casual check-ins return an empty plan (no artificial task card).
/// - Simple requests produce a single lead task (no unnecessary multi-agent overhead).
/// - Multi-stage requests (e.g. schematic + ERC + PCB + DRC, or review + fix + verify) produce
///   a dependency-ordered task graph where review roles always hold `WriteScope::None` and
///   mutating tasks sharing a write scope are strictly serialized.
pub fn plan_tasks(
    prompt: &str,
    base_revision: u64,
    lead_model: Option<&str>,
) -> Vec<OrchestratedTask> {
    if is_conversational_greeting(prompt) {
        return vec![];
    }
    let p = prompt.to_ascii_lowercase();
    let domain = classify_request_domain(prompt);
    let model = lead_model.map(str::to_string);

    let wants_sync_and_drc = (p.contains("update") && p.contains("pcb"))
        || (p.contains("schematic") && p.contains("pcb") && p.contains("drc"));
    let wants_full_review =
        p.contains("review") && (p.contains("erc") || p.contains("drc") || p.contains("all"));
    let wants_route_and_check = (p.contains("route") || p.contains("place"))
        && (p.contains("drc") || p.contains("check") || p.contains("verify"));

    if wants_sync_and_drc {
        return vec![
            OrchestratedTask {
                id: "t1_erc".into(),
                title: "Verify schematic connectivity (ERC)".into(),
                role: Role::ErcReview,
                write_scope: WriteScope::None,
                depends_on: vec![],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: model.clone(),
                revision_before: Some(base_revision),
                revision_after: None,
                summary: None,
                error: None,
            },
            OrchestratedTask {
                id: "t2_pcb_sync".into(),
                title: "Synchronize schematic to PCB".into(),
                role: Role::PcbPlanning,
                write_scope: WriteScope::Pcb,
                depends_on: vec!["t1_erc".into()],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: model.clone(),
                revision_before: Some(base_revision),
                revision_after: None,
                summary: None,
                error: None,
            },
            OrchestratedTask {
                id: "t3_drc".into(),
                title: "Run PCB design rule check (DRC)".into(),
                role: Role::DrcReview,
                write_scope: WriteScope::None,
                depends_on: vec!["t2_pcb_sync".into()],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: model,
                revision_before: Some(base_revision),
                revision_after: None,
                summary: None,
                error: None,
            },
        ];
    }

    if wants_full_review {
        return vec![
            OrchestratedTask {
                id: "t1_erc".into(),
                title: "Run ERC review".into(),
                role: Role::ErcReview,
                write_scope: WriteScope::None,
                depends_on: vec![],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: model.clone(),
                revision_before: Some(base_revision),
                revision_after: None,
                summary: None,
                error: None,
            },
            OrchestratedTask {
                id: "t2_drc".into(),
                title: "Run DRC review".into(),
                role: Role::DrcReview,
                write_scope: WriteScope::None,
                depends_on: vec![],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: model.clone(),
                revision_before: Some(base_revision),
                revision_after: None,
                summary: None,
                error: None,
            },
            OrchestratedTask {
                id: "t3_eval".into(),
                title: "Synthesize findings and blockers".into(),
                role: Role::Evaluator,
                write_scope: WriteScope::None,
                depends_on: vec!["t1_erc".into(), "t2_drc".into()],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: model,
                revision_before: Some(base_revision),
                revision_after: None,
                summary: None,
                error: None,
            },
        ];
    }

    if wants_route_and_check {
        return vec![
            OrchestratedTask {
                id: "t1_route".into(),
                title: "Plan PCB placement/routing changes".into(),
                role: Role::Routing,
                write_scope: WriteScope::Pcb,
                depends_on: vec![],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: model.clone(),
                revision_before: Some(base_revision),
                revision_after: None,
                summary: None,
                error: None,
            },
            OrchestratedTask {
                id: "t2_drc".into(),
                title: "Verify DRC after routing".into(),
                role: Role::DrcReview,
                write_scope: WriteScope::None,
                depends_on: vec!["t1_route".into()],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: model,
                revision_before: Some(base_revision),
                revision_after: None,
                summary: None,
                error: None,
            },
        ];
    }

    let (role, write_scope, title) = match domain {
        "erc_review" => (Role::ErcReview, WriteScope::None, "Investigate ERC checks"),
        "drc_review" => (Role::DrcReview, WriteScope::None, "Investigate DRC checks"),
        "manufacturing" => (
            Role::DfmReview,
            WriteScope::None,
            "Review manufacturing readiness",
        ),
        "routing" => (Role::Routing, WriteScope::Pcb, "PCB routing task"),
        "pcb_layout" => (Role::Placement, WriteScope::Pcb, "PCB placement task"),
        "schematic" => (
            Role::SchematicGeneration,
            WriteScope::Schematic,
            "Schematic engineering task",
        ),
        "component_research" => (
            Role::ComponentResearch,
            WriteScope::None,
            "Component research",
        ),
        "requirements" => (
            Role::Requirements,
            WriteScope::None,
            "Requirements analysis",
        ),
        _ => (Role::Evaluator, WriteScope::None, "Engineering analysis"),
    };

    vec![OrchestratedTask {
        id: "t1_lead".into(),
        title: title.into(),
        role,
        write_scope,
        depends_on: vec![],
        status: OrchestratedTaskStatus::Pending,
        assigned_model: model,
        revision_before: Some(base_revision),
        revision_after: None,
        summary: None,
        error: None,
    }]
}

/// Return indices of tasks that are ready to execute now, enforcing:
/// 1. All `depends_on` tasks are `Completed`.
/// 2. Review roles never hold a write scope.
/// 3. At most one `Running` task may hold a given non-`None` `WriteScope` at a time.
pub fn ready_task_indices(tasks: &[OrchestratedTask], max_parallel: usize) -> Vec<usize> {
    let completed: BTreeSet<&str> = tasks
        .iter()
        .filter(|t| t.status == OrchestratedTaskStatus::Completed)
        .map(|t| t.id.as_str())
        .collect();
    let mut active_write_scopes: BTreeSet<WriteScope> = tasks
        .iter()
        .filter(|t| {
            t.status == OrchestratedTaskStatus::Running && t.write_scope != WriteScope::None
        })
        .map(|t| t.write_scope)
        .collect();
    let running_count = tasks
        .iter()
        .filter(|t| t.status == OrchestratedTaskStatus::Running)
        .count();

    let mut ready = Vec::new();
    for (idx, task) in tasks.iter().enumerate() {
        if running_count + ready.len() >= max_parallel {
            break;
        }
        if task.status != OrchestratedTaskStatus::Pending {
            continue;
        }
        if task.role.is_reviewer() && task.write_scope != WriteScope::None {
            continue;
        }
        if !task
            .depends_on
            .iter()
            .all(|d| completed.contains(d.as_str()))
        {
            continue;
        }
        if task.write_scope != WriteScope::None && active_write_scopes.contains(&task.write_scope) {
            continue;
        }
        if task.write_scope != WriteScope::None {
            active_write_scopes.insert(task.write_scope);
        }
        ready.push(idx);
    }
    ready
}

/// Mark any pending tasks built against an older revision as `Invalidated`.
pub fn invalidate_stale_tasks(tasks: &mut [OrchestratedTask], current_revision: u64) -> usize {
    let mut count = 0;
    for task in tasks {
        if task.status == OrchestratedTaskStatus::Pending
            && task.revision_before.is_some_and(|r| r < current_revision)
        {
            task.status = OrchestratedTaskStatus::Invalidated;
            task.error = Some(format!(
                "invalidated: project moved to revision {current_revision}"
            ));
            count += 1;
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("eak-conv-test-{name}-{}", Uuid::new_v4()));
        fs::create_dir_all(&p).unwrap();
        p
    }

    #[test]
    fn persistence_ordering_restoration_and_provider_switch() {
        let dir = temp_dir("persist");
        let conv_id = {
            let store = ConversationStore::open(Some(dir.clone())).unwrap();
            let c = store
                .create(
                    None,
                    Some("prj_1".into()),
                    Some("stm32".into()),
                    Some("/tmp/stm32".into()),
                    Some("nvidia".into()),
                    Some("nemotron".into()),
                )
                .unwrap();
            store
                .append_message(
                    &c.summary.id,
                    ConversationMessage {
                        id: "m1".into(),
                        role: MessageRole::User,
                        text: "Review the power schematic".into(),
                        timestamp_ms: 100,
                        provider_id: Some("nvidia".into()),
                        model: Some("nemotron".into()),
                        agent_role: Some("lead".into()),
                        tool_calls: vec![],
                        proposal_ids: vec![],
                        agent_proposals: vec![],
                        outcome: None,
                        error: None,
                        revision_before: Some(1),
                        revision_after: Some(1),
                    },
                    Some(vec![ChatMessage::User {
                        text: "Review the power schematic".into(),
                    }]),
                    Some(1),
                )
                .unwrap();
            store
                .set_model(
                    &c.summary.id,
                    Some("anthropic".into()),
                    Some("claude".into()),
                )
                .unwrap();
            c.summary.id
        };

        let restored = ConversationStore::open(Some(dir.clone())).unwrap();
        let c = restored.get(&conv_id).unwrap();
        assert_eq!(c.summary.title, "Review the power schematic");
        assert_eq!(c.summary.provider_id.as_deref(), Some("anthropic"));
        assert_eq!(c.summary.model.as_deref(), Some("claude"));
        assert_eq!(c.messages.len(), 1);
        assert_eq!(c.transcript.len(), 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn restart_reconciles_running_runs_to_interrupted() {
        let dir = temp_dir("reconcile");
        let conv_id = {
            let store = ConversationStore::open(Some(dir.clone())).unwrap();
            let c = store
                .create(
                    Some("Interrupted test"),
                    Some("prj_1".into()),
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap();
            store
                .upsert_run(
                    &c.summary.id,
                    TaskRunRecord {
                        run_id: "run_1".into(),
                        conversation_id: c.summary.id.clone(),
                        project_id: Some("prj_1".into()),
                        base_revision: 3,
                        status: TaskRunStatus::Running,
                        domain: "erc_review".into(),
                        tasks: plan_tasks("Run ERC review", 3, None),
                        started_at_ms: 10,
                        finished_at_ms: None,
                        error: None,
                    },
                )
                .unwrap();
            c.summary.id
        };

        let reopened = ConversationStore::open(Some(dir.clone())).unwrap();
        let c = reopened.get(&conv_id).unwrap();
        assert_eq!(c.summary.active_run_id, None);
        assert_eq!(c.runs[0].status, TaskRunStatus::Interrupted);
        assert_eq!(
            c.runs[0].tasks[0].status,
            OrchestratedTaskStatus::Interrupted
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn cross_project_isolation_and_search() {
        let store = ConversationStore::in_memory();
        let c1 = store
            .create(
                Some("STM32 power"),
                Some("prj_a".into()),
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let _c2 = store
            .create(
                Some("ESP32 RF"),
                Some("prj_b".into()),
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let list_a = store.list(Some("prj_a"), None).unwrap();
        assert_eq!(list_a.len(), 1);
        assert_eq!(list_a[0].id, c1.summary.id);
        let search_rf = store.list(None, Some("RF")).unwrap();
        assert_eq!(search_rf.len(), 1);
        assert_eq!(search_rf[0].title, "ESP32 RF");
    }

    #[test]
    fn scheduler_enforces_dependencies_write_scopes_and_invalidation() {
        let mut tasks = plan_tasks("Review schematic and run ERC and DRC", 5, Some("m1"));
        assert_eq!(tasks.len(), 3);
        // t1_erc and t2_drc are both WriteScope::None with no deps -> can run in parallel
        let ready = ready_task_indices(&tasks, 2);
        assert_eq!(ready, vec![0, 1]);
        // Mark both completed -> t3_eval becomes ready
        tasks[0].status = OrchestratedTaskStatus::Completed;
        tasks[1].status = OrchestratedTaskStatus::Completed;
        assert_eq!(ready_task_indices(&tasks, 2), vec![2]);

        // Write scope mutual exclusion
        let mut write_tasks = vec![
            OrchestratedTask {
                id: "w1".into(),
                title: "Edit 1".into(),
                role: Role::Placement,
                write_scope: WriteScope::Pcb,
                depends_on: vec![],
                status: OrchestratedTaskStatus::Running,
                assigned_model: None,
                revision_before: Some(5),
                revision_after: None,
                summary: None,
                error: None,
            },
            OrchestratedTask {
                id: "w2".into(),
                title: "Edit 2".into(),
                role: Role::Routing,
                write_scope: WriteScope::Pcb,
                depends_on: vec![],
                status: OrchestratedTaskStatus::Pending,
                assigned_model: None,
                revision_before: Some(5),
                revision_after: None,
                summary: None,
                error: None,
            },
        ];
        assert!(ready_task_indices(&write_tasks, 4).is_empty());
        let invalidated = invalidate_stale_tasks(&mut write_tasks, 6);
        assert_eq!(invalidated, 1);
        assert_eq!(write_tasks[1].status, OrchestratedTaskStatus::Invalidated);
    }

    #[test]
    fn bind_project_and_pop_failed_turn_work() {
        let store = ConversationStore::in_memory();
        let c = store
            .create(Some("Pre-project chat"), None, None, None, None, None)
            .unwrap();
        assert!(c.summary.project_id.is_none());

        let bound = store
            .bind_project(
                &c.summary.id,
                Some("prj_1".into()),
                Some("stm32".into()),
                Some("/tmp/stm32".into()),
            )
            .unwrap();
        assert_eq!(bound.project_id.as_deref(), Some("prj_1"));

        store
            .append_message(
                &c.summary.id,
                ConversationMessage {
                    id: "u1".into(),
                    role: MessageRole::User,
                    text: "continue".into(),
                    timestamp_ms: 1,
                    provider_id: None,
                    model: None,
                    agent_role: None,
                    tool_calls: vec![],
                    proposal_ids: vec![],
                    agent_proposals: vec![],
                    outcome: None,
                    error: None,
                    revision_before: None,
                    revision_after: None,
                },
                None,
                None,
            )
            .unwrap();
        store
            .append_message(
                &c.summary.id,
                ConversationMessage {
                    id: "a1".into(),
                    role: MessageRole::Assistant,
                    text: "HTTP 404".into(),
                    timestamp_ms: 2,
                    provider_id: None,
                    model: None,
                    agent_role: None,
                    tool_calls: vec![],
                    proposal_ids: vec![],
                    agent_proposals: vec![],
                    outcome: Some("failed".into()),
                    error: Some("HTTP 404".into()),
                    revision_before: None,
                    revision_after: None,
                },
                None,
                None,
            )
            .unwrap();

        assert!(store.pop_failed_turn(&c.summary.id, "continue").unwrap());
        assert_eq!(store.get(&c.summary.id).unwrap().messages.len(), 0);
    }

    #[test]
    fn pop_failed_turn_preserves_turns_with_progress() {
        let store = ConversationStore::in_memory();
        let c = store
            .create(Some("Retry progress"), None, None, None, None, None)
            .unwrap();
        store
            .append_message(
                &c.summary.id,
                ConversationMessage {
                    id: "u1".into(),
                    role: MessageRole::User,
                    text: "design stm32".into(),
                    timestamp_ms: 1,
                    provider_id: None,
                    model: None,
                    agent_role: None,
                    tool_calls: vec![],
                    proposal_ids: vec![],
                    agent_proposals: vec![],
                    outcome: None,
                    error: None,
                    revision_before: None,
                    revision_after: None,
                },
                None,
                None,
            )
            .unwrap();
        store
            .append_message(
                &c.summary.id,
                ConversationMessage {
                    id: "a1".into(),
                    role: MessageRole::Assistant,
                    text: "timeout: global".into(),
                    timestamp_ms: 2,
                    provider_id: None,
                    model: None,
                    agent_role: None,
                    tool_calls: vec![ToolCallRecord {
                        id: "tc1".into(),
                        name: "SetRequirementField".into(),
                        input_preview: String::new(),
                        summary: "set rail".into(),
                        is_error: false,
                    }],
                    proposal_ids: vec![],
                    agent_proposals: vec![],
                    outcome: Some("failed".into()),
                    error: Some("timeout: global".into()),
                    revision_before: Some(14),
                    revision_after: Some(25),
                },
                None,
                None,
            )
            .unwrap();

        assert!(!store
            .pop_failed_turn(
                &c.summary.id,
                "Continue from where the interrupted turn left off."
            )
            .unwrap());
        assert_eq!(store.get(&c.summary.id).unwrap().messages.len(), 2);
    }

    #[test]
    fn the_cli_session_survives_a_restart_and_older_files_have_none() {
        let dir = std::env::temp_dir().join(format!("eak-conv-session-{}", Uuid::new_v4()));
        let store = ConversationStore::open(Some(dir.clone())).unwrap();
        let c = store.create(None, None, None, None, None, None).unwrap();
        assert_eq!(c.agent_session, None);
        assert!(!serde_json::to_string(&c).unwrap().contains("agent_session"));
        let session = AgentSession {
            tool: "claude".into(),
            session_id: "s-1".into(),
            messages: 2,
        };
        store
            .set_agent_session(&c.summary.id, Some(session.clone()))
            .unwrap();
        let again = ConversationStore::open(Some(dir.clone())).unwrap();
        assert_eq!(
            again.get(&c.summary.id).unwrap().agent_session,
            Some(session)
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn conversational_greeting_skips_task_graph() {
        assert!(plan_tasks("Hey", 1, None).is_empty());
        assert!(plan_tasks("hello!", 1, None).is_empty());
        assert!(plan_tasks("thanks", 1, None).is_empty());
        assert!(!plan_tasks("Hey, run ERC on the schematic", 1, None).is_empty());
    }
}
