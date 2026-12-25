# ADR-0079: Slots and non-plated holes in the footprint model (schema v12)
- **Date:** 2026-12-25
- **Status:** Accepted
- **Context:** A pad was SMD or a plated round drill. USB-C shell tabs were imported as 0.6 mm round
  holes, locating pegs were dropped, and no NPTH drill file could exist.
- **Options considered:**
  1. A new `Hole` object on the board beside pads. Rejected: these holes come with parts, so they
     would have to be kept in step with every footprint move.
  2. A slot with a free angle. Rejected: pads and footprints turn in quarter steps only.
  3. **Chosen:** two optional fields on `PadDef`.
- **Decision:**
  - `PadDef.slot` (`length`, `axis` x or y in the footprint's frame) makes the hole oblong; `drill`
    is then its width. `PadDef.plated` (default true) false means a bare hole: no copper on any
    layer, no net, no pin, and a pad size equal to the hole.
  - Both are left out of the file at their defaults. The schema becomes v12 all the same, because a
    v11 build would drop them without a word and drill plated round holes. The migration changes
    nothing in the project.
  - `Project::pad_hole` gives the two end centres of a hole on the board. DRC, fills, routers and
    the drill writer all use it.
  - **Bare holes as obstacles:** `copper::items` lists copper only, so they are not in it.
    `copper::obstacles` adds them for the autorouter, route tool and stitcher. Zone fills keep the
    larger of the zone and minimum clearance from them. The Specctra export writes keep-outs.
  - **DRC-034** (error): copper closer than the minimum clearance to a slot or a bare hole. DRC-018
    keeps round plated holes. Bare holes also get the board-edge clearance of DRC-005.
  - **DRC-035**: a plated slot under 0.5 mm or a bare slot under 1.0 mm wide (error), or a slot
    shorter than twice its width (warning). The limits are EAK defaults, not a fabricator's figures.
    A fabrication profile can state its own widths, checked by DFM-003.
  - **Output:** bare holes go to `<project>-NPTH.drl` (`NonPlated,1,N,NPTH`), written only when there
    are any. A slot is one `G85` line. IPC-D-356 marks bare holes `U`.
  - **KiCad import:** `(drill oval X Y)` becomes a slot and `np_thru_hole` a bare hole, numbered
    `MPH1`, `MPH2`, ... when the file gives no number. Repeated through-hole numbers, as on
    connector shells, become `S1`, `S1_2`, ... and are mapped to the same pin.
- **Consequences:**
  - The built-in USB-C receptacle (ADR-0078) now has slotted shell tabs and non-plated pegs. Its
    land pattern is still unverified.
  - Footprints imported, and copies of that receptacle saved in projects, before this change keep
    their round holes until they are replaced.
  - Limitations: the part editor shows and keeps slots and bare holes but has no control to make
    them. A drill offset from the pad centre is imported centred, and copper around a non-plated hole is dropped; the import report says so.
    IPC-D-356 records give a slot's width, not its length. The STEP export does not cut holes.
- **Source requirement:** product-owner instruction of 2026-12-25 (slots and NPTH).
