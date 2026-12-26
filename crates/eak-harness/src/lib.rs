//! # eak-harness — the EAK engineering harness (ADR-0018)
//!
//! Lets external coding agents (Pi, OpenCode, Claude Code, any CLI or MCP client) work on an
//! EAK project through the same typed command engine the desktop uses. There is no second
//! design model and no direct project-file write: every mutation is an
//! `eak_runtime::Engine::execute` call with an explicit expected revision, an agent actor
//! (agent name + session id) and a standing approval bounded by the session policy.
//!
//! * `context`  – explicit project/session context (flags, `EAK_*` environment), never a global
//!   "active project".
//! * `tools`    – the typed tool registry and its dispatcher over an `Engine`; every response is
//!   one structured JSON envelope.
//! * `engineering` – unit-aware copper/power calculations and the fail-closed gates as tools.
//! * `circuit_block` – the `add_circuit_block` tool and its report (ADR-0077).
//! * `eyes`     – schematic rendering (SVG, PDF, PNG) and the readability report (ADR-0073).
//! * `board_eyes` – board rendering (SVG, PNG; ADR-0085).
//! * `parts`    – KiCad symbol + footprint import into the project library (ADR-0078).
//! * `endpoint` – the authenticated local socket the desktop app serves while it has a project
//!   open (single writer), and its client.
//! * `route`    – picks the running app's engine (socket) or a direct engine under the project
//!   lock, and invokes a tool.
//! * `intake`   – the strict check of arguments, revision and names before a tool runs, and the
//!   refusals that say what to send instead (ADR-0101).
//! * `listing`  – the core tool set an MCP client is shown and the tools that find the rest
//!   (ADR-0083).
//! * `routing_gate` – what holds AutoRoute, for which nets and where, and its human waiver
//! * `stage`    – stage gates before the PCB and a release export, and the human waiver
//!   (ADR-0083).
//! * `mcp`      – Model Context Protocol server over stdio exposing the same tools.
//! * `proposal` – propose mode (ADR-0051): design edits collected on a copy, reviewed with their
//!   ERC/DRC delta and applied by a person as one checkpointed `Batch`.
//! * `weft`     – WEFT orchestration (ADR-0053): agent registry, delegated tasks, typed
//!   messages and review verdicts in one journal; proposal conflict detection.
//! * `agents`   – `eak agent` and the `agent_*` tools: launch, message and watch coding agents in
//!   the desktop app's terminal (ADR-0129).
//! * `ownership`, `approval`, `approval_request` – whose an object is, what an agent may delete, and
//!   the requests a person decides in the app (ADR-0131).
//! * `agent_files` – the `AGENTS.md` / `CLAUDE.md` notes in a project folder.
//! * `cache`    – check results kept by the hash of their input (ADR-0124).
//! * `jobs`     – long calls that answer with a job id (ADR-0124).
//! * `cli`      – the `eak` command line.

pub mod activity;
pub mod agent_files;
pub mod agent_task;
pub mod agents;
pub(crate) mod approval;
pub mod approval_request;
pub mod board_eyes;
#[cfg(test)]
mod board_scale;
pub mod cache;
pub mod circuit_block;
pub mod cli;
pub mod context;
pub mod conversation;
pub mod design;
pub mod endpoint;
pub mod engineering;
pub mod eyes;
pub(crate) mod flow;
pub mod intake;
pub mod intel;
pub mod jobs;
pub mod kicad_export;
pub mod kicad_stock;
pub mod knowledge;
pub mod listing;
pub mod make_part;
pub mod mcp;
pub mod memory;
pub(crate) mod ownership;
pub mod parts;
pub(crate) mod person;
pub mod proposal;
pub mod provenance;
mod quick;
pub mod rework;
pub mod route;
pub(crate) mod routing_gate;
pub mod stage;
pub mod task_approval;
pub mod task_context;
pub mod task_graph;
pub mod task_invalidate;
pub mod task_journal;
pub mod tools;
pub mod weft;

pub use context::{CallContext, ProjectRef};
pub use tools::{
    envelope_error, handle, handle_queued, lock_free, reads_only, tool_specs, ErrorCode, Queued,
    ToolSpec,
};

/// Agent-facing guide, embedded so `eak guide` and the MCP `guide` tool work from any folder.
pub const GUIDE: &str = include_str!("../../../docs/AGENT_HARNESS.md");
