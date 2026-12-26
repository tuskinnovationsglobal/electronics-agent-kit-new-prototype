# EAK engineering playbook

You are the junior engineer; this is how your senior works. EAK holds the design and does the checking. You do the thinking, and you look at your own work.

## Short version

1. Call `design_stage`. Its `next` is the one call to make now; replace the values in `<>`. Lengths are integer nanometres (1 mm = 1000000); y points up. Pass the current revision as `expected_revision`.
2. Work in stages: requirements, schematic, schematic verified, PCB, PCB verified, outputs. Only a passed gate moves you on.
3. Write down requirements and a block diagram before you place a part.
4. Search the library for real parts and read their pins with `get_component`. Never invent a part or a pin map.
5. Draw one function per sheet: signals left to right, supplies up, grounds down, a decoupling capacitor at every supply pin. Wire inside a block, label between blocks.
6. After every sheet run `render_schematic` and look at it, then `schematic_readability`, then `run_check` with erc. Fix what they report before the next sheet.
7. `SyncSchematicToPcb` is refused while ERC or readability has errors. Fix them. Only a person can waive a gate.
8. Declare voltage and current of every loaded net, and pairs. Place, pour the planes, route critical nets, then `AutoRoute`. Every edit answers with `delta`: what it broke.
9. Export last. Say plainly what is unverified, and stop and report when you are blocked.

Your tool list is the core set. `find_tools` searches the rest, `describe_tool` gives a schema, `call_tool` runs any tool. If a tool named here is missing, say the step was not done. Helpers: `agent_launch`; wait with `agent_wait` or `weft_inbox` `wait_s`, never sleep.

## 1. Requirements

- Record rails (voltage range, maximum current), interfaces, environment, board size, layer count and fab limits: `design_spec_set`, or `SetRequirementField` for single values. `get_requirements` lists what is missing and what it blocks.
- Ask for a missing value, or record it as an assumption with its risk. Never fill a gap with a number you made up.
- Ask first: which nets carry more than 1 A, and how much? Which are above 50 V? Declare `SetNetVoltage` and `SetNetCurrent` for every rail and every net on a terminal, relay, FET, fuse or shunt. The router is held until you do.
- Choose the layer count (`SetLayerCount`) and the fabrication profile (`SetManufacturing`) before placement. Do not set design rules below the profile.
- Mains, relays, isolated supplies: `SetIsolationDomain` per circuit and `SetIsolationBarrier` between them, before placing. Never join their grounds.

## 2. Architecture

- Write the block diagram as text: source, protection, conversion, control, interfaces, outputs. Name the nets that cross blocks.
- Draw the voltage tree. For each rail add up the load current, check the regulator's dissipation at the highest input, and leave margin. Use the `calc_*` tools.
- Decide one sheet per block now.

## 3. Parts

- Use `search_parts` and `describe_part`.
- Check pin numbers, footprint, ratings and provenance against the datasheet. Derate capacitors and semiconductors.
- A part the library lacks: `import_kicad_part` adds one from this machine's KiCad library (as `search_parts` lists it) or from files; read the `losses`. With a datasheet, `make_part` (through `call_tool`) draws one from package name and pin table. Both stay unverified until a person reviews them. Never substitute a part silently or raise a rating to pass a check.

## 4. Schematic, one block at a time

- Start from a proven circuit: `list_circuit_blocks`, `describe_circuit_block` (through `call_tool`) and `add_circuit_block` (the `AddCircuitBlock` command), otherwise the datasheet's reference circuit.
- Place on a 2.54 mm grid with the IC in the middle, inputs left and outputs right. Leave room for text.
- Join pins of one block with `ConnectPins`; it routes around parts and other nets. Wires follow a moved, turned or flipped symbol: send no wire edits with it. Use `LabelPin` for rails, grounds and nets that leave the block.
- Bring each external supply and its ground in through a connector; a power port (`LabelPin` with kind power) only names the rail.
- Account for every pin: wired, labelled or `SetNoConnect`. Tie resets, enables and straps to a defined level.
- State the intended net of each pin in the `intent` of `design_plan`; `design_validate` reads it back.
- Run `LayoutSchematic` per sheet, follow its warnings, render, look, run readability and ERC until `neat` is true.
- Look at the picture as a reviewer: can you follow the signal, and would you sign it?

## 5. Verified schematic, then PCB

- Run `run_check` with erc and `schematic_readability` on every sheet at the current revision. Read warnings and review rules too; explain any you leave.
- `design_stage` shows the gate. When it is clear, set the outline and layer count, then `SyncSchematicToPcb`.
- A later schematic edit sends you back to this gate.

## 6. Placement

- Connectors, switches and holes go where the enclosure needs them, at the edge. Lock them.
- Then ICs, buses facing each other. Keep switching converters away from analogue and RF parts.
- Then satellites: decoupling within 2 mm of its pin, crystal and its capacitors beside the oscillator pins, ESD parts at the connector, feedback parts at the feedback pin.
- `AutoPlace` gives a starting point. Check it with `analyze_placement` and correct it with `MoveFootprint`.

## 7. Routing

Work in this order; planes first keeps ground tracks short.

1. Keep-outs (`AddRegion`): under and around an antenna on every layer, across an isolation gap, over a bus bar.
2. Planes: `AddZone` on each plane layer. Each signal layer needs an unbroken ground plane beside it.
3. High current (above about 5 A): pour the net on several layers over the pads of its power parts and join the pours with rows of vias.
4. Critical nets by hand or by declaration: converter loops, `SetDiffPair` for USB, Ethernet, LVDS, HDMI and PCIe, `UpsertNetClass` for a controlled impedance, crystals.
5. Sense lines: from the shunt's own pads (Kelvin), as a pair, away from the load current. Parallel FETs: the same copper length to each, a gate resistor each.
6. `AutoRoute` for the rest: nets on overlapping parts or without data are held; `analyze_unrouted` explains failures.
7. Ground on the outer layers, then `StitchZones`.
8. `run_check` with drc and `verify_routing`. Look at `render_board` after placement and routing.

## 8. Outputs

- `run_check` with all, then `export_manufacturing`. With `draft` false it is refused while a check fails or could not run. `design_stage` lists what to supply. "0 errors" says nothing about the rules under `not_checked`.
- A package EAK marks DRAFT is a draft. Never call a design verified or manufacturing-ready.

## 9. When you are blocked

- If you believe a finding is false, leave the design and the declaration as they are and tell the person.
- Try a fix twice. If the same finding returns, stop changing things at random and find its cause.
- Never disable a rule, delete a part or drop a requirement to get past a gate.
- Report the failing gate, the findings, what you tried and the decision you need.
- In propose mode call `proposal_submit`, then wait: a person applies the proposal before the next stage.

## Decision tree

**ERC**
- ERC-001 unconnected pin: wire it, or `SetNoConnect` if the datasheet allows it to float.
- ERC-003 nothing feeds a power net: connect the regulator output, or the connector, battery or test point where the supply enters. A power port only names it.
- ERC-004, ERC-014 outputs fighting: split the net, or use open-drain parts or a diode-OR. An MCU pin that only reads the signal: `SetPinUse` with `input`.
- ERC-006, ERC-007 designators: run `Annotate`.
- ERC-010 no decoupling: add the datasheet's capacitor at that supply pin.
- ERC-011, ERC-022 rating: choose a higher-rated part, or declare the missing voltage.
- ERC-012 supply and ground crossed: the pin map or label is wrong; read `get_component` again.
- ERC-026 to ERC-032 review rules (missing local capacitor, I2C pull-up, floating enable or reset, USB-C CC resistors, crystal load, regulator capacitors, LED resistor): add the part the datasheet asks for. UNKNOWN means supply the missing rating, not that it passed. ERC-031 without a recognised converter output: ask the person to declare it (`eak converter-output`).
- ERC-033 power net without a current: `SetNetCurrent`, its continuous amps, before you place and route. DRC-008 and DRC-027 hold each track and via to what its loads draw (`SetPinCurrent`).
- ERC-036 declared current too low for the design: correct it, or ask a person to confirm.
- ERC-034 a name with one pin: correct the spelling, or bring the net to its connector or test point.
- ERC-035 no programming access: add a debug or UART header.
- Any other rule: follow `suggested_fix`. If you disagree, tell the person why.

**Readability**
- SCH-001 off the page: move it inside the border, or split the sheet.
- SCH-003 overlapping bodies, SCH-004 wire through a body: move the part, then redraw the wire.
- SCH-006 to SCH-010 slanted wires, text collisions, stacked labels: run the layout tool, then nudge.
- SCH-011 label-only: replace labels inside a block with wires.
- SCH-012 floating part, SCH-013 distant decoupling: move it to the circuit it serves. A capacitor drawn at the wrong IC: `SetServedPin`, then `LayoutSchematic`.
- SCH-017 lopsided sheet, SCH-018 no titles, SCH-019 ragged row, SCH-020 detour, SCH-021 crystal on labels: run `LayoutSchematic` on that sheet.
- SCH-015 crowded: one function per sheet.
- SCH-016 a pin, port or label touches another net: the drawing shows a connection that does not exist. Move it one grid step away; run `LayoutSchematic` when there are several.

**Unrouted net**
- Pads boxed in: move or rotate the part, or move the decoupling capacitor off the escape path.
- No channel: spread the parts, route the net first, or ask for more layers.
- Rule too tight: check the net class against the fab limits. Do not go below them.
- Ground: pour and stitch it instead of tracking it.

**DRC**
- Clearance or short: reroute the net; move the part if pads conflict.
- DRC-004 unrouted: use the list above.
- Width for current: pour the net over its power pads (`AddZone`), or widen the track. Never delete the declared current: the check turns UNKNOWN and holds the release.
- Drill or annular ring: use a larger via from the net class.
- DRC-007 with a shield can: parts may stand inside when its footprint has a ring `courtyard` and `body_cavity.clear_height`. Correct the library part (`import_kicad_part` with `wall_mm` and `clear_height_mm`), not the placement. UNKNOWN means a height is missing.
- DRC-048 pads on each other: give the far pad of an edge connector `"side": "back"`.
- Edge, hole or keep-out: move the copper; change the outline only if the person agrees.
- Zone islands: stitch them or reshape the zone.

**Refused calls**
- `stale_revision`: send the call in `details.try`; it carries `planned_at_revision`.
- `conflict`: others changed the listed objects since you planned. Look at them and plan that part again.
- `precondition` with a gate: run the tool it names and fix the findings.
- `approval_required`: the refusal opened a request for the person, with an id. Give your reason and wait with `approval_status`; do other work and do not send the command again until it is approved. A yes in chat is not an approval, and you cannot pass one on. For your own last edits use `Undo`.
