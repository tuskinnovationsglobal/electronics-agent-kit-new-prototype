# ADR-0136: The copper of a zone is polygons with holes
- **Date:** 2026-12-27
- **Context:** A zone fill was a raster (ADR-0047): square cells of 0.1 mm, 0.15 to 0.25 mm on a large zone. Every
  reader used the cells: DRC, connectivity, the board picture, the editor, the 3D view, and the Gerber writer, which
  wrote one region per row of cells. So the staircase was not only drawn, it was in the fabrication files: slanted and
  round edges came out as steps, and a narrow place was as wide as the cells that happened to fall into it.
- **Options considered:**
  1. Trace the edge of the raster and smooth it. Rejected: the result depends on the cells, not on the obstacles, so it
     cannot promise a clearance, and what is checked and what is drawn would differ again.
  2. A finer raster. Rejected: four times the cells for half the step, and it stays a staircase.
  3. **Chosen:** compute the polygons from the obstacles by polygon clipping: the zone outline minus every obstacle
     grown by its clearance.
  - For the clipping itself: our own implementation was rejected, because robust clipping of tens of thousands of
    overlapping edges is a project of its own. `i_overlay` (MIT OR Apache-2.0, pure Rust, no system library, integer
    coordinates, deterministic) does it. It is used in one module only.
- **Decision:**
  - `eak_engineering::fill::Piece { outer, holes }` is one connected piece of copper; `ZoneFill::pieces` holds those of
    a zone. They are worked out from the same `FillInputs` as the cells and remembered with them (ADR-0123).
  - **Clearance is never less than the rules ask.** A straight edge lies at the clearance plus 0.1 um, which covers all
    rounding to whole nanometres. Round a pad, via or track end the edge is a polyline of tangents to the exact arc:
    no point of it is inside the arc, and its corners lie at most 5 um outside.
  - **Narrow copper is removed by an opening** with the narrowest track of the board (`min_track_width`): the copper is
    computed half that width too small and grown back. Corners of the copper get that half width as radius.
  - **Thermal reliefs are constructed.** The gap is kept round the whole pad. A spoke is a rectangle as wide as the
    default track of the net; where that does not fit it is as wide as fits, never below `min_track_width`. It is drawn
    only when it keeps every clearance over its full length and ends in copper of the pour or in the spoke of a
    neighbouring pad. When none of the four along the axes holds, the four diagonal ones are tried.
  - A piece that touches no pad, track or via of its net is removed and counted, as before.
  - Priority between zones is unchanged (ADR-0070): the smaller zone keeps its copper. No schema change.
  - `FillView` (the `zone_fills` of the `connectivity` IPC and the `fill_views` of `board_geometry`) gets
    `polygons: [{ outer: [[x, y], ...], holes: [[[x, y], ...], ...] }]` in board nm: outer edges counter-clockwise,
    holes clockwise (Y up), each ring closed from its last corner to its first. `rects` stays until its readers moved.
- **Readers:** the polygons came first, beside the cells; every reader then moved to them. DRC, connectivity, the board
  picture, the 3D view and the Gerber files use the same `ZoneFill::pieces`.
  - **Gerber:** one G36 region per piece, with the corners unchanged. A region has no holes, so a horizontal slit of no
    width joins each hole to the ring on its left (`Piece::cut_open`). Clear polarity was rejected: it would erase the
    copper of another pour drawn before.
  - **The cells are a sampling of the polygons**, kept for the current and resistance solvers, stitching and the router,
    which need a mesh. Where copper is narrower than a cell the parts of a piece are joined by a stored link, so the
    mesh is connected exactly where the polygons are. `FillView.rects` comes from these cells, for the old canvas only.
- **Consequences:** a new dependency (`i_overlay` with `i_float`, `i_shape`, `i_key_sort`, `i_tree` and `libm`).
