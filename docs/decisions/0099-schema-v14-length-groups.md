# ADR-0099: Length groups, schema v14
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** Only the two members of a declared pair could be matched in length. A memory bus or
  another source-synchronous interface could not be declared, tuned or checked.
- **Decision:**
  - `constraints.length_groups`: name, nets, and optionally `max_skew_ps` (largest difference in
    delay, from the timing budget), `clock_net` (the delays are compared with this net's) and
    `tolerance` (largest difference in length). `SetLengthGroup` replaces the group of the same name,
    `DeleteLengthGroup` removes it. EAK gives no default: an SDRAM bus at 100 MHz with 23 mm of
    spread lost 0.16 ns of a margin of 1.1 ns, so serpentines there buy nothing.
  - **Delay** per net: `sqrt(er) x 3.336 ps/mm`, on outer layers with the effective permittivity
    `0.475 er + 0.67` (IPC-2141A), about 5.5 ps/mm on FR-4 and 6.9 inside. A via counts the depth
    between its layers, not its capacitance. Loads and the parts' own delays are not modelled.
  - **`AutoRoute`** lengthens the short nets of a group with a budget or a tolerance, only as far as
    that needs, once every net is routed and clear of all other copper, and names each net that
    stays short. Without either it lengthens nothing and says how far apart the nets are.
  - A data bus of four or more nets named like ULPI, RGMII, GMII, DDR, SDRAM, FMC or DQ that is in no
    group is named in an information finding of DRC-040 with its spread in picoseconds, and so are the
    pairs of one interface (HDMI, LVDS, MIPI, PCIe lanes). Names prove nothing, so nothing is declared
    for them.
  - **DRC-040** compares lengths and delays, measured as for pairs (ADR-0089). A miss is an error; a
    group with neither limit, or a net that is not routed end to end, makes it UNKNOWN.
- **Consequences:**
  - Schema v14. A v13 project loads unchanged; v13 builds refuse v14 files.
  - A net of a declared pair is not lengthened for its group. The note says so.
  - KiCad exports do not carry the groups, and the export says so.
- **Source requirement:** product-owner instruction of 2026-12-26 (high-speed boards from default
  tool arguments).
