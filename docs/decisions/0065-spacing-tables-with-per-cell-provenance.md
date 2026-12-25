# ADR-0065: Spacing tables as datasets with per-cell provenance
- **Date:** 2026-11-27
- **Status:** Accepted (roadmap M8.2 increment; DESK study §4.3-§4.4; task eak-eng-rules).
- **Context:** DRC-002, `eak_engineering::clearance` and `verify` read IPC-2221B Table 6-1 and
  IEC 60664-1 Table F.4 from constants in `eak_engineering::ipc`, behind one global flag
  (`VERIFIED_AGAINST_STANDARD = false`). M8.2 asks for clearance, creepage and insulation rules
  with standard provenance and verified tables. The study (§4.4) proposes a `TableDataset` with
  per-cell status and a loader that refuses untraceable data.

## Decision
- The table constants in `ipc.rs` become `pub` (with docs). No value changes and none is copied.
- **`eak_validation::tables`** builds `TableDataset`s from those constants:
  - Table 6-1: 7 conditions × 9 bands, plus the per-volt slope above 500 V;
  - Table F.4: pollution degree 1, and pollution degree 2 for material groups I, II and III,
    × 21 rows.
  Each dataset records its standard (id, edition, clause, table) and provenance. Each cell
  records its key (`B2@<=300V`), column, upper voltage, value, unit and status, all
  `PROVISIONAL`. Each dataset has a content SHA-256.
- **`clearance_cell(v, condition)`** names the exact cell a clearance lookup reads. A test proves
  it equals `ipc::clearance_mm` for every condition.
- **Loader `validate`** refuses:
  - a missing standard reference or provenance;
  - a content hash that does not match the cells;
  - a column that is not monotone in voltage, or a negative or non-finite value;
  - a VERIFIED cell without `verified_by` and `verified_at`;
  - any VERIFIED cell while the table is flagged unverified.
- Surface: harness read tool `spacing_tables` with `compliance_claim: false`.

## Consequences and limitations
- No cell is verified. Verifying one needs a person with the standard text and a record of that
  review, which EAK cannot store yet (IR decision). "Verified tables" therefore stays open.
- DRC-002 findings do not yet cite the cell key; `clearance_cell` makes that the next step.
- Creepage applies only where an insulation is declared (unchanged); surface creepage paths are
  not computed (ADR-0061 lists it as an uncovered concern).
