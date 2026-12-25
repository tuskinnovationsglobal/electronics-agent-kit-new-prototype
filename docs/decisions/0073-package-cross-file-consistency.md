# ADR-0073: Cross-file consistency of a written package, read back from disk
- **Date:** 2026-11-27
- **Status:** Accepted (roadmap M9.3 increment; task eak-eng-rules). Stacked on ADR-0072.
- **Context:** `verify_package` checks each file's hash and syntax. Nothing compared the files
  with each other, so a package could pass while its CPL placed a part the BOM does not buy, or
  a BOM line's quantity disagreed with its designators. That happens when a package is assembled
  or edited by hand, or mixes two exports.

## Decision
- **`eak_manufacturing::readback::consistency(dir)`** reads the manifest and its files back from
  disk and compares them with each other, not with the project:
  - BOM: every line's quantity equals its number of designators, and no designator appears on
    two lines;
  - CPL: no designator repeats, and every placed designator has a BOM line;
  - JSON netlist: its components are exactly the BOM's designators;
  - BOM designators with no CPL row are listed as `unplaced` and are not problems, because
    virtual or hand-fitted parts can be intended;
  - a package without a BOM is a problem ("nothing to compare").
- `checked` lists what was compared.
- The harness `export_manufacturing` result carries `consistency`.

## Consequences and limitations
- Release (`verify_package_for`) does not yet refuse on these problems. Making it refuse changes
  the release gate and needs its own decision. The end-to-end test asserts that a generated
  package has no problems.
- Not compared yet: IPC-D-356 nets against the JSON netlist (the PCB and the schematic can
  legitimately differ before synchronisation), and drill hits against the IPC-D-356
  through-hole records.
