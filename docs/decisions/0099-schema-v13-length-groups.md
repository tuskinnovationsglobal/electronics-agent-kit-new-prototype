# ADR-0099: Length groups, schema v13
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** Only the two members of a declared pair could be matched in length. A memory bus or
  another source-synchronous interface could not be declared, tuned or checked.
- **Decision:**
  - `constraints.length_groups`: name, nets, tolerance (largest difference between the longest and
    the shortest net). `SetLengthGroup` replaces the group of the same name, `DeleteLengthGroup`
    removes it. EAK gives no default tolerance: it comes from the interface or the part's layout
    guide.
  - **`AutoRoute`** lengthens the short nets of a group with serpentines once every net is routed,
    clear of all other copper, and names each net that stays short.
  - A data bus of four or more nets named like ULPI, RGMII, GMII, DDR, SDRAM, FMC or DQ that is in no
    group gets a DRC-040 warning asking for one. Names prove nothing, so nothing is declared for it.
  - **DRC-040** compares the lengths, measured as for pairs (ADR-0089). A miss is an error; a net
    that is not routed end to end makes it UNKNOWN.
- **Consequences:**
  - Schema v13. A v12 project loads unchanged; v12 builds refuse v13 files.
  - Lengths, not delays: vias and the different speeds of outer and inner layers count nothing.
  - A net of a declared pair is not lengthened for its group. The note says so.
  - KiCad exports do not carry the groups, and the export says so.
- **Source requirement:** product-owner instruction of 2026-12-26 (high-speed boards from default
  tool arguments).
