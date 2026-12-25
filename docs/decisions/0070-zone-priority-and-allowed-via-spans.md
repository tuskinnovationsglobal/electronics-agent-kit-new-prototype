# ADR-0070: Overlapping zones are cut apart by a fixed priority; vias keep to the declared spans
- **Date:** 2026-12-25
- **Status:** Accepted
- **Context:** Two holes could reach the fabricator unreported.
  1. `copper::fill_zone` subtracted pads, tracks and vias of other nets, but not other zones. Two
     overlapping zones of different nets on one layer were both filled over the overlap, and
     neither the short detection nor DRC compared one fill with another.
  2. `Constraints.via_spans` (ADR-0055) bound only the autorouter. `AddVia` made any blind or
     buried span, the route tool asked for one on every switch to or from an inner layer, and no
     check compared a via with the declared spans.
- **Options considered (zones):**
  1. A `priority` field on `Zone`. Deferred: it changes the IR, two commands, the editor and every
     tool schema, and an unset field still needs a default rule.
  2. Cut each zone back from the fill of the higher-priority one. Rejected: every fill would then
     depend on the others, and callers that fill one zone would have to fill them all.
  3. **Chosen:** a fixed rule derived from the zones, cutting back from the outline.
- **Decision:**
  - **Priority** (`copper::zone_outranks`): of two zones of different nets on one layer, the one
    with the smaller outline area keeps its copper. Equal areas go to the lower net name, then the
    lower zone id. An island drawn inside a plane therefore splits the plane.
  - **Clearance** (`copper::zone_clearance`): the lower-priority fill stays away from the whole
    outline of the other zone by the largest of the DRC-002 rule for the two nets, both zones' own
    clearances and the zone / zone clearance-matrix cell, plus the raster halo of both fills.
  - **DRC-032** (error) measures the gap between the filled cells of different-net zones, which are
    the cells the Gerber writer emits. Fills that touch are also shorts in `Connectivity`.
  - **Via spans** (`Constraints::via_span_allowed`): a through via is always allowed; any other
    span only when `via_spans` declares it, in either direction. `AddVia` refuses other spans with
    a precondition error naming the allowed ones, and the route tool sends a through via unless the
    span is declared. **DRC-033** (error) reports existing vias of any other span.
  - DRC-032 feeds the `no_shorts` and `clearances` gates, DRC-033 the `stackup` gate.
  - `AddZone` refuses a negative clearance, as `EditZone` already did.
- **Consequences:**
  - No IR change and no schema bump. Fills of boards with overlapping zones change, and projects
    with undeclared blind or buried vias now fail DRC until the span is declared or the via replaced.
  - A script that adds a blind or buried via must send `SetViaSpans` first.
  - Limitations: the priority cannot be set per zone. A zone also yields to the outline of a
    higher-priority zone that has no fill. DRC-033 does not compare drill sizes with the declared
    span.
  - Update (2026-12-25): the KiCad export writes the same order as zone priorities (KiCad's higher
    number wins) and the layer pair of blind and buried vias. The harness tool `export_kicad` writes
    those files; before it, no tool or user interface reached the exporter.
- **Source requirement:** product-owner instruction of 2026-12-25 (board safety holes).
