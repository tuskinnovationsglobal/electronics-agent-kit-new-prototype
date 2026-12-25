# ADR-0068: Fabrication profile integrity, a loader check and a content hash
- **Date:** 2026-11-27
- **Status:** Accepted (roadmap M8.7 increment; task eak-eng-rules).
- **Context:** DFM-001..010 and the `fabricator_capability` gate read a `FabProfile` (a
  transcribed fabricator capability page). The profile was taken on trust:
  - a minimum above its maximum, a zero or NaN limit, or a missing source still produced PASS
    rows;
  - a DFM report did not say exactly which limits it used.

## Decision
- **`FabProfile::problems()`** is the loader check. It refuses:
  - an empty id, name, source URL or retrieval date;
  - a non-positive or non-finite limit;
  - a minimum above its maximum (layers, drill, thickness, board size, board sides);
  - zero layers.
- **`FabProfile::sha256()`** hashes the serialized profile. Every DFM report lists
  `Fabrication profile <id> sha256 <hash>` in its limitations, so a report names the exact limits
  it was checked against.
- **`dfm::run`** with a malformed profile degrades every DFM rule to UNKNOWN, naming the
  problems. Findings already FAIL stay FAIL; nothing reads as PASS.
- Surface: harness read tool `fab_profile` (limits, source, `verified`, hash, problems).

## Consequences and limitations
- `verified` stays false for the built-in profile. Verifying it needs a quotation or a
  fabricator DFM review on record.
- One built-in profile only. Profiles for more fabricators, and a project-selected profile, are
  later increments (a project-selected profile needs an IR decision).
- The checks the DFM report lists as not implemented are unchanged (mask webs, acid traps,
  panelisation, stencil, assembly DFM).
