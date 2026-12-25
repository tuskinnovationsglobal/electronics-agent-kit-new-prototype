# ADR-0077: Parametric circuit blocks
- **Date:** 2026-12-25
- **Context:** Agents draw every USB-C input, regulator, pull-up pair and crystal pin by pin. Each
  one costs dozens of commands, and the known mistakes recur: one resistor shared by CC1 and CC2,
  I2C pull-ups on every device, LED resistors by guess, floating enable pins.
- **Options considered:**
  1. Documentation or prompt recipes. Rejected: the agent would still do the arithmetic and wiring.
  2. Stored schematic snippets to paste. Rejected: fixed values, and a second store of design data.
  3. A harness tool that sends many commands. Rejected: the desktop, CLI and AI would not share it,
     and it would not be one undo step.
  4. **Chosen:** one command that expands into existing commands inside `Engine::execute`.
- **Decision:**
  - `eak_engineering::circuit_blocks` plans a block without changing anything: parts, nets, wires,
    positions, and each computed value with formula, inputs, assumptions and a generic cited basis.
    Eight kinds: USB-C sink, LDO, MCU minimum system, I2C pull-ups, indicator LED, crystal, reset
    button, resistor divider.
  - `Command::AddCircuitBlock` applies the plan with `PlaceSymbol`, `ConnectPins`, `LabelPin`,
    `Group`, `SetNoConnect` and `SetNetVoltage` on the engine's working copy. It then rebuilds the
    netlist and refuses the block unless every pin is on its planned net and every earlier pin is
    still on its own.
  - Parts come from the project library, then the built-in one, and are recognised by pin names
    and ratings. A missing part, an unsuitable one and an exceeded rating are typed errors. A
    rating the library lacks gives a warning that the limit was not checked.
  - The catalogue generates `list_circuit_blocks` and `describe_circuit_block`, which returns the
    schema of one kind. The command tool only lists the kinds, to keep the tool listing small.
    `add_circuit_block` is a second name for the command tool; both return the plan.
- **Consequences:**
  - New `Command` variant, `EngineeringImpacting`. No EAK-IR or schema version change: a placed
    block is ordinary symbols, wires, labels and a group, and keeps no link to its parameters.
  - A new kind needs parameters, a catalogue entry and a build function; the match arms do not
    compile without them.
  - Not covered: adjustable and switching regulators, USB Power Delivery, battery circuits,
    PCB placement of the block, and re-computing a placed block.
- **Source requirement:** product spec, engineering numbers recomputed by the engine and typed
  commands for every mutation; AGENTS.md.
