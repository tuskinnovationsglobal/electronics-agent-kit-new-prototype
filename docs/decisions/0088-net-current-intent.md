# ADR-0088: Net currents from the design, and copper checked as a flow
- **Date:** 2026-12-26
- **Context:** A 12 V to 5 V converter and a 24 V, 20 A half bridge, built with default arguments, were
  routed with 0.25 mm tracks and passed DRC without an error. DRC-008 and DRC-027 looked only at
  declared currents, and nobody had declared one. With a declared current they asked every track of the net
  to carry all of it, also the branch to a divider, and gave parallel tracks and vias no credit.
- **Options considered:**
  1. Refuse to route without declared currents. Rejected: most nets carry milliamps and nobody knows a
     figure for them.
  2. Default currents. Rejected: an invented figure would pass or fail boards for no reason.
  3. **Chosen:** read what the design already says, name the source, and keep the net unknown when
     nothing says anything.
- **Decision:**
  - `eak_engineering::current::net_currents`. Order: declared (`SetNetCurrent`), requirement rail
    (`current_continuous`), fuse rating, connector value (`24V 20A`), then the output rating of a
    converter where nothing else is known. A stated current also holds for the nets in series
    through transistors, inductors, shunts, fuses and diodes, up to the rating of the part between.
  - `weak_copper`. Per net, the parts of the power path are the ends. The largest flow between them
    through tracks and vias, each limited to its IPC-2221 capacity, must reach the net current (or
    the rating of the converter at that end). What holds the flow back is reported: DRC-008 for tracks,
    DRC-027 for vias. Pads do not limit the flow; a pour does at its necks, measured on the fill. A net with fewer than two power parts is
    checked track by track against its declared current, as before.
  - Ground without a declared current carries back what the supply nets bring to each connector,
    converter and switch (`add_returns`), and is checked in the same way.
  - An error for declared, requirement, fuse and connector currents. A warning for a converter rating.
  - A pour neck that would rise more than 40 °C as a long track is an error, else a warning.
  - ERC-033 asks for the current of every power net that has none declared. It is an error on a
    relay contact without a declared voltage or current.
  - `AutoRoute` without a net filter first pours each net with a known current that needs more than
    1 mm of outer copper (`power_pour::plan`). Pads carrying 2 A or more join their pour solidly.
  - `StitchZones` puts vias in exposed pads and beside power pads. It refuses a via that would cut the
    pour of another net, and any via through a pour that carries 2 A or more.
  - The necks of a thermal relief (DRC-014) are judged by conduction to both ends, not by IPC-2221,
    which describes a long track.
  - DRC-030 counts heat (declared losses, linear regulators, shunts), not the power the rails deliver.
    It is UNKNOWN when the delivered power could exceed the budget and losses are not declared.
  - ERC-022 to ERC-024 read every limit the library holds. A rating under a name no check reads is
    reported.
  - The antenna area of a radio module keeps out tracks, vias and pours (DRC-021), and `AutoRoute`
    routes with those areas as keep-outs.
  - A net without a declared current keeps DRC-008, DRC-014 and DRC-027 UNKNOWN, also when an assumed
    current was checked.
- **Consequences:**
  - A branch narrower than the net current is no longer an error. Its own current is unknown, and the
    report's limitations say so.
  - The input current of a converter is lower than the peak current in its switch. A current stated only
    for the input is a lower bound for the switching node.
  - Not covered: ripple current, transient current, a current limit in a branch, heat of neighbouring conductors,
    IPC-2152. The formula and its constants are not verified against the standard text.
- **Source requirement:** AGENTS.md ("unknown or unimplemented checks are never reported as passing");
  owner feedback of 2026-12-26 on high-current boards.
