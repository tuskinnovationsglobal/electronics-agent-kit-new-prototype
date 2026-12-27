# EAK agent harness — guide for coding agents

You are working on an **EAK electronics project** (schematic + PCB in one canonical EAK-IR).
Never edit `project.eak.json` or any project file yourself. Every change goes through the EAK
harness, which submits typed commands to EAK's engine with a revision check, journals them under
your agent name and session, and lets EAK's deterministic validators (not you) judge the result.

## Interfaces (same tools, same JSON)

| Interface | How |
|---|---|
| CLI | `eak <command> --json` (see `eak --help`) |
| MCP (stdio) | `eak mcp` or `eak-mcp` — e.g. `claude mcp add eak -- eak mcp` |
| Any tool by name | `eak call <TOOL> '<ARGS_JSON>' --json` |

`eak tools` names every tool on one line, `eak tools <NAME>` gives one schema. MCP `tools/list` shows a core set (ADR-0083): find the rest
with `find_tools`, read a schema with `describe_tool`, and run any tool with `call_tool`. Start the
server with `--all-tools` or `EAK_MCP_TOOLS=full` to list everything. Full reference:
`docs/ENGINEERING_API.md`.

How to engineer with these tools, and what to do about each kind of finding, is in the playbook:
`eak playbook`, or `guide {"topic":"playbook"}`.

## Stages and gates (ADR-0083, ADR-0102)

`eak stage --json` (tool `design_stage`) shows where the design stands, what holds each gate, and in
`next` the one call to make now: `tool`, `arguments` and `why`. Send it as it is. When `fill_in` is
present, first replace the values in `<>`: they are figures only the designer knows, and EAK does not
make them up. Until every part has a place, `area_budget` compares the courtyard area of each sheet with
the board (full at 70 %); settle a size in `warnings` **before** you synchronise and place (ADR-0132).
`UpsertFloorZone` plans a part of the board for the parts of some sheets; the budget and
`analyze_placement` then follow the floorplan. Three gates are enforced for agents:

| Gate | Holds | Clear when |
|---|---|---|
| `pcb_sync` | `SyncSchematicToPcb` in any form | ERC has run on this schematic, and ERC and readability have no error |
| `routing` | `AutoRoute`, `RouteDiffPair`, `ApplyFanout` and `TuneLength`, also in a batch | every part is on the board without overlap, the supplies and loaded nets have a voltage and a current, fast pairs have an impedance |
| `release` | `export_manufacturing {"draft":false}` | nothing would mark the package DRAFT: ERC, DRC, MECH, DFM and the engineering gates ran and passed. UNKNOWN holds it |

A refusal is `precondition` with `details.gate`, what holds it, and the call to make next. Disabling a
rule does not open a gate. Only a person can waive, in an interactive terminal; you cannot:

- `eak gate waive <FINGERPRINT> <REASON>` for `pcb_sync` findings, and for release checks that could not
  run. A failing release check cannot be waived.
- `eak gate waive <FINDING_ID> <REASON>`, or `part:<REF>` for all of one part, for a placement finding
  that holds `routing` (a courtyard overlap, a part off the board). The router then goes on; DRC and the
  release still report the finding. The waiver ends when one of the parts moves or changes.

A placement finding holds only the nets with a pad on the parts it names, and for an overlap its own area (ADR-0122).
`AutoRoute` routes the other nets and lists under `held` what it left out and why; ask for `nets`
elsewhere on the board meanwhile. `details.blockers` lists every blocker by kind. If many parts lie inside
one courtyard, that library courtyard is wrong (a frame or shield): correct it, do not move the parts.

Every accepted design call returns `delta`: the findings the edit brought (`new`, with a `fix` call where
there is one), the ones it `fixed`, and the state of each check `now`. Read it before the next call. On a
board with much on it (tracks, vias, parts, zones) `delta` holds the fast DRC tier near what changed, and
`coverage` says which rules ran and what did not. `partial`: the time was up, so it is not a pass.

While you place and route, use `run_check {"check":"drc","tier":"fast"}`: shorts, clearance, board edge,
holes, layers and connectivity in seconds. `rules`, `nets`, `objects`, `region` and `since_revision` narrow
a DRC. Such a run is named `DRC-PARTIAL`, is not evidence and opens no gate: finish with a whole
`run_check drc`.
Give every `Batch` that draws copper or moves parts `"reject_if_new":["DRC-002","DRC-003"]`: a batch that
would bring a new clearance violation or short is then refused whole, with the objects, nets and places.

**Regions.** A `region` narrows a call to a rectangle in nm. `render_board`, `run_check`, `AutoRoute`,
`StitchZones` and `analyze_unrouted` all take `[x0, y0, x1, y1]`, `{"min":{"x","y"},"max":{"x","y"}}` and
`{"rect":{"min","max"}}`. The last three also take a polygon, `{"outline":[{"x","y"},...]}`, and
`"layers"` beside either form.

## Project context

Inside an EAK terminal session these are exported; flags and tool arguments override them:

| Variable | Meaning |
|---|---|
| `EAK_PROJECT_DIR` | absolute project folder (`--project`, arg `project_dir`) |
| `EAK_PROJECT_ID` | the call is refused (`project_mismatch`) if the folder holds another project (`--project-id`, arg `project_id`) |
| `EAK_SESSION_ID` | your session id, recorded in the journal (`--session`) |
| `EAK_AGENT_NAME` | your agent name, recorded in the journal (`--agent`) |
| `EAK_SESSION_AGENT` | set by EAK for an agent it launched under a name; wins over `--agent` in that session (ADR-0129) |
| `EAK_HARNESS_SOCKET`, `EAK_HARNESS_TOKEN_FILE` | the desktop app's harness endpoint (informational; the CLI finds it from `<project>/.harness.json`) |
| `EAK_HARNESS_APPLY_MODE=propose` | propose mode (`--propose`, ADR-0051): design tools build a proposal the user reviews and applies in EAK; the project does not change |

There is no global "active project": every call names its project, and every response echoes
`project.id` and `project.revision` — check them.

If the EAK desktop app has the project open, calls go through the app's engine (`route: "app"`)
and the editor shows your edits; otherwise the CLI opens the project directly under its lock
(`route: "direct"`). Two engines never write the same project.

## Calls beside each other, time limits and stored results (ADR-0124)

Only edits take turns. Reads, checks, gates, renders and analysis work on the last committed
revision, wait for nobody and keep nobody waiting; the answer names the revision it judged.

- `timing` in every answer: `queued_ms` (waiting), `exec_ms` (working), `queue_depth` and
  `blocked_by` (the tool and agent an edit waited for).
- Long tools take `max_seconds`. When it is over they answer with `partial: true`, `covered` and
  `not_covered`; `errors` is then `null` and `eak` exits with code 5. That is not a pass. Call again
  with more time: finished checks are not repeated.
- A read may describe a revision that is no longer the newest: compare its `revision` with the one you
  are about to change.
- A long tool blocks until it is done; that is all most agents need. With `wait_s` it answers after
  that time at the latest, with its result or with a `job_id`. `job_status {"job_id", "wait_s"}`
  gives the state (`running`, `done`, `failed`, `cancelled`, `lost`), the phase, and the tool's
  answer in `answer`; `job_cancel {"job_id"}` stops it. AutoRoute takes `wait_s` too, but as an edit
  it is not cancelled: `Undo` it. Jobs are kept for a day.
- `cached: true` means the same input was checked before, in `compute_ms`. The files are in
  `%LOCALAPPDATA%\EAK\cache\<project id>\` (Linux `~/.cache/eak/`, macOS `~/Library/Caches/EAK/`),
  which may be deleted at any time. An export checks again. A `.eak-cache` folder in a project is
  from an earlier version and not used; `eak info` names it in `unused_cache`.

## Live synchronisation (terminal → editor)

The path of one agent edit, from the shell in an EAK terminal to the pixels:

1. **Context.** The terminal session exports `EAK_PROJECT_DIR`, `EAK_PROJECT_ID`, `EAK_SESSION_ID`,
   `EAK_HARNESS_SOCKET` and `EAK_HARNESS_TOKEN_FILE` (`eak-terminal` base env + the space's
   project binding, `apps/desktop/src-tauri/src/lib.rs::terminal_state`). `eak` / `eak mcp` read
   them into a `CallContext` (`crates/eak-harness/src/context.rs`).
2. **Route.** `route::invoke` finds the app via `<project>/.harness.json` and sends one JSON line
   to the endpoint (`endpoint.rs`, token-authenticated). The app handler is
   `apps/desktop/src-tauri/src/lib.rs::harness_call`, which only serves the project the app has
   open (`project_mismatch` otherwise).
3. **Commit.** `eak_harness::handle` runs the tool on the app's engine: a design tool is a typed
   `Command` through `Engine::execute_planned` with `expected_revision` (stale → `stale_revision`) and the
   agent actor `agent:<name>@<EAK_SESSION_ID>`. Nothing writes project files directly.
4. **Event.** If the revision moved, `harness_call` emits `eak://revision-changed`
   (`apps/desktop/src-tauri/src/sync.rs`, ADR-0031): project id and dir, `revision_before/after`,
   `source: "harness"`, the caller's `session_id`, and `areas` — the top-level IR sections
   (`schematic`, `pcb`, `library`, …) read from the engine's journalled change list. Reads and
   rejected commands emit nothing.
5. **Refetch.** The open workspace (`apps/desktop/src/Workspace.tsx`, decisions in
   `revisionSync.ts`) drops events for another project or for a revision it already shows, fetches
   one `current_project` snapshot, and applies it only if it is strictly newer than what is on
   screen. The schematic, PCB and 3D views render from that snapshot; the airwires and
   classification refetch only when an area they read changed. The 1.5 s event poll remains as a
   fallback if an event is missed.
6. **Check reports.** `run_check` moves no revision; it saves the report in the project
   (`evidence/`) and the engine records an `evidence_recorded` event. The same event poll sees it
   and the workspace reads the reports saved for the revision on screen (`saved_checks`), so ERC
   run by `eak` shows in the app, and a report of an older revision does not.

Switching between the Terminal and EDA workspaces keeps both mounted, so terminal sessions and
design state survive. Commits made by the UI itself do not emit the event (the caller already has
the response). Tests: `apps/desktop/src-tauri/tests/live_sync.rs`, `apps/desktop/src/liveSync.test.tsx`
(run in CI; not run locally).

## Workflow

1. `eak info --json` → note `project.id`, `project.revision` and `result.sheets` (id and name):
   the ids that `sheet_id` takes in `PlaceSymbol`, `AddWire`, `AddNetLabel` and others.
2. Read: `list_symbols`, `get_component`, `get_netlist`, `list_footprints`, `get_board`,
   `get_connectivity`, `get_history`. Find parts with `search_parts` (`eak parts usb-c`) and read
   one with `describe_part` (`eak part <ID>`): its pads, ratings, what is unverified and what its
   footprint cannot express. Add a user's KiCad part with `import_kicad_part`
   (`eak import-kicad`); it stays unverified (ADR-0078).
3. Modify with **one typed command per call**, passing the revision you read:
   `eak exec <REV> '{"type":"PlaceSymbol","component_id":"R_0805","position":{"x":10000000,"y":20000000}}' --json`
   The response has `revision_after`; use it as the next `expected_revision`. Group related steps
   with the `Batch` command (one revision, one undo step).
   Others may work on the project at the same time: see "Several agents on one project".
4. Verify: `eak check all --json` → structured findings (`rule_id`, `severity`, `message`,
   `location`, `objects`, `suggested_fix`) plus `not_implemented` and `limitations`.
5. Fix findings with further commands, re-check, then `eak export --json` if asked.
6. Report what you changed (revisions, op ids) and the validation results — never claim a check
   passed that you did not run, and never call a design "manufacturing-ready".

## Several agents on one project (ADR-0125)

- Send `planned_at_revision`: the revision you read when you planned the call. The call is accepted at
  a later revision when nothing it names, changes or draws over changed since. Otherwise it is
  refused with `conflict`, and `details.conflicts` lists each object with its net, layer, position,
  revision, actor and the reason.
- After a `conflict`, look at those objects and plan that part again. Do not put a newer revision
  into the same call: EAK recognises it, and copper that collides stays refused.
- With `expected_revision` alone, any change since is refused with `stale_revision`. `details.try` is
  the same call with `planned_at_revision` added.
- A `Batch` takes up to 1000 steps. Send a longer plan as several batches with the same
  `planned_at_revision`.
- `Undo` takes back your own latest change and `Redo` makes it again; what others did stays.
- `import_kicad_part` and `make_part` do not conflict with other work unless the part name was taken.

Lengths are **integer nanometres** (1 mm = 1 000 000). Rotations are `R0|R90|R180|R270`, counter-clockwise.

**The y axis points up**, on sheets, symbols, footprints and the board, in every argument and every answer:
a larger y is higher. The board is always described as seen from its top side, bottom parts included.

| Where | Axes |
|---|---|
| tool arguments and answers, Gerber, drill, placement file, DSN, STEP | x right, y up |
| pictures (`render_board`, `render_schematic`) | rulers show board millimetres with y up; pixel and SVG coordinates count y downwards; a bottom view is mirrored left to right |
| KiCad files | y down; import and `export_kicad` convert |
| the `offset_mm` of a 3D model | y down, as in KiCad |

## Operation categories

| Category | Effect | Tools |
|---|---|---|
| `read` | none | `project_info`, `list_symbols`, `get_component`, `list_footprints`, `get_board`, `get_connectivity`, `get_history`, `get_design_summary`, `get_requirements`, `get_netlist`, `analyze_placement`, `analyze_unrouted`, `analyze_length_matching`, `plan_fanout`, `verify_routing`, `approval_status`, `list_library_components`, `search_parts`, `describe_part`, `list_circuit_blocks`, `describe_circuit_block`, `classify_domain`, `render_schematic` (writes only `output/schematic-rev-N/`), `render_board` (writes only `output/board-rev-N/`), `export_kicad` (writes only `output/kicad-rev-N/`), `calc_*` (incl. `calc_copper_trace_width`, `calc_copper_voltage_drop`: every input explicit; `calc_impedance`: width and gap for a target on each layer of the stack-up), `power_analysis`, `spacing_tables`, `thermal_analysis`, `fab_profile` |
| `design` | one new revision (needs `expected_revision`) | one tool per EAK command (`PlaceSymbol`, `ConnectPins`, `SyncSchematicToPcb`, `SetBoardOutline`, `MoveFootprint`, `MoveFootprints`, `UpsertFloorZone`, `AddTrack`, `AddVia`, `AddZone`, `ApplyFanout`, `RouteDiffPair`, `TuneLength`, `AutoRoute`, `StitchZones`, `Batch`, ...), `add_circuit_block` (the `AddCircuitBlock` command: a computed USB-C, LDO, MCU, I2C, LED, crystal, reset or divider circuit; `docs/agents/CIRCUIT_BLOCKS.md`), `import_ses`, `import_kicad_part`, `make_part` (a part from a package name and a pin table), `Undo`, `Redo` |
| `simulation` | none (ngspice on a snapshot) | `simulation_status`, `run_simulation` |
| `validation` | stores evidence only | `run_check` (`erc`, `drc`, `mech`, `dfm`, `all`; causes first, with filters, ADR-0128), `run_gates` (fail-closed gates, ADR-0021; only PASS passes; `fab_profile` is optional, see "Board flow"), `schematic_readability` (SCH-001..021, ADR-0073) |
| `manufacturing` | writes `output/rev-N/` or, for a draft, `output/rev-N-DRAFT-not-for-fabrication/`; nothing while a check has errors | `export_manufacturing` |
| `flow` | spec/plan/claim/report records in `design-flow/`; `design_apply` = one new revision | `design_spec_set`, `design_spec_get`, `design_plan`, `design_apply`, `design_validate`, `design_claim`, `design_iteration_log`, `design_report` (ADR-0020; loop in `docs/agents/AUTONOMOUS_DESIGN.md`) |
| `rework` | evidence in `rework/<session>/`; `rework_apply` = one revision per repair after human approval (`eak rework approve`) | `rework_inspect`, `rework_baseline`, `rework_audit`, `rework_protect`, `rework_plan`, `rework_apply`, `rework_report` (ADR-0022; loop in `docs/agents/REWORK.md`) |
| `knowledge` | none for the design; `knowledge_import` writes only `knowledge/index.json` | `knowledge_search`, `knowledge_lookup`, `knowledge_cite`, `knowledge_import` (ADR-0024): advisory text with source/page/revision/hash, **never a validation result** |
| `task` | `<project>/agent-tasks.json` only (progress record, never evidence) | `agent_task_begin`, `agent_task_finish`, `agent_task_status` (ADR-0036): phases are recorded from observed calls; `completed` is granted only when evidence supports it. `SyncSchematicToPcb` is refused (`precondition`, `details.gate = "pcb_sync"`) until the `pcb_sync` gate is clear. `save_checkpoint` saves a named snapshot; `job_status` and `job_cancel` follow a long call (ADR-0124) |
| `proposal` | `<project>/proposals/` only; never applies | `proposal_begin`, `proposal_status`, `proposal_list`, `proposal_submit`, `proposal_discard` (ADR-0051, see "Propose mode") |
| `weft` | `<project>/weft/journal.jsonl` only; never the design | `weft_register`, `weft_agents`, `weft_send`, `weft_inbox`, `weft_tasks`, `weft_conflicts`, `weft_milestone`, `weft_history` (ADR-0053, see "WEFT orchestration") |
| `agent` | none for the design; starts, messages and ends programs in the app's terminal | `agent_launch`, `agent_list`, `agent_send`, `agent_read`, `agent_wait`, `agent_stop` (ADR-0129, see "Starting other agents") |
| `project` / `discovery` | creates a folder / none | `create_project`, `list_tools`, `find_tools`, `describe_tool`, `call_tool`, `guide`, `design_spec_schema` |

## Requirements (schema v9, ADR-0057; conflicts and domain classification v11, ADR-0060)

`eak requirements --json` (tool `get_requirements`) returns the structured requirement record,
its evaluation and the field catalogue: completeness per section, which operations (architecture,
part selection, schematic capture, power sizing, board outline, placement, routing, safety
spacing, manufacturing release) each missing value blocks (`blocked_by`), which recorded values
each still needs confirmed (`unconfirmed`), and targeted questions.
A field with nothing recorded is `UNKNOWN`. Never put a number where nobody gave one.

Missing and unconfirmed are different (ADR-0072). A **missing** value (nothing recorded, UNKNOWN,
in conflict, or derived from a changed input) blocks. A value you recorded with its source as
`NEEDS_CONFIRMATION` does **not** block: checks compute with it, DRC-031 warns with the list of
unconfirmed values, and no result that rests on it is a pass for that value. It never becomes
`CONFIRMED` without a person. So record what you know with where it came from, and list the
unconfirmed values in your report.

- Record a value: `{"type":"SetRequirementField","path":"supply.input_voltage","status":"NEEDS_CONFIRMATION","value":{"kind":"range","min":4.5,"nom":5.0,"max":5.5,"unit":"V"},"source":{"kind":"client","reference":"kick-off call 2026-11-20"},"owner":"Client PM","risk_if_wrong":"the input protection and regulator are re-selected"}`.
  NEEDS_CONFIRMATION needs a source, the `owner` who must confirm it and `risk_if_wrong`.
  A rail or interface field is `<item id>/<field>`. Add the item first with
  `UpsertRequirementItem` (`kind` `rail` or `interface`; a rail's `parent` is the rail it is
  generated from).
- As an agent you record `UNKNOWN` or `NEEDS_CONFIRMATION`, with the source kind the value came
  from: `client` (the user said so), `document`, `datasheet`, `standard`, `calculation`,
  `assumption`, or `agent_proposal`. Only a person records `CONFIRMED` or
  `NOT_APPLICABLE`: the engine refuses them from an agent (`precondition`). Only `ClassifyDomain`
  records `DERIVED`. A recorded `UNKNOWN` names its `owner`. A rail
  or interface list has no status of its own: it is as firm as its items' material fields. Ask the person, and quote the report's question for the field.
- A different value never overwrites a recorded one: it is kept beside it in the entry's
  `conflicts`, the response warns, and the field counts as missing until a person resolves it with
  `ResolveRequirementConflict` (an agent's call is refused). `supersede: true` replaces a value
  instead, but never a person's `CONFIRMED` or `NOT_APPLICABLE` value and never an entry in
  conflict when you are an agent. Shortcut: `eak requirement set <REV> '<SetRequirementField
  arguments>'`.
- `ClassifyDomain` (`eak requirement classify <REV>`) runs the deterministic domain classifier
  and records the `domain.*` classes: `DERIVED` only for strong evidence from firm values,
  `NEEDS_CONFIRMATION` for weak evidence, and a conflict where evidence points both ways.
  `get_requirements` shows `classification` with the evidence for and against each class, and
  `recorded_up_to_date`. Do not record a class yourself as fact: propose it as
  `NEEDS_CONFIRMATION`, or run the classifier.
- Readiness is advisory: no tool refuses an operation on it yet. Say which operations are
  still blocked, and which rest on unconfirmed values, when you report.

## Look at every sheet (ADR-0073)

You cannot see the canvas, and ERC says nothing about neatness: a sheet with parts off the page
and text over wires passes ERC. After you finish or change a sheet:

1. `eak render [SHEET] --json` (tool `render_schematic {sheet?, formats?, png_size?}`) draws it to SVG and PDF
   (and PNG when `formats` has `"png"`) in `output/schematic-rev-N/` and returns the paths, the sheet size, the border and title-block
   rectangles, and the bounding box of every symbol, label and bus. `SHEET` is an id, a name or a
   1-based number. Open the PNG, PDF or SVG if you can view files; otherwise use the boxes. Objects in
   `outside_page` are not visible in the files at all.
2. `eak readability [SHEET] --json` (tool `schematic_readability {sheet?}`) measures the same drawing
   and returns findings `SCH-001`..`SCH-021` with `objects`, `location` and `suggested_fix`, metrics per
   sheet (`label_only_ratio`, `floating_symbols`, `wire_crossings`, `occupancy`, ...), a `score`
   (at most 89 with a warning, 50 with an error), `neat` and `next`, the call to make next.
3. Fix the findings with typed commands and repeat. `LayoutSchematic {sheet_id?}` (ADR-0076) places and
   wires a whole sheet from its netlist and is the first thing to try; the netlist never changes. It moves every
   symbol; with `keep: ["U1"]` those named stay as placed, with `only: ["R9"]` all others do (ADR-0134). Do not call a schematic done while `neat` is
   false; if a finding has to stay, name it and say why. Judge the info findings (crossings, an
   almost empty sheet) yourself: they do not affect `neat`.

`neat: true` means every rule ran and none reported a warning or an error. It is not an
electrical check: run ERC as well. Error-level findings hold the `pcb_sync` gate. In propose mode both tools show the
copy with your proposal applied. The rule table is at the top of
`crates/eak-validation/src/readability.rs`.

## Look at the board (ADR-0085)

DRC tells you what breaks a rule, not whether the placement makes sense. Render the board and open
the pictures **after placement** and again **after routing**:

1. `eak render-board [VIEW] --json` (tool `render_board {view?, region?, nets?,
   include_unplaced?, formats?, highlight_nets?, show_ratsnest?, show_drc?, png_size?}`) writes SVG and PNG files to `output/board-rev-N/` and
   returns their paths, the board's bounding box and, per view, the `tracks`, `vias`, `zones` and
   `holes` drawn and the number of `unrouted` connections on the whole board. A later render of the
   same view and revision replaces the file.
2. Views: `top`, `bottom`, `all` (every copper layer through the board; these three are the
   default), `layers` (one picture per layer) or one layer such as `layer:In1.Cu`, `layer:F.Mask`,
   `layer:drills`. The bottom view and single bottom layers are mirrored: they show the board from
   below. The rulers give board coordinates in millimetres in every view, so you can read a
   position off the picture and use it in a command.
   The picture shows the board; parts that still wait beside it are listed in `unplaced`, by sheet.
   To look closer give a `region` (`[x0, y0, x1, y1]`, nm, y up) or `nets` to crop to.
3. After placement look for parts off the board or on top of each other, connectors away from
   their edge, decoupling capacitors far from their pins, and long or crossing dashed yellow lines
   (unrouted connections). Move parts and render again before you route: `MoveFootprint` for one,
   `MoveFootprints {"footprint_ids", "by", "rotate"}` for a group that keeps its arrangement.
4. After routing look for yellow lines that are left, detours, pours cut into strips and tracks
   through keep-outs. `highlight_nets` draws named nets in magenta and fades the rest; `show_drc`
   marks each finding that has a location with its number and rule, listed under `drc.marked`.

A picture proves nothing: run `run_check drc` as well. A PNG leaves out pad numbers too small to
read (`pad_numbers_too_small`); raise `png_size` or open the SVG for them.

## Design review checks (ERC-026..032)

`run_check erc` also looks for what a senior engineer looks for in a schematic review. Run it
before you sync to the PCB and fix the findings; a schematic that only connects is not complete.

| Rule | Expects | Severity |
|---|---|---|
| ERC-026 | for every supply pin of an IC, its own capacitor (at most 4.7 µF) to ground on that net; larger ones, one per regulator on the net and the bulk capacitor of an IC with 3 or more supply pins do not count. The finding names the pins left over | warning |
| ERC-027 | exactly one pull-up per SDA/SCL line, not below (V - 0.4 V) / 3 mA (1 kΩ if the rail voltage is not declared) | warning |
| ERC-028 | enable, reset, boot and chip-select inputs driven, pulled, tied or marked no-connect | warning |
| ERC-029 | USB-C sink: its own 5.1 kΩ ±10 % to ground on CC1 and on CC2 | warning |
| ERC-030 | a load capacitor on each crystal pin, matching, and C = 2 (CL - Cstray) for 2 to 7 pF stray | warning |
| ERC-031 | a capacitor to ground on each regulator input and output (behind the inductor or diode, also across the coupling capacitor of a SEPIC, Zeta or Ćuk converter; for any other circuit a person declares it with `eak converter-output <REF> <NET>`); per output one of at least the `output_capacitance_min` rating (1 µF without it), besides one bulk capacitor (1 µF or more) per IC with 3 or more supply pins on the net | warning |
| ERC-032 | a series resistance for every LED | warning; error straight across a supply |
| ERC-033 | a declared current (`SetNetCurrent`) on every net a power transistor (5 A or more), a shunt or a converter switches or feeds. Without one the current is unknown and DRC-008, DRC-014 and DRC-027 stay UNKNOWN; the finding lists what a requirement rail, fuse, connector or converter rating says | warning; error at a shunt or a transistor of 10 A or more |
| ERC-036 | a declared current that the design does not contradict: not below a requirement, not below the sum of the declared loads (`SetPinCurrent`), not far below the ratings of the fuse, terminals, transistors or converter on the net | error for a requirement or a sum; else a warning, and the rule stays UNKNOWN until the figure is corrected or a person accepts it |

- `UNKNOWN` means not checked: the rule's `reason` and the report's `limitations` name the part and
  why (an IC without a supply pin in its library definition, a crystal without a
  `load_capacitance` rating, a bus that leaves through a connector). Fix the library data or check
  it yourself and say so. Do not report it as passed.
- The rules go by library `category`, reference prefix, pin names and pin types. Give parts you
  create a real category (`Capacitor`, `Connector`, `Crystal`, `Power`, ...), datasheet pin names
  and correct pin types, or the rules cannot see them.
- They do not know your part's datasheet. Strapping pins named as GPIO (ESP32 IO0, IO2, IO8, IO9),
  capacitor values, internal pull-ups and built-in crystal load capacitors are yours to check. If
  a warning does not apply for such a reason, say why instead of adding parts.

The heuristics are listed at the top of `crates/eak-validation/src/design_review.rs`.

## Board flow (DESK method; heuristics, not a certification)

1. Mark where each supply enters the board: a connector pin, a battery or a test point on the
   rail. A power port only names the net and draws it as a supply:
   `{"type":"LabelPin","symbol_id":"<J1>","pin":"1","name":"VBUS","kind":"power"}`. Without a source
   ERC-003 reports that nothing feeds the rail.
2. `SetBoardOutline`, `SyncSchematicToPcb`, `AutoPlace`, `render_board` (look at the placement and fix it).
   Keep copper out from under antennas (`AddRegion`) and pour the plane layers (`AddZone`) before you
   route. Then `AutoRoute` and `render_board` again.
   If no connection can be routed, AutoRoute fails with `precondition` and lists each connection
   and why; `nothing_to_do` names the nets still unrouted. `region` keeps a run to one part of the
   board, `max_seconds` limits it, and what it routed is kept either way (`allow_partial` false: all
   or nothing). Copper that is there stays unless `keep_existing` is false. Read `held` in the answer: nets
   left out for a placement finding were not tried. Under a ball grid, `plan_fanout` finds the
   place of each via, the balls that parts below block, and a better pattern for those parts;
   `ApplyFanout` lays it. For a circuit that repeats, lay out one channel and copy it with `ReplicateLayout`
   (`plan_replication` first: it matches parts and nets by the circuit). `analyze_length_matching` finds swapped pairs and length groups without
   room while parts can still move. `RouteDiffPair` routes one pair coupled on the layer you name,
   `TuneLength` brings routed nets to a length. `AddTracks` and `AddVias` lay a route you planned
   yourself, thousands of tracks or vias in one edit; put both in a `Batch` with `reject_if_new`. Before routing,
   `analyze_unrouted` and `AutoRoute {"dry_run":true}` say what is blocked and by what; they write
   nothing and need no open gate.
3. Pour GND on the outer layers too (`AddZone` per layer), except across an isolation gap, then
   `StitchZones {"net":"GND"}`: via + short track for each GND SMD pad with no via of
   its net within 1.5 mm, and a stitching via for each pour island without one. Islands that
   touch no GND copper are dropped from the fill as dead copper.
4. `run_check all`. Read `causes` first: each says how many findings it explains, which gates it
   blocks and, in `run`, the call that fixes it. Fix a cause, run again; supply what `not_checked`
   asks for. See "Reading a check report". Nothing here certifies
   the board. `run_gates {"fab_profile":"fabricator_standard"}` checks that fabricator's
   capabilities (1-2 layers); `"eak_multilayer"` holds a 3-6 layer board to EAK's own defaults,
   which are no fabricator's figures. Without the argument the profile the project declares (`SetManufacturing`,
   `fabricator_profile`) is used, and one EAK has no data for (or `"none"`) leaves the capability
   gate UNKNOWN.

**Reading a check report** (ADR-0128). The counts are always those of the whole report, and a gate
reads every finding, shown or not. By default a report holds its causes and the first findings of
each. Ask for more: `{"check":"drc","cause":"C-1a2b3c4d"}` for all findings of a cause, `rules`,
`net`, `owner` (an agent name), `zone` (a schematic sheet) and `introduced_since` (a revision) as
filters (`rules` on a DRC makes it a partial run, see above), `not_evaluated` with a rule id for the whole list of what that rule could not judge,
`"full":true` for everything: without it the answer is a digest. `owner` is the author of the object (ADR-0131);
`introduced_at_revision` and `introduced_by` say which edit brought it, `introduced_estimated` that
no earlier report confirms it, and `introduced_after_revision` that several edits come into
question. Findings on another agent's objects are that agent's to fix. *Stitching pending* is the
normal state between pouring and `StitchZones`; it still holds the release.

**Parts imported earlier.** A shield can or an edge connector imported before ADR-0121 keeps its old shape:
a filled courtyard, or far-side pads on the near side (DRC-048). Nothing repairs it until the part is
imported again: `import_kicad_part` with the same `component_id` and `"replace": true`, for a shield also
`wall_mm` and `clear_height_mm`, and `body_height_mm` for the parts inside.

What the checks assume: ground nets (`GND*`, `*GND`, `VSS`, `0V`) are 0 V unless you declare
another voltage. `supply_voltage_max` is compared directly with the part's supply rail, not derated.

## Errors

Every response is `{"ok", "tool", "category", "route", "project", "session", "result" | "error"}`.
Arguments are checked against the published schema before anything runs (ADR-0101). A refusal says
what was wrong, `error.details.next` names the call to make next, and `error.details.try`, when it
is there, is the corrected call ready to send: read it, and send it if it is what you meant. A
designator such as `R1` may stand for a `symbol_id` or `footprint_id`, and a pin name for a pin
number when only one pin has it; the result lists what was used under `resolved`.
`error.code` is one of: `unknown_tool`, `invalid_arguments`, `no_project`, `project_not_found`,
`project_exists`, `project_mismatch`, `project_locked`, `missing_expected_revision`,
`stale_revision` (the project moved on: send the call in `details.try`, which has EAK compare it with what
changed; never put only a new revision into copper planned earlier),
`conflict` (the objects in `details.conflicts` changed since you planned: plan that part again),
`approval_required` (deleting what is not yours; see "Deleting"), `not_found`, `precondition`,
`integrity`, `storage`, `nothing_to_do`,
`simulator_unavailable`, `simulation_failed`, `export_failed`, `app_unreachable`, `auth_failed`,
`internal`. CLI exit codes: 0 ok, 1 error, 2 usage, 3 validation errors found, 4 stale revision or
conflict, 5 the result is partial: stopped at its time limit, or a DRC narrowed by `tier`, `nets` or the like
(also when that found errors).

## Deleting (ADR-0131)

You may delete what is yours: what you created and no other agent changed in substance. A footprint
belongs to whoever drew its symbol, not to whoever ran the sync or placed it. What a person drew or
arranged is the person's.

Another agent's tracks, vias, wires and net labels go without a person when the same command replaces
them (new copper on the net and no connection lost; a new wire or label and every pin still on its
net), or when they are at most 5 per owner and hour. The owner is told. Anything else is refused with
`approval_required` and becomes a request:

1. The refusal has `details.request.id`. Send `approval_status {"id":"apr-…","reason":"<why>","wait_s":50}`:
   the person sees the objects and your reason in the EAK app, and the call returns when they decide.
2. `approved`: send the same command again, unchanged, with the current `expected_revision`. It works once,
   and only while the objects are as they were. `denied`: leave them and read the note.
3. Do not repeat the refused command to ask again; it joins the same request. Do other work meanwhile.

A decision and a deletion of your own objects by another agent also reach you as `notices` in the answer to
your next call. A yes in chat is not an approval, and you cannot pass one on: point the person to the app.

## Propose mode (ADR-0051)

When the user starts your session in propose mode (`--propose` or
`EAK_HARNESS_APPLY_MODE=propose`), nothing you do changes the project or its revision:

- A design tool call is checked on a copy of the project (same command code and integrity check
  as the engine) and added as a step to your session's **open proposal**, started at the current
  revision. The response has `"proposed": true`, `proposal_id`, the `created` ids and the
  `changes`; `revision_after` equals `revision_before`. Pass the same `expected_revision` (the
  project's revision) on every call. Objects you create keep the ids you were shown, so later
  steps may name them.
- Reads, `run_check`, `run_gates` and simulation show the copy with your open proposal applied
  (`result.proposal_view`); such checks store no evidence. `project_info`, `get_history` and
  `intel_*` show the project itself.
- `Undo`, `Redo` and `rework_apply` are refused (`precondition`); `design_apply` adds its plan's
  steps to the proposal.
- `proposal_begin {title, rationale}` names it (the rationale is shown to the reviewer as
  *assumed*); `proposal_status` gives EAK's review: each step's changes and the steps it
  `requires`, the total delta, ERC/DRC before and after on the copy (findings that appear or are
  resolved, rules newly UNKNOWN, labels), and `problem` if it cannot be applied;
  `proposal_submit` marks it ready; `proposal_discard` drops it.
- **There is no apply tool.** The user applies the proposal in EAK: Apply is refused unless the
  project is still at the proposal's base revision, saves a checkpoint
  (`checkpoints/rNNNNNN-before-<id>`), and executes the chosen steps as one `Batch` — one
  revision, one undo step, journalled as your agent with the user's approval. If the project moved
  on, the proposal is stale: discard it and propose again at the new revision.


## Starting other agents (ADR-0129)

Needs the EAK desktop app: agents run in its Terminal workspace, where a person sees them. Without the
app every command says so and does nothing. The same calls exist as tools (`agent_launch`, ...).

```
eak agent tools                                   # installed tools, their models, how their state is known
eak agent launch --name layout --tool claude --brief brief.md --scope pcb
eak agent wait layout --until idle --timeout 300  # exit code 5: it did not come
eak agent read layout                             # clean text; the cursor goes to stderr
eak agent send layout "Move J1 to the left edge"  # types and submits in one call
eak agent list
eak agent stop layout
```

- **Launch** returns when the tool runs, or fails with the reason and leaves no session and no name
  behind. `--dry-run` checks everything and creates nothing. A brief is a file, or `-` for stdin.
- **Edits** are proposals a person applies. `--apply` lets the agent change the project at once; an agent
  that is itself in propose mode cannot give it.
- **One name.** The tab, the project journal and WEFT all call it `layout`; its calls are recorded as
  `agent:layout@<session>`, and it is on the WEFT bus without `weft_register`.
- **State:** `starting`, `working`, `idle` (its turn is over), `needs_input` (it asks a person),
  `blocked` (it stopped on an error), `exited`. `state_source` says how EAK knows: `process` and `hook`
  are facts, `guess` is read off the screen and may be wrong. Claude Code reports through its hooks.
  Codex runs hooks only after a person trusted them in Codex, so its state is a guess, like that of
  OpenCode, Gemini CLI and Kimi.
- **Send** answers `delivered` (the tool confirmed it), `queued` (it works; the message follows when its
  turn ends) or `typed` (typed, not confirmed). `--now` types at once, which answers an open question.
- **Known limits.** Claude Code asks whether to trust a new folder before any hook runs: the state is then
  `needs_input` as a guess, and a person answers in the tab. After Esc in Claude Code the state stays
  `working` until its idle notification, about a minute later.

## WEFT orchestration (ADR-0053)

Agents on one project coordinate through typed messages in `<project>/weft/journal.jsonl`. The
registry, the tasks and every inbox are rebuilt from that journal, so the history is the state.

- **Register.** `weft_register {tool, model, capabilities}` registers the session as
  `agent:<name>@<session>`, the label the engine journal uses. `weft_agents` lists who is there.
- **Delegate.** `weft_send {kind: delegate, to, title, depends_on?}` creates a task owned by `to`.
  - Only the owner sets its status.
  - `in_progress` and `done` are refused until every `depends_on` task is `done`.
  - `weft_tasks` shows what each task waits on and whether it is ready.
- **Talk.** `weft_send` also takes `context_share`, `finding`, `status` and `blocker`.
  `weft_inbox {since}` returns what was sent to you or to everyone; pass the previous
  `next_since`. `to` takes an agent's name or its id.
- **Wait, do not poll.** `weft_inbox {since, wait_s}` comes back when a message arrives (at most 300 s;
  stay below your client's own limit for a tool call). Every answer to a registered agent has
  `unread_messages`.
- **Milestones.** `weft_milestone {action: set, name, note}` once, `{action: wait, name, wait_s}` for
  the others, `{action: list}`. It is what an agent said, not a check by EAK.
- **Refused message.** When one reading is left, `details.try` has the corrected call.
- **Review.** `weft_send {kind: review_request, proposal_id, to: <agent>|engineer}` routes a
  proposal to a reviewer other than its author. That reviewer answers with
  `{kind: review_verdict, proposal_id, verdict}`. A verdict is advice: only the engineer applies a
  proposal, in EAK.
- **Conflicts.** `weft_conflicts` lists open proposals that are `stale` (made at another revision)
  or that `overlap` (touch the same object). Applying one makes the others stale, and a stale
  proposal is refused, so nothing is overwritten silently. Reject one, or propose again on the
  new revision; EAK does not rebase.
- **History.** `weft_history` returns every event with its agent, task, proposal and revision.
- **Launched sessions.** A launcher (the Agents panel, ADR-0075) that starts `eak-mcp` with
  `EAK_AGENT_TOOL` (plus `EAK_AGENT_MODEL`, `EAK_AGENT_CAPABILITIES`, `EAK_AGENT_NAME`,
  `EAK_SESSION_ID`) gets the session registered automatically once the project exists. An
  agent launched under a name (`EAK_SESSION_AGENT`) is registered under it, and mail to the identity of
  its tool (`agent:claude-code@<session>`) reaches it too. Other sessions call `weft_register`.
