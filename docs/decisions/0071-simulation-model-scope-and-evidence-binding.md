# ADR-0071: Documented simulation model scope, and simulation results bound to the revision
- **Date:** 2026-11-27
- **Status:** Accepted (roadmap M9.1 increment; task eak-eng-rules).
- **Context:** `eak-simulation` exports R, C, L, D/LED, V and I to an external ngspice. Its scope
  lived only in code comments. Roadmap gap: "No simulation scope document (M9.1)". A run's
  result was returned and then forgotten: nothing tied it to the revision or its input, and
  nothing kept it.

## Decision
- **`eak_simulation::scope()`** returns the model scope as data: for each element kind, its
  prefix, model and what is not modelled; the analyses (`op`, `tran`); what is outside the
  scope; and the evidence status ("engineering aid ... never verification evidence, never a gate
  input, never certifies a design").
  - The match on `ElementKind` is exhaustive, so a new kind does not compile without a scope
    entry.
  - The diode and LED model cards are the exporter's own constants, not copies.
- **docs/engineering/SIMULATION_SCOPE.md** gives the same scope for people. A unit test checks
  that every kind is listed there.
- **Harness:**
  - `simulation_status` returns `scope`.
  - `run_simulation` returns the revision, `input_sha256` and `label: engineering_aid`, and
    stores the result as `SIMULATION` evidence (`evidence_path`).
  - A proposal view is in memory and stores nothing, as before.

## Consequences and limitations
- Simulation results remain outside every gate and every release decision.
- No new analysis or model. AC analysis, manufacturer models and parasitics stay out of scope,
  and the scope lists them.
