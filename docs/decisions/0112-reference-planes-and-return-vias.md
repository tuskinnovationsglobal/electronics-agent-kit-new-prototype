# ADR-0112: Fast nets need an unbroken reference plane and a return path at layer changes
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** A pair could cross a split in its plane, or change layer with no ground via nearby, and
  no check said so. The impedance estimate assumes a solid plane, so it was wrong exactly there.
- **Decision:**
  - **Controlled nets** are the members of declared pairs and the nets of classes with a target
    impedance.
  - **DRC-039, plane:** from 1.8 mm away from its pads, each stretch of a controlled net on one layer
    has filled copper of one net on the layer above or below it. One good neighbour is enough. The
    filled copper is sampled every 0.2 mm, as fabricated. Antipads are no gap up to 2 mm in a row.
  - **DRC-039, layer change:** where the planes of the two sides differ, a via or through pad of the
    plane net joins them within `return_via_max_distance` (2 mm if not declared), or, for two plane
    nets, a capacitor between them has a pad within twice that distance.
  - Error for a net with a target impedance, warning for a pair without one, UNKNOWN while a
    controlled net has no track.
  - **`AutoRoute` and `StitchZones` place the missing return vias**, checked against every routing
    rule and off SMD pads. Where there is no room, or the planes carry two nets, they say so.
- **Consequences:**
  - No schema change. The distances are EAK defaults (engineering judgement), not standard values.
  - The router does not yet avoid plane gaps; the check reports them.
  - Planes poured after `AutoRoute` need `StitchZones` to get the return vias.
  - A fast net declared neither as a pair nor in a class with a target impedance is not checked.
- **Source requirement:** product-owner instruction of 2026-12-26 (high-speed boards from default
  tool arguments).
