# ADR-0121: Real courtyards, hollow bodies and pads on two sides, schema v16
- **Date:** 2026-12-27
- **Context:** A footprint had only a rectangular courtyard, a solid body and pads on the side of the part.
  A shield can was therefore a block: every part inside was a courtyard overlap and a body collision, and the
  advice was to move the parts out. The KiCad importer flattened rings, circles and L shapes to their bounding
  box and dropped footprint keep-outs and body heights. An edge-mount connector got its far-side pads on top of
  the near ones, and no check said so.
- **Options considered:**
  1. A flag "ignore overlaps inside this part". Rejected: it hides a part that is too tall or stands in the wall.
  2. Replace the half extents by a polygon. Rejected: every reader and old file would change for the few parts
     that need it.
  3. **Chosen:** optional fields beside the old ones. Absent means exactly the v15 meaning.
- **Decision:**
  - `FootprintDef::courtyard`: regions, each an `outline` with `holes`. A loop is corners plus arc edges; a
    circle is two half turns, and `{"circle": {"center", "radius"}}` is accepted on input. Arcs are stored exactly
    and flattened for geometry with a chord error of at most 10 µm. The half extents stay and must enclose it.
  - `FootprintDef::body_cavity { outlines, clear_height, open_top }`: room for other parts. Without `outlines` it
    is the holes of the courtyard. A courtyard with a hole and no `body_cavity` has room of unknown height.
  - `FootprintDef::keepouts` (outline, `front`/`back`/`inner`, forbidden objects) and `body_height_assumed`.
  - `PadDef::side`: `front` (default) or `back`, relative to the part, for SMD pads only.
  - One geometry for every consumer: `eak_engineering::courtyards`. `meeting(a, b)` answers `Overlap`, `TooTall`
    or `Unknown`; `courtyard_overlaps(project)` adds the region and the nets it touches, for the routing gate.
    DRC-007, MECH-002 and the placer use it. A missing height or clear height leaves the rule UNKNOWN.
    So does a height that is only assumed and would fit (added 2026-12-27): `Assumed`. The placer may still use it.
  - A solid courtyard that contains the courtyards of three or more parts is reported as a frame that its library
    probably draws filled; the next step offers to correct the library part.
  - DRC-048: two copper pads of one part with the same place, size and kind on one side are an error, whatever
    their nets. A new definition with such pads is refused.
  - The importer keeps closed loops, nests them into regions, reads pad sides and keep-outs, and reads a height
    from a property, a name or the description, flagged as assumed. It never opens the 3D model. Lines that do
    not close fall back to their box with a note. `import_kicad_part` takes `body_height_mm`, `clear_height_mm`
    and `wall_mm`; `make_part` draws `SHIELD-20x15 W1 H6 C5.8`.
- **Consequences:**
  - Migration v15 to v16 changes only the version number. A v15 build refuses a v16 file, which it would flatten.
  - A v15 project with doubled pads from an earlier import now gets DRC-048 errors; import the part again.
  - The auto-placer may put a low part inside a shield with a stated clear height, as a person may.
  - The PCB view draws and picks the real courtyard shape and each pad on its own side. The 3D view draws a
    hollow part as walls and a lid that can be taken off (nominal 0.2 mm sheet, view only). STEP exports walls and
    a lid from the bounding boxes.
  - Keep-outs of a footprint are not written into an exported KiCad board; the export lists them as lost.
- **Source requirement:** engineering feedback on a dense board with shield cans, 2026-12-26.
