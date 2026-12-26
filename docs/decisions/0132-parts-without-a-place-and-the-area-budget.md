# ADR-0132: Parts without a place, and the area budget
- **Date:** 2026-12-27
- **Context:** On a board of about 650 parts three things went wrong between the finished schematic and the
  first placement. `SyncSchematicToPcb` staged new parts in one column about two metres tall; pictures of the
  board were scaled to that column, and every check tried each of those parts against all others.
  The synchronisation took over two minutes and the next `design_stage` more than four. And nothing said that
  the parts did not fit the board, although every courtyard was known once the schematic was drawn.
- **Options considered:**
  1. Store a "parked" flag on each footprint. Rejected: every command, undo and import that moves a part has
     to keep it true, and files written before it have none.
  2. Call a part unplaced when its centre is off the board, as some callers did. Rejected: an edge connector
     may have its centre beyond the edge and is placed.
  3. **Chosen:** one definition computed from the geometry, in `eak-core`, that everyone asks.
- **Decision:**
  - `Project::unplaced()` (`eak_core::placed`): the board has an outline, and neither the courtyard nor a pad
    of the part touches it. A part that hangs over the edge is placed, and the checks judge it. Without an
    outline no part is unplaced.
  - What leaves unplaced parts out says how many there are. They are never reported as checked.
  - The synchronisation parks new parts in one block beside the board: sheet by sheet, within a sheet function
    by function, in rows, with 0.5 mm between parts. The block touches neither the board nor another part.
    `SetBoardOutline` moves parts that waited beside the board out of the way when it would cover them; it says
    so, and one undo reverts both.
  - `render_board` shows the board and the parts on it and lists the others in `unplaced`. New arguments:
    `region`, `nets`, `include_unplaced`; `view` takes several names, separated by commas.
  - `analyze_placement` leaves unplaced parts out of distances, airwire length and findings, and lists them.
  - `eak_engineering::area_budget`: courtyard area for each sheet and in all, against one side of the board. An
    area is full at 70 % (`FILL_LIMIT`), an EAK default from dense designs. Parts count on the top; small
    surface-mount passives may go to the bottom; through-hole parts take both sides. A part without a footprint
    has an unknown area and is named. `design_stage` shows the budget until every part is placed, with a warning
    and the smallest board that would do; the synchronisation repeats the warning.
  - Schema v18: `pcb.floor_zones` (name, outline, owner, sheets) is the floorplan, set with `UpsertFloorZone`
    (replaces the zone of that name) and `DeleteFloorZone`; `constraints.courtyard_fill_limit_pct` replaces the
    70 %, set with `SetCourtyardFillLimit`. The budget compares each zone with its sheets and shares a sheet that
    has several zones out by their size. `analyze_placement` names parts outside the zones of their sheet
    (`PLACE-FLOOR-ZONE`). `Project::floor_zone_at(point)` answers which zone a place is in. Zones are not
    `Region`s: they plan and restrict nothing.
  - The budget warns and holds no gate: it is an estimate, and DRC-007 judges the placement.
  - The pin-1 dot search looks only at what is near the part, and not at all for a part off the board. The
    dots come out the same. This search was what made the checks slow while parts were parked.
  - `MoveFootprints` moves and turns several parts as one, and `EditPcbText` changes a board text.
- **Consequences:**
  - Files of v17 load unchanged. A v18 file is refused by older builds, which would drop the floorplan.
  - Projects synchronised before this keep their column until the parts are placed; pictures leave it out.
  - Parts arranged by hand beside the board move when the outline is drawn over them, unless they are locked.
- **Source requirement:** field report of 2026-12-26, items P1-5 and P1-6.
