# ADR-0103: Land-pattern checks on new definitions
- **Date:** 2026-12-26
- **Context:** Agents draw parts the library lacks. Stress projects stored definitions with
  overlapping pads, a courtyard inside the pads, a mirrored QFN-48 and a mirrored battery connector;
  `validate_component_definition` answered `valid: true` for each. `ComponentDef::validate` also runs
  when a project is opened (`integrity::check`), so a stricter rule there would lock people out of
  existing files.
- **Options considered:**
  1. Add the rules to `ComponentDef::validate`. Rejected: old projects would not open.
  2. Extend `footprint::verify` (ADR-0052). Rejected: it compares with a land-pattern table, which an
     agent does not have, and it lives above the engine, which could then not refuse.
  3. **Chosen:** `eak_core::land_check`, run where a land pattern enters a project.
- **Decision:**
  - Checks: `PAD-OVERLAP`, `COURTYARD`, `PAD-PINS`, `MASK-WEB`, `PACKAGE-PINS`, `EXPOSED-PAD`,
    `PAD-ORDER`, `PIN-1`, `PITCH`. Each is `error`, `warning`, `not_checked` or `pass`; the verdict is
    `rejected`, `suspect`, `not_fully_checked` or `consistent`.
  - `UpsertComponentDefinition` and `AssignComponentFootprint` refuse a new land pattern with an
    error and return warnings and unchecked points as command warnings. An edit that leaves footprint
    and pin map as they were is not held up. Upserting a part nobody reviewed always warns.
  - `validate_component_definition` returns `valid: true`, `false` (error or warning) or `null`
    (something could not be checked), with `verdict` and `land_pattern_checks`.
  - The package family, lead count, pitch and exposed pad are read from the footprint name. A named
    package numbered clockwise is an error; without a known name it is a warning.
  - The JST rule (pin 1 end from the solder tabs) covers single-row horizontal and vertical parts
    except ACH and AUH, which are drawn the other way. Every other connector is `not_checked`: its
    geometry does not show the pin 1 end.
  - `eak_core::package` draws a land pattern from a package name and dimensions; `builtin::make` adds
    symbol and pin map; the tool `make_part` offers both. Dimensions that differ between parts of one
    package name are asked for, never guessed. The generated parts of the library are the rows of
    `builtin/parts.json`, in the format the tool takes. Pin tables of named ICs were read from the
    KiCad 10 symbols (CC-BY-SA 4.0 with the library exception), which `provenance` says.
  - A rating whose name no rule reads is a warning with the right name (`eak_core::rating_names`).
- **Consequences:**
  - A clean result means the definition agrees with itself and its name. It is no datasheet check;
    the part stays unverified.
  - Conventions were tried against the footprints of an installed KiCad 10 library (about 1,480
    leaded packages, 276 ball grids, 205 JST parts) with a throw-away script; no file was copied.
    The only clockwise leaded package there is a TSOP sold as reverse.
- **Source requirement:** LIB-01.
