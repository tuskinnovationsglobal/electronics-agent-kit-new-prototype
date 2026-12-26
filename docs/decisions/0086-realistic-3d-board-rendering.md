# ADR-0086: Realistic 3D board rendering and parts generated from footprints
- **Date:** 2026-12-25
- **Context:** The 3D view drew the board as flat coloured slabs and every part without a model file as
  an amber box with a label ("no 3D model attached"). Most projects have no model files, so the labels
  covered the board. It also drew the board mirrored: EAK-IR coordinates are Y-up, but the viewer
  mapped PCB +Y to world +Z (towards the viewer), so text and part order were reversed from above.
- **Options considered:**
  1. Bundle a third-party model library. Rejected: licences and size, and a bundled model would claim
     to be a part it was never checked against.
  2. Real geometry for every copper feature under the mask. Rejected: thousands of tracks and zone
     cells cost far more than one texture, and relief under a mask is only a shading effect.
  3. A texture for the whole board side. Rejected: pads and silkscreen blur when zoomed in.
  4. **Chosen:** textures for what lies under the solder mask, real geometry for what lies on it, and
     parametric component models generated from the footprint.
- **Decision:**
  - **Axes.** World = (x, height, -y). Model placement, presets, picking and measuring use it. The
    model offsets of ADR-0025 keep their meaning (model x right, y up the page, z up).
  - **Data.** `BoardGeometry` gains `mask: { top, bottom }`, the fabricated solder-mask openings. It is
    derived data from the same function the Gerber mask layer uses. The viewer adds no board data.
  - **Board.** Each side is painted once per appearance into colour, surface (clear coat, roughness,
    metalness) and height textures, up to 100 px/mm and at most 2048, 4096 or 8192 px a side by
    performance tier. Pads, silkscreen, drilled walls and the laminate edge are geometry.
  - **Zone fills** are the DRC raster. The painter joins the midpoints of its boundary edges, so no
    point moves by more than half a cell. This is for drawing only; DRC reads the cells.
  - **Parts.** `classify.ts` picks a package class from the footprint name, the part and the pads;
    `packages.ts` builds it from one generator per family in `viewer3d/parts/`. `partCoverage.test.ts` holds
    every built-in footprint and generated package family to a real generator and to its pads. A
    footprint nothing recognises is drawn from its pads and courtyard and is listed in the side panel
    as a generic model. A real model file still replaces the generated part when it loads. The
    status of a generated part is `GENERATED`, shown in the side panel; it is never
    `DERIVED_VALIDATED` and nothing is written over the board.
  - **Heights.** Without a library body height a nominal one for the package class is drawn and the
    side panel says it is approximate. It stays inside the viewer: STEP export, clearance and MECH
    checks and reports still treat the height as missing.
  - **Light.** A room environment computed in code, one key light with shadows, neutral tone mapping,
    and ambient occlusion once the view is still. Shadows and occlusion need a GPU that draws a frame
    in under 60 ms and are off in the Low resource profile. Frames are drawn on demand.
  - **Images.** Save image writes a PNG to the project's `renders/` folder through the existing project
    file command; it is not a design change.
- **Consequences:**
  - No new dependency: three.js, already in the app, covers all of it.
  - Generated models show a package class, not the exact part, and must not be used to judge fit.
  - Vias are drawn with open holes although the mask tents them.
  - Boards above about 100 mm get fewer than 40 px/mm under the mask in the Balanced profile.
- **Source requirement:** product spec, 3D board view (slices C6 and E6); product-owner feedback of
  2026-12-25 on the quality of the 3D view.
- **Amendment (2026-12-26), board finish.** The split between texture and geometry stays; what each holds
  changed.
  - One single-channel map per side says where copper is. A material reads it twice: as mask over
    laminate or copper, and as laminate or plated finish inside a mask opening. It replaces the colour,
    surface and height textures, sharpens copper edges when magnified, and gives the 35 µm copper step a
    relief that does not depend on the zoom.
  - Mask openings are geometry at the fabricated size. All drills, slots and cut-outs, vias included, are
    cut out of the board faces, openings, pads and ink; nothing is cut through texture alpha any more.
  - Pads have rounded edges by finish. Plated walls are metal, bare walls laminate, vias copper.
  - The room environment is replaced by a studio computed in `studio.ts`, the same above and below.
    Occlusion darkens the finished picture instead of replacing it, so silhouettes keep their antialiasing.
  - `palette.ts` holds the metals and black plastics that the board and the generated parts share.
