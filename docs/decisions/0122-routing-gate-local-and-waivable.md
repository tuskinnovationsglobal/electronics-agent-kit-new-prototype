# ADR-0122: The routing gate is quick, local, complete and waivable by a person

Status: accepted (2026-12-27). Changes the routing gate of ADR-0102 and the waiver of ADR-0083.

## Context

On a board of about 650 parts `AutoRoute` was refused again and again for one placement defect, whatever
nets were asked for. A shield whose library courtyard is a filled rectangle overlaps every part under it.
The refusal took over a minute, showed one defect at a time, and offered to move a part out of its shield.
Nobody could tell whether a person may waive the gate.

The minute had one cause: the gate read two DRC rules (DRC-007, DRC-010) out of a complete run of ERC,
readability and DRC, and DRC fills every zone. An edit also ran those checks before it looked at the gate.

## Decision

**Cost.** The gate reads the placement and the netlist only. `eak_validation::placement` holds the code of
DRC-007 and DRC-010; DRC and the gate call the same functions, so ids and messages are the same. A
decision is kept by the hash of the project. The gate is asked before the "before" state of `delta`.

**What holds everything.** No outline, no parts, pad nets that differ from the schematic, a multilayer
board without a plane, and missing voltage, current or pair data for a net that is asked for. One call
fixes each, and a route laid without them is wrong wherever it is.

**What a placement finding holds.** A part off the board and a courtyard overlap hold:

1. every net with a pad on a part the finding names, as a whole net, and the other member of its declared
   pair. When that part moves, the tracks of these nets are the ones that become wrong.
2. an area: the box around what both courtyards claim, and nothing for a part off the
   board, which by the definition of ADR-0132 (`Project::unplaced()`) does not touch it. No new track or via enters it, on the side of the parts, or on every layer when one
   of them has holes. No automatic power pour is drawn over it.

All other nets are routed. `AutoRoute` is refused when nothing is left of what was asked for. Holding
whole nets is on the strict side: an overlap at one decoupling capacitor holds its supply and ground.
Planes and `StitchZones` do not pass this gate.

The harness puts this on the command as `hold` (nets and areas). It is in no tool schema, a value the
caller sends is refused, and it can only take nets and room away. The person who routes in the app is not
held. The result names what was held and why under `held`. A run with `allow_partial: false` is refused when
any net it asks for is held. `RouteDiffPair` passes the same gate, as a
whole. A `dry_run` (ADR-0126) is always answered, and says when the run would be refused.

**This is no loophole.** `design_stage` shows the gate as not clear (`state: held_in_part`) until the last
finding is gone. DRC reports each overlap as an error, and the release gate does not change.

**Everything at once.** `details.blockers` groups all blockers by kind with a count and the first five.
Parts inside a courtyard are a group of their own, so that they do not hide a real overlap.

**Hints.** Shapes are those of ADR-0121. A part inside a frame whose library courtyard is drawn filled (it
holds three parts or more) is never told to move out: the call offered is the library part with the real
shape to fill in. With one or two parts inside and clear of its pads, a frame and a solid body look the same,
so the call offered reads the library part and the text names both possibilities. In a shield with a known
shape only a part that is too tall is told to move. A pair that cannot be judged for want of a height holds
no net; `not_judged` lists it, DRC-007 stays UNKNOWN and the release stays held.

**Waiver.** `eak gate waive <FINDING[,FINDING...]|part:REF> <REASON>` accepts placement findings.

- Only a person at an interactive terminal can do it, with a typed phrase, as for `eak allow-destructive`.
  There is no tool, flag or environment variable for it.
- One line for each finding goes to `design-flow/stage-waivers.jsonl`, the append-only record that holds
  the other waivers: who, when, why, revision. `journal.jsonl` holds changes of the design, and only the
  process that has the project open writes it; a person can waive while the app is open. `get_history`
  returns both.
- It is bound to the geometry: footprint, place, turn and side of the parts, and the outline for a part off
  the board. Any change ends it. Putting back exactly what the person saw makes it valid again.
- It opens the router for that finding and nothing else. The state is `waived_by_person`, not clear. DRC
  still reports the error and the release stays held.
- `design_stage`, `run_gates`, `get_history` and `manifest.json` (`routing_waivers`) list every one,
  also after it has ended (`active: false`).

**Every command that lays copper by itself** (added 2026-12-27). `ApplyFanout` and `TuneLength` choose the
place of tracks and vias as `AutoRoute` does, and passed no gate. They pass it now and take `hold` too:

- `ApplyFanout` asks for the nets of the part that have another pad. The balls of a held net are left alone
  and named; the call is refused when nothing is left. `plan_fanout` writes nothing and is always answered.
- `TuneLength` asks for its net, or for all members of its group. A group gets one common length, so one
  held member holds the call, as with a pair.
- `AddTrack`, `AddVia`, `MoveTrack`, `EditTrack` and `MoveVia` stay outside: one object at coordinates the
  caller gives. A finding is repaired with them, and DRC judges the result. `AddZone`, `EditZone` and
  `StitchZones` stay outside as above.
- The test `every_command_that_lays_copper_is_gated_or_exempt` lists every `Command` without a wildcard. A
  new one does not compile there until somebody decides, and an exemption carries its reason.

## Options considered

- Holding connections, not nets: a ground pad elsewhere could be routed, but the shortest path of a
  net often runs over the held part, and the answer would be hard to read.
- A waiver as a typed command in EAK-IR: it would move the revision and so void other agents' plans,
  and the person could not give it from a terminal while the app has the project open.
- Letting the waiver count for the release: refused, it would weaken that gate.

## Consequences

- DRC-007, the gate and the `fix` of a finding read the same `placement::overlaps`.
- As in ADR-0104, an agent that drives a pseudo terminal or writes the file could forge a waiver. This is a
  policy with a record, not a sandbox.
- A batch is judged on the state before it, so a move and a route belong in two calls.
