# ADR-0081: Rule-based automatic placement
- **Date:** 2026-12-25
- **Context:** `AutoPlace` was one greedy pass that put each part near the parts it connects to. On a
  30 x 40 mm USB-C sensor node it left the receptacle about 2 mm inside the edge, turned the ESP32
  antenna towards the buttons, put the ESP32 decoupling capacitors beside the sensor and left the top
  quarter of the board empty. The tester placed everything by hand.
- **Options considered:**
  1. Tune the weights of the greedy pass. Rejected: it has no notion of a mating face, an antenna end
     or which IC a capacitor on a shared rail belongs to.
  2. Simulated annealing over all parts. Rejected: random, slow to converge on hard rules, and hard to
     explain part by part.
  3. **Chosen:** a constructive pass in layout order with the hard rules as constraints, then a bounded
     local search that keeps only improvements.
- **Decision:**
  - Roles come from the library category and identity first, the reference prefix second.
  - The mating face of a connector is opposite its off-centre row of contacts; the antenna end of a
    module is its pad-free end. USB, HDMI, RJ45 and jack connectors overhang so that the courtyard
    front is 1.5 mm outside the edge, never so far that a pad breaks the edge clearance. A library
    rating `board_edge_offset` (mm, footprint origin to board edge) replaces that estimate.
  - Bypass capacitors are given to ICs one each before any gets a second: bulk values (1 uF and up) to
    regulators first, small values to other ICs first, schematic distance between equals.
  - The antenna keep-out is the pad-free end plus 5 mm on each side. It narrows only when no edge has
    room, and `analyze_placement` still reports parts against the full 5 mm.
  - Costs are integers, parts are ordered by reference designator and nothing is random, so there is
    no seed parameter.
  - A surface-mount IC with 12 or more signals asks for a fan-out channel on every side: 1 mm plus
    the tracks of a quarter of its signals, at most 5 mm, and 0.7 mm to small parts so that a via fits
    between their pads. Cut-outs, track keep-outs and board edges count like neighbouring parts, and
    standing in a track keep-out (for such an IC also a via keep-out) is a last resort. These are
    costs, not hard rules: a crowded board still gets placed. Found on the routing benchmark
    (`keepout_cutout_2l`, `bga256_6l`), where parts packed around an IC closed its pins in.
  - A sensor (library category) keeps 10 mm from regulators and 5 mm from processors and radio
    modules, because their heat reads as ambient. A cost, like the fan-out channel.
  - Reference designators have no stored position. `silk::labels` derives it from the board: the first
    free slot above, below, left or right of the part, then turned, then at 0.8 mm height, clear of
    pads, other parts, other legend and the board edge. It follows every move and every routed via
    without a command. The Gerber legend, 2D and 3D views, renders and the KiCad export all use it.
    A designator without a slot is not printed, and DRC-038 names it. The legend is clipped to the
    board and off cut-outs.
  - The pin-1 dot stands beside pad 1 (or A1) as placed, after rotation and side flip. Where
    neighbours take that room it stands inside the courtyard, near pad 1; a dot under the body shows
    on the drawing and before assembly only. It is left out when the footprint has no single pin 1 or
    no place is free of other parts, pads and the board edge, and DRC-038 names an oriented part
    (IC, connector, diode, LED, crystal, polarised capacitor) without one, and one whose dot is
    inside the outline. The dots of two parts never share a place.
  - `AutoPlace` gains `only_unplaced` and `bottom_passives`, both false by default. No IR change.
  - Reasons and unmet rules are measured on the finished board by `placement_intel::analyze`, not
    reported by the placer: `rationale` per part, and the findings PLACE-CONNECTOR-FACING,
    PLACE-ANTENNA-EDGE, PLACE-ANTENNA-KEEPOUT and PLACE-DECAP-IC. The command result carries them as
    warnings; `analyze_placement` returns the typed form.
  - Power stages (2026-12-26): `power_path` reads the parts the load current runs through and the
    switching nodes from categories, pin names and values. The low-side switch and the rectifier
    follow the high-side switch, the inductor follows the switch pin, the bootstrap capacitor its two
    pins, the shunt the transistor it measures, and capacitors on a switched rail or an inductor
    output stand there instead of at the nearest IC. Supply and load connectors that share only
    ground pull apart, so that the current crosses the board. Mounting holes share one corner inset.
    New findings with measured distances: PLACE-POWER-LOOP, PLACE-SWITCH-NODE, PLACE-OUTPUT-CAP and
    PLACE-MOUNT-HOLE. The finished layout then moves as one piece
    towards the middle of the board, unless a part is locked. The limits (30 mm round a loop, 12 mm at a switching node; bypass capacitors
    2 mm, 6 mm from 4 uF, 15 mm from 33 uF) are EAK defaults, not values from a standard.
- **Consequences:**
  - Snap distances in `analyze_placement` are now pad to pad instead of part centre to pad.
  - The legend outline of an overhanging connector, and the reference text above a module on the top
    edge, are off the board: they are clipped there.
  - Not covered: tracks and zones in the antenna keep-out (add a keep-out region), thermal spacing,
    differential-pair escape, edges that are neither horizontal nor vertical, and connectors whose
    footprint gives no sign of the mating face.
- **Source requirement:** product spec, placement; AGENTS.md ("unknown or unimplemented checks are
  never reported as passing").
