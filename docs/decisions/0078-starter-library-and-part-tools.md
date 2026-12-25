# ADR-0078: Starter library, part search tools and KiCad part import for agents
- **Date:** 2026-12-25
- **Context:** The built-in library had 48 parts and no USB-C receptacle, USB protection, buck
  converter in a small package, ARM microcontroller, USB-UART bridge, op-amp, EEPROM, dual-row header
  or mechanical part. Agents had to write whole `ComponentDef` JSON by hand for them. The only way to
  find a part was `list_library_components`, which returned every pin of every part. KiCad files could
  be imported only through the desktop app.
- **Options considered:**
  1. Ship converted KiCad library files. Rejected: their licence and origin would have to be carried
     per file, and `LICENSING.md` rules it out.
  2. Fetch parts from an online service. Rejected: not available offline and a vendor dependency.
  3. **Chosen:** parts drawn by EAK from package standards and published dimensions, generated as
     families where possible, plus search tools and an import for everything else.
- **Decision:**
  - `eak_core::builtin::starter` adds the parts. Every one is `unverified`. The provenance states the
    basis of pinout and land pattern. A rating cites a datasheet only when that document was read
    while the part was written, and even then `verified` stays false. An MPN is given only for a part
    number that exists; generic parts have none.
  - Geometry the footprint model cannot hold is marked in the provenance with `NEEDS-SLOT`,
    `NEEDS-NPTH` or `NEEDS-NO-PASTE`; the tools report it as `geometry_gaps`. No schema change.
  - Read tools `search_parts` (words, category, package, rating ranges) and `describe_part` (pins,
    pads, ratings, provenance, verification, check results), for harness, MCP and the in-app AI.
  - Design tool `import_kicad_part` builds one part from a user's `.kicad_sym` and `.kicad_mod` and
    commits it with `UpsertComponentDefinition`. Licence and source are required and recorded; the
    part is always unverified. It reads only files with those extensions.
  - `list_library_components` lists pins for project parts only; built-in parts carry `pin_count`.
- **Consequences:**
  - Callers that read built-in pins from `list_library_components` must use `describe_part`.
  - The USB-C receptacle does not fit until slotted and non-plated holes exist: its shell tabs are
    drawn with round holes. It must be corrected before a board with it is ordered.
    **Update (ADR-0079):** corrected. Projects that already hold the old drawing keep it, and its
    `geometry_gaps`, until the part is replaced.
  - KiCad footprint files measure Y downwards and EAK upwards. `import_footprint` converts, once, for
    every caller, and `export_footprint` converts back (fixed 2026-12-25; before that the desktop
    imports stored mirror images). Footprints imported earlier stay mirrored until imported again:
    nothing in the stored part tells them from correct ones.
  - The import writes to the project library only, not to the user library of the desktop app.
- **Source requirement:** LIB-01.
