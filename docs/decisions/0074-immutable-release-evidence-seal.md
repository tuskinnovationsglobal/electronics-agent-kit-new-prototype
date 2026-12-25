# ADR-0074: Immutable release evidence: a write-once seal over the package and its reports
- **Date:** 2026-11-27
- **Status:** Accepted (roadmap M9.4 increment; task eak-eng-rules). Stacked on ADR-0072 and
  ADR-0073. The human approval step depends on M3.8 (approval and decision requests, owned
  elsewhere) and is not part of this increment.
- **Context:** A package's manifest hashes its files, but the check reports its gates decided
  on were not kept with it. Re-exporting into the same folder silently replaced everything.
  Nothing made a released package's evidence immutable.

## Decision
- **`eak_manufacturing::seal::seal(dir, p, reports)`** refuses unless:
  - `verify_package_for(dir, p)` finds nothing (right project, revision and hash; files intact);
  - `readback::consistency` finds no problem (ADR-0073);
  - at least one report is supplied and every report is bound to this revision and EAK-IR hash.

  It then writes each report to `evidence/<CHECK>.json` and writes `evidence-seal.json`. The
  seal holds:
  - the project, revision, input hash and package status;
  - the manifest digest;
  - every file's digest (manifest files, then reports);
  - a root digest over all of them;
  - the generator;
  - a statement that the seal proves the files unchanged, not the design correct, and that no
    person has approved it.
- **Write-once:**
  - sealing again with identical content returns the existing seal;
  - sealing different content is refused;
  - `compile` and `compile_with_footprints` refuse to write into a sealed folder.
- **`verify_sealed(dir)`** recomputes the digests of every sealed file, the manifest and the root
  from the bytes on disk.

## Consequences and limitations
- A seal is not an approval. Recording who approved a release, and refusing release without
  it, needs the M3.8 approval record and an IR decision.
- No harness or desktop surface yet. Both call the library once the approval flow exists.
- The seal stops EAK from rewriting. It cannot stop someone editing files by hand;
  `verify_sealed` detects that.
