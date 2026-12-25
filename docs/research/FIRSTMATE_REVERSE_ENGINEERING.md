# Firstmate study and its adaptation to EAK (M1.2)

Roadmap goal M1.2, deliverable D3 (`ROADMAP_EXECUTION.md` Appendix B), brief §6.

- **Source read:** the public repository https://github.com/kunchenguid/firstmate at commit
  `b119e42`. It was cloned read-only into a scratch folder outside the EAK worktree on 2026-11-27.
  Files read: `README.md`, `AGENTS.md`, `docs/architecture.md`, `docs/fleet-ledger.md`, and the
  headers of `bin/fm-task-inbox-lib.sh` and `bin/fm-teardown.sh`. The listing of `bin/`,
  `bin/backends/` and `tests/` was also read.
- **EAK compared:** `main` at `e0822c0`.
- **Clean room:** this note describes patterns in its own words. It copies no Firstmate code or
  text, and Firstmate (MIT) is not a dependency of EAK.
- **What was not done:** no Firstmate script was run and none of its 347 test scripts was
  executed. The behaviour below comes from documentation and script headers. Where a line says
  "observed", it means "stated in those files", not "seen running".

Each finding is marked **[O]** (observed in the files read) or **[I]** (inference by this author).

---

## 1. What Firstmate is

- **[O]** It is an "agent distro": a directory of instructions (`AGENTS.md`), skills
  (`.agents/skills/`), shell tooling (`bin/`, 265 entries) and state conventions. A
  general terminal coding agent launched in it becomes the coordinator. There is no app and no
  daemon to install.
- **[O]** Roles:
  - the **captain**, the human;
  - the **first mate**, the single coordinating agent;
  - **crewmates**, autonomous workers, one per task;
  - optional **secondmates**, persistent coordinators with their own isolated home, which act as
    direct reports with a written scope.
- **[I]** The design rests on two ideas: the coordinator never does project work itself, and all
  truth lives on disk, not in any agent's conversation.

### Repository map (the parts relevant to EAK)

| Area | Where | Role |
|---|---|---|
| Supervisor contract | `AGENTS.md` §1–§11 | hard rules, task lifecycle, supervision, escalation, backlog, briefs |
| Briefs | `bin/fm-brief.sh`, `bin/fm-dod-lib.sh` | scaffold of a worker's task contract and its definition of done |
| Spawn and isolation | `bin/fm-spawn.sh`, treehouse pool | one disposable git worktree per task; refuses the primary checkout |
| Runtime backends | `bin/fm-backend.sh`, `bin/backends/*.sh` (tmux, herdr, zellij, orca, cmux, …) | one interface over many session hosts |
| Supervision | `bin/fm-watch.sh`, `bin/fm-classify-lib.sh`, `bin/fm-busy-lib.sh` | event-driven watcher, wait classification, semantic busy state |
| Steering | `bin/fm-send.sh`, `bin/fm-task-inbox-lib.sh` | durable per-task inbox with a doorbell |
| Lifecycle control | `bin/fm-control.sh` | interrupt, exit, relaunch, kept apart from messages |
| Landing and cleanup | `bin/fm-pr-merge.sh`, `bin/fm-merge-local.sh`, `bin/fm-teardown.sh` | guarded merge and landed-work test |
| Backlog | `bin/fm-tasks-axi.sh`, `bin/fm-captain-hold.sh` | durable work queue; decisions are held items |
| Ledger | `docs/fleet-ledger.md`, `bin/fm-fleet-ledger.sh` | opt-in append-only JSONL activity record |
| Tests | `tests/*.test.sh` (347) | shell behaviour tests per script |

---

## 2. Lifecycle

```
captain request
   │
   ▼
first mate: intake ──► classify: ship | scout ──► resolve delivery mode + merge posture
   │                                                     │
   │  write brief (intent, spec, rules, definition of done)
   ▼                                                     ▼
spawn ──► isolated worktree + runtime endpoint ──► worker verifies isolation, branches
   │
   ▼
worker runs ──► appends status events ──► watcher wakes the first mate only when actionable
   │                  ▲
   │   steer: inbox record + doorbell; acknowledged by moving it to handled/
   ▼
ship:  PR or ready local branch ──► merge authority decides ──► guarded merge ──► cleanup
scout: report in data/<id>/report.md ──► open decisions resolved ──► cleanup
```

- **[O] Intake.** The request is classified:
  - **ship** (the default) changes a project through its delivery mode;
  - **scout** produces a report only and never pushes.

  Before commissioning research, the first mate checks reports it already has, and it does not
  run a design scout in parallel with an answer that is already good enough.
- **[O] Briefs.** A generated scaffold has fixed sections:
  - the captain's intent (the ask, unwidened, which a reviewer treats as acceptance criteria);
  - the coordinator's spec (only what the ask needs, with out-of-scope items named);
  - setup with an isolation assertion;
  - rules;
  - a status protocol;
  - the steering inbox;
  - a definition of done generated per delivery mode.

  The spawn refuses a brief whose recorded mode disagrees with the task record.
- **[O] Delivery modes.** Each task is assigned one of three modes:
  - **no-mistakes**: a validation pipeline, then a PR;
  - **direct-PR**: the worker opens the PR itself;
  - **local-only**: a clean ready branch that the coordinator fast-forwards after approval.

  A separate `yolo` flag governs merge authority only. Without it, the captain approves every
  merge. A red PR is never merged, and destructive or security-sensitive merges always escalate.
  A `done:` report is refused unless the named head commit has actually been pushed.
- **[O] Cleanup.** Teardown refuses to remove unlanded work. It writes its intended backlog
  transition to a pending record before removing anything, so an interrupted cleanup is finished
  at the next session start. Only an explicit captain authorization can override a refusal.

## 3. Supervision, status and wake model

- **[O] Status events.** A worker appends one line per supervisor-relevant event to its status
  file. The states are `working`, `needs-decision`, `blocked`, `paused`, `done` and `failed`.
  - A `paused:` line declares a self-clearing wait and may carry `until <UTC>`.
  - A `blocked:` line asks for help.
  - A decision stays open until a `resolved` line with its key arrives. A later `done:` does not
    close it.
- **[O] A status line is a wake event, not current state.** A separate reconciler derives current
  state.
- **[O] Event-driven, zero-token watcher.** A shell watcher sleeps on the fleet. It classifies
  wakes in shell and wakes the coordinating agent only for actionable ones: a status signal, a
  stale pane, a poll result such as a merged PR, or a heartbeat. Before calling a quiet worker
  wedged, it checks for positive evidence that the worker is waiting or working:
  - a declared wait;
  - a captain hold on the backlog item;
  - recent file writes in the worktree;
  - a dead or missing endpoint, which it reports once and then stops re-escalating.
- **[O] Durable wake queue.** Wakes are queued on disk and acknowledged only after they are
  handled, with a generation-bound acknowledgement, so an interrupted turn re-handles them.
- **[O] Busy state is semantic.** Each runtime adapter reports busy, idle, unknown or dead from
  the vendor's own lifecycle hooks, together with the source of that verdict.
  - Missing or untrusted data is `unknown`, never `idle`, and `unknown` is never promoted to
    `busy`.
  - Records are bound to an incarnation token, so events from a superseded launch are rejected.
- **[O] Steering semantics.** A steer is a numbered record file in the task's inbox. The terminal
  receives only a constant doorbell line, and the worker acknowledges by moving the record to
  `handled/`.
  - An unacknowledged record is re-rung on a bounded schedule and then escalated.
  - Re-enqueue is idempotent, so a duplicated doorbell is harmless.
  - Lifecycle control (interrupt, exit, relaunch) uses a separate verified control path and is
    never sent as message text.
- **[O] Escalation etiquette.** Workers never address the human; everything goes through the
  coordinator. Captain-facing messages state outcomes, consequences and the decision needed, with
  full PR URLs, and never expose internal mechanics. Routine progress and automatic retries are
  not reported.

## 4. Backlog, recovery and ledger

- **[O] Backlog.** One durable queue tracks work items, never agents.
  - A decision is a task held for the captain through a hold record, optionally with a date.
  - The spawn moves an item to "in flight", and cleanup closes or reopens it. Both refuse rather
    than report success without making the transition.
  - Notes must not carry temporary paths or copied state that will rot.
- **[O] Recovery.** All state lives on disk (status logs, task metadata, backlog, inboxes) and in
  the live runtime inventory. At session start the coordinator:
  - takes a session lock (without it, the session is read-only);
  - reconciles only its own recorded workers;
  - preserves the worktree and any unlanded work of a dead worker.

  The aim is that a restart is a non-event.
- **[O] Ledger.** It is opt-in: `state/fleet-ledger.jsonl`, append-only JSON Lines. Every record
  has `v`, `ts`, `event` and `task`, and readers ignore members and events they do not know. The
  five events are `task.dispatched`, `task.status`, `task.pr_ready`, `task.merged` and
  `task.cleaned_up`.
- **[O] Backend abstraction.** One backend interface covers tmux (the reference) and many other
  session hosts. A missing dependency or an unsupported backend is a blocker, never a silent
  fallback to another backend.

## 5. Tests and evidence

- **[O]** The repository holds 347 `*.test.sh` files. `docs/architecture.md` names regressions
  for spawn isolation, base freshness and relaunch preservation, and maintainer verification docs
  under `docs/verification/`.
- **[O]** None of these were run for this study. Their pass state is UNKNOWN here.

---

## 6. Adaptation to EAK (brief §6.1–§6.3)

### 6.1 Patterns worth adapting, mapped to EAK's current code

| Firstmate pattern | EAK today (`main` e0822c0) | Gap, and the goal that owns it |
|---|---|---|
| One liaison; workers never address the human | The Agents workspace shows a "Needs you" list (ADR-0058); the engineer is the only actor who applies a proposal (ADR-0051) | No single EAK coordinator role is defined (M3.2) |
| Explicit task contract (intent, spec, scope, definition of done) | WEFT `delegate` creates a task with an owner, dependencies and a parent (ADR-0053); `agent_task` phases need evidence for `completed` (ADR-0036) | No structured contract fields: scope, permission tier, acceptance and outputs (M3.1, M0.3) |
| Scout vs ship | Not modelled. Propose mode separates "propose" from "apply" | A read-only investigation task kind that cannot open a proposal (M3.1) |
| Isolation per worker | Agent edits are proposals at a base revision; a stale apply is refused (ADR-0051) | Source-code workers only: worktree per task (M3.9). Design workers: see 6.2 |
| Event-driven supervision; semantic busy state; unknown is never idle | Sessions restored after a restart come back `unknown` and cannot be stopped (ADR-0058); `crates/eak-agents/src/sessions.rs` | No per-adapter lifecycle hooks and no wake-on-event (M3.4, M2.8) |
| Durable state; restart reconciliation | WEFT journal `<project>/weft/journal.jsonl` replayed into the registry, tasks and inboxes; `task_journal.rs` | No reconcile pass that compares the journal with live sessions (M3.5) |
| Message states (queued, delivered, acknowledged, answered, expired) | WEFT records sends and answers; the workspace shows `recorded`, because reads are not tracked (ADR-0058) | Delivery, acknowledgement and expiry events (M3.3) |
| Decisions escalated; an approval wait is not a failure | `weft::engineer_queue`, review requests to `engineer` | A typed decision request with a recorded answer and a hold state (M3.8) |
| Workers cannot merge, publish, release or destroy | No tool applies a proposal; release outputs stay DRAFT | Permission tiers per task and per tool (M3.6, M0.4) |
| Separate lifecycle control from messages | Stop and Restart in the session view (Restart since #131; Stop on a restored session refused, ADR-0058) | Interrupt and resume, where an adapter supports them (M2.8) |
| Versioned append-only ledger | WEFT journal entries `{seq, ts_ms, by, revision, event}`; engine journal | A version member and a documented reader contract (M3.5) |

### 6.2 PCB/EDA is not source code: no blind merges

**[I]** The key difference: Firstmate's isolation works because git can merge text branches and
CI can judge the result. An EAK design is one authoritative EAK-IR. Two workers must never
mutate it independently, and a textual merge of two boards is meaningless. So EAK should adapt
the *supervision* patterns, not the *branch* pattern, for design work:

1. Every design worker reads the same **read-only snapshot at a named revision** (the base
   revision, as in ADR-0051).
2. Its changes exist only as a **typed proposal**: a delta of `Command`s, never a copy of the
   board.
3. The proposal names what it touches: sheets, components, nets, pads, tracks, vias, zones,
   constraints and stack-up. Object-level overlap is detected; `weft_conflicts` already reports
   `overlap` and `stale`.
4. Semantic conflicts that touch no shared object (a rail budget, a clearance class, a stack-up
   change) are found by re-running the dependent **deterministic checks** on the proposal
   against the current revision.
5. The **engineer approves** at the permission tier the change requires (M0.4).
6. The accepted change is applied through `Engine::execute` as one batch by the **single
   writer**. A stale base is refused, never rebased silently.
7. Dependent checks re-run after the apply, and their evidence is stored with the revision.

**[I]** Code workers, such as changes to EAK itself or firmware, can keep the Firstmate model: a
worktree per task, a PR, CI, and a human merge (M3.9).

### 6.3 What not to carry over

- **[I]** Merge semantics. A green CI run is not engineering evidence. In EAK, PASS needs the
  checks to run, never an operation that merely completed (`AGENTS.md`, ADR-0021).
- **[I]** Terminal panes as the source of truth. EAK already has typed sessions and journals, so
  the rendered-tail heuristics Firstmate keeps for some runtimes are not needed.
- **[I]** The breadth of Firstmate's runtimes. Firstmate supports many session hosts. EAK needs
  only its own PTY sessions (`crates/eak-terminal`) and the adapters in `crates/eak-agents`.

### 6.4 Suggested order

**[I]** Each step builds on code that is already on `main`:

1. M0.4 mutation authority and permission tiers.
2. M3.1 task contract fields and the scout kind, added to WEFT `delegate`.
3. M3.3 delivery and acknowledgement events.
4. M3.5 reconcile on start.
5. M3.4 semantic session state.
6. M3.8 typed decisions.

Each IR or envelope change needs its own ADR.

## 7. Limitations of this study

- Documentation and script headers only. No Firstmate behaviour was observed running, and its
  tests were not run.
- One commit (`b119e42`). Firstmate changes quickly, and paths may move.
- The EAK mapping cites ADRs and paths on `main` at e0822c0. It does not re-run EAK tests.
