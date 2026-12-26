# EAK engineering playbook

EAK holds the design and does the checking. You think, and look at your own work.

## Short version

1. Call `design_stage`. Its `next` is the one call to make now; replace the values in `<>`. Lengths are integer nanometres (1 mm = 1000000); y points up. Pass the current revision as `expected_revision`.
2. Work in stages: requirements, schematic, schematic verified, PCB, PCB verified, outputs. Only a passed gate moves you on.
3. Write requirements and a block diagram before you place a part.
4. Search the library for real parts and read their pins with `get_component`. Never invent a part or a pin map.
5. Draw one function per sheet: signals left to right, supplies up, grounds down, a decoupling capacitor at every supply pin. Wire inside a block, label between blocks.
6. After every sheet run `render_schematic` and look at it, then `schematic_readability`, then `run_check` with erc. Fix what they report.
7. `SyncSchematicToPcb` is refused while ERC or readability has errors. Fix them. Only a person can waive a gate.
8. Declare voltage and current of every loaded net, and pairs. Check `area_budget`, place, pour planes, fan out, route critical nets, then `AutoRoute`. Every edit answers with `delta`: what it broke.
9. Export last. Say plainly what is unverified; stop and report when blocked.

Your tool list is the core set. `find_tools` searches the rest, `describe_tool` gives a schema, `call_tool` runs any tool. Helpers: `agent_launch`; wait with `agent_wait` or `weft_inbox` `wait_s`, never sleep.

## 1. Requirements

- Record rails (voltage range, maximum current), interfaces, environment, board size, layer count and fab limits: `design_spec_set`, or `SetRequirementField` for single values. `get_requirements` lists what is missing and what it blocks.
- Ask for a missing value, or record it as an assumption with its risk. Never make a number up.
- Ask first which nets carry more than 1 A or are above 50 V. Declare `SetNetVoltage` and `SetNetCurrent` for every rail and every net on a terminal, relay, FET, fuse or shunt, or the router is held; `SetPinCurrent` for what each load draws, or a thin branch is held to the whole rail.
- Before placement choose the layer count (`SetLayerCount`) and the fabrication profile (`SetManufacturing`). Set no design rule below the profile.
- Mains, relays, isolated supplies: `SetIsolationDomain` per circuit, `SetIsolationBarrier` between them. Never join their grounds.

## 2. Architecture

- Write the block diagram as text, one sheet per block: source, protection, conversion, control, interfaces, outputs. Name the nets that cross blocks.
- Draw the voltage tree. For each rail add up the load current and check the regulator's dissipation at the highest input (`calc_*` tools).

## 3. Parts

- Use `search_parts` and `describe_part`. Check pin numbers, footprint, ratings and provenance against the datasheet. Derate capacitors and semiconductors.
- A part the library lacks: `import_kicad_part` adds one from this machine's KiCad library or from files; read the `losses`. `make_part` draws one from package name and pin table. Both stay unverified until a person reviews them. Never substitute a part silently or raise a rating.

## 4. Schematic, one block at a time

- Start from `list_circuit_blocks`, `describe_circuit_block` and `add_circuit_block`, else from the datasheet's reference circuit.
- Place on a 2.54 mm grid, the IC in the middle.
- Join pins of one block with `ConnectPins`; it routes around parts. Wires follow a moved symbol: send no wire edits with it. Use `LabelPin` for rails, grounds and nets that leave the block.
- Bring each external supply and its ground in through a connector; a power port only names the rail.
- Account for every pin: wired, labelled or `SetNoConnect`. Tie resets, enables and straps to a defined level.
- State the intended net of each pin in the `intent` of `design_plan`; `design_validate` reads it back.
- Run `LayoutSchematic` per sheet, follow its warnings, render, look, run readability and ERC until `neat` is true.

## 5. Verified schematic, then PCB

- Run `run_check` with erc and `schematic_readability` on every sheet. Explain any warning you leave.
- `design_stage` shows the gate and `area_budget`: the courtyards of each sheet against the board. Settle its `warnings` now.
- When the gate is clear, set the outline, plan which sheet goes where with `UpsertFloorZone`, then `SyncSchematicToPcb`.

## 6. Placement

- Connectors, switches and holes go where the enclosure needs them, at the edge. Lock them.
- Then ICs, buses facing each other, switching converters away from analogue and RF parts.
- Then satellites: decoupling within 2 mm of its pin, crystal and its capacitors beside the oscillator pins, ESD parts at the connector, feedback parts at the feedback pin.
- Parts may stand inside a shield can whose library part is a ring with a clear height (DRC-007 below).
- `AutoPlace` gives a starting point. Check it with `analyze_placement`; correct one part with `MoveFootprint`, a group with `MoveFootprints`.
- `analyze_length_matching` finds swapped pairs and length groups without room.

## 7. Routing

Give every `Batch` that draws copper or moves parts `"reject_if_new":["DRC-002","DRC-003"]`: one that brings a short is refused whole.

1. Keep-outs (`AddRegion`): under and around an antenna on every layer, across an isolation gap, over a bus bar.
2. Planes: `AddZone` on each plane layer. Each signal layer needs an unbroken ground plane beside it.
3. Above about 5 A: pour the net on several layers over the pads of its power parts, joined with rows of vias.
4. Ball grids: `plan_fanout` shows the vias and the parts that block balls; move those, then `ApplyFanout`.
5. Critical nets: declare `SetDiffPair` (USB, Ethernet, LVDS, HDMI, PCIe) or `UpsertNetClass` with an impedance. `RouteDiffPair` lays one pair on the layer you name, `TuneLength` matches a net or a `SetLengthGroup`. Converter loops and crystals: short, by hand.
6. Sense lines: from the shunt's own pads (Kelvin), as a pair, away from the load current. Parallel FETs: equal copper length and a gate resistor each.
7. `AutoRoute` for the rest, by `nets` or `region`; try with `dry_run`. Existing copper stays unless `keep_existing` is false; `allow_partial` false writes all or nothing.
8. Read `held`: a courtyard overlap leaves out its nets and its area, a part off the board its nets. `analyze_unrouted` explains open nets.
9. Ground on the outer layers, then `StitchZones`.
10. While you work, `run_check` with drc and `tier` fast takes seconds, but opens no gate. Finish with a whole drc, and look at `render_board`.

## 8. Outputs

- `run_check` with all prints a digest: fix `causes` first; `"full": true` lists everything. Then `export_manufacturing`. With `draft` false it is refused while a check fails or could not run. "0 errors" says nothing about the rules under `not_checked`.
- Never call a design verified or manufacturing-ready.

## 9. When you are blocked

- If you believe a finding is false, change nothing and tell the person.
- Try a fix twice, then find the cause.
- Never disable a rule, delete a part or drop a requirement to get past a gate. Only a person can waive one (`eak gate waive`).
- Report the failing gate, the findings, what you tried and the decision you need.
- In propose mode call `proposal_submit`, then wait until a person applies it.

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
- SCH-017 lopsided sheet, SCH-018 no titles, SCH-019 ragged row, SCH-020 detour, SCH-021 crystal on labels: run `LayoutSchematic` on that sheet; `keep` names symbols that stay where they are.
- SCH-015 crowded: one function per sheet.
- SCH-016 a pin, port or label touches another net: the drawing shows a connection that does not exist. Move it one grid step away; run `LayoutSchematic` when there are several.

**Unrouted net**
- Pads boxed in: move or rotate the part, or move the decoupling capacitor off the escape path.
- `blocked_by_routes`: the reason names the nets in the way. Reroute those if they are yours, or allow `keep_existing` false.
- `held`: the net was left out for a placement finding, which it names. Fix that and route again.
- No channel: spread the parts, route the net first, or ask for more layers.
- Rule too tight: check the net class against the fab limits. Do not go below them.
- Ground: pour and stitch it instead of tracking it.

**DRC**
- Clearance or short: reroute the net; move the part if pads conflict.
- DRC-004 unrouted: use the list above.
- Width for current: pour the net over its power pads (`AddZone`), or widen the track. Never delete the declared current: the check turns UNKNOWN and holds the release.
- Drill or annular ring: use a larger via from the net class.
- DRC-007 with a shield can: correct the library part, not the placement. Import it again with `import_kicad_part`, the same `component_id`, `"replace": true` (refused without it), `wall_mm` (width of the wall land, when the courtyard is drawn filled) and `clear_height_mm` (free height under the lid). UNKNOWN means a height is missing or only assumed: also give the parts inside their `body_height_mm`. A part taller than the clear height has to move or change.
- DRC-048 pads on each other: an edge connector imported by an older EAK has its far pads on the near side. Import it again with `"replace": true`; in a part you define, give the far pad `"side": "back"`.
- Parts imported before EAK knew shields and edge connectors stay wrong until they are imported again.
- Edge, hole or keep-out: move the copper; change the outline only if the person agrees.
- Zone islands: stitch them or reshape the zone.

**Partial answers**
- `DRC-PARTIAL`: a `run_check` narrowed by `tier`, `rules`, `nets`, `objects`, `region` or `since_revision`. The rules it did not run are UNKNOWN and it opens no gate.
- `errors: null` with `partial: true`: the time ran out. That is not a pass: raise `max_seconds`, or send `wait_s` and follow the `job_id` with `job_status`.
- An older `revision` in an answer: somebody changed the design while it ran. Check again before you rely on it.

**Refused calls**
- `stale_revision`: send the call in `details.try`; it carries `planned_at_revision`, so EAK compares it with what changed. Never put only a new revision into copper planned earlier.
- `conflict`: others changed the listed objects since you planned. Look at them and plan that part again.
- `reject_if_new`: nothing was written. Change the steps that made the listed findings.
- `precondition` with a gate: run the tool it names and fix the findings.
- `approval_required`: the refusal opened a request for the person, with an id. Give your reason and wait with `approval_status`; do other work and do not send the command again until it is approved. A yes in chat is not an approval, and you cannot pass one on. Another agent's tracks, vias, wires and labels go without one only when the same command replaces them, or at most 5 per owner and hour. `Undo` takes back only your own latest change.
