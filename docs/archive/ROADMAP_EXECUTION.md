> **Archived 2026-12-25. Historical record, not current status:** see `STATUS.md` and `ROADMAP.md` at the repository root. Relative links are as written at the old location.

# EAK execution roadmap

The live record of the EAK product transformation: what each goal needs, its current state, and the
evidence behind that state. It follows the captain's execution brief (§2 to §18). Goals start from
the brief's M0–M11 list and are re-sequenced only where the live code requires it. No goal is
dropped.

- **Repository:** https://github.com/NijoP/electronics-agent-kit-new-prototype
- **Roadmap keeper:** Firstmate crew worker `ux-docs` (product and docs workstream, from
  2026-11-27; before that `eak-roadmap`). Firstmate liaison: the main firstmate. The keeper updates
  this file after each milestone event, not after each PR. Every merge is still recorded.
- **Last audited:** 2026-12-12T06:00Z, `main` at
  [167f150](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/167f150) (README-only commit after [e0822c0](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/e0822c0), the merge of #157; no PR merged since 2026-11-27T06:31Z). The §4 baseline is the 2026-11-26T16:33Z snapshot at 500e938.
- **Rules for this file:** the state vocabulary is below. §1 sets the `*` rules and §3 sets the
  evidence rules. The change log (§9) is append-only.

`ROADMAP.md` (the older stage table) and `STATUS.md` (capability labels) still exist. When this file
and either of them disagree, use this file for goal state and `STATUS.md` for per-capability
verification labels. Then fix the stale one.

### State vocabulary

Each goal is in exactly one of these states. They are not merged into one green colour.

| State | Meaning | Evidence it needs |
|---|---|---|
| `NOT STARTED` | No branch, PR or commit exists for the goal. Groundwork from other goals may exist. | none |
| `IN PROGRESS` | Work exists but does not yet cover the goal's whole scope. Open PRs for part of the goal are listed here with their links. | the open PR or branch |
| `IMPLEMENTED - NOT VERIFIED` | The goal's whole scope is implemented in a PR (open or merged), but no green `ci` run on `main` that contains it has been read. | the PR link and the commit |
| `CI VERIFIED` | Merged, and the `ci` workflow on a `main` commit that contains the change was read as success on all jobs. This is the most a merged PR alone can reach. | the main run link and its conclusion (§3.1) |
| `BLOCKED` | The goal cannot move. The row names what it waits on, such as captain authorization, a dependency or a missing input. | the blocker |
| `COMPLETE (*)` | Every acceptance criterion has passed and the evidence record (§1.2, §3.2) is linked. | the full §1.2 evidence |

- A merged PR is never `COMPLETE` by itself.
- `IMPLEMENTED - NOT VERIFIED` and `CI VERIFIED` are different states. The first has no main CI run read for it.
- Where a goal's acceptance also needs real-window, engineering or manufacturing evidence, those
  levels (`DESKTOP VERIFIED`, `ENGINEERING VERIFIED`, `MANUFACTURING VERIFIED`, §1.3) are recorded
  on the row under `CI VERIFIED`, and the goal stays at `CI VERIFIED` until they are shown.
- Hardware fabrication and physical validation (M9.6, M9.7) stay `BLOCKED` until the captain
  authorizes them.
- Missing evidence is written as UNKNOWN or as a `gap:` line, never assumed.
- `IN REVIEW`, used before 2026-11-27, maps to `IN PROGRESS` while the PR is open and to
  `IMPLEMENTED - NOT VERIFIED` once it is merged and its main run has not been read.

---

## 0. Now / Next / Blocked / Recently completed

**Completed goals (`*`): M4.1, M7.4, M7.5.** M4.1: [#145](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/145), main [ci 45873336787](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45873336787). M7.4 and M7.5: [#142](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/142) and [#148](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/148), main [ci 45880446742](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45880446742). Each goal lists its limitations. Other merged work is at most **CI VERIFIED**, never COMPLETE, until its full §1.2 evidence is linked.

| | Items |
|---|---|
| **Now** (open PRs, `IN PROGRESS`) | M7.6 planes stack, all with PR CI 5/5 green and no review yet: [#150](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/150), [#151](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/151), [#153](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/153), [#154](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/154), [#162](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/162). **#151 reuses rule ID DRC-028**, which #143 now uses on `main` for voltage drop. M7.7: [#163](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/163) (PR CI 5/5 green). M4.4: [#164](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/164) (ADR-0061; PR CI **red**, 4 of 5 jobs failed). M4.5: [#166](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/166) (ADR-0062, DESK knowledge port; PR CI 5/5 green). M10.5: [#167](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/167) (install, update, rollback and uninstall scripts; PR CI 10/10 green, but it **conflicts with main** in README.md; independent review requested changes, [pullrequestreview-6311132037](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/167#pullrequestreview-6311132037)). M5.1/M5.6/M5.7: [#165](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/165) (PR CI 5/5 green). Docs: [#169](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/169) M1.2, [#178](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/178) M10.9, [#191](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/191) M11.4 (ux-docs). Router stack [#170](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/170), [#171](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/171), [#172](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/172), [#173](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/173), [#174](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/174), [#175](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/175), [#176](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/176), [#177](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/177) on top of the M7.6 stack (M7.8–M7.12, M6.3, M6.5; #173 placement DRC has no roadmap ID); engineering rules [#179](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/179), [#180](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/180), [#181](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/181), [#182](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/182), [#183](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/183), [#184](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/184), [#185](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/185), [#186](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/186), [#187](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/187), [#188](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/188) (M4.6, M8.1, M8.2, M8.4, M8.6–M8.9). PR CI at 2026-12-12T06:00Z: #170, #171, #181–#185 and #187 green; #172–#177, #179, #180, #186 and #188 **red**. Opened later on 2026-11-28 (M5 and M9 lanes): [#189](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/189)–[#206](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/206) except #191 (M9.1–M9.5, M9.8, M9.9, M5.2–M5.5, M5.8, M5.9; under each goal in §5); #195, #196, #200, #201, #204 and #205 are **red**, the rest green. **ADR numbers are claimed twice or more:** 0061–0065 by the router stack and the engineering-rules lane, and 0063 again by #203 (as the PR titles give them). No other PR in this list has a review yet. |
| **Next** | M0.3 task contracts and M0.4 mutation authority (firstmate). M1.4 surface map, then M1.5 UX spec. Desktop evaluations for M2.1/M2.2 and M4.2. M2.5 login profiles. M7.11 diverse acceptance suite (M7.4 is starred, so it is unblocked; no owner work recorded yet). |
| **Blocked** | M9.6 fabricate a prototype and M9.7 assemble/test it: **BLOCKED, awaiting captain authorization** (standing restriction: no PCB fabrication, ordering or hardware testing until the captain allows it). M9.8 waits on M9.6/M9.7. Old hardware-board PRs [#9](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/9), [#10](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/10) and [#53](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/53) are held for the same reason. |
| **Recently completed** | Merged since the last update ([#161](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/161), 218605a), each with main `ci` 5/5 success: [#143](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/143) DRC-028 voltage drop (c1d666b, M8.3); [#158](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/158) v10 limits kept (ec7977b, M7.6); [#157](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/157) conflicts, intake panel, domain classifier (e0822c0, M4.2/M4.3 → CI VERIFIED, ui-evidence success). Earlier: **M7.4 and M7.5 `*`** (#148 at 87af553), **M4.1 `*`** (#145 at 53e8313). Released: [v0.2.0-rc.1](https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/tag/v0.2.0-rc.1) at 6b71bb2 (unsigned pre-release). |

---

## 1. The `*` completion protocol (brief §2)

### 1.1 Marker form
Every goal uses one form:

```md
- [ ] Mn.m — Title · `STATE` · owner · deps · evidence …
- * Mn.m — Title · `COMPLETE (*)` · owner · evidence record linked
```

`- [ ]` means the goal is not complete, whatever its state. `- *` means **every** acceptance
criterion has passed **and** the evidence record (§3.2) is linked. A goal is never starred because work
started, compiled, merged or went green on one PR. A milestone gate is starred only when every goal in it
is starred and the gate's own condition is shown.

### 1.2 Evidence needed before a `*`
1. Implementation paths and the commit or PR that landed them.
2. Test commands and a **real** CI run on `main` with its result. Execution evidence is never invented.
3. UI capability: a real Tauri/WebView window (the ui-evidence workflow at minimum), not jsdom alone.
4. Engineering capability: known inputs, calculation and check provenance, tests, and an independent
   cross-check where relevant.
5. Negative tests: missing inputs, invalid state, a blocked operation and the error path.
6. Limitations, or `none known within the tested scope`.
7. Hardware-facing release goals: a real hardware or manufacturing validation record.

### 1.3 States
The vocabulary table at the top of this file defines the states. The usual order is
`NOT STARTED` → `IN PROGRESS` → `IMPLEMENTED - NOT VERIFIED` → `CI VERIFIED` (on `main`, CI green).
Above that come the evidence levels a goal's acceptance may need: `DESKTOP VERIFIED` (real-window
evidence), `ENGINEERING VERIFIED` and `MANUFACTURING VERIFIED`. Then `COMPLETE (*)`. `BLOCKED`
names what it waits on. A goal only claims the levels its acceptance needs: a docs goal can go from
CI VERIFIED to COMPLETE once reviewed.

### 1.4 Reopening
If a regression breaks a starred goal, the `*` is removed. A change-log line is added with the
regression link, and the goal returns to `IN PROGRESS`. The goal's old evidence stays in its record,
struck through, never deleted.

---

## 2. Owners

| Owner | Scope |
|---|---|
| main firstmate (coordinator) | dispatch, merge sequencing, M0.3, M0.4, captain escalations |
| `ux-docs` (roadmap keeper from 2026-11-27) | product and docs workstream: this file, `STATUS.md`, `FEATURE_MATRIX.md`, `README.md`, developer and architecture docs, M1.2 |
| `eak-roadmap` (keeper until 2026-11-27) | M0.1, M0.2, M0.5, M0.6; this file until the handover to `ux-docs` |
| electronics lead, secondmate `eak-electronics` | routing, verification, manufacturing: M7, M8, M9.1–M9.5 |
| library lead `eak-library` | library and sourcing: M5 |
| `eak-v2-proposal` | WEFT landing (#126/#129/#130), proposal work in M3 |
| scout `eak-desk-study` | M1.3 DESK study |
| `eak-req-model` | M4.1 requirements model |
| captain (founder) | M9.6/M9.7 authorization, M10.10 release decision, M11.5 sign-off |
| `eak-agents-ws` | agents workspace and provider integrations: M2 |
| `eak-domain` | DESK workflow: M4 (from M4.2) |
| `unassigned` | firstmate dispatches it. Not started until an owner is named here |

---

## 3. CI evidence convention and stable link format (M0.5)

### 3.1 What counts as CI evidence
- **The `ci` workflow on a `main` commit that contains the change.** Its jobs are `linux`, `render-qa`,
  `cross-platform (windows-latest)`, `cross-platform (macos-latest)` and
  `cross-platform (macos-15-intel)`. Together they cover fmt, clippy `-D warnings`,
  `cargo test --workspace --locked`, vitest, the Python-free check, the engine boundary and the docs
  checks. Every job must be `success`. A PR run supports `IN PROGRESS` or `IMPLEMENTED - NOT VERIFIED` only. `CI VERIFIED` needs the
  run on `main`.
- **The `ui-evidence` workflow** (real window under Xvfb) for UI goals. It runs only when
  `apps/desktop/**` changes, so cite the run for the commit that changed the UI, plus the scenario
  file. A UI goal is not `DESKTOP VERIFIED` without its own scenario rows.
- **Named tests.** Cite them as `path::test_name`, for example
  `crates/eak-validation/tests/acceptance_route.rs`. Mark tests that use fakes, fixtures or fake
  binaries as `(fixture)`. A fixture is never cited as live integration.
- **Only cite a run after reading its result** with `gh run view <id>` (or `--log-failed`). Record
  the conclusion as it was printed.
- No builds or tests run on the founder's laptop. All execution evidence comes from GitHub Actions.

### 3.2 Evidence record for each goal
When a goal leaves `NOT STARTED`, it gets indented fields under its line. A missing field means
"none yet". A field is never left blank to suggest a pass.

```md
  - paths: crates/…, apps/desktop/src/…
  - landed: [#NNN](…/pull/NNN) · [abc1234](…/commit/abc1234)
  - ci: [ci 45858355299](…/actions/runs/45858355299) success (main abc1234, 2026-11-26)
  - ui: [ui-evidence 45823077028](…/actions/runs/45823077028) success · scenarios/<scenario>.json
  - engineering: inputs, provenance, cross-check
  - negative: tests for missing input, invalid state, blocked op, error path
  - limits: … | none known within the tested scope
  - next: …
```

### 3.3 Stable link format
Every link is a full `https://github.com/NijoP/electronics-agent-kit-new-prototype/…` URL:

| Kind | Form |
|---|---|
| PR | `[#142](…/pull/142)` |
| Commit | `[500e938](…/commit/500e938)`: the 7-character SHA as printed by git |
| CI run | `[ci <run-id>](…/actions/runs/<run-id>) <conclusion>` |
| CI job | `[<job name>](…/actions/runs/<run-id>/job/<job-id>)` |
| UI evidence | `[ui-evidence <run-id>](…/actions/runs/<run-id>) <conclusion>`, then the scenario file |
| Release | `[v0.2.0-rc.1](…/releases/tag/v0.2.0-rc.1)` |
| Repo file | a path relative to the repo root, in backticks |

Run IDs and SHAs do not change, so these links stay stable. Never link to a branch name as
evidence, because a branch moves.

---

## 4. Baseline report (M0.1, brief §0.2), 2026-11-26T16:33Z

**Checkout.** `main` = [500e938](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/500e938)
(merge of #140). The working tree is clean. 56 remote branches, 53 of them `fm/*`. Schema
`SCHEMA_VERSION = 8`. The highest ADR is 0056 (`docs/decisions/`).

**CI on `main`.** [ci 45858355299](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45858355299)
at 500e938 succeeded on all 5 jobs. The last `ui-evidence` run on `main` was
[ui-evidence 45823077028](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45823077028)
at c107f52, success. Later `main` commits did not touch `apps/desktop/**`. The ui-evidence
workflow runs 34 scenarios.

**Open PRs.**

| PR | Branch | Owner | State at audit |
|---|---|---|---|
| [#143](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/143) DRC-028 DC voltage drop | `fm/eak-verify-vdrop` | electronics lead | CI **red**: `crates/eak-validation/tests/rule_config.rs:206` `known_rule_ids_are_the_rules_the_checks_declare` fails on all platforms ([run 45858036095](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45858036095)) |
| [#142](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/142) constrained acceptance board | `fm/eak-route-dp` | electronics lead | red by design (§7). New head 890bcc9; its CI was running at audit time. **Must not be weakened.** |
| [#130](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/130) WEFT conflicts and review | `fm/eak-v2-weft-review` | `eak-v2-proposal` | CI running at audit time |
| [#129](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/129) WEFT launch integration | `fm/eak-v2-weft-launch` | `eak-v2-proposal` | CI running at audit time |
| [#126](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/126) agent activity view | `fm/eak-v2-activity` | `eak-v2-proposal` | CI running at audit time |
| [#53](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/53), [#10](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/10), [#9](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/9) hardware boards | old | captain | held: need hardware authorization (`docs/qa/old-pr-triage.md`) |
| [#6](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/6) buck calcs and rating ERC | `fm/eak-power-calc` | unassigned | held: rule IDs ERC-014..016 were reused on `main`, so it needs new IDs (triage) |
| [#1](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/1) Ponytail method in AGENTS.md | `fm/eak-dev-method` | captain | held: changing agent rules is the captain's choice |

**Active workers** (as briefed to this worker by firstmate; this worker does not inspect other
lanes): electronics lead `eak-electronics`, library lead `eak-library`, `eak-v2-proposal`,
`eak-desk-study`, `eak-req-model` and `eak-roadmap`.

**Application as it stands** (labels from `STATUS.md`):
- Tauri desktop: Project Home, journey bar, Problems panel, schematic, PCB, 2D/3D, library,
  checks, outputs and the Terminal workspace. 34 real-window scenarios.
- One EAK-IR (v8) through `Engine::execute`.
- Propose mode and the in-app proposal review dialog (ADR-0051).
- WEFT agent-to-agent tools (ADR-0053). AI tool adapters with Settings › AI tools, and an AI
  session view with a live log. Both use probes and fake binaries only.
- Multilayer autorouter: coupled diff pairs, push-and-shove, blind/buried vias and per-net
  inflation retry.
- Verification engines DRC-024..027 and ERC-025.
- Release integrity: revision-bound packages and Gerber/drill parse-back. Outputs remain **DRAFT**.
- Library: MPN part model, KiCad import/export, local DB, user library, datasheet refs, and a
  not-connected LCSC slot.

**Gaps between the brief and the code:**
- No Agents workspace separate from settings (M2.1).
- No real-CLI adapter tests; fakes only (M2.3/M2.4/M2.9).
- No keyring-backed login profiles for coding agents (M2.5).
- No requirements intake UI. The requirements model in `eak-intelligence::systems` is
  code-reviewed only (M4.1/M4.2).
- No domain classifier wired to the UI (M4.3).
- No real LCSC source (M5.2) and no JLCPCB mapping (M5.3).
- No block-spec schematic compilation (M6).
- The router fails a dense constrained board (M7.4).
- Voltage drop has not landed (M8.3).
- No simulation scope document (M9.1).
- No fabricated board (M9.6).
- No code signing (M10.6).
- None of the §16 research or architecture documents exist yet (Appendix B).

**Immediate preserve and continue:** let #142 and #143 continue under the electronics lead, and
let WEFT land under `eak-v2-proposal`. Do not edit their files. **First slices being started:**
this roadmap (M0), M1.3 DESK study and M4.1 requirements model.

---

## 5. Milestones and goals

**Row fields (firstmate msg 011).**
- **acceptance:** the goal text, verbatim from the brief, plus its milestone's acceptance and §1.2.
- **status:** the backticked state.
- **owner:** the third field.
- **branch/PR, test/CI evidence:** the `landed:`/`open:`/`ci:` sub-lines.
- **remaining blockers:** `next:`/`limits:`/`gap:`.

A `gap:` line marks a field with nothing recorded yet.

The `Deps` lists use goal IDs. "groundwork" lists merged work that a goal builds on, which is not
completion.

### M0 — Baseline, safety and project execution control
- [ ] M0.1 — Audit repository, branches, open PRs, CI, working tree, Firstmate workers and current product baseline · `CI VERIFIED` · eak-roadmap · deps: none
  - landed: [#144](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/144) · [641729a](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/641729a); baseline in §4
  - ci: [ci 45863110358](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45863110358) success (main 641729a, all 5 jobs); reviewed and approved by firstmate 2026-11-26
  - limits: the worker list is as briefed by firstmate and was not inspected independently
  - next: `*` only on firstmate confirmation; re-audit at every roadmap event
- [ ] M0.2 — Create `ROADMAP_EXECUTION.md` with the entire roadmap, dependencies, owners, evidence fields and `*` rules · `CI VERIFIED` · eak-roadmap · deps: M0.1
  - paths: `ROADMAP_EXECUTION.md`, README link
  - landed and ci: as M0.1
  - next: `*` only on firstmate confirmation
- [ ] M0.3 — Define task contracts, ownership boundaries, scout/ship modes and safe branch/worktree discipline for the current fleet · `NOT STARTED` · main firstmate · deps: M0.1
  - groundwork: firstmate launch briefs (scout vs ship, one worktree per task, inbox steering)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M0.4 — Define EAK design mutation authority, project revision binding, single-writer policy, proposal lifecycle and approval semantics · `NOT STARTED` · main firstmate · deps: M0.1
  - groundwork: `AGENTS.md` non-negotiables, ADR-0039 engine boundary, ADR-0051 propose mode (stale apply refused), ADR-0020 TTY approval
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M0.5 — CI evidence convention and stable link format · `CI VERIFIED` · eak-roadmap · deps: M0.2
  - paths: §3 of this file; landed and ci: as M0.1
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M0.6 — Preserve and map router PRs #138–#142 (and #143) with owners and status · `CI VERIFIED` · eak-roadmap · deps: M0.1
  - paths: §7 of this file; landed and ci: as M0.1
  - gap: remaining: a §1.2 evaluation by firstmate before `*`

**Gate M0:** the current system is understood, active work is safe, the canonical roadmap is
running, and no destructive task has been performed. Gate state: **open** (M0.3 and M0.4 not started).

### M1 — Product and architecture discovery
- [ ] M1.1 — Traycer research using REA; evidence-based report `docs/research/TRAYCER_REVERSE_ENGINEERING.md` · `CI VERIFIED` · eak-traycer-rea · deps: M0.1
  - landed: `docs/research/TRAYCER_REVERSE_ENGINEERING.md` (verbatim scout report; Traycer 4ad190d, REA 6.10.1 MCP handshake verified with 263 tools, EAK 641729a); committed by eak-roadmap in [#147](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/147) · [bf0d17a](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/bf0d17a) (PR CI 5/5 success); main [ci 45869350235](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45869350235) success (read 2026-11-27)
  - limits: **runtime inspection of Traycer's closed Host was not performed** (closed signed binary, account sign-in, laptop limits); REA static analysis covered the desktop preload and IPC contracts only
  - next: reviewer pass; not `*` before firstmate confirms it
- [ ] M1.2 — Deep Firstmate repository study; `docs/research/FIRSTMATE_REVERSE_ENGINEERING.md` · `NOT STARTED` · unassigned · deps: M0.1
  - gap: no PR or main CI evidence yet · blocker: deps M0.1; no owner
- [ ] M1.3 — DESK workflow/domain study; `docs/research/DESK_TO_EAK_DOMAIN_WORKFLOW.md` · `CI VERIFIED` · eak-desk-study · deps: M0.1
  - landed: `docs/research/DESK_TO_EAK_DOMAIN_WORKFLOW.md` (verbatim scout report; DESK `main` 9e44e7c read-only, EAK 500e938); committed by eak-roadmap in [#146](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/146) · [3fdaea3](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/3fdaea3); main [ci 45866314914](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45866314914) success
  - limits: no DESK or EAK test was run; IPC-2221B/IEC 60664-1 readings in its §4.3 still need checking against the standard text
  - next: gate M1 needs the reviewer pass; not `*` before firstmate confirms it
- [ ] M1.4 — Map current EAK surfaces, user flows, feature status and technical debt from source · `NOT STARTED` · unassigned · deps: M0.1
  - groundwork: `STATUS.md`, `FEATURE_MATRIX.md` (older rows need a re-audit), `docs/qa/UI_INVENTORY.md`, the Phase-1 DoD audit
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M1.5 — Consolidated product architecture, design principles and staged UX spec · `NOT STARTED` · unassigned · deps: M1.1, M1.2, M1.3, M1.4
  - groundwork: accepted vision `docs/product/eak-product-vision.html`, design system `docs/product/README.md`
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M1.6 — Traceability from product requirements to roadmap features, tests and evidence · `NOT STARTED` · unassigned · deps: M0.2, M1.5
  - groundwork: `docs/REQUIREMENTS_TRACEABILITY.md` (source-of-truth spec rows)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`

**Gate M1:** the reports separate direct observation from inference, cite concrete source paths,
name the actual EAK gaps and give a feasible order. Gate state: **open**.

### M2 — Agent workspace foundation and real runtime integration
- [ ] M2.1 — Real Agents workspace entry point separate from model/provider settings · `CI VERIFIED` · eak-agents-ws · deps: M1.5
  - landed: [#152](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/152) · [74a8063](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/74a8063): the Agents workspace control room and durable sessions (ADR-0058). Fix [#159](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/159) · [2cca381](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/2cca381): a failed session-index write is surfaced. ci: [ci 45903734163](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45903734163) and [ci 45908713259](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45908713259) success; ui-evidence [45903734193](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45903734193) success. Not starred: no real-window (DESKTOP VERIFIED) evaluation done yet
  - groundwork: Settings › AI tools [#125](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/125), AI session view [#131](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/131), activity view [#126](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/126) (merged e4364f7)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M2.2 — Agent roster, durable sessions, task list/graph, activity timeline, session detail · `CI VERIFIED` · eak-agents-ws · deps: M2.1, M3.5
  - landed: [#152](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/152) · [74a8063](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/74a8063): the Agents workspace control room and durable sessions (ADR-0058). Fix [#159](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/159) · [2cca381](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/2cca381): a failed session-index write is surfaced. ci: [ci 45903734163](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45903734163) and [ci 45908713259](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45908713259) success; ui-evidence [45903734193](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45903734193) success. Not starred: no real-window (DESKTOP VERIFIED) evaluation done yet
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M2.3 — Real Claude Code adapter, tested against an installed official CLI/account flow · `IN PROGRESS` · eak-agents-ws · deps: M2.9
  - detection: [#160](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/160) · [93fb197](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/93fb197) adds Kimi Code detection; Gemini CLI and Kimi sign-in are reported unknown, not signed in. [ci 45908722231](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45908722231) success. Blocker: no test yet against an installed official CLI/account flow
  - groundwork: `crates/eak-agents` probe and Connect (#125); CI-verified with fake binaries only `(fixture)`
  - limits: never run against a real installed CLI
- [ ] M2.4 — Real Codex adapter, tested against an installed official CLI/account flow · `IN PROGRESS` · eak-agents-ws · deps: M2.9
  - detection: [#160](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/160) · [93fb197](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/93fb197) adds Kimi Code detection; Gemini CLI and Kimi sign-in are reported unknown, not signed in. [ci 45908722231](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45908722231) success. Blocker: no test yet against an installed official CLI/account flow
  - groundwork and limits: as M2.3
- [ ] M2.5 — Account login vs API-key connection profiles with secure keyring storage · `NOT STARTED` · unassigned · deps: M2.3
  - groundwork: keyring-backed distributor credentials (ADR-0032), model provider settings
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M2.6 — Provider/runtime/model discovery and a real connection test with billing/auth identity · `NOT STARTED` · unassigned · deps: M2.5
  - groundwork: staged provider connection test (code-reviewed only)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M2.7 — Terminal/session binding and native PTY interaction from the Agents workspace · `NOT STARTED` · unassigned · deps: M2.1
  - constraint: the Terminal workspace stays functional and visually unchanged; `terminal.test.tsx` is unchanged
  - gap: no PR or main CI evidence yet · blocker: deps M2.1; no owner
- [ ] M2.8 — Lifecycle start/stop/interrupt/resume/restart as supported, with real status and errors · `IN PROGRESS` · unassigned · deps: M2.3, M2.4
  - groundwork: Restart in the AI session view (#131)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M2.9 — Real integration tests and capability contracts (fake-binary tests stay unit coverage) · `NOT STARTED` · unassigned · deps: M1.1
  - gap: no PR or main CI evidence yet · blocker: deps M1.1; no owner

**Gate M2:** the founder can connect supported coding agents, start real sessions, see real output,
inspect state, stop or interrupt them, and recover sessions, all without mock data. Gate state: **open**.

### M3 — Multi-agent task orchestration and review
- [ ] M3.1 — Structured task contract and scout/ship modes · `NOT STARTED` · unassigned · deps: M0.3
  - gap: no PR or main CI evidence yet · blocker: deps M0.3; no owner
- [ ] M3.2 — Parent/child delegation, bounded workers and a single liaison · `NOT STARTED` · unassigned · deps: M3.1
  - gap: no PR or main CI evidence yet · blocker: deps M3.1; no owner
- [ ] M3.3 — Agent messaging with queued/delivered/reply/expiry semantics · `IN PROGRESS` · eak-v2-proposal · deps: M3.1
  - groundwork: WEFT [#117](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/117) (`eak-harness/src/weft.rs`, `tests/weft.rs` with two real `eak-mcp` clients)
  - landed: WEFT launch integration [#129](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/129) · [4c2a79d](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/4c2a79d) (approved by firstmate review); main [ci 45864147947](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45864147947) success (main 4c2a79d)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M3.4 — Event-driven supervision and true runtime status classification · `IN PROGRESS` · eak-v2-proposal · deps: M3.3
  - landed: activity view from project journals [#126](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/126) · [e4364f7](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/e4364f7) (approved by firstmate review); main [ci 45864029350](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45864029350) success; [ui-evidence 45864029101](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45864029101) success (e4364f7, read 2026-11-27)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M3.5 — Persistent task/session/event ledger and restart reconciliation · `IN PROGRESS` · unassigned · deps: M3.4, M0.4
  - groundwork: `eak-harness` `agent_task`, `task_journal` (ADR-0036); code-reviewed in parts
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M3.6 — Project-scoped context, permissions and secrets boundary · `NOT STARTED` · unassigned · deps: M0.4, M2.5
  - gap: no PR or main CI evidence yet · blocker: deps M0.4, M2.5; no owner
- [ ] M3.7 — Artifact/result panel, transcript, tool-call trace and failure diagnostics · `NOT STARTED` · unassigned · deps: M2.2
  - gap: no PR or main CI evidence yet · blocker: deps M2.2; no owner
- [ ] M3.8 — Engineer approval/decision requests and escalation flows · `IN PROGRESS` · eak-v2-proposal · deps: M0.4
  - groundwork: proposal review dialog [#111](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/111) (ui-evidence `scenarios/g4-proposal.json`); WEFT conflicts and engineer review [#130](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/130) **merged** as [a284a7d](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/a284a7d) after its changes (the WEFT set #117/#126/#129/#130 is complete per firstmate); main [ci 45868840423](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45868840423) success; desktop approval (Traycer review slice S11) not started
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M3.9 — Isolated code-worker branches/worktrees and conflict-aware integration · `NOT STARTED` · unassigned · deps: M3.2
  - gap: no PR or main CI evidence yet · blocker: deps M3.2; no owner
- [ ] M3.10 — Design proposal isolation, object-level diff and stale-revision conflict handling · `IN PROGRESS` · eak-v2-proposal · deps: M0.4
  - groundwork: propose mode [#106](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/106) refuses an apply at a stale revision (ADR-0051)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`

**Gate M3:** a real multi-agent engineering task can be delegated, supervised, recovered and
reviewed. No worker can silently mutate the authoritative design or exceed its authority. Gate state: **open**.

### M4 — Engineering requirements, knowledge and domain intelligence
- * M4.1 — Structured requirements model with units, source, status and completeness · `COMPLETE (*)` · eak-req-model · deps: M1.3
  - landed: [#145](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/145) · [53e8313](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/53e8313). Paths: `crates/eak-core/src/requirements.rs`, `ir.rs`, `migrate.rs` (schema v9), `crates/eak-runtime/src/command.rs` (`SetRequirementField`, `ClearRequirementField`, `UpsertRequirementItem`, `DeleteRequirementItem`, all through `Engine::execute`), and the harness CLI/MCP tools
  - decision: [ADR-0057](docs/decisions/0057-schema-v9-structured-requirements.md) (schema v9, status semantics, completeness and blocking evaluator)
  - review: independent review pullrequestreview-6078344803 (two concerns, both fixed) → re-review **approve** pullrequestreview-6078741471 at 7bf7917
  - ci: [ci 45873336787](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45873336787) success (main 53e8313, all 5 jobs). Read by eak-roadmap in the `linux` log, each `... ok`:
    - `requirements::tests::`: `an_empty_record_is_all_unknown_and_blocks_everything`, `status_rules_refuse_invented_values`, `derived_values_are_only_as_firm_as_their_inputs`, `not_applicable_needs_a_reason_and_counts_as_decided`, `rails_form_a_tree_and_gate_power_sizing`, `evaluation_is_deterministic_and_the_record_round_trips`, `catalogue_is_consistent`;
    - `crates/eak-runtime/tests/requirements.rs`: `requirement_fields_are_set_stamped_undone_and_saved`, `an_agent_proposes_values_but_never_confirms_them`, `rails_and_interfaces_are_items_with_their_own_fields`;
    - `migrate::tests::v9_requirement_record_migrates_and_round_trips`;
    - e2e `cli_records_requirements_and_an_agent_never_confirms_them`
  - ui: n/a. This is a data-model goal; per ADR-0057 no UI is part of the record. The readiness UI is M4.2
  - negative: invented values refused; NOT_APPLICABLE needs a reason; an agent can never set CONFIRMED or NOT_APPLICABLE (engine and CLI); each refusal changes nothing (`refused_as`, including `CommandError::Precondition`); migration rejects a newer schema
  - **limitations (ADR-0057):**
    - **not implemented:** cross-field consistency (rail currents against the budget, rail voltages against the input range);
    - **enforcement:** readiness is advisory; no engine refuses an operation on it yet (M4.2/M4.6);
    - **traceability:** requirement-to-constraint compilation and traceability are missing (M4.6/M4.7);
    - the operation table is EAK's own, not a standard;
    - a CONFIRMED value is only as right as its source
  - starred 2026-11-27 on firstmate approval (msg 009), after the main run read 5/5
- [ ] M4.2 — Requirements intake and project readiness/blocking UI · `CI VERIFIED` · eak-domain · deps: M4.1
  - landed: [#157](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/157) · [e0822c0](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/e0822c0) (schema v11, [ADR-0060](docs/decisions/0060-schema-v11-requirement-conflicts-and-domain-classification.md)). Paths: `crates/eak-core/src/requirements.rs` (`ReqEntry.conflicts`), `migrate.rs` (v10 → v11), `crates/eak-runtime/src/command.rs` (`SetRequirementField.supersede`, `ResolveRequirementConflict`), `apps/desktop/src/RequirementsPanel.tsx`, IPC `requirements_report` in `src-tauri/src/lib.rs`, CLI `eak requirement set`
  - ci: main [ci 45924997381](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45924997381) success (e0822c0, all 5 jobs); [ui-evidence 45924997271](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45924997271) success · `apps/desktop/e2e/scenarios/m4-requirements.json`
  - tests (as named in the PR, not re-read in the log): `RequirementsPanel.test.tsx`, IPC `requirements_report_reads_the_record_and_its_classification`, `crates/eak-runtime/tests/requirements.rs`, `migrate.rs` v11 round trip, harness e2e
  - review: independent review 6080224165 (one concern), then re-review **approve** 6080536473 at 2c4a9c9
  - negative (per the PR): agents cannot replace, restate, clear or resolve a person's decision or an entry in conflict; a field in conflict is Missing for every operation
  - limits: readiness is still advisory (no operation is refused on it, from M4.1); no DESK sub-archetypes or domain-required fields (M4.4)
  - gap: no DESKTOP VERIFIED evaluation by firstmate yet; then a §1.2 evaluation before `*`
- [ ] M4.3 — Deterministic domain/archetype classifier and ambiguity review · `CI VERIFIED` · eak-domain · deps: M4.1, M1.3
  - landed: [#157](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/157) · [e0822c0](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/e0822c0): `crates/eak-engineering/src/domain.rs` (7 archetypes, 10 overlays, evidence for and against, no score), command `ClassifyDomain`, CLI `eak requirement classify`
  - ci and review: as M4.2
  - engineering: Applies only with strong evidence from a firm value, else NEEDS_CONFIRMATION; evidence both ways is a Conflict; DESK defects from study §3.2 fixed (no inherited overlays, mains isolation split in three)
  - limits: no rules per class yet (M4.4); keywords alone never give DERIVED
  - gap: a §1.2 evaluation by firstmate before `*`
  - groundwork: domain registry (ADR-0028), `DomainPanel.tsx`
- [ ] M4.4 — Composable domain overlays and a versioned engineering rule registry · `IN PROGRESS` · `fm/eak-eng-rules` lane (owner not yet named in §2) · deps: M4.3
  - open: [#164](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/164) (`fm/eak-eng-rules`, ADR-0061) at dea5d53: PR CI **red** (`linux`, `cross-platform (windows-latest)`, `cross-platform (macos-latest)` failure at 06:31Z; still red at 2026-11-28T18:48Z, 4 of 5 jobs failed); no review yet
  - groundwork: rule configuration and the rule-ID registry (ADR-0046)
  - gap: green PR CI, review, merge and main CI
- [ ] M4.5 — Port validated DESK taxonomy/knowledge with provenance and licensing review · `IN PROGRESS` · unassigned · deps: M1.3
  - open: [#166](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/166) (ADR-0062): `crates/eak-intelligence/data/desk_knowledge.json`, generated by `scripts/gen-desk-domains.sh` from DESK 9e44e7c (MIT): 66 rules, 46 references (bibliographic only), 206 component families; no IR change. PR CI 5/5 green; no review yet
  - gap: review, merge and main CI; then a §1.2 evaluation by firstmate before `*`
- [ ] M4.6 — Design profile compiled from confirmed/derived values only · `IN PROGRESS` · unassigned · deps: M4.1, M4.4
  - open: [#179](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/179): design profile from confirmed values and readiness gates (title: ADR-0063; stacked on #164). PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - gap: review, merge and main CI · blocker: deps M4.1, M4.4; no owner
- [ ] M4.7 — Traceability requirements → constraints → parts → blocks → nets → checks · `NOT STARTED` · unassigned · deps: M4.6, M6.1
  - gap: no PR or main CI evidence yet · blocker: deps M4.6, M6.1; no owner
- [ ] M4.8 — Rules/knowledge editor or inspectable knowledge browser, with validation tooling · `NOT STARTED` · unassigned · deps: M4.4
  - gap: no PR or main CI evidence yet · blocker: deps M4.4; no owner

**Gate M4:** EAK classifies a real board request, exposes missing values, compiles a traceable
profile and blocks unsafe or under-specified operations. Gate state: **open**.

### M5 — Component intelligence, datasheets and BOM
- [ ] M5.1 — Component-family requirements and role-driven candidate search · `IN PROGRESS` · eak-library · deps: M4.1
  - open: [#165](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/165) (`fm/eak-m5-1`) at 523e2e5, role-driven candidate search, comparison and equivalence: PR CI 5/5 success; no review yet
  - groundwork: MPN discovery [#114](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/114), library DB search [#122](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/122)
  - gap: review, merge and main CI; then a §1.2 evaluation by firstmate before `*`
- [ ] M5.2 — Reliable LCSC source integration and matching with evidence/timestamps · `IN PROGRESS` · eak-library · deps: M5.1
  - open: [#206](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/206): LCSC part source over the documented signed agent API (stacked on `fm/eak-m5-9`). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: LCSC not-connected slot [#120](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/120); constraint: no LCSC private APIs
  - gap: review, merge and main CI; then a §1.2 evaluation by firstmate before `*`
- [ ] M5.3 — JLCPCB assembly-part mapping and provider status reporting · `IN PROGRESS` · eak-library · deps: M5.2
  - open: [#199](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/199): assembly class per sourcing line from explicit records, with provider status (stacked on `fm/eak-m5-2`). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: assembly classification from user attestation (ADR-0034)
  - gap: review, merge and main CI; then a §1.2 evaluation by firstmate before `*`
- [ ] M5.4 — Datasheet ingestion/parsing with source/page traceability and confidence · `IN PROGRESS` · eak-library · deps: M5.1
  - open: [#200](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/200): datasheet table ingestion with page, section and confidence (stacked). PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: datasheet references and typed specs [#116](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/116); no parsing on `main` yet
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M5.5 — Verified pin maps, symbol/footprint/pad mapping and package validation · `IN PROGRESS` · eak-library · deps: M5.4
  - open: [#201](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/201): datasheet pinout verification PP-006/PP-007 (stacked on #200). PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: footprint verification FP-001..010 [#113](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/113); personal-library editing [#128](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/128)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M5.6 — Candidate comparison on electrical, mechanical, thermal, supply and cost criteria · `IN PROGRESS` · eak-library · deps: M5.1, M5.4
  - open: [#165](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/165), as M5.1
  - gap: no main CI evidence yet; M5.4 (datasheet parsing) is not done
- [ ] M5.7 — Safe alternative/equivalence checks with explicit unknown states · `IN PROGRESS` · eak-library · deps: M5.6
  - open: [#165](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/165), as M5.1
  - gap: no main CI evidence yet
- [ ] M5.8 — Passive derivation/calculation records and structured BOM approvals · `IN PROGRESS` · unassigned · deps: M4.6
  - open: [#202](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/202): passive derivation records with E-series choice and worst case. PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - open: [#203](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/203): structured BOM approvals (title: schema v14, ADR-0063; stacked on `fm/eak-m5-8`). PR CI 6/6 green; no review yet
  - open: [#204](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/204): desktop BOM approval panel (stacked on #203). PR CI **red** (5 of 6 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: held [#6](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/6) (buck derivations, not ported)
  - gap: review, merge and main CI · blocker: dep M4.6 (#179, red)
- [ ] M5.9 — Supplier stock/price freshness semantics, inventory states and sourcing report · `IN PROGRESS` · eak-library · deps: M5.2
  - open: [#198](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/198): sourcing report with offer freshness, inventory states and second source (stacked on `fm/eak-m5-1`). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - open: [#205](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/205): desktop sourcing report and library tools (M5.9, M5.1; stacked). PR CI **red** (5 of 6 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: `SupplierOffer` and stale labels (ADR-0028/0032, code-reviewed only)
  - gap: review, merge and main CI; then a §1.2 evaluation by firstmate before `*`

**Gate M5:** a real BOM is assembled from sourced candidate records, with datasheet, pin and
footprint evidence, derived passives, procurement states and no fictional availability. Gate state: **open**.

### M6 — Requirements-driven schematic and design compilation
- [ ] M6.1 — Functional block planning tied to requirements and chosen parts · `NOT STARTED` · unassigned · deps: M4.6, M5.6
  - gap: no PR or main CI evidence yet · blocker: deps M4.6, M5.6; no owner
- [ ] M6.2 — Machine-readable block specs and typed schematic compilation · `NOT STARTED` · unassigned · deps: M6.1
  - gap: no PR or main CI evidence yet · blocker: deps M6.1; no owner
- [ ] M6.3 — Pin/net-level verification against the intended block/netlist · `IN PROGRESS` · unassigned · deps: M6.2
  - open: [#176](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/176): pin-by-pin schematic vs intended netlist, both directions (router stack). PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - gap: review, merge and main CI · blocker: deps M6.2; no owner
- [ ] M6.4 — Schematic change proposals with readable object diffs and impact summaries · `IN PROGRESS` · eak-v2-proposal · deps: M3.10
  - groundwork: proposal review groups rows by object (#111)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M6.5 — Extend ERC coverage and gate traceability · `IN PROGRESS` · electronics lead · deps: M4.4
  - open: [#177](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/177): required schematic_erc gate (title: ADR-0065; router stack). PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: ERC with `not_implemented`/`limitations` reporting; ERC-025 (#141)
- [ ] M6.6 — Validate the complete workflow on representative embedded, power, RF and mixed-signal boards · `NOT STARTED` · unassigned · deps: M6.3, journeys A–C
  - gap: no PR or main CI evidence yet · blocker: deps M6.3, journeys A–C; no owner

**Gate M6:** a confirmed requirements/BOM set produces or guides a real schematic, with every
part, pin and net traceable and all required ERC gates truly evaluated. Gate state: **open**.

### M7 — Multilayer PCB engine and advanced routing
- [ ] M7.1 — Complete PR #138/#139 differential-pair work after verifying CI and integration · `CI VERIFIED` · electronics lead · deps: none
  - landed: [#138](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/138) · [ef566c8](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/ef566c8); [#139](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/139) · [a202556](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/a202556)
  - ci: [ci 45844579169](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45844579169) success (main ef566c8); [ci 45853087718](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45853087718) success (main a202556)
  - limits: integration on a dense constrained board is not yet proven (M7.4)
  - next: starred only when #142 passes with the pair coupled and within skew
- [ ] M7.2 — Complete and verify PR #140 blind/buried via routing and stack-up-valid via spans · `CI VERIFIED` · electronics lead · deps: none
  - landed: [#140](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/140) · [500e938](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/500e938)
  - ci: [ci 45858355299](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45858355299) success (main 500e938, all 5 jobs)
  - next: acceptance on the M7.11 suite (blind/buried board)
- [ ] M7.3 — Complete and verify PR #141 via current, junction temperature and insulation/spacing checks · `CI VERIFIED` · electronics lead · deps: none
  - landed: [#141](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/141) · [0df008b](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/0df008b) (DRC-027, ERC-025, DRC-002 per declared insulation)
  - ci: [ci 45855454190](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45855454190) success (main 0df008b)
  - limits: IPC/IEC tables not checked against the standard text; engineering cross-check not recorded
- * M7.4 — Complete the PR #142 constrained acceptance-board failure without weakening it · `COMPLETE (*)` · electronics lead · deps: M7.5
  - landed: [#142](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/142) · [24a8789](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/24a8789) (the board), then [#148](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/148) · [87af553](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/87af553): the DRC-019 check moved into `via_spacing()` and got a regression test. Paths: `crates/eak-validation/tests/acceptance_route.rs`, `crates/eak-engineering/src/router/diffpair.rs`
  - ci: main [ci 45868276462](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45868276462) (24a8789) and [ci 45880446742](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45880446742) (87af553), each 5/5 success. Read by eak-roadmap in the `linux` log, each `... ok`:
    - `constrained_usb_device_is_auto_routed_complete_coupled_and_drc_clean`;
    - `router::diffpair::tests::member_vias_closer_than_the_hole_spacing_are_a_drc_019_conflict`
  - review: #142 was reviewed twice, then approved (6078057384). #148 was approved by independent review (6079030774)
  - engineering: every power segment is ≥ max(IPC-2221, net class); +5V is > 0.25 mm; pair skew and Zdiff are within tolerance. Cross-check: IPC-2221 external, k = 0.048, gives 0.116 mm at 0.5 A and 0.302 mm at 1 A
  - negative: centres 0.752 mm apart (0.452 mm edge to edge, against a 0.5 mm minimum) give `CLEARANCE_CONFLICT [DRC-019]`; 0.8 mm apart passes; covers any pair, not only the first, and a member with no vias. The board also asserts an empty ratsnest, no shorts and zero DRC errors
  - **limitations:**
    - IPC-2221B data is `VERIFIED_AGAINST_STANDARD = false`, and IPC-2152 is not implemented;
    - one board only, and its inner layers are planes, so no inner-layer signal routing is proven;
    - #148 nit 2: `pair_clearance` takes the largest matrix cell, including hole and outline cells. That is conservative, but stricter than `violation()`
  - starred 2026-11-27 on the firstmate rule (msgs 007, 012, 013): main CI 5/5 at 87af553 on all platforms
- * M7.5 — Per-net width and clearance semantics, including closely spaced module pads · `COMPLETE (*)` · electronics lead · deps: none
  - landed:
    - [#148](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/148) · [87af553](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/87af553): the per-net retry grid (`own_grid`) grows each obstacle by the pairwise rule `pair_clearance` (= `clearance::required`, raised to the matrix) instead of the routed net's largest clearance. Before, the retry could never fire when any class had a larger clearance. It also restores `routing_spacing_follows_the_declared_insulation` on `required`;
    - earlier: #140 (`own_grid`/`inflate`) and #141 (`clearance::required`, DRC-002)
  - ci: main [ci 45880446742](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45880446742) 5/5 success (87af553). Each `... ok` in the `linux` log:
    - (a) `a_nets_own_larger_clearance_is_enforced_while_a_fine_net_routes_closer`;
    - (b) `the_router_reports_a_connection_whose_own_clearance_cannot_be_met`;
    - (c) `voltage_spacing_is_unknown_not_pass_while_an_input_is_undeclared`;
    - `clearance::tests::routing_spacing_follows_the_declared_insulation`;
    - `fine_pitch_escapes_route_next_to_a_wide_power_net` (ci 45868276462)
  - review: #148 independent review **approve** (6079030774). Its IPC-2221B Table 6-1 reading (51–100 V B2 0.6 mm; 251–300 V B2 1.25 mm) matches `ipc.rs`
  - negative: (a)–(c) above cover the PASS, FAIL/refusal and UNKNOWN paths
  - **limitations:**
    - as M7.4. Creepage only across declared barriers; clearance and creepage share the |V1−V2| basis;
    - #148 nit 1: test (b) checks the WIDE net in the neck only by track endpoints. A single straight segment would slip past that check, but is still caught by `wide.len()==1`, the ratsnest entry and DRC-002 clean;
    - #148 nit 2, as M7.4;
    - #148 nit 3: the limitation text at `drc.rs:1009` still says the autorouter keeps neither the matrix nor the net-pair rules. That understates the router (no overclaim)
  - starred 2026-11-27 on the firstmate rule (msgs 007, 012, 013): main CI 5/5 at 87af553 on all platforms
- [ ] M7.6 — Real multilayer autorouting with layer transitions/via selection and robust rip-up/reroute · `IN PROGRESS` · electronics lead · deps: M7.2
  - planes increments: inc 1, [#155](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/155) · [fed9a6d](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/fed9a6d): schema v10 reference-plane limits (ADR-0059), [ci 45882581969](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45882581969) success. Its review fix [#158](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/158) · [ec7977b](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/ec7977b) merged: `SetEngineeringInputs` keeps the v10 limits when a caller omits them (`crates/eak-runtime/src/command.rs`, regression test `crates/eak-runtime/tests/ir_v10.rs`, ADR-0059 updated; independent review approve 6079578221); main [ci 45921742555](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45921742555) success, 5/5
  - open (stacked, each with PR CI 5/5 success, no review yet): [#150](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/150) plane model, [#151](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/151) reference-plane DRC, [#153](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/153) split-plane routing and return vias, [#154](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/154) acceptance board, [#162](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/162) declared return-via distance and plane neck check
  - gap: **#151 adds rules under DRC-028..031, but DRC-028 is already the voltage-drop rule on `main` (#143).** The stack needs new rule IDs before it can merge. Blocker: that stack must land
  - landed: [#135](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/135) · [58f4fe3](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/58f4fe3), determinism [#136](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/136) · [cea00f7](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/cea00f7)
  - ci: [ci 45832122842](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45832122842) success; [ci 45847891125](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45847891125) success
  - limits: robustness on dense boards not shown (M7.4, M7.11)
- [ ] M7.7 — Pair-aware differential routing, impedance and skew/length constraints across layers · `IN PROGRESS` · electronics lead · deps: M7.1
  - landed: [#133](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/133) · [73be8a3](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/73be8a3) (ADR-0055/0056); ci: [ci 45841440634](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45841440634) success
  - open: [#163](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/163) (`fm/eak-m77-pairs`) at fe6f6cd, pair-aware layer choice by impedance band: PR CI 5/5 green at 2026-11-28T18:48Z; no review yet
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M7.8 — RF keep-out/antenna/return-path checks and reference-plane awareness · `IN PROGRESS` · electronics lead · deps: M7.6
  - open: [#170](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/170): antenna keep-out declared (DRC-033), region keep-outs, return-path rules. PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - open: [#172](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/172): footprint-carried antenna keep-out (title: schema v13, ADR-0062). PR CI **red** (4 of 6 jobs failed) at 2026-12-12T06:00Z; no review yet
  - landed: RF keep-out test in [#137](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/137) · [969e3c5](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/969e3c5); ci: [ci 45849973705](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45849973705) success
  - limits: no return-path or reference-plane continuity check yet
- [ ] M7.9 — High-speed rules where inputs/models are defined · `IN PROGRESS` · electronics lead · deps: M7.7
  - open: [#171](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/171): single-ended impedance DRC-034 (title: schema v12, ADR-0061). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - gap: review, merge and main CI · blocker: deps M7.7
- [ ] M7.10 — Copper plane, connectivity, stitching, thermal and power-distribution checks · `IN PROGRESS` · electronics lead · deps: M7.6
  - open: [#174](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/174): DRC-037 stitching-via spacing (title: schema v15, ADR-0064). PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: planes and stack-up (E5, ui-evidence `scenarios/e5-planes.json`); zone stitching and dead-copper removal (ADR-0030, code-reviewed only)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M7.11 — Diverse constrained-board acceptance suite (dense MCU pads, blind/buried, diff pair, RF, high-current, high-voltage, mixed-signal, multilayer) · `IN PROGRESS` · electronics lead · deps: M7.4
  - open: [#175](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/175): acceptance suite: RF, blind/buried, mixed-signal, high-current. PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - gap: review, merge and main CI · blocker: deps M7.4
- [ ] M7.12 — Deterministic route quality and performance on measured boards; benchmark report · `IN PROGRESS` · electronics lead · deps: M7.11
  - open: [#175](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/175): route benchmark, with the M7.11 suite. PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: determinism evidence in CI output (#136)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`

**Gate M7:** all required nets route on supported stacks, constraints and keep-outs are respected,
geometry and readback validate, the acceptance boards pass, and no rule was weakened. Gate state: **open** (M7.6 stack open; M7.11 open in #175, red).

### M8 — Comprehensive engineering verification
- [ ] M8.1 — Complete electrical rule coverage with explicit UNKNOWN/NOT_IMPLEMENTED reporting · `IN PROGRESS` · electronics lead · deps: M4.4
  - open: [#180](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/180): electrical rule coverage report with NOT_IMPLEMENTED rows (title: ADR-0064; stacked on #164). PR CI **red** (4 of 5 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: reports list `not_implemented` and `limitations`; engineering gates PASS/FAIL/UNKNOWN/NOT_RUN (ADR-0021)
- [ ] M8.2 — Clearance/creepage/insulation rules with standard provenance and verified tables · `IN PROGRESS` · electronics lead · deps: M8.1
  - open: [#181](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/181): spacing tables as datasets with per-cell provenance (title: ADR-0065). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - landed: DRC-002 per declared insulation (#141)
  - limits: tables not verified against the standard text
- [ ] M8.3 — Current capacity, via capacity, voltage drop and power-distribution verification · `IN PROGRESS` · electronics lead · deps: M7.10
  - landed: DRC-027 via current (#141). DRC-028 DC voltage drop: [#143](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/143) · [c1d666b](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/c1d666b). Paths: `crates/eak-engineering/src/pathres.rs` (resistor network of the routed copper: track chords, via barrels, equipotential pads, ρ(T)), `crates/eak-validation/src/drc.rs`, `gates.rs` (`electrical_constraints` gate), `crates/eak-validation/tests/voltage_drop.rs`
  - ci: main [ci 45921705426](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45921705426) success (c1d666b, all 5 jobs)
  - review: request changes 6078623809 (arc tracks could give a false PASS), concerns 6079146426, then re-review **approve** 6079529737 at ffcfbf0
  - engineering: hand-calculated cases in `pathres.rs` (straight track, track+via+track, parallel paths, mid-track split, arc ρ·r·θ/(w·t)); independent cross-check beyond the reviewer's not recorded
  - negative: UNKNOWN names a missing current, ambient temperature, copper weight, via plating, unrouted pads or source pad; a power net with no allowed drop is UNKNOWN, never PASS
  - **limits:** a net with a copper zone is UNKNOWN (pour conduction not modelled), so the 4-layer reference board stays DRAFT on DRC-028; no power-distribution (PDN) analysis
  - gap: pour conduction and PDN verification are still to do, so the goal stays IN PROGRESS; then a §1.2 evaluation before `*`
- [ ] M8.4 — Thermal/junction-temperature and copper-heating analysis with defensible assumptions · `IN PROGRESS` · electronics lead · deps: M8.3
  - open: [#182](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/182): thermal analysis of copper heating and junction temperature (title: ADR-0066). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - landed: ERC-025 junction temperature (#141)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M8.5 — Differential pair/impedance/SI checks for declared supported stack-ups · `IN PROGRESS` · electronics lead · deps: M7.7
  - landed: DRC-024..026 (#137)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M8.6 — Mechanical/3D/clearance/cutout/height/connector/enclosure checks · `IN PROGRESS` · electronics lead · deps: M4.1
  - open: [#183](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/183): MECH-005 part bodies within the outline and clear of cut-outs (title: ADR-0067). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: MECH checks; one board geometry for DRC/2D/3D [#107](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/107)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M8.7 — DFM/fabricator rule profiles and fabrication-output integrity checks · `IN PROGRESS` · electronics lead · deps: M9.3
  - open: [#184](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/184): fabrication profile loader check and content hash (title: ADR-0068). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: release integrity [#123](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/123) (ADR-0054)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M8.8 — Unified Checks workspace with object-linked findings and remediation workflow · `IN PROGRESS` · unassigned · deps: M8.1
  - open: [#185](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/185): checks queue with remediation tracking (title: ADR-0069). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - open: [#186](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/186): desktop Checks workspace, stacked on #185. PR CI **red** (1 of 6 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: Findings panel (ui-evidence `scenarios/b5-findings.json`), Problems panel [#105](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/105) (`scenarios/g2-problems.json`)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M8.9 — Independent verification of agent-generated design proposals · `IN PROGRESS` · eak-v2-proposal · deps: M3.10
  - open: [#187](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/187): independent verification verdict and gate delta on proposal reviews (title: ADR-0070). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - open: [#188](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/188): desktop shows EAK's verification verdict in the proposal review (stacked on #187). PR CI **red** (1 of 6 jobs failed) at 2026-12-12T06:00Z; no review yet
  - groundwork: proposals carry a check delta (ADR-0051)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`

**Gate M8:** every applicable required check has a real evaluator and traceable evidence, missing
inputs stay visibly UNKNOWN or BLOCKED, and negative tests prove fail-closed behaviour. Gate state: **open**.

### M9 — Simulation, manufacturing and real-board validation
- [ ] M9.1 — Simulation workflow integration and documented supported model scope · `IN PROGRESS` · electronics lead · deps: M1.4
  - open: [#189](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/189): documented model scope and revision-bound simulation evidence (title: ADR-0071). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: `crates/eak-simulation`, `SimulationPanel.tsx` (honesty pass F9)
  - gap: review, merge and main CI; then a §1.2 evaluation by firstmate before `*`
- [ ] M9.2 — Revision-bound BOM, Gerber, drill, CPL, netlist and documentation package · `IN PROGRESS` · electronics lead · deps: M8.7
  - open: [#190](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/190): IPC-D-356 and JSON netlists in the revision-bound package (title: ADR-0072). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: revision-bound packaging (#123); output documents D3 (ui-evidence `scenarios/d3-output.json`); outputs remain DRAFT
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M9.3 — Output parsing/readback and cross-file consistency checks · `IN PROGRESS` · electronics lead · deps: M9.2
  - open: [#192](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/192): cross-file consistency of a written package (title: ADR-0073; stacked on #190's lane). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: Gerber/drill parse-back (#123)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M9.4 — Manufacturing approval/release flow with an immutable evidence package · `IN PROGRESS` · electronics lead · deps: M9.3, M3.8
  - open: [#193](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/193): immutable release evidence seal (title: ADR-0074; stacked on #192). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: release check surface (ui-evidence `scenarios/e7-release.json`)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M9.5 — Representative reference designs routed through EAK end to end · `IN PROGRESS` · electronics lead · deps: M6.6, M7.11
  - open: [#194](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/194): representative reference designs end to end (test only). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - gap: review, merge and main CI · blocker: deps M6.6, M7.11 (#175, red)
- [ ] M9.6 — Fabricate at least one EAK-generated prototype through a real manufacturer · `BLOCKED` (awaiting captain authorization) · captain · deps: M9.5
- [ ] M9.7 — Assemble, inspect and run documented electrical tests on the fabricated board · `BLOCKED` (awaiting captain authorization) · captain · deps: M9.6
- [ ] M9.8 — Record rework/failure lessons and compare predictions with measurements · `BLOCKED` (waits on M9.6/M9.7) · unassigned · deps: M9.7
  - open (software side only): [#195](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/195) bench measurements against predicted DC drop (title: ADR-0076; PR CI **red**, 4 of 5 jobs failed) and [#196](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/196) desktop Bench panel for human-only measurements (stacked; PR CI **red**, 5 of 6 jobs failed), at 2026-12-12T06:00Z; no review yet. The goal stays BLOCKED: no board exists to measure.
- [ ] M9.9 — Prototype/manufacturing validation status separate from software test status · `IN PROGRESS` · unassigned · deps: M0.5
  - open: [#197](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/197): hardware validation apart from software status (title: ADR-0075). PR CI 5/5 green at 2026-12-12T06:00Z; no review yet
  - groundwork: `STATUS.md` verification labels already separate CI from real-window evidence
  - gap: review, merge and main CI; then a §1.2 evaluation by firstmate before `*`

**Gate M9:** a real board made from EAK outputs is inspected and measured, and discrepancies are
recorded and fixed. One board does not prove universal hardware correctness. Gate state: **blocked** (captain authorization).

### M10 — Product polish, installation, reliability and release
- [ ] M10.1 — End-to-end journeys for first run, project, agent, schematic, PCB, checks, manufacturing · `IN PROGRESS` · unassigned · deps: M2.1, M8.8
  - groundwork: Project Home and first run [#108](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/108) (`scenarios/g1-home-firstrun.json`), real-window PCB flow (`scenarios/p1-pcb-flow.json`)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M10.2 — Every visible control functional, accessible and keyboard-operable · `IN PROGRESS` · unassigned · deps: M1.4
  - groundwork: dead-control sweep (`scenarios/a1-menus.json` e1 rows), honesty pass (`scenarios/f9-honesty.json`), keys (`scenarios/f8-keys.json`)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M10.3 — App restart/recovery, crash handling, log/export and project backup/restore · `IN PROGRESS` · unassigned · deps: M3.5
  - groundwork: journal recovery, persisted UNKNOWN_OUTCOME recovery block
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M10.4 — Supported platforms verified on real CI desktop environments; platform limits documented · `IN PROGRESS` · unassigned · deps: none
  - groundwork: `ci` cross-platform jobs (Windows, macOS arm64/x64); ui-evidence is Linux/Xvfb only; `docs/PLATFORM_SUPPORT.md`
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M10.5 — Reliable install/update/uninstall, checksums, provenance and release automation · `IN PROGRESS` · unassigned · deps: M10.4
  - open: [#167](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/167): `scripts/install.sh` and `scripts/install.ps1` rewritten (install, update, rollback, uninstall, status; SHA256SUMS checked before unpacking; staged switch with rollback), plus CI that runs them. PR CI 10/10 green at 2026-12-12T06:00Z, including the five `install` jobs (Linux, macOS arm64/Intel, Windows PowerShell 5.1); **conflicts with main** in README.md since 167f150. Independent review: changes requested, [pullrequestreview-6311132037](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/167#pullrequestreview-6311132037) (resolve the conflict; add CI coverage for a missing release and for rollback with no previous version; `install.sh` does not skip draft releases)
  - groundwork: `release.yml` (SHA256SUMS, provenance.json, installer smoke tests); [v0.2.0-rc.1](https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/tag/v0.2.0-rc.1)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M10.6 — Code-sign/notarize builds where credentials permit; disclose unsigned builds otherwise · `IN PROGRESS` · unassigned · deps: M10.5
  - limits: no signing credentials; releases are disclosed as unsigned pre-releases
  - gap: no PR or main CI evidence yet · blocker: deps M10.5; no owner
- [ ] M10.7 — Performance/memory benchmarks on modest hardware; optimize measured bottlenecks · `NOT STARTED` · unassigned · deps: M7.12
  - groundwork: resource profiles and bounded jobs (code-reviewed only)
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M10.8 — Security review of secrets, provider login, MCP/tool execution, workspace access, agent isolation · `NOT STARTED` · unassigned · deps: M2.5, M3.6
  - gap: no PR or main CI evidence yet · blocker: deps M2.5, M3.6; no owner
- [ ] M10.9 — Documentation, tutorials, troubleshooting, architecture and feature status · `IMPLEMENTED - NOT VERIFIED` · ux-docs · deps: Appendix B
  - open: [#178](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/178) (branch `fm/ux-m10-9`, base e0822c0): `docs/ARCHITECTURE.md` (crates `eak-agents` and `eak-library`, actual dependencies, workspaces, schema v11, project lock and `recovery.blocked`), `docs/DEVELOPER_OVERVIEW.md` (repository map, workflows, links), `docs/DEVELOPMENT.md` (the three GitHub workflows; it said CI was disabled), new `docs/TROUBLESHOOTING.md`, and one stale line in `docs/TERMINAL_ARCHITECTURE.md` (harness variables are exported)
  - limits: docs written from reading code on e0822c0; no build, test or app run; troubleshooting steps not exercised; no tutorials yet
  - gap: tutorials; review, merge and main CI; not `*` before firstmate confirms it
- [ ] M10.10 — Release-candidate acceptance review and release decision · `NOT STARTED` · captain · deps: M10.1–M10.9
  - gap: no PR or main CI evidence yet · blocker: deps M10.1–M10.9

**Gate M10:** the release build is reproducible, verified, installable and documented, with no
high-severity issues or misleading status claims. Gate state: **open**.

### M11 — Finished-product acceptance and ongoing quality
- [ ] M11.1 — Full end-to-end product acceptance on representative projects and domains · `NOT STARTED` · unassigned · deps: Appendix A journeys
  - gap: no PR or main CI evidence yet · blocker: deps Appendix A journeys; no owner
- [ ] M11.2 — Failure/recovery tests for agents, provider auth, task persistence and project writes · `NOT STARTED` · unassigned · deps: M3.5, journey F
  - gap: no PR or main CI evidence yet · blocker: deps M3.5, journey F; no owner
- [ ] M11.3 — All engineering, DRC/ERC, routing, DFM and release gates on supported acceptance projects · `NOT STARTED` · unassigned · deps: M7.11, M8
  - gap: no PR or main CI evidence yet · blocker: deps M7.11, M8; no owner
- [ ] M11.4 — A precise feature matrix separating unit/CI/desktop/engineering/manufacturing/hardware evidence · `IMPLEMENTED - NOT VERIFIED` · ux-docs · deps: M9.9
  - open: [#191](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/191) (branch `fm/ux-m11-4`, base e0822c0): `docs/verification/EAK_ACCEPTANCE_MATRIX.md` (D9): 29 feature rows split by unit, CI, desktop, engineering, manufacturing and hardware evidence, with each goal's state, plus journeys A–F with today's evidence and blockers
  - groundwork: `FEATURE_MATRIX.md` (older rows need a re-audit)
  - limits: compiled from `ROADMAP_EXECUTION.md`, `STATUS.md`, `FEATURE_MATRIX.md` and the repository; no CI log or ui-evidence run was re-read for it; M9.9 (its dependency) is NOT STARTED, so hardware cells stay BLOCKED
  - gap: remaining: a §1.2 evaluation by firstmate before `*`
- [ ] M11.5 — Founder sign-off on product readiness and documented limitations · `NOT STARTED` · captain · deps: M11.1–M11.4
  - gap: no PR or main CI evidence yet · blocker: deps M11.1–M11.4

**Gate M11:** every roadmap-critical goal has `*` with evidence, unresolved limitations are
explicit, and the product completes its supported workflow reliably. Gate state: **open**.

---

## 6. Standing constraints for every goal
- One EAK-IR. No write path outside `Engine::execute`. Every IR change needs an ADR, a migration
  and a round-trip test, using the next free ADR and schema number at push time. On `main` at
  e0822c0 (unchanged at 167f150) the highest ADR is 0060 and `SCHEMA_VERSION = 11`. Open PRs already claim ADR-0061 to 0076, several numbers twice (see §0).
  Rule IDs are numbered the same way: the next free DRC ID on `main` is DRC-029.
- The Terminal workspace stays functional and visually unchanged. `terminal.test.tsx` stays as it is.
- Every control does real work against real state. An unbuilt capability is shown as unavailable,
  never faked.
- Clean-room: never copy EasyEDA, Traycer, Cursor or Claude code, icons, artwork or text. No LCSC
  private APIs. No Python.
- All validation runs in GitHub Actions. No builds, tests or app runs on the founder's laptop.
- Acceptance tests are never weakened, and failures are never relabelled. Nothing is called
  manufacturing-ready.

---

## 7. Router and verification PR map (M0.6)

| PR | What | Owner | State | Roadmap goal |
|---|---|---|---|---|
| [#133](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/133) | coupled diff pairs, stack-up impedance, push-and-shove | electronics lead | merged [73be8a3](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/73be8a3); [ci 45841440634](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45841440634) success | M7.7 |
| [#134](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/134) | first verification engines (workstream B) | electronics lead | merged [c46646d](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/c46646d); [ci 45837718640](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45837718640) success | M8.1 |
| [#135](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/135) | multilayer autorouter on the real stack-up | electronics lead | merged [58f4fe3](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/58f4fe3); [ci 45832122842](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45832122842) success | M7.6 |
| [#136](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/136) | router determinism, acceptance evidence in CI output | electronics lead | merged [cea00f7](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/cea00f7); [ci 45847891125](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45847891125) success | M7.6, M7.12 |
| [#137](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/137) | diff-pair DRC-024..026, RF keep-out test | electronics lead | merged [969e3c5](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/969e3c5); [ci 45849973705](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45849973705) success | M7.8, M8.5 |
| [#138](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/138) | diff-pair length matching | electronics lead | merged [ef566c8](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/ef566c8); [ci 45844579169](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45844579169) success | M7.1 |
| [#139](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/139) | diff-pair push-and-shove | electronics lead | merged [a202556](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/a202556); [ci 45853087718](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45853087718) success | M7.1 |
| [#140](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/140) | blind/buried vias of an allowed span; per-net inflation retry | electronics lead | merged [500e938](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/500e938); [ci 45858355299](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45858355299) success | M7.2, M7.5 |
| [#141](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/141) | via current DRC-027, junction temperature ERC-025, DRC-002 insulation | electronics lead | merged [0df008b](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/0df008b); [ci 45855454190](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45855454190) success | M7.3, M8.2–M8.4 |
| [#142](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/142) | complex constrained acceptance board | electronics lead | **merged** [24a8789](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/24a8789); [ci 45868276462](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45868276462) success. CI VERIFIED; `*` waits on a DRC-019 regression test. **Not weakened** (two independent reviews). | M7.4, M7.5 |
| [#148](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/148) | per-net retry grid keeps pairwise clearance, plus the M7.4/M7.5 regression tests | electronics lead | **merged** [87af553](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/87af553); [ci 45880446742](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45880446742) 5/5 success | M7.4, M7.5 |
| [#155](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/155) | schema v10 reference-plane limits (ADR-0059) | electronics lead | **merged** [fed9a6d](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/fed9a6d); [ci 45882581969](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45882581969) success. Stack [#150](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/150)/[#151](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/151)/[#153](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/153)/[#154](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/154)/[#158](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/158) open | M7.6, M7.8 |
| [#143](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/143) | DRC-028 DC voltage drop on a copper-network model | electronics lead | **merged** [c1d666b](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/c1d666b); [ci 45921705426](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45921705426) 5/5 success | M8.3 |
| [#158](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/158) | `SetEngineeringInputs` keeps the v10 limits when not sent (#155 review) | electronics lead | **merged** [ec7977b](https://github.com/NijoP/electronics-agent-kit-new-prototype/commit/ec7977b); [ci 45921742555](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45921742555) 5/5 success | M7.6 |
| [#150](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/150), [#151](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/151), [#153](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/153), [#154](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/154), [#162](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/162) | M7.6 planes stack (model, DRC, routing, acceptance board, return-via distance and neck check) | electronics lead | **open**, stacked; PR CI 5/5 success on each. #151's DRC-028 ID collides with #143 | M7.6, M7.8, M7.10 |
| [#163](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/163) | pair-aware layer choice by impedance band | electronics lead | **open**; PR CI running at 06:31Z | M7.7 |
| no PR | diff-pair and RF keep-out checks (screenshot task) | electronics lead | landed in #137; reference-plane/return-path part still open | M7.8 |

---

## 8. Appendices

### Appendix A — Acceptance journeys (brief §14)
| Journey | Scope | State | Feeds |
|---|---|---|---|
| A — Embedded sensor board | MCU, battery/USB power, sensors, radio option, full flow to a draft package | NOT STARTED | M6.6, M9.5, M11.1 |
| B — Power electronics board | buck/boost or motor control; trace/via sizing, spacing, thermal, voltage drop, approvals | NOT STARTED (old [#10](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/10) held) | M6.6, M8.3, M11.1 |
| C — RF/wireless board | antenna region, matching, keep-outs, honest unsupported EM states | NOT STARTED | M7.8, M11.1 |
| D — Dense multilayer diff-pair board | stack-up, constrained pads, pairs, skew, vias, keep-outs, per-net clearance | IN PROGRESS (#142) | M7.4, M7.11 |
| E — Multi-agent engineering task | scout/ship delegation, evidence, one proposal, approval, engine apply, re-check | NOT STARTED | M3, M11.1 |
| F — Recovery and audit | kill/restart agents or the app; ledger, status, proposal and revision reconcile | NOT STARTED | M3.5, M11.2 |

### Appendix B — Documentation deliverables (brief §16)
| ID | File | State | Goal |
|---|---|---|---|
| D1 | `ROADMAP_EXECUTION.md` | CI VERIFIED (#144) | M0.2 |
| D2 | `docs/research/TRAYCER_REVERSE_ENGINEERING.md` | CI VERIFIED (#147; reviewer pass pending) | M1.1 |
| D3 | `docs/research/FIRSTMATE_REVERSE_ENGINEERING.md` | NOT STARTED | M1.2 |
| D4 | `docs/research/DESK_TO_EAK_DOMAIN_WORKFLOW.md` | CI VERIFIED (#146; reviewer pass pending) | M1.3 |
| D5 | `docs/product/EAK_PRODUCT_ARCHITECTURE.md` | NOT STARTED | M1.5 |
| D6 | `docs/product/EAK_AGENT_WORKSPACE_SPEC.md` | NOT STARTED | M1.5, M2.1 |
| D7 | `docs/architecture/EAK_AGENT_RUNTIME.md` | NOT STARTED | M2.9, M3 |
| D8 | `docs/architecture/EAK_ENGINEERING_KNOWLEDGE.md` | NOT STARTED | M4 |
| D9 | `docs/verification/EAK_ACCEPTANCE_MATRIX.md` | IMPLEMENTED - NOT VERIFIED ([#191](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/191)) | Appendix A, M11.4 |
| D10 | `STATUS.md`, `FEATURE_MATRIX.md`, release status, `README.md` kept to actual capability | IN PROGRESS (ongoing) | M10.9, M11.4 |

---

## 9. Change log (append-only, UTC)

- 2026-11-26T16:33Z — eak-roadmap — Roadmap created from the execution brief at `main` 500e938
  ([ci 45858355299](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45858355299)
  success). Baseline audit recorded in §4. M0.1, M0.2, M0.5 and M0.6 set to IN REVIEW. Router PRs
  #133–#143 mapped in §7. M9.6 and M9.7 set to BLOCKED (awaiting captain authorization). No goal
  starred.
- 2026-11-26T16:45Z — eak-roadmap — Opened [#144](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/144) for M0.1/M0.2/M0.5/M0.6.
- 2026-11-26T16:54Z — eak-roadmap — Merged [#144](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/144) as 641729a after firstmate approval and PR CI 5/5 success ([ci 45860988207](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45860988207)).
- 2026-11-26T17:10Z — eak-roadmap — Main CI on 641729a succeeded ([ci 45863110358](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45863110358)). M0.1, M0.2, M0.5 and M0.6 moved to CI VERIFIED; no `*` until firstmate confirms. #142 is IN REVIEW with its merge on hold: the independent reviewer requested changes (per-segment width floor = max(IPC-2221, net-class)). #130: changes requested (3 UI-truth bugs). #126 and #129 were approved and merged (e4364f7, 4c2a79d), with main CI pending. #143's PR CI is now green at 72e8065. M1.3: the DESK study was committed to `docs/research/DESK_TO_EAK_DOMAIN_WORKFLOW.md` and set to IN REVIEW pending the reviewer pass.
- 2026-11-26T17:30Z — eak-roadmap — [#146](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/146) merged as 3fdaea3 (main [ci 45866314914](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45866314914) success). Main CI also succeeded on #126 (e4364f7, [ci 45864029350](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45864029350); its ui-evidence run is still going) and #129 (4c2a79d, [ci 45864147947](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45864147947)). #142 was approved by the second independent review (pullrequestreview-6078057384) and is landing. #145 (M4.1) is in independent review. M1.1: the Traycer/REA study was committed to `docs/research/TRAYCER_REVERSE_ENGINEERING.md` and set to IN REVIEW; runtime inspection of Traycer's closed Host was not performed and is recorded as a limitation.
- 2026-11-26T17:45Z — eak-roadmap — [#142](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/142) merged as 24a8789, with main [ci 45868276462](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45868276462) 5/5 success. Firstmate decided option A (strict): M7.4 and M7.5 are set to **CI VERIFIED, not `*`**. M7.4 is missing a dedicated DRC-019 pair-via regression test; M7.5 is missing three negative tests (listed under each goal). The M7.5 evidence was corrected: 3c9901f's `routing_required` was dropped in the #140 merge, and the shared `clearance::required` replaces it. [#130](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/130) merged as a284a7d, completing WEFT. [#147](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/147) merged as bf0d17a.
- 2026-11-27 — eak-roadmap — **M4.1 starred** (first `*`). [#145](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/145) merged as 53e8313 after independent review (6078344803, then approval 6078741471). Main [ci 45873336787](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45873336787) completed 5/5 success, and the M4.1 tests are `ok` in its `linux` log. Firstmate approved the star (msg 009). Limitations stay listed under the goal. M4.2 and M4.3 are IN PROGRESS (eak-domain). Main CI also succeeded on a284a7d (#130, [ci 45868840423](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45868840423)), bf0d17a (#147, [ci 45869350235](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45869350235)) and e29179d (#149, [ci 45872919486](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45872919486)).
- 2026-11-27T01:00Z — eak-roadmap — the single 06:30 IST update (firstmate msgs 010–013).
  - **M7.4 and M7.5 starred.** [#148](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/148) merged as 87af553. Main [ci 45880446742](https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/runs/45880446742) is 5/5 success on all platforms, macOS Intel included, which meets the msg 013 condition. The DRC-019 regression test and the three M7.5 negative tests are `ok` in its `linux` log. #148's 3 non-blocking nits are recorded as limitations.
  - **Merged since #156:**
    - #155 (fed9a6d, M7.6 schema v10, ci 45882581969);
    - #152 (74a8063, M2.1/M2.2, ci 45903734163, ui-evidence 45903734193);
    - #159 (2cca381, ci 45908713259);
    - #160 (93fb197, M2.3/M2.4 detection, ci 45908722231).

    All succeeded on main.
  - **Goal states:** M2.1 and M2.2 → CI VERIFIED (eak-agents-ws).
  - **Owners updated** per msg 011.
  - **Rows:** every goal row now carries a `gap:` line where evidence or a blocker was missing.
- 2026-11-27T06:31Z — ux-docs — Took over as roadmap keeper (product and docs workstream). Audited `main` at e0822c0.
  - **State vocabulary** added at the top: NOT STARTED, IN PROGRESS, IMPLEMENTED - NOT VERIFIED, CI VERIFIED, BLOCKED, COMPLETE (`*`). `IN REVIEW` is retired.
  - **Merged since #161**, each with main `ci` 5/5 success, read with `gh run view`:
    - #161 (218605a, roadmap, ci 45920626554);
    - #143 (c1d666b, M8.3 DRC-028, ci 45921705426);
    - #158 (ec7977b, M7.6, ci 45921742555);
    - #157 (e0822c0, M4.2/M4.3, ci 45924997381, ui-evidence 45924997271).
  - **Goal states:** M4.2 and M4.3 → CI VERIFIED. M1.1 and M1.3 IN REVIEW → CI VERIFIED (main runs 45869350235 and 45866314914 success; reviewer pass still pending). M4.4, M5.6 and M5.7 → IN PROGRESS (open #164, #165). M8.3 stays IN PROGRESS (pours and PDN not done).
  - **Open PRs recorded:** #150, #151, #153, #154, #162 (M7.6), #163 (M7.7), #164 (M4.4, PR CI red), #165 (M5.1/M5.6/M5.7).
  - **Found:** #151 reuses DRC-028, which #143 took on `main`.
  - Stale "pending" or "running" notes for main runs 45869350235, 45864029101 and 45868840423 are replaced by their read result (success). No goal starred or unstarred.
- 2026-11-28T18:48Z — ux-docs — Re-audit before opening the docs PRs. `main` is still e0822c0: no merge since the last entry.
  - **Open PRs recorded:** #166 (M4.5 NOT STARTED → IN PROGRESS; PR CI 5/5 green), #167 (M10.5 stays IN PROGRESS; PR CI pending). #163 PR CI now 5/5 green; #164 still red (4 of 5 jobs). No goal starred or unstarred.
- 2026-11-28T18:55Z — ux-docs — Open PRs recorded while the docs PRs were opened. `main` is still e0822c0.
  - **Goal states:** M4.6, M6.3, M7.9, M7.11 and M7.12 NOT STARTED → IN PROGRESS (open PRs). Open lines added to M6.5, M7.8, M7.10, M8.1, M8.2, M8.4 and M8.6–M8.9. M1.2, M10.9 and M11.4 are set in their own PRs (#169, #178, #191).
  - **Found:** the router stack (#170–#177) and the engineering-rules PRs (#164, #166, #179–#181) claim ADR numbers 0061–0065 twice. PR CI for #168–#191 was not read.
- 2026-12-12T06:00Z — ux-docs — Re-audit after a 13-day pause. `main` is 167f150: one direct README commit (an install prompt for AI coding agents) after e0822c0; no PR merged, so no goal changed state on evidence from `main`.
  - **Goal states (open PRs only):** M5.2, M5.3, M5.8, M5.9, M9.1, M9.5 and M9.9 NOT STARTED → IN PROGRESS, after #189–#206 were opened on 2026-11-28 (#191 is the docs acceptance matrix). M9.8 stays BLOCKED: #195/#196 are its software side only. No goal starred or unstarred.
  - **PR CI read** for #163–#206 (the "not read" notes are replaced). Red: #164, #172–#177, #179, #180, #186, #188, #195, #196, #200, #201, #204, #205.
  - **#167 (M10.5):** independent review [pullrequestreview-6311132037](https://github.com/NijoP/electronics-agent-kit-new-prototype/pull/167#pullrequestreview-6311132037), changes requested (posted as a comment, because the PR's own account cannot request changes). Since 167f150 it conflicts with main in README.md.
  - **Found:** #203 claims ADR-0063 as well, a third claim on that number.
