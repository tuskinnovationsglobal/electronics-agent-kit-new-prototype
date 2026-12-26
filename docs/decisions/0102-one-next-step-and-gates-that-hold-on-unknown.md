# ADR-0102: One next step, and gates that hold on UNKNOWN

Status: accepted (2026-12-26). Extends ADR-0083 and ADR-0021.

## Context

Ten boards were built through the harness by agents of different strength. The same failures came back:

- `design_stage` reached `pcb_verified` with the release gate clear on a 30 A board with 0.25 mm
  tracks, on a board with ground 0.2 mm from 250 V relay contacts, and with 398 DFM errors. The
  harness had its own release gate (ERC and DRC errors only), while `run_gates` and the exporter,
  which were right, said FAIL, UNKNOWN and DRAFT.
- Nothing asked for currents, voltages, a fabrication profile or pair impedances.
- `next` was a sentence. A weak agent could not turn it into a call.
- An edit answered with ids. What it broke was visible only after the next check.

## Decision

1. **One release verdict.** The release gate is `eak_manufacturing::release_gates`, the function that
   writes DRAFT on a package. It covers ERC, DRC, MECH, DFM, the engineering gates and footprint
   verification, and it holds on UNKNOWN. A person can accept checks that could not run, with
   `eak gate waive`; a failing check cannot be waived. The package stays marked DRAFT either way.
2. **A routing gate.** `AutoRoute`, also inside a batch, is refused while a part is off the board,
   courtyards overlap, the board does not follow the schematic, or data is missing: voltage and
   current of every supply and of every net on a terminal, relay, fuse, shunt, inductor or power
   transistor, and the impedance of USB, Ethernet, LVDS, HDMI, DSI, CSI and PCIe pairs. With `nets`,
   only those nets count. A net that only carries a signal is declared as such with its small
   current. `AddTrack` is not held: critical nets are routed by hand first.
3. **One next step.** `design_stage` returns `next` with `tool`, `arguments` and `why`. The order is
   requirements, schematic, outline, engineering data, sync, placement, antenna keep-outs and planes,
   routing, outer pour, verification, release data, outputs. EAK never makes up a figure: a value
   only the designer knows is `<...>`, named in `fill_in`, and the argument check refuses it as sent.
4. **What an edit changed.** Every accepted design call returns `delta`: findings it brought (with
   the call that fixes each) and removed, by rule, and a headline per check. Design rules set below
   the fabrication profile are named. Above 1200 tracks and vias the delta is left out and says so.
5. **Unknown is in the headline.** `run_check` returns `summary` and `not_checked`; `export_manufacturing`
   returns `status`, `summary` and `draft_because`.

DFM is checked against the profile the project declares, and only without one against the profile for
its layer count.

## Consequences

- `design_stage.next` was a string and is an object. `gates.release` has `blocked_by` in place of `checks`.
- A project whose rules cannot all be evaluated stays at stage `pcb`. That was the case before; it
  was not shown.
- The list of nets that need an answer goes by part category, name and rating. A load on a part EAK
  does not recognise is not asked for.
