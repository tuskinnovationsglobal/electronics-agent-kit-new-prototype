# ADR-0085: Board render and PNG output for agents
- **Date:** 2026-12-25
- **Context:** Agents place and route through the CLI and MCP without seeing the board. Only the
  desktop canvas drew it. ADR-0073 gave them the schematic as SVG and PDF, but many multimodal agents
  read a raster image far better than an SVG.
- **Options considered:**
  1. Draw the board from its Gerber files. Rejected: nets, pad numbers, part names and object ids
     are gone there.
  2. Write SVG and rasterise it with `resvg` (MPL-2.0). Rejected: it adds a text shaper, a font
     database and an XML parser to turn our own shapes into text and back.
  3. **Chosen:** one flat list of shapes (`eak_manufacturing::picture`) with an SVG writer and a PNG
     writer over `tiny-skia` (BSD-3-Clause, pure Rust).
- **Decision:**
  - `board_render` draws `BoardGeometry` (ADR-0052), the value DRC and connectivity read, and
    `silk::mask_openings`, which matches the soldermask Gerber. It derives no copper of its own.
  - Text in PNG files is drawn from the outlines of the JetBrains Mono file the repository already
    bundles, read with `ttf-parser` (MIT OR Apache-2.0). System fonts are never used.
  - A zone that is declared and has no copper is drawn as a dashed outline and listed in `unfilled_zones`
    with the reason, so it does not disappear from the picture.
  - The bottom view and single bottom-side layers are mirrored and say so in the title; every other
    view is seen from above. Rulers show board coordinates in both.
  - Harness tool `render_board` (category `read`; writes only `output/board-rev-N/`), and format
    `png` in `render_schematic`. An unknown view or net is refused, not ignored.
- **Consequences:**
  - Six new crates in the lockfile, listed in `LICENSING.md`; the font adds about 0.2 MB to each
    program.
  - A schematic PNG and SVG show the same shapes. The PNG uses another typeface, squeezed to the
    widths the layout assumes.
  - `show_drc` runs DRC for orientation only. It stores no evidence and replaces no check.
  - No EAK-IR, schema, `Command` or envelope change.
  - Not covered: paste layers, documentation-layer text and dimensions, component bodies, and
    drawing a part of the board enlarged.
- **Source requirement:** product spec, verification with explicit limits; AGENTS.md ("unknown or
  unimplemented checks are never reported as passing").
