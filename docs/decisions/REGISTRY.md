# ID registry

The single place to take a new rule ID, ADR number or schema version. Take the next free value, and
change this file **in the same pull request** that uses it. If two pull requests take the same value,
the one that merges second renumbers. IDs are never reused.

Maxima computed from `main` at `ab9acb4` on 2026-12-25.

| Kind | Highest on `main` | Reserved | Next free |
|---|---|---|---|
| DRC rule | DRC-033 | DRC-034, DRC-035: work in progress on 2026-12-25. From DRC-040: open stacks | **DRC-036** (to 039) |
| ERC rule | ERC-025 | ERC-026 to ERC-032: work in progress on 2026-12-25. From ERC-040: open stacks | **ERC-033** (to 039) |
| MECH rule | MECH-004 | MECH-005: #183 | **MECH-006** |
| SCH rule | SCH-015 | none | **SCH-016** |
| ADR | 0073 | 0071 to 0084: allocated on 2026-12-25. From 0090: open stacks | **0085** (to 0089) |
| IR schema version | 11 | none; see below | **12** |

Where they are declared: `RULE_FAMILIES` in `crates/eak-core/src/ir.rs` (ERC, DRC, DFM, MECH, SRC),
`RULES` in `crates/eak-validation/src/readability.rs` (SCH), the files in this folder (ADR),
`SCHEMA_VERSION` in `crates/eak-core/src/ir.rs`. `RULE_FAMILIES` holds a count for each family, so a
gap in the numbers needs a change to that check first.

## Open pull-request stacks
Stacks opened before 2026-12-25 took numbers independently, and those numbers collide. When a stack
is integrated, renumber it into the block from DRC-040, ERC-040 or ADR 0090, and record it here:

- **DRC-034 to DRC-037** (#170 to #177): renumber from DRC-040.
- **ADR 0061 to 0077** in the open stacks: renumber from 0090. The numbers 0061 to 0069 are not on
  `main`; do not use them for new work.
- **Schema versions 12 to 15** are claimed by several stacks for different changes. A version number
  is fixed only on merge: the first to merge takes 12, and the others move up.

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
