# ADR-0066: Thermal analysis: copper heating per track and junction temperature in one report
- **Date:** 2026-11-27
- **Status:** Accepted (roadmap M8.4 increment; task eak-eng-rules).
- **Context:** DRC-008 sizes each track for its declared current at the project's allowed rise
  (pass or fail, no temperature). ERC-025 estimates junction temperatures. Nothing reported how
  hot a conductor actually runs, which track is hottest, or which nets were never evaluated.

## Decision
- `eak_engineering::ipc::temp_rise_c` solves the same IPC-2221 conductor formula that DRC-008
  uses for ΔT. A test proves it inverts `trace_current_a`.
- `eak_engineering::verify::copper_temperature_rise` checks the estimated rise against the
  allowed rise. It is UNKNOWN when the current, copper weight or allowed rise is missing, and
  BLOCKED when an input is invalid. Its source is `SOURCE_COPPER_RISE`.
- `eak_validation::thermal::analyse(p)` builds the report, bound to the revision and input hash:
  - one row per track with a declared net current, using the copper weight of its own layer;
  - the conductor temperature (ambient + rise), given only when the ambient is declared;
  - verdict counts and the hottest track;
  - the nets with copper but no declared current, listed as not evaluated and never passed;
  - the ERC-025 state, reason and findings, read from the ERC report and not recomputed;
  - its assumptions and what it does not model.
- Surface: harness read tool `thermal_analysis`.

## Consequences and limitations
- No change to DRC-008 or ERC-025 verdicts and no new gate. Adding one would change release
  behaviour and needs its own decision.
- Each track is treated as isolated. Heat spreading into zones and planes, zone and pour heating,
  IPC-2152, transient and pulsed heating, and board-level and enclosure simulation are not
  modelled, and the report lists each of these.
- The IPC-2221 constants are not verified against the standard text (ADR-0065).
