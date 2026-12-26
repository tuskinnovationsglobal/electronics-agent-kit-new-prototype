# ADR-0135: Replicating the layout of a channel
- **Date:** 2026-12-27
- **Context:** A board with the same circuit several times is laid out once and then repeated. There was no
  command for that: an agent computed the place of each part and each track itself, by arithmetic on
  designators and net names. That breaks as soon as the numbers do not run alike, and it lands in many edits.
- **Options considered:**
  1. Pair the channels by designator offset or by net-name pattern. Rejected: a wrong pair looks like a right
     one and gives a layout that is wrongly connected.
  2. Replicate sheets as linked instances, with the layout following the first. Rejected for now: it needs a
     hierarchy in the design model.
  3. **Chosen:** one command that copies the layout once, with the pairing taken from the circuit.
- **Decision:**
  - `eak_engineering::channels` pairs parts and nets as a graph match: the same component, and every pad pair on
    the same net pair. Colour refinement tells parts apart; the part values and the nets both channels are on
    settle what the connections leave open. The result is checked pad by pad.
  - Parts on the same nets, and equal branches that end inside the channel, are the same circuit whichever is
    which: they pair in the order of their designators. A choice that decides where a net leading out of the
    channel goes is **open**, and `ReplicateLayout` refuses until `mapping` settles it.
  - Channels that differ are not matched halfway in silence. The largest agreement found is shown, every part and
    net left over is named with the nearest counterpart and the pads that differ, and the command refuses. An
    explicit `mapping` says which parts to replicate; it is held against the circuit, and the others stay.
  - `ReplicateLayout { from, to, mapping, offset | anchor, rotation, mirror, include, dry_run }`. A channel is a
    list of parts, a sheet or a floorplan zone. The copy is a rigid motion in quarter turns about the middle of
    the source parts, then the shift. `mirror` turns it over to the other side of the board: parts change side,
    tracks and vias go to the layer as far from the other face. Parts have no mirror image on their own side.
  - Copper: a net that ends in the channel is copied whole. Of a net that goes on (ground, a rail, an output) only
    the copper between the pads of the channel, its vias and the pours is copied, within 2 mm of the parts; the way
    out is left and counted. Pours and silk texts are copied only when asked for, a pour only when its net has a
    counterpart. Regions are never copied.
  - It moves only target parts and deletes nothing. It refuses with a list when a locked part would move, when
    the target meets other parts, copper, keep-outs or the board edge, or when old copper of the target channel is
    in the way (`ClearRouting` first, in one `Batch`).
  - `dry_run` and `plan_replication` give the whole answer without writing: the pairing, the new places, the
    copper per net, the collisions and what the fast DRC tier (ADR-0123) finds new and fixed.
  - The routing gate (ADR-0122) judges the board with the parts in their new place and the nets that get copper.
    It lets the copy through whole or not at all; the placement alone is not held.
- **Consequences:**
  - No schema change: the copy is ordinary parts, tracks and vias. A later change of the source does not follow.
  - The delta covers the fast rules only and names what it left out; `run_check` judges the board.
  - The search for a match is bounded. Where it gives up, the channels count as different and nothing is written.
- **Source requirement:** field report of 2026-12-26, item P2-9.
