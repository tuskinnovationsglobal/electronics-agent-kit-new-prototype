# ADR-0110: Framed functions, capacitor rows and one layout behind both tidy commands
- **Date:** 2026-12-26
- **Context:** Schematics that scored 99 were still rejected by engineers. Seen in renders of an MCU
  board and a buck converter drawn with default arguments: `TidySheet` after `LayoutSchematic` drew
  wires across the whole sheet and false connections (score 99.8 to 59); decoupling capacitors hung in
  a staircase; output capacitors stood at a connector instead of the converter; everything was dumped
  into the upper left corner; no function had a title; dots at label ends read as junctions. A sheet
  that did not fit was refused.
- **Options considered:**
  1. Ask agents for better coordinates. Rejected: the engine has to be neat by default.
  2. Store functions as a new IR object. Rejected: a frame is a drawing, and `SheetGraphic` exists.
  3. **Chosen:** extend the layout of ADR-0076.
- **Decision:**
  - `TidySheet` is `LayoutSchematic` on every sheet that layout accepts. The older packing is left for
    sheets it refuses (buses), and is refused itself when it would add a readability error.
  - Two or more capacitors on one supply and ground stand in a row at one pitch between a supply line
    and a ground line (at most six per row). SCH-013 measures a row from its nearest capacitor.
  - The output capacitors of a switching regulator belong to the pin its inductor is on. Inductors,
    ferrites, fuses and parts between two supplies lie across, in the direction of the current.
  - Each function (circuit block, or an IC or connector with its parts) gets a dashed frame and a title.
    They are sheet drawings with ids `frm_<symbol>` and `frt_<symbol>`; the layout owns drawings with
    these prefixes and leaves others alone. A capacitor inside the frame of an IC stays with it.
  - Functions stand in columns in signal order: power entry, regulators, clock and buttons, main IC, other
    ICs, outputs. Columns are filled evenly and spread over the sheet, clear of the title block.
  - Larger parts that follow each other are one function, drawn wired from left to right: a power path
    (terminals, fuse, shunt, transistors), a transceiver with its protection and connector, a crystal
    with its IC. Nets that a big IC or more than three larger parts share stay labels. When such a
    chain finds no place, each part is drawn on its own as before.
  - A supply made from another one stands to the right of its source. Supply pins are wired to their row
    of capacitors. Negative supplies (`-12V`, `PACK-`, `VEE`) point down. Mounting holes and fiducials
    are one function of their own, last.
  - A row of capacitors stands in line with its pin where it can, so that the supply runs straight
    past the capacitors into the IC, or out of the inductor past the output capacitors.
  - `AddCircuitBlock` lays its sheet out when nobody placed parts there by hand, and takes a larger
    sheet when it has no room. `PlaceSymbol`, `LabelPin` and `ConnectPins` are refused when they would
    short a named supply to a ground, and warn when they join two other named nets.
  - A port with no room anywhere becomes a net label of the same name instead of a refusal.
  - A ground and a supply on one net are named in a warning: parts were placed on top of each other.
  - What does not fit moves to A4, then A3; then it continues on new sheets of that size right after the
    first; when local net names forbid that, one A2 or A1 sheet. A warning says what was done.
  - A net label draws a dot only when it touches no wire or pin.
- **Consequences:**
  - No schema change, no new command. `LayoutSchematic` may change the sheet size and add sheets, all in
    one undo step.
  - `crates/eak-harness/tests/golden` holds the drawings of six designs; CI job `schematic-renders`
    compares them and uploads PNG files to look at.
  - Not covered: moving a function by hand leaves its frame behind until the next layout; symbols keep the
    pin order of the library, so an IC whose supply pins are at the side is drawn that way.
- **Source requirement:** product owner feedback of 2026-12-26: generated schematics look messy.

## Thresholds from the review of the wearable design

A senior review of a sheet that scored 99.1 set these limits: text crossed by a wire is an error;
a drawing covers at most 85 % of its sheet; a lone decoupling capacitor stands within 30 mm of a pin
of its supply; a crystal within 40 mm of its pins; more than three ICs need titles.

* **Less than half covered** is a warning only when a call can cure it: the drawing sits at one side,
  or a smaller standard sheet would hold it. A centred drawing on A4 has nothing smaller to go to.
* **A row of capacitors on one supply wire** is right wherever it stands, and so is a bulk capacitor
  from 10 uF.
* The layout keeps to the same limits, so that its own result does not break them.
