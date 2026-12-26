import type { AiProposal } from "../types";

export type AgentMode = "manual" | "assisted" | "autonomous";
export type MessageRole = "user" | "assistant" | "system";
export type TaskRunStatus = "running" | "completed" | "failed" | "cancelled" | "interrupted" | "stale";
export type OrchestratedTaskStatus =
  | "pending"
  | "running"
  | "completed"
  | "failed"
  | "cancelled"
  | "interrupted"
  | "invalidated"
  | "blocked";

export interface RuntimeCapabilities {
  kind: "native_provider" | "external_cli";
  installed: boolean;
  authenticated: boolean | null;
  can_launch: boolean;
  can_send_message: boolean;
  can_stream: boolean;
  can_stop: boolean;
  can_interrupt: boolean;
  can_resume: boolean;
  can_discover_model: boolean;
  can_access_mcp: boolean;
  permissions: string;
}

export interface ToolCallRecord {
  id: string;
  name: string;
  is_error: boolean;
  input_preview?: string;
  summary: string;
}

export type TimelineEntry =
  | { kind: "text"; text: string }
  | {
      kind: "tool";
      id: string;
      name: string;
      inputPreview?: string;
      summary?: string;
      status: "running" | "done" | "error";
    };

export interface ConversationMessage {
  id: string;
  role: MessageRole;
  text: string;
  timestamp_ms: number;
  provider_id?: string | null;
  model?: string | null;
  agent_role?: string | null;
  tool_calls: ToolCallRecord[];
  proposal_ids: number[];
  /** Proposals a CLI agent submitted through EAK's tools, reviewed in the proposal review. */
  agent_proposals?: string[];
  outcome?: string | null;
  error?: string | null;
  revision_before?: number | null;
  revision_after?: number | null;
}

export interface OrchestratedTask {
  id: string;
  title: string;
  role: string;
  write_scope: string;
  depends_on: string[];
  status: OrchestratedTaskStatus;
  assigned_model?: string | null;
  revision_before?: number | null;
  revision_after?: number | null;
  summary?: string | null;
  error?: string | null;
}

export interface TaskRunRecord {
  run_id: string;
  conversation_id: string;
  project_id?: string | null;
  base_revision: number;
  status: TaskRunStatus;
  domain: string;
  tasks: OrchestratedTask[];
  started_at_ms: number;
  finished_at_ms?: number | null;
  error?: string | null;
}

export interface ConversationSummary {
  id: string;
  title: string;
  project_id?: string | null;
  project_name?: string | null;
  project_dir?: string | null;
  provider_id?: string | null;
  model?: string | null;
  agent_mode: AgentMode;
  lead_agent: string;
  created_at_ms: number;
  updated_at_ms: number;
  message_count: number;
  active_run_id?: string | null;
  last_revision?: number | null;
}

export interface Conversation {
  summary: ConversationSummary;
  messages: ConversationMessage[];
  runs: TaskRunRecord[];
}

export interface ChatSendResult {
  conversation: Conversation;
  message: ConversationMessage;
  proposal: AiProposal | null;
  run: TaskRunRecord;
  auth_failure?: AuthFailure | null;
}

/** A CLI's key or sign-in was refused. Must match `cli_chat::AuthFailure`. */
export interface AuthFailure {
  tool: string;
  label: string;
  /** Names of the set variables that the CLI uses instead of its sign-in. */
  key_variables: string[];
  /** They were already left out of this turn. */
  own_sign_in: boolean;
}

export type ChatEventKind =
  | { type: "run_started"; domain: string; tasks: OrchestratedTask[] }
  | { type: "task_updated"; task: OrchestratedTask }
  | { type: "text_delta"; text: string }
  | { type: "thinking_delta"; text: string }
  | { type: "tool_call_started"; id: string; name: string }
  | { type: "tool_call_input"; call_id: string; name: string; input_preview: string }
  | { type: "tool_call_output"; call_id: string; name: string; is_error: boolean; summary: string }
  | { type: "tool_executed"; call_id: string; name: string; is_error: boolean }
  | { type: "plan_step_recorded"; step: number; command: string }
  | { type: "proposal_created"; proposal: AiProposal }
  | { type: "run_completed"; message: ConversationMessage; conversation: Conversation }
  | { type: "run_failed"; error: string; conversation: Conversation }
  | { type: "run_cancelled"; conversation: Conversation };

export interface ChatEventPayload {
  conversation_id: string;
  run_id: string;
  project_id: string | null;
  event: ChatEventKind;
}

export interface ProjectMemory {
  project_id: string;
  objectives: string;
  requirements: string[];
  decisions: string[];
  progress: string[];
  key_files: string[];
  notes: string;
  updated_at_ms: number;
}

export interface ChatAttachment {
  name: string;
  relPath?: string;
  size: number;
  mimeType: string;
  textPreview?: string;
}
