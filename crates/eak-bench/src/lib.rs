//! # eak-bench — routing and placement benchmark
//!
//! Authored boards (`boards`) are built through `Engine::execute`, placed and routed by the
//! `AutoPlace` and `AutoRoute` commands, and scored (`score`) by EAK's own DRC and copper
//! connectivity, never by the router's own claims. `report` turns the results into a table with
//! deltas against the committed baseline; `export` writes each routed board in neutral formats
//! for an external checker, and `schematics` does the same for schematic nets. How to run it and what each metric means:
//! `docs/qa/ROUTING_BENCHMARK.md`.

pub mod big_board;
pub mod boards;
pub mod export;
pub mod parts;
pub mod power_boards;
pub mod report;
pub mod schematics;
pub mod score;
pub mod script;
