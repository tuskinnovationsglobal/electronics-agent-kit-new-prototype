# ADR-0134: LayoutSchematic can leave symbols where they are

- **Context:** `LayoutSchematic` (ADR-0076) gives every symbol of a sheet a new position. Someone who has
  placed a part on purpose, or adds one part to a finished sheet, lost the drawing.
- **Decision:** two optional arguments, one or neither:
  - `LayoutSchematic { sheet_id?, keep: [symbol ids] }` leaves these where they are.
  - `LayoutSchematic { sheet_id?, only: [symbol ids] }` leaves all others where they are. An empty `only`
    is refused as "nothing to do"; it does not mean "everything".
  - Tool calls may name symbols by designator. Both lists together, an unknown symbol and a symbol of
    another sheet are refused.
  - A kept symbol keeps position, turn, mirror and text places. Wires and labels that join only kept
    symbols do not change. Wiring that goes on to a part that moves is cut back to the kept pins and to
    the labels nearest to them; the net is then joined by labels on both sides. A frame stays when the
    main part of its function is kept.
  - The other parts are laid out as before, as if the kept ones were on another sheet, and packed around
    them. The netlist is proved unchanged as before, or nothing changes.
- **Why no field in the project:** what to leave alone belongs to one call. A stored "placed by hand"
  mark would be set by every `MoveSymbol`, also by those of an agent that only drops parts roughly, and
  would need rules for who may clear it. The IR and its schema version do not change.
- **Consequences:**
  - A part that moves is never drawn next to a kept one. A capacitor that serves a kept IC stands apart
    from it, and a warning names it: keep both or neither.
  - A kept symbol that is off the grid or overlaps another kept one stays so; the readability report says it.
  - `TidySheet` and `AddCircuitBlock` have no such list.
