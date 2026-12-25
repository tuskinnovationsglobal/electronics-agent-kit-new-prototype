# ADR-0072: One status truth: saved evidence in the app, unconfirmed is not missing, one deletion policy
- **Date:** 2026-12-25
- **Status:** Accepted for implementation; the owner decisions listed at the end are open.
- **Context:** The desktop app and the `eak` harness work on the same project but showed different
  states. The app said "No requirements recorded" (it counted only brief lines) and "ERC not run"
  (it kept check results in the window's memory) after both were done through `eak`. An agent could
  record a requirement value but not confirm it, so its values blocked readiness and left DRC-031
  UNKNOWN for ever. Several checks reported wrong states, and `DeleteZone` ran without the opt-in
  that `DeleteSymbol` needs. Report, harness and IPC contracts change, so the decisions are here.

## Decision
- **The project folder is the truth.** The new read-only IPC `saved_checks` returns the saved ERC,
  DRC and DFM reports that match the project's exact revision and input hash. The workspace reads
  it when the project opens, when the revision moves, and when the existing event poll sees an
  `evidence_recorded` event. There is no second watch mechanism. Requirement counts (journey bar,
  overview, Project Home) include the structured record.
- **Unconfirmed is not missing.** `OperationReport` gains `unconfirmed`. `blocked_by` holds only
  values that are missing, in conflict, or derived from a missing or changed input; `ready` means
  nothing blocks. A `NEEDS_CONFIRMATION` value is listed in `unconfirmed` where a confirmed one is
  needed.
- **Checks compute with unconfirmed values and never pass them.** DRC-031 proofs for such a value
  are `REQUIRES_HUMAN_APPROVAL`, a mismatch is a warning (which side is wrong is not settled), and
  one warning lists every unconfirmed value. DRC-029 uses the larger of an unconfirmed working
  voltage and the declared net voltages, so an assumption cannot relax the spacing. UNKNOWN and
  conflicting values are not evaluated, as before. Only a person records `CONFIRMED`.
- **Ground is 0 V.** `eak_engineering::power::net_voltage` gives a reference net 0 V when nothing
  is declared; a declared value wins.
- **Supply limits are hard limits.** `supply_voltage_max` is compared directly with the voltage
  between the part's supply and ground pins (ERC-022). `supply_voltage_recommended_max`, when a
  part has it, gives a warning. Other voltage ratings keep their derating.
- **Power is counted once.** DRC-030 follows the regulator tree (schematic, then the requirement
  rails' `parent`) and sums the rails nothing on the board feeds. A linear regulator dissipates
  (Vin − Vout) × Iout + Vin × Iq.
- **One deletion policy.** Deleting a symbol, sheet, footprint, zone, region, board cut-out or
  requirement item, and `ClearRouting`, are `destructive`. Deleting one connection or drawing has
  the class of adding it.
- **`run_gates` without `fab_profile`** uses the profile the project declares. One EAK has no data
  for leaves the capability gate UNKNOWN and is named.

## Options considered
- *Let an agent confirm a value that cites a datasheet:* refused, it is self-certification.
- *Keep unconfirmed values blocking:* an agent-led project could never finish a readiness report.
- *A file watcher on `evidence/`:* a second mechanism beside the event poll that sees every check.

## Consequences
- A consumer that read `ready: false` for an unconfirmed value must now read `unconfirmed`.
- Agents that delete zones, footprints, regions or cut-outs need the user's opt-in.
- ERC-022 no longer compares a supply limit with the part's signal pins. The rule text says so.
- DRC-030 recognises a linear regulator by "LDO" or "linear" in the part's name, category or value;
  another regulator is counted without its losses. Rails joined only by a fuse or ferrite are still
  added.

## Open owner decisions
- Whether unconfirmed values may stay a warning for manufacturing release and safety spacing, or
  must block those two.
