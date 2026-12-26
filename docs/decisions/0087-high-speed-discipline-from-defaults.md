# ADR-0087: A target impedance is enough to route a pair to it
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
- **Consequences:**
  - No schema change. `RouteResult` gains `sized_pairs`.
  - After a stack-up change the stored width and gap may miss the target: DRC-026 then says so.
  - One size is used on all layers. A layer where it is out of band is not used for the pair.
  - The impedances are closed-form estimates (IPC-2141A, IPC-D-317A; typically ±10 %). The
    fabricator's controlled-impedance stack-up is authoritative.
- **Source requirement:** product-owner instruction of 2026-12-26 (high-speed boards from default
  tool arguments).
