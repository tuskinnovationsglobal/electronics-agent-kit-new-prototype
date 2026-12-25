//! # eak-intelligence — the EAK Intelligence Engine
//!
//! One lead agent that plans and proposes, and applies changes only through the shared
//! typed command engine under the user's approval (Execution Instructions §5, §10, §11;
//! Spec §5.1, §6, AG-01..AG-03). It cannot bypass the command API or certify design
//! correctness: verification is `eak-validation`, numbers are `eak-engineering`.
//!
//! * `message`  – provider-neutral chat types and the cancellation token.
//! * `provider` – provider trait; OpenAI-compatible, Anthropic Messages and Ollama adapters;
//!   API keys from user configuration or the environment only.
//! * `tools`    – typed tools generated from `eak_runtime::Command`, plus read-only tools
//!   (design summary, netlist, ERC/DRC reports, calculators).
//! * `agent`    – bounded, cancellable agent loop with Manual/Assisted/Autonomous modes
//!   and approvals.
//! * `knowledge` – local BM25 retrieval with chunk provenance; advisory only, never validation.
//! * `mock`     – scripted provider for tests (no network).
//! * `playbook` – the engineering playbook every agent receives at launch (ADR-0083).
//! * `stage`    – the stage gates an agent cannot pass without a person (ADR-0083).
//! * `systems`  – multi-domain engineering model: domains, requirements, constraint graph,
//!   interactions, risks and mental models (ADR-0027).

pub mod agent;
pub mod domain;
pub mod knowledge;
pub mod mental;
pub mod message;
pub mod mock;
pub mod playbook;
pub mod provider;
pub mod stage;
pub mod systems;
pub mod tools;

pub use agent::{
    ActionRecord, Agent, AgentConfig, AgentEvent, AgentMode, AgentOutcome, AgentRun,
    AgentStreamEvent, ApprovalRequest, Approver, DenyAll, PlannedStep,
};
pub use message::{
    CancelToken, ChatMessage, ChatRequest, ChatResponse, StreamEvent, ToolCall, ToolSpec,
};
pub use provider::{
    build_provider, ErrorClass, Provider, ProviderConfig, ProviderError, ProviderKind,
};
