//! # eak-runtime — application runtime
//!
//! * `circuit_block` – expands a planned circuit block into ordinary commands (ADR-0077).
//! * `command` – the typed command set and its preconditions (single mutation path).
//! * `conflict` – whether an edit planned at an older revision still fits (ADR-0125).
//! * `delta`   – reversible change sets (undo/redo).
//! * `engine`  – per-project command engine: revisions, approvals, transactions, events.
//! * `store`   – project folder persistence, journal, checkpoints, crash reconciliation.
//! * `route_checkpoint` – finished nets of a running `AutoRoute`, for the run after a kill (ADR-0126).
//! * `replicate` – `ReplicateLayout`: the layout of one channel for another one (ADR-0135).
//! * `process` – project-scoped process supervisor.
//! * `tasks`   – small durable engineering task model.
//! * `tidy`    – connectivity-preserving `TidySheet`.
//! * `schematic_layout` – `LayoutSchematic`: place and wire a sheet from its netlist (ADR-0076).
//! * `sheet_arrange` – where the framed functions of a laid-out sheet stand (ADR-0112).
//! * `schematic_wires` – orthogonal routes for `ConnectPins`, and wires that follow a moved symbol.
//! * `index`   – SQLite metadata index (recent projects, event log); rebuildable cache.

mod circuit_block;
pub mod command;
pub mod conflict;
pub mod delta;
pub mod engine;
pub mod fixtures;
pub mod index;
mod parking;
pub mod process;
pub mod replicate;
pub mod route_checkpoint;
mod schematic_layout;
mod schematic_wires;
mod sheet_arrange;
pub mod status;
pub mod store;
pub mod tasks;
mod tidy;

pub use circuit_block::plan_circuit_block;
pub use command::{
    sync_changes, AnnotateOrder, AnnotateScope, Command, CommandError, OperationClass, SyncChange,
};
pub use conflict::Conflict;
pub use engine::{
    same_actor, Actor, ActorKind, Approval, CommandRequest, CommandResponse, Engine, Event, Plan,
    Reader, SAME_WORK_MS,
};
