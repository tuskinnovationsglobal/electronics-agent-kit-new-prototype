# EAK status

The only status document. Checked against the code on `main` at `289118d0` on 2026-12-25 (after #241); the CI,
checks, routing, agent and count entries again on 2026-12-27 (after #320).
Direction: [ROADMAP.md](ROADMAP.md). Older records: [docs/archive](docs/archive/README.md).

**EAK is a pre-release. No board made with it is on record as fabricated, no independent engineer has
reviewed its results, and no output of it may be called ready for manufacture.**

## What the evidence means
- Builds and tests run only on GitHub Actions. **For now they run on Windows only**, by the owner's
  instruction of 2026-12-26 (#323): `windows` runs the policy scripts, frontend tests, clippy and the
  workspace tests for every pull request and on `main`. `ci` (Linux, macOS), `golden-corpus`, `benchmark` and
  `ui-evidence` start by hand only. What was merged since is **untested on Linux and macOS**.
- `ui-evidence` drives the debug app in a real window on Linux under Xvfb
  ([scenarios](docs/qa/UI_EVIDENCE.md)). It does not run on Windows or macOS. The last finished run
  ([51849359933](https://github.com/tuskinnovationsglobal/electronics-agent-kit-new-prototype/actions/runs/51849359933),
  the branch of #236) passed; the run on `main` had not finished when this was written.
- "Works" below means implemented and covered by automated tests. It does not mean proven on real
  hardware or accepted by a fabricator.

## What works

| Area | State |
|---|---|
| Design model | One EAK-IR, **schema v18**, with migration from older files. 121 typed commands with revision checks, batch, undo/redo, journal, crash recovery and project lock |
| Schematic editor | Multi-sheet: place, wire, labels, power ports, buses, off-page connectors, multi-select, rotate, mirror, copy/paste, groups, find/replace, annotation. Dragging keeps wires horizontal and vertical; pin labels sit on short stubs; field texts can be moved. Sheets have a size and title block, and placing a part off the page is refused |
| Circuit blocks | `AddCircuitBlock` computes, places and wires one of fifteen common circuits as one undo step: USB-C sink, LDO, MCU minimum, I2C pull-ups, LED, crystal, reset button, divider, buck converter, input protection, half bridge, current sensing, low-side switch, isolated input, RS-485 port. For agents and the CLI; the app has no button for it ([guide](docs/agents/CIRCUIT_BLOCKS.md)) |
| Schematic layout | `LayoutSchematic` places and wires a sheet from its netlist. It and `TidySheet` work on a copy and are refused if the netlist would change |
| PCB | 2–16 copper layers (even counts), arcs, cut-outs, keep-outs and regions, zones with thermal reliefs, stitching, declared blind/buried vias, slots and non-plated holes through to the drill files |
| Layer stack | Nominal templates for 2–16 layers; changing the count keeps edits and refuses to drop copper unless forced. Impedance models include offset stripline and embedded microstrip |
| Autorouter | Negotiated congestion on exact grids, coupled differential pairs, and a stated reason for each open connection. By net or region, with a dry run; existing copper stays unless asked. Fan-out of ball grids, single pairs and length tuning as commands of their own |
| Manual routing | Walkaround and push-and-shove. The route tool and stitching share one set of obstacle rules (`route_rules`): clearances, edges, holes and keep-outs |
| Placement | `AutoPlace` by function: connectors and antennas at the edge, ICs by signal flow, supporting parts at their pins, room around dense ICs |
| Checks | ERC, DRC, MECH, DFM, sourcing, footprint, pin-to-pad and readability rules (below). A report starts with causes and names the edit behind a finding. A fast DRC tier answers in seconds for a part of the rules or of the board; it is never evidence. Declared pairs, length groups, impedance and return paths are judged from estimates (DRC-024 to 026, 031, 037, 039, 040) |
| Requirements | Structured record with status, source and conflicts; DRC-031 compares the values with the design and warns about unconfirmed ones |
| Library | 252 built-in parts, **all unverified**; project, personal and imported libraries; part search; symbol and footprint editors; KiCad symbol and footprint import |
| 3D | Board drawn from the engine's layer data, with generated bodies for parts without a model. The bodies show a package class and must not be used to judge fit |
| Outputs | Gerber, Excellon, BOM, CPL, IPC-D-356 and JSON netlists, schematic PDF/SVG. Bound to a revision and labelled DRAFT while any gate blocks |
| Exchange | KiCad board and schematic export (`eak export-kicad`), which lists what it leaves out; Specctra `.dsn` export and `.ses` import |
| Simulation | ngspice `.op` and `.tran`, if installed; generic models only ([scope](docs/engineering/SIMULATION_SCOPE.md)); never evidence for a gate |
| Agent tools | `eak` CLI and `eak-mcp`: 234 tools, 50 listed by default, the rest through `find_tools`. `render_schematic` and `render_board` give agents pictures to look at |
| Agent workflow | Built-in [playbook](docs/agents/PLAYBOOK.md). Agents cannot update the PCB while ERC or readability has errors, nor export a non-draft package without clean ERC and DRC. A placement error holds the router for the nets and the area it concerns. Only a person can waive a gate or approve deleting another's work. Agents can start and message other agents in the app's terminal |
| Desktop app | Simplified shell with 5 navigation entries; proposals to review; embedded terminal. The Agents panel picks a ready agent, and Claude Code and Codex answer in the chat; OpenCode, Gemini CLI and Kimi Code open in a terminal. It reads check results made by the CLI. 134 IPC commands |
| Model providers | 12 cloud adapters, Ollama, LM Studio and custom endpoints; keys in the OS credential store |
| Releases | v0.2.0-rc.7 has unsigned packages for Linux x64, Windows x64 and macOS (arm64, x64). The next release will also contain `eak` and `eak-mcp` in each package |

Where the counts come from: commands, a test in `crates/eak-intelligence/src/tools/commands.rs`; IPC,
`IPC_COMMANDS` in `apps/desktop/src-tauri/src/lib.rs`; tools, the CI log of the listing test in
`crates/eak-harness/src/listing.rs`; parts, 48 in ADR-0078 plus 73 in #242.

## Rules
The authoritative list is `RULE_FAMILIES` in `crates/eak-core/src/ir.rs` (a test keeps it equal to the
ERC, DRC, DFM, MECH and SRC rule tables). Every report lists its own rules, `not_implemented` and
`limitations`: run `eak check all --json`.

| ERC | DRC | DFM | MECH | SRC (sourcing) | FP (footprint) | PP (pin-to-pad) | SCH (readability) |
|---|---|---|---|---|---|---|---|
| 36 | 48 | 12 | 5 | 12 | 9 | 5 | 21 |

Free IDs: [docs/decisions/REGISTRY.md](docs/decisions/REGISTRY.md).

## Routing benchmark
Twelve authored boards (2 to 16 layers, four held out), scored by EAK's own DRC and copper connectivity.
From the committed baseline, `crates/eak-bench/baseline.json`:

| Placement | Connections routed | Boards fully routed | DRC errors besides open nets |
|---|---|---|---|
| As given | 97.0–100 % | 9 of 12 | 1 (DRC-024, pair length) |
| After `AutoPlace` | 97.0–100 % | 6 of 12 | 0 |

A lower score does not fail the benchmark job. Details: [ROUTING_BENCHMARK.md](docs/qa/ROUTING_BENCHMARK.md).

## Known limits
- **Missing inputs give UNKNOWN, not PASS**, and UNKNOWN keeps the package DRAFT. The design review
  rules can add new blockers to existing projects, for example a crystal without a load capacitance.
- **Standards values are not checked against the standards.** IPC-2221 and IEC 60664-1 tables are
  transcriptions, two impedance formulas come from a published calculator page, and the I2C, USB-C and
  crystal limits are general knowledge ([ELECTRICAL_RULES.md](docs/engineering/ELECTRICAL_RULES.md)).
  Layer stacks are nominal FR-4, not a fabricator's stack.
- **Zones:** the fill is still a 0.1 mm raster, not polygons. Relief settings and priority cannot be set
  per zone; voltage drop is UNKNOWN on a net with a pour.
- **Autorouter:** a heuristic, so an open connection does not prove that no route exists. A track
  narrows only to leave a pad. Lengths are matched only within pairs and length groups that are declared.
- **Schematic layout:** `LayoutSchematic` refuses sheets with buses and content that does not fit.
- **Circuit blocks** are not verified designs: values rest on unverified library ratings, and an unknown
  rating gives a warning, not a pass. Switching and adjustable regulators, USB Power Delivery and battery
  circuits are not covered.
- **Re-annotating** an existing design gives different numbers than before #236.
- **Pads:** rectangle, circle and oval only. The part editor cannot create slots or non-plated holes.
- **Old imports:** KiCad footprints imported by the desktop app before #246 are mirrored until they are
  imported again.
- **Agents:** one end-to-end run is on record, with Claude Code (2026-11-15,
  [DEVBOARD_E2E.md](docs/qa/DEVBOARD_E2E.md)); it left ERC and DRC errors. It predates the playbook and
  the gates. CI uses fake agent programs, and the Codex chat was never tried with a running Codex.
- **Packages** are unsigned and not notarized. The rc.7 desktop packages lack `eak` and `eak-mcp`;
  install the CLI archive as well.

## Code exists, but no user can reach it
No command, app function or agent tool calls these; only tests do:
- STEP assembly export (`eak-manufacturing/src/step.rs`), which also does not cut holes;
- the write-once evidence seal for a package (`eak-manufacturing/src/seal.rs`);
- KiCad board and schematic **import** (`eak-library/src/kicad_project.rs`);
- the live distributor and datasheet adapter (`eak-library/src/sources/live.rs`). The LCSC source
  reports "not connected".

## Not implemented
- Hierarchical sheets; bus aliases.
- Signal integrity beyond declared pairs, length groups and net classes with a target impedance: crosstalk,
  reflections, via stubs, losses.
- Heat spreading and current density in zones; creepage along the surface.
- STEP-model collision; acid-trap, copper-sliver, solder-mask web and paste checks.
- Panelisation; IPC-2581, ODB++ and GenCAD output.
- Vertex AI, Amazon Bedrock and Azure OpenAI providers; an LCSC connection.
- Signed installers; Windows and Linux ARM64 packages.

## Not verified
- **KiCad export:** no exported file has been opened in the KiCad editor, and no schematic file in any
  KiCad program. CI runs KiCad's command-line DRC on the benchmark boards, for information only.
- **3D view:** full boards were drawn only on a test page with software rendering. The real-window test
  uses one resistor and no board outline. Not checked on a real GPU.
- **The app on real Windows and macOS desktops:** CI builds, tests and installs it there, but opens no
  window.
- **The next release's packages:** AppImage, Windows and macOS contents are checked only when a release
  is built.
- **Built-in parts:** no land pattern, pin map or rating is checked against a manufacturer's datasheet.
- **Live services:** the distributor catalogue and the model providers.
- **Gerber and drill files** in an external viewer or at a fabricator. CI reads them back with its own
  independent test parser only.
