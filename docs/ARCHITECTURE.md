# EAK architecture

Governing sources: Spec §2, §7, §8.1; Execution Instructions §5–7. A modular monolith: one
desktop process, one Rust runtime, a small set of crates with one-directional dependencies.

```
             +-------------------------+     +--------------------------+
 Desktop UI  | apps/desktop (Tauri 2 + |     | eak-harness (CLI, MCP;   |
             | React/TS) — presentation|     | agent actor, typed tools)|
             +-----------+-------------+     +------------+-------------+
                         | CommandRequest (typed)         | CommandRequest (Agent actor + approval)
                         v                                v
             +---------------------------------------------------------+
             | eak-runtime  Engine::execute                            |
             |  revision check → approval policy → apply on clone →    |
             |  integrity → diff (delta) → journal pending → atomic    |
             |  write → journal committed → event                      |
             |  undo/redo · checkpoints · recovery · processes · tasks |
             +---------------------------+-----------------------------+
                                         | &mut Project (only here)
             +---------------------------v-----------------------------+
             | eak-core  EAK-IR (single source of truth)               |
             +---------------------------+-----------------------------+
                  read-only              |               read-only
        +----------------------+   +-----v--------------+   +---------------------+
        | eak-engineering      |   | eak-validation     |   | eak-manufacturing   |
        | calcs, netlist,      |-->| ERC / DRC / MECH   |-->| Gerber, drill, BOM, |
        | copper, router,      |   | revision-bound     |   | CPL, manifest,      |
        | placer, 3D scene     |   | evidence           |   | release gate        |
        +----------------------+   +--------------------+   +---------------------+
```

Other components (see `docs/PRODUCT_VISION.md`; the crate list matches the workspace on `main` at e0822c0):
- `apps/desktop`: Tauri 2 + React shell over `Engine`: IDE shell (workspaces, explorer, multi-project), EDA workspace, and the Terminal workspace UI (`docs/TERMINAL_ARCHITECTURE.md`).
- `crates/eak-terminal`: PTY sessions, status, local control API. No design access.
- `crates/eak-harness`: `eak` CLI, MCP server and the app endpoint. Agents call typed tools; the harness submits `Command`s through the engine (`docs/AGENT_HARNESS.md`, `docs/ENGINEERING_API.md`). Code-reviewed only.
- `crates/eak-intelligence`: optional model providers, typed tools, approvals. There is no assistant UI.
- `crates/eak-simulation`: SPICE netlist export and an optional external ngspice runner (found on `PATH` or through `EAK_NGSPICE`).
- `crates/eak-library`: component library data, not EAK-IR: MPN-keyed part records, provider-independent part sources, land-pattern specs, KiCad symbol/footprint export and a local SQLite library database. Depends on `eak-validation`, never the reverse (ADR-0052).
- `crates/eak-agents`: AI tool adapters. Finds locally installed coding-agent CLIs (Claude Code, Codex, ...), reads their sign-in state through their own commands (unknown stays unknown), registers the `eak-mcp` server with them, and runs headless sessions with captured logs. It reads no credential file and stores no key for these tools (ADR-0054); the Agents workspace and durable sessions are ADR-0058; answering in the Agents panel with Claude Code or Codex is ADR-0075.

Actual crate dependencies are slightly wider than the drawing: `eak-runtime` depends on `eak-engineering` and `eak-validation` (`TidySheet` compares readability scores), `eak-manufacturing` depends on `eak-runtime` types, and the tests of `eak-validation` use `eak-runtime`. By rule (AGENTS.md) a project changes only through `Engine::execute`. The desktop crate (`apps/desktop/src-tauri`) links every crate; `scripts/check-engine-boundary.sh` (run in CI) fails if its IPC layer writes project folders directly.

Desktop workspaces registered through `registerWorkspace` (`apps/desktop/src/workspaces/`): Terminal, Agents and 3D viewer, next to the built-in EDA workspace.

The diagram above shows the engine path; external agents reach `Engine::execute` through `eak-harness` (agent actor, approval policy) exactly as the desktop UI does.

## Key decisions (see `docs/decisions/`)
- **ADR-0001 Project format:** a folder holding `project.eak.json` (canonical, pretty and
  byte-stable JSON) and `journal.jsonl`, plus the `checkpoints/`, `evidence/` and `outputs/` folders.
  SQLite holds only rebuildable metadata (recent projects, event log).
- **ADR-0002 Identity:** stable, prefixed random ids (`sym_`, `fp_`, `trk_`...). A footprint carries
  `symbol_id`, which is the cross-probe key across schematic, PCB and 3D. Nets are derived from
  connectivity and never stored as a second truth; PCB pad nets are synchronised from the schematic,
  and DRC-010 flags any drift.
- **ADR-0003 Transactions and undo:** a command is applied to a clone and must pass the integrity
  check. A section-level JSON diff is then stored as the reversible delta. Undo and redo apply the
  delta's before/after values and are new revisions (history is never rewritten). A property test
  checks that undoing every command kind restores the exact prior state.
- **ADR-0004 Approval policy:** risk classes are ReadOnly, ReversibleLocal, EngineeringImpacting and
  Destructive. Human edits authorise themselves (the UI confirms destructive actions). Agent
  requests need an `Approval` covering the class.
- **ADR-0005 Geometry:** integer nanometres and quarter-turn rotations, for exact, cross-platform
  deterministic results.
- **ADR-0006 Python-free, cross-platform toolchain:** stable Rust and npm only. CI covers Windows,
  Ubuntu, macOS arm64 and macOS x64.
- **Schema:** the IR is at schema v18 (`SCHEMA_VERSION` in `crates/eak-core/src/ir.rs`; v9 requirements ADR-0057, v10 reference-plane limits ADR-0059, v11 requirement conflicts and domain classification ADR-0060, v12 slots and non-plated holes ADR-0079, v13 isolation domains ADR-0110, v14 length groups ADR-0099, v15 pin currents ADR-0127, v16 real footprint shapes ADR-0121, v17 tolerance, pin use and converter output of a symbol ADR-0130, v18 floorplan zones ADR-0132). `eak-core::migrate` handles older versions; an unknown or newer schema fails safely instead of loading.
- ADRs run to 0060; the index is `docs/decisions/README.md`.

## Crash safety
Write order per commit:
1. Append a `pending` journal record containing the delta (fsync).
2. Atomically replace `project.eak.json` (temp file, fsync, rename).
3. Append a `committed` record.

On open, each pending operation is reconciled against the on-disk revision:
- Revision equals `revision_after`: the operation is marked committed.
- Revision equals `revision_before`: the operation is marked aborted.
- Anything else: UNKNOWN_OUTCOME, which blocks writes until the user acknowledges the state. The block
  is persisted as `recovery.blocked` in the project folder, so reopening never lifts it silently.

One writer per project: `eak-runtime` takes a `.lock` file in the project folder. A lock held by a live
process, or one whose holder cannot be checked, is never overridden; take-over is offered only when the
previous holder is proven gone. Recovery steps for users: `docs/TROUBLESHOOTING.md`.
