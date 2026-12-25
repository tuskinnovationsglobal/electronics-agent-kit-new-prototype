# ADR-0067: MECH-005, part bodies within the board outline and clear of cut-outs
- **Date:** 2026-11-27
- **Status:** Accepted (roadmap M8.6 increment; task eak-eng-rules). Adds a rule ID to
  `eak_core::RULE_FAMILIES` (MECH 4 → 5); no schema change.
- **Context:** DRC-005 keeps copper inside the board and out of cut-outs. Nothing checked part
  bodies: a part placed off the board, overhanging an edge or sitting over a cut-out passed every
  mechanical check.

## Decision
- **MECH-005 "Part body within the board outline"** checks each part's parametric body (the box
  MECH-002 uses) against the flattened board outline and every cut-out:
  - a body wholly outside the outline is an **error**;
  - a body with a corner outside the outline is a **warning** (edge connectors overhang on
    purpose). The fix asks the user to move the part or confirm the overhang;
  - a body overlapping a cut-out is a **warning** (parts can sit over or through a slot on
    purpose).
- It is **UNKNOWN** when parts with bodies exist but there is no board outline, and when any part
  has no body data (as MECH-001..003). It is never a pass in either case.
- The required `mechanical_fit` gate now includes MECH-005. An error fails it; UNKNOWN leaves it
  UNKNOWN. Warnings do not block, as for every other rule.

## Consequences and limitations
- The test samples the body's four corners (plus the centre, and outline vertices inside the
  box). A concave outline notch narrower than a body and entirely between its corners is missed.
- Only the parametric box is checked. STEP solids, enclosure walls and connector mating faces
  are not.
