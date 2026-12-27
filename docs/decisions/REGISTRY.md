# ID registry

The single place to take a new rule ID, ADR number or schema version. Take the next free value, and
change this file **in the same pull request** that uses it. If two pull requests take the same value,
the one that merges second renumbers. IDs are never reused.

Maxima computed from `main` at `289118d0` on 2026-12-25.

| Kind | Highest on `main` | Reserved | Next free |
|---|---|---|---|
| DRC rule | DRC-048 | From DRC-049: open stacks | **DRC-049** |
| ERC rule | ERC-036 | From ERC-040: open stacks | **ERC-037** (to 039) |
| MECH rule | MECH-005 | none | **MECH-006** |
| SCH rule | SCH-021 | none | **SCH-022** |
| ADR | 0135 | 0116 to 0133: open pull requests | **0136** |
| IR schema version | 18 | none | **19** |

Where they are declared: `RULE_FAMILIES` in `crates/eak-core/src/ir.rs` (ERC, DRC, DFM, MECH, SRC),
`RULES` in `crates/eak-validation/src/readability.rs` (SCH), the files in this folder (ADR),
`SCHEMA_VERSION` in `crates/eak-core/src/ir.rs`. `RULE_FAMILIES` holds a count for each family, so a
gap in the numbers needs a change to that check first.

## Taken on 2026-12-25

- **DRC-032, DRC-033:** #224. **DRC-034, DRC-035:** #237. **DRC-036, DRC-037:** router fixes for release candidate 8 (ADR-0080). **DRC-038:** #256. **DRC-039:** ADR-0114. **DRC-040:** ADR-0099. **DRC-041:** ADR-0100.
- **DRC-042 to DRC-047, DFM-012:** board checks from design audits (ADR-0111). **DRC-048:** pads on each other (ADR-0121).
- **ERC-026 to ERC-032:** #240. **ERC-033:** current intent (ADR-0088). **MECH-005:** #232. **SCH-001 to SCH-015:** #229. **SCH-016:** layout fixes (branch `fable/v3-layout-fixes`). **SCH-017 to SCH-021:** #272 (ADR-0112).
- **Schema version 12:** #237. **Schema version 13:** isolation domains (ADR-0110). **Schema version 14:** ADR-0099 (branch `fable/hs-length-groups`). **Schema version 15:** ADR-0127 (#316). **Schema version 16:** real footprint shapes (ADR-0121). **Schema version 17:** ADR-0130 (#318). **Schema version 18:** floorplan zones (ADR-0132).
- **ADR on `main`:** 0070 (#224), 0072 (#227), 0073 (#229), 0075 (#231), 0076 (#234), 0077 (#241), 0078 (#242), 0079 (#237),
  0080 (#243, extended by #248), 0081 (#239, extended by #251), 0082 (#238), 0083 (#244), 0084 (#236), 0085 (#235),
  0086 (#245), 0087 (branch `fable/hs-sizing`), 0088 (current intent), 0089 (branch `fable/hs-skew`), 0090 to 0098 (#232), 0099 (branch `fable/hs-length-groups`), 0100 (branch `fable/hs-protect`), 0103 (#287), 0110 (isolation domains), 0112 (schematic neatness, #272), 0113 (served pin, #272), 0114 (branch `fable/hs-protect`).
- **ADR 0071 and 0074** were set aside and not used. Leave them empty.
- **ADR 0115:** sign-in without a key (#269).
- **ADR 0120:** exports ask where to save (desktop).
- **ADR 0121:** real courtyards, hollow bodies and pad sides (branch `fable/r1-courtyard-shapes`).
- **ADR 0126:** what a routing run may touch and how long it takes (branch `fable/r6-autoroute-regions`).
- **ADR 0128:** causes, origin and size of check reports (branch `fable/r8-finding-causes`).
- **ADR 0130:** impedance between two dielectrics, declared pin use, converter outputs, value tolerance (engine stream R10).
- **ADR 0101:** strict tool arguments (agent harness). The harness takes 0101 to 0109 on 2026-12-26.
- **ADR 0102:** one next step, gates that hold on UNKNOWN (agent harness).
- **ADR 0127:** currents by sink, ERC-036, **schema version 15** (`fable/r7-sink-currents`).
- **ADR 0105:** ERC-034, ERC-035 and supply sources (agent harness).
- **ADR 0129:** agents under one name, terminal API (branch `fable/r9-agent-api`).
- **ADR 0122:** the routing gate is quick, local and waivable by a person (engine stream R2).
- **ADR 0132:** parts without a place, compact parking, area budget, floorplan zones, **schema version 18** (branch `fable/r12-floor-zones`).
- **ADR 0104:** lock takeover, `eak recover`, who may delete (agent harness).
- **ADR 0125:** a plan is compared with the objects that changed, undo per actor (branch `fable/r5-object-conflicts`).
- **ADR 0123:** fast DRC tier, partial runs, the delta after every edit and `reject_if_new` (engine stream R3).
- **ADR 0124:** calls that do not wait for each other (branch `fable/r4-snapshot-workers`).
- **ADR 0135:** replicating the layout of a channel (`ReplicateLayout`, `plan_replication`).
- **ADR 0133:** many tracks or vias in one command (`AddTracks`, `AddVias`).
- **ADR 0131:** ownership through synchronisation, approval requests (2026-12-27).
- **ADR 0134:** `LayoutSchematic` around kept symbols (2026-12-27).
- **ADR 0136:** the copper of a zone is polygons with holes (2026-12-27).

## Open pull-request stacks
Stacks opened before 2026-12-25 took numbers independently, and those numbers collide. When a stack
is integrated, renumber it into the block from DRC-041, ERC-040 or ADR 0100, and record it here:

- **DRC-034 to DRC-037** (#170 to #177): renumber from DRC-041 (034 and 035 were used by #237).
- **ADR 0061 to 0077** in the open stacks: renumber from 0100 (0090 to 0098 were used by #232). The numbers 0061 to 0069 are not on
  `main`; do not use them for new work.
- **Schema versions 12 to 17** are claimed by several stacks for different changes. A version number
  is fixed only on merge, so each stack takes the next free one when it is integrated.

## Known debt: duplicate ADR numbers
Two files on `main` share each of these numbers. Code and documents already cite them, so they are not
renumbered. Cite these by file name.

| Number | Files |
|---|---|
| 0008 | `interactive-editors-over-existing-commands`, `per-layer-stackup` |
| 0010 | `distributor-provider-and-fabricator-prep`, `model-adaptor-and-credential-storage` |
| 0013 | `batch-command`, `ngspice-simulation` |
| 0036 | `agent-task-graph-contract`, `agent-task-phases-and-pcb-sync-gate` |
| 0041 | `eco-preview-for-update-pcb`, `output-documents` |
| 0042 | `pcb-objects-and-edits`, `route-step-push-and-shove` |
| 0052 | `footprint-verification-report`, `one-board-geometry` |
| 0054 | `ai-tool-adapters`, `release-integrity-footprints-and-revision` |
