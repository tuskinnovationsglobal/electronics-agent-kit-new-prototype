# ADR-0084: Schematic text placement, pin label stubs and sheet size
- **Date:** 2026-12-25
- **Context:** A label placed on a pin sat on the pin tip and its name always ran to the right, over
  the symbol. Reference and value text had fixed places and could not be moved. The canvas and the
  exported document each had their own placement rules, so what was tidy in one overlapped in the
  other. New sheets had no title block and no way to choose a page size.
- **Options considered:**
  1. Port the export's placement rules to TypeScript. Rejected: two copies drift apart.
  2. Compute text places when a symbol is placed and store all of them. Rejected: they would be
     stale after every wire edit, and every old file would need a migration.
  3. **Chosen:** store only what a person or a command decided; derive the rest in one place and
     give the canvas the result.
- **Decision:**
  - EAK-IR gains two optional fields, left out of the file when unset, so there is **no schema
    bump**: `NetLabel.orientation` (`right`, `left`, `up`, `down`) and
    `SymbolInstance.field_placement` (per field: the offset of the middle of its baseline from the
    symbol origin, and `R0` or `R90`). An offset turns and mirrors with its symbol.
  - `eak_engineering::schematic_draw` places every other text: a field clear of its own symbol and
    the wires on its pins, a label's name away from the body or wire it ends.
  - The desktop snapshot carries those texts and each sheet's border, zones and title block
    (`schematic_doc::frame`), so the canvas and the PDF/SVG show the same thing.
  - `LabelPin` draws a wire stub of two grid units (2.54 mm) away from the body, one where two do
    not fit, and puts the label on its end. It falls back to the pin itself when the pin is wired or
    the stub would touch another connection. The readability report counts a pin on a stub as wired
    (SCH-011), as for `LayoutSchematic`.
  - `LayoutSchematic` (ADR-0076) sets `orientation` on the labels of its stubs by the same rule
    (names on vertical stubs stay horizontal) and clears `field_placement` of the parts it places.
  - New commands `SetFieldPlacement`, `SetNetLabelOrientation` and `SetSheetSize`. `PlaceSymbol`
    takes optional `mirror` and `no_connects`, `AddNetLabel` an `orientation` and `AddBus` its
    `entries`, so a pasted copy is complete in one undo step.
  - `PlaceSymbol` refuses a position off the page. `MoveSymbol` and `SetSheetSize` only warn, so
    existing designs stay editable.
  - New projects and sheets are A4 landscape with the standard drawing format.
  - `Annotate` numbers in reading order: Y points up in EAK-IR, so `across` starts at the largest Y.
- **Addendum 2026-12-26** (same drawing, no new fields):
  - `~{RESET}` in any text is drawn, and measured, as RESET with a bar over it. The net keeps its
    name. The canvas shows such a label name without the bar.
  - Pins of one symbol at one point show their name once and their numbers as one list (`1,3`), or
    the first and a count (`1 +8`) when the list is longer than the pin.
  - A pin name moves up to 2.6 mm into the body to clear the symbol's own graphics.
  - The no-connect cross is 1.2 mm wide and the pin number stands beyond it.
  - A net label that joins labels on other sheets is followed by their sheet numbers, `[2,4]`. The
    reference is drawn only where the sheet is free, so it needs no room in a layout and never
    causes a readability finding; on a crowded sheet some labels go without. Power ports and local
    labels have none.
- **Consequences:**
  - An older build ignores the two new fields and drops them when it saves the project.
  - Re-annotating an existing design gives different numbers than before.
  - The snapshot computes the sheet drawing after every command.
- **Source requirement:** product spec, schematic capture and documentation outputs; AGENTS.md (one
  typed command path, one design representation).
