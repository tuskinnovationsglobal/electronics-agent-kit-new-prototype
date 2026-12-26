# ADR-0076: LayoutSchematic, a deterministic schematic layout command
- **Date:** 2026-12-25
- **Context:** Agents place schematic parts by raw coordinates without seeing them and fall back to a
  label on every pin. `TidySheet` keeps connections (#226) but only packs symbols and re-draws what was
  there. The readability report (ADR-0073) measures the mess; nothing could fix it.
- **Options considered:**
  1. Extend `TidySheet`. Rejected: it promises to keep a drawing's own wiring style and handles buses;
     a layout from the netlist replaces both placement and wiring.
  2. One global placement with one router over the sheet. Rejected: long wires between functions are
     what makes sheets unreadable, and one congested corner would fail the whole sheet.
  3. **Chosen:** lay out functional blocks one by one on their own canvas, connect blocks by labels
     only, then pack the finished blocks.
- **Decision:**
  - New command `LayoutSchematic { sheet_id? }` (`ReversibleLocal`), algorithm in
    `crates/eak-runtime/src/schematic_layout.rs`. It works on a copy and commits only when the netlist
    (net names, pins, power ports) is unchanged, by the check `TidySheet` uses.
  - Parts with more than two pins and connectors anchor blocks. Decoupling capacitors join an IC supply
    pin, other two-pin parts the block they share the most signal nets with.
  - Inside a block a grid router draws orthogonal wires. A net that leaves the block gets its label on a
    stub; a net without a label that has to be split gets its automatic name as a global label.
  - Collisions are tested against the shapes of `eak_engineering::schematic_draw`, which the
    readability report measures too.
  - The result depends on the circuit, not on where the parts were. New wires and labels take over the
    ids of the old ones.
  - The desktop's "Tidy" button becomes "Auto-arrange sheet"; on a sheet with buses it still sends
    `TidySheet`.
- **Added on 2026-12-26, after the validation of release candidate 8:**
  - The parts of a schematic group (a circuit block, ADR-0077) are drawn only in blocks of that group,
    and those blocks are packed as one unit; apart only when the sheet has no room for the units. A
    group with one part on the sheet does not count.
  - A capacitor without a group stays with the IC whose supply pin it was wired to, else the one
    within 20 mm. Only this depends on the old drawing. A crystal keeps its load capacitors.
  - Every IC on a rail gets a capacitor before any gets a second one. An IC left without one takes a
    capacitor that was only wired, not drawn within 20 mm, from an IC that has more than supply pins.
  - The drawing of a port keeps 0.3 mm from the wires, pins and ports of other nets, and no wire of
    another net runs through the box around a port or label and its name. A block without
    room for a label is built again with wider spacing; when a port still has no clear place the
    command refuses. Rule SCH-016 of the readability report checks the result.
  - A wire that `TidySheet` draws again goes around the power ports of other nets where a clean way
    around them exists. Wires it moves as they are, and a pin right beside a port, are not covered.
  - `TidySheet` compares its result with this layout by readability score and names this command
    when it scores higher. `eak-runtime` depends on `eak-validation` for that.
- **Consequences:**
  - No IR or schema change. The command is a schematic change for the agent ledger: ERC and the
    approval must be renewed.
  - A power port is drawn only for a net that already has one on the sheet. Turning a plain `GND` label
    into a port would mark the net as driven and hide an ERC finding.
  - Refused: sheets with buses or bus entries, and content that does not fit (it never adds sheets).
  - Not covered: hand-placed parts that should stay, alignment of repeated channels, moving sheet
    drawings and texts with the parts, the position of blocks by their connections beyond the
    left-to-right order (connectors, regulators, main IC, others).
- **Source requirement:** product spec, readable schematics from the agent workflow; AGENTS.md ("every
  design mutation goes through `Engine::execute` with a typed `Command`").
