# ADR-0087: A target impedance is enough to route to it
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** An agent that declares only "USB, 90 ohm" and runs `AutoRoute` got two single nets,
  and DRC raised nothing. Two causes:
  1. The router kept the net-class width and searched only the gap. On the common 4-layer stack-ups
     no gap gives 90 or 100 ohm with a 0.15 mm track, so the pair counted as not derivable.
  2. DRC reported a missing tolerance or skew limit as UNKNOWN, and UNKNOWN stops nobody.
- **Decision:**
  - **Width and gap are worked out together** (`impedance::pair_for`, `pair_rules::complete`) on the
    first signal layer that can have the target: gap from the smallest the rules and 0.1 mm allow up
    to 0.5 mm and twice the width, and of these the size nearest to the class width, with a price on
    a wider gap. A width or gap the project declares is kept, and only the other one is worked out.
  - **`AutoRoute` stores what it worked out** in the pair's declaration, in the same undo step as the
    tracks. Clearances, DRC and the exports then agree with the copper. Figures the project declares
    are never changed. Nothing is stored where the impedance has no model (no reference plane).
  - **Defaults for a pair with a target impedance:** tolerance ±10 %, skew limit 0.25 mm. They are
    EAK's, not those of an interface standard. A pair without a target keeps UNKNOWN.
  - **A declared width and gap that meet the target on no layer are a DRC-026 error**, before any
    track is laid. The fix names a size that meets it. The router does not overrule the declaration.
  - A pair with no gap and no derivable one runs coupled at its net-class clearance, not as two nets.
    Its impedance stays UNKNOWN.
  - **A net class with a target impedance gives its nets the width the stack-up asks for**, per layer
    group (outer, inner), in place of the class width. DRC-031 judges it.
  - **Neck-down:** a track whose width has no way out of an outer pad leaves it narrower, straight
    along an axis, until the full width fits. The neck is at least the board minimum and,
    without an impedance target, half the class width. The current declared for the whole net does
    not widen it: a small pad is a branch, and DRC-008 judges the copper.
  - **Fan-out:** within 1.8 mm of a pad of its net a track may be narrower than its class (DRC-001),
    and neither DRC-026 nor DRC-031 judges its impedance. A track without an estimate elsewhere
    makes DRC-031 UNKNOWN, also beside tracks that have one.
- **Consequences:**
  - No schema change. `RouteResult` gains `sized_pairs`.
  - After a stack-up change the stored width and gap may miss the target: DRC-026 then says so.
  - The gap is the same on all layers. Where the stored width is out of band on a layer, a pair whose
    members leave their pads alone uses the width that meets the target there at that gap. A class
    with a target impedance has a width for each layer.
  - A declared pair with no figure at all and a name such as USB, HDMI or PCIe gets the usual
    impedance of that name (90 or 100 ohm), and a note says so.
  - The impedances are closed-form estimates (IPC-2141A, IPC-D-317A; typically ±10 %). The
    fabricator's controlled-impedance stack-up is authoritative.
- **Source requirement:** product-owner instruction of 2026-12-26 (high-speed boards from default
  tool arguments).
