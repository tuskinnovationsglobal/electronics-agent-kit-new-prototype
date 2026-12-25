# EAK status

The only status document. Checked against the code on `main` on 2026-12-25 (after #232). Direction:
[ROADMAP.md](ROADMAP.md). Older records: [docs/archive](docs/archive/README.md). The previous long
per-feature table is in git history (`git show ab9acb4:STATUS.md`).

**EAK is a pre-release. No board made with it is on record as fabricated, no independent engineer has
reviewed its results, and no output of it may be called ready for manufacture.**

## What the evidence means
- Builds and tests run only on GitHub Actions. `ci` runs clippy and the workspace tests on Linux and
  Windows for every pull request, and also on macOS (arm64, x64) on `main`. Frontend tests run on Linux.
- `ui-evidence` drives the debug app in a real window on Linux under Xvfb
  ([scenarios](docs/qa/UI_EVIDENCE.md)). It does not run on Windows or macOS.
- "Works" below means implemented and covered by those automated tests. It does not mean proven on
  real hardware or accepted by a fabricator.

## What works

| Area | State |
|---|---|
| Design model | One EAK-IR (schema v11) with migration from older files; typed commands with revision checks, batch, undo/redo, journal, crash recovery and project lock |
| Schematic | Multi-sheet editor: place, wire, labels, power ports, buses, off-page connectors, multi-select, drag, rotate, mirror (`FlipSymbol`), copy/paste, groups, find/replace, annotation. Agents can render sheets to SVG/PDF and get a readability report |
| PCB | 2–16 copper layers (even counts), outline with arcs, cut-outs, keep-outs and regions, footprint lock, copper zones with thermal-relief spokes, zone stitching, declared blind/buried via spans, update from schematic with a change preview |
| Routing and placement | Interactive walkaround and push-and-shove; multilayer autorouter with coupled differential pairs; constructive auto-placer. Quality is not measured yet |
| Checks | ERC, DRC, MECH, DFM, sourcing, footprint, pin-to-pad and schematic readability rules (see below); per-project enable and severity; clearance matrix; findings link to objects and export |
| Requirements | Structured record with status, source and conflicts; requirements panel; domain classifier; DRC-031 compares confirmed values with the design |
| Library | Built-in generic parts, project library, **personal (user) library**, imported libraries with licence; symbol and footprint editors; KiCad symbol/footprint import; SQLite library database |
| 3D | Board viewer with cut-outs, camera presets, measuring and cross-probing |
| Outputs | Gerber, Excellon, BOM (CSV/XLSX), CPL, IPC-D-356 and JSON netlists, schematic PDF/SVG, manifest. Netlists are part of the package, and its files are compared with each other. Bound to a revision and labelled DRAFT while any gate blocks |
| Router exchange | Specctra `.dsn` export and `.ses` import (`eak export-dsn`, `eak import-ses`) |
| Simulation | ngspice netlist, `.op` and `.tran`, if ngspice is installed; generic device models only ([scope](docs/engineering/SIMULATION_SCOPE.md)); never evidence for a gate |
| Agents | `eak` CLI, `eak-mcp` server and app endpoint; proposals a person reviews; agent-to-agent messages (WEFT); Agents workspace with conversations; embedded terminal |
| Model providers | 12 cloud adapters, Ollama, LM Studio and custom endpoints; keys in the OS credential store |
| Releases | v0.2.0-rc.7 has unsigned packages for Linux x64, Windows x64 and macOS (arm64, x64), and `eak`/`eak-mcp` archives |

## Rules
The authoritative list is in the code: `RULE_FAMILIES` in `crates/eak-core/src/ir.rs` (a test keeps it
equal to the ERC, DRC, DFM, MECH and SRC rule tables). Every report also lists its own rules,
`not_implemented` and `limitations`: run `eak check all --json`. On 2026-12-25:

| ERC | DRC | DFM | MECH | SRC (sourcing) | FP (footprint) | PP (pin-to-pad) | SCH (readability) |
|---|---|---|---|---|---|---|---|
| 25 | 33 | 10 | 5 | 12 | 9 | 5 | 15 |

Free IDs: [docs/decisions/REGISTRY.md](docs/decisions/REGISTRY.md).

## Known limitations
- **Missing inputs give UNKNOWN, not PASS.** Undeclared currents, voltages, heights or temperatures
  leave the affected rules open and the package DRAFT.
- **Standards tables are transcriptions** of IPC-2221 and IEC 60664-1, not checked against the
  purchased texts ([ELECTRICAL_RULES.md](docs/engineering/ELECTRICAL_RULES.md)).
- **Zones:** fill connectivity uses a 0.1 mm raster; relief settings and zone priority cannot be set per
  zone; voltage drop is UNKNOWN on a net with a pour.
- **Autorouter:** uses through vias, and declared blind/buried spans only where a through via does not
  fit. It ignores the clearance matrix and net-pair rules; DRC checks them afterwards.
- **Pads:** rectangle, circle and oval only.
- **Agents:** one recorded end-to-end run with Claude Code through the shipped CLI (2026-11-15,
  [DEVBOARD_E2E.md](docs/qa/DEVBOARD_E2E.md)); it ended with ERC and DRC errors left on the board. CI
  tests external agents only with fake programs.
- **Packages:** unsigned and not notarized. The rc.7 desktop packages do not contain `eak` and
  `eak-mcp`; install the CLI archive as well.

## Code exists, but no user can reach it
These have unit tests in their crate, but no command, app function or agent tool calls them:
- STEP assembly export (`eak-manufacturing/src/step.rs`);
- the write-once evidence seal for a package (`eak-manufacturing/src/seal.rs`);
- KiCad `.kicad_pcb` and `.kicad_sch` import and export (`eak-library/src/kicad_project.rs`);
- live distributor and datasheet adapter (`eak-library/src/sources/live.rs`). The LCSC source reports
  "not connected".

## Not implemented
- Hierarchical sheets; bus aliases.
- Single-ended impedance checks and signal integrity beyond declared pairs.
- Thermal analysis beyond the power-density budget, track heating (each track alone, reported by the
  `thermal_analysis` agent tool) and declared junction temperatures; current density
  in zones; creepage along the surface.
- STEP-model collision; acid-trap, copper-sliver, solder-mask web and paste checks.
- Panelisation; IPC-2581, ODB++ and GenCAD output.
- Vertex AI, Amazon Bedrock and Azure OpenAI providers; an LCSC connection.
- Signed installers; Windows and Linux ARM64 packages.

## Unverified
- The app on real Windows and macOS desktops: CI builds, tests and installs it there, but starts no window.
- The distributor catalogue against a live account, and model providers against live services.
- Gerber and drill files in an external viewer or at a fabricator. CI parses them back with its own
  independent test parser only.
