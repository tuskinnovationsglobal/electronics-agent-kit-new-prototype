# ADR-0113: The pin a decoupling capacitor serves is recorded
- **Date:** 2026-12-26
- **Context:** In a stress test with several ICs on one supply, `LayoutSchematic` drew the charger's
  capacitor at the fuel gauge and the regulator's at the charger, and `analyze_placement` then made a third
  assignment. All capacitors of a supply are on the same two nets, so the netlist cannot say whose each one is.
- **Options considered:**
  1. A better guess in each engine. Rejected: a guess cannot know the intent, and each engine guesses anew.
  2. Object groups. Rejected: a group names no pin, needs the same sheet, and an object has only one.
  3. A field on the symbol instance. Works, but it is about a pair of symbols and must go with either.
  4. **Chosen:** a map in the schematic.
- **Decision:**
  - `Schematic::serves`: capacitor symbol id -> `ServedPin { symbol_id, pin }`. It is omitted from the file
    when empty, and it has no effect on connectivity, so the schema version stays (as in ADR-0084).
  - Command `SetServedPin { capacitor_id, serves }`; null forgets it. Refused when the part is not a two-pin
    capacitor between a supply and a ground, or when the pin is not on its supply net. Deleting either part
    removes the entry.
  - `eak_engineering::decoupling::served_pins(project, netlist)` is the one resolver. Order: the recorded pin
    (ignored once it is on another net); the only part whose supply pins drawn wires join to the capacitor; the
    only part with supply pins in its group. Otherwise it gives no answer and the caller uses its own rule.
  - `AddCircuitBlock` records its capacitors. `LayoutSchematic` follows the resolver, records the pin of each
    capacitor it draws at an IC, and names in a warning those it had to assume.
  - `analyze_placement` and `AutoPlace` follow the resolver too: a recorded pin always, a pin known from the
    drawing unless a power stage wants capacitors on that net. For the other capacitors the engine's own rule
    chooses the IC. `analyze_placement` then measures to the supply pad the capacitor stands nearest to;
    `AutoPlace`, which has no positions yet, deals the pads out in turn.
  - `list_symbols` and the assistant's project summary show `serves` with its basis.
- **Consequences:**
  - A capacitor wired to one IC stays there, also when another IC on the supply has none. ERC-010 reports that.
  - An older build ignores the field and drops it when it saves the project.
  - Not covered: an output capacitor behind an inductor has no IC pin on its net, so nothing is recorded for
    it. A copy pasted in the desktop app does not carry the entry.
- **Source requirement:** product owner's stress test of 2026-12-26, project p09, finding 8.
