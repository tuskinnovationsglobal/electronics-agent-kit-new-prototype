# ADR-0100: Protected copper

- **Status:** accepted, 2026-12-26
- **Context:** On two stress-test boards AutoRoute laid signal tracks across pours that carry a load (a
  24 V bus at 30 A, the switch node of a converter). A pour is refilled around new tracks, so no
  spacing rule was broken; the bus was cut and nothing reported it. On a third a slow net ran under
  the coupling capacitors of two USB 3 pairs.
- **Decision:**
  - **Protected pours:** on signal layers, the pours of nets with a known current (ADR-0088) of 1 A or more, and
    of any other net but ground over at most a quarter of the board. Tracks of other nets keep out.
    They may leave a pad inside such a pour for 1 mm, to a via for instance; vias may stand in it.
  - **Gaps under series parts** with two pads, of a declared pair or a net with a target impedance, are
    closed to all other nets on the layer of the pads.
  - A connection with no other way stays failed and names the pour. A pour cut all the same is noted
    first, and AutoRoute does not mend it with a thin track.
  - **DRC-041** reports a protected pour that tracks and vias of other nets leave in more pieces of
    2 mm² or more than the pads do (error), and a track under a series part of a controlled net (warning).
- **Consequences:** the 1 A, 1 mm, 2 mm² and quarter-board figures are EAK defaults, not standard values.
  A pour that is only narrowed is not reported by this rule. Ground pours are not protected: DRC-039
  judges them where a controlled net needs them.
- **Source requirement:** product-owner instruction of 2026-12-25 (high-speed and high-current boards).
