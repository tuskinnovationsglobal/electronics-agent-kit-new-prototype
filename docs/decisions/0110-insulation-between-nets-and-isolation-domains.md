# ADR-0110: Insulation between nets, and isolation domains as data
- **Date:** 2026-12-26
- **Status:** Accepted.
- **Context:** Boards built with EAK were audited. 250 V AC relay contacts 0.2 mm from logic ground passed
  every check. A 48 V converter could not pass DRC-029 at all: the rule compared the board's minimum
  clearance with the highest voltage on the board, named no object, and its fix text raised the
  minimum for every net. Ground pours ran under the primary side of a PoE supply, and renaming the
  primary ground to `GND` improved the ERC result.
- **Options considered:**
  1. Raise net-class clearances by hand. Rejected: it is what the audited boards forgot.
  2. A separate rule for mains nets. Rejected: DRC-002, DRC-029, the routers and the zone fill would
     answer one question in different ways.
  3. **Chosen:** one engine for the spacing of two nets, and isolation domains in the IR.
- **Decision:**
  - `eak_engineering::insulation` answers for every caller (DRC-002, DRC-029, routers, zone fill,
    stitching, KiCad rules). It uses the voltage between the two nets.
    - Functional insulation: IPC-2221B Table 6-1, with the column chosen by layer, coating and altitude;
      pads of one ordinary part use the termination columns A6 or A7. An IEC basis adds the
      printed-wiring creepage of IEC 60664-1 Table F.4 on outer layers.
    - Basic and reinforced: IEC 60664-1 clearance (Tables F.1, F.2, A.2) and creepage (Table F.4,
      doubled for reinforced), on every layer. Coating does not reduce them.
    - A net over 120 V with no declared barrier gets basic insulation from every other net, also from
      one without a declared voltage. The report says that this is assumed.
  - Schema v13: `constraints.isolation_domains` `{name, nets, working_v_rms, ovc, ground?}` and
    `constraints.isolation_barriers` `{a, b, insulation, test_v_rms?}`. Commands `SetIsolationDomain`
    and `SetIsolationBarrier`. A net can be in one domain only, so an edit that joins two is refused.
  - `eak_engineering::isolation` reads the schematic. A domain spreads from its named nets through
    ordinary parts and stops at relays, optocouplers, isolators, transformers and connectors.
  - A signal net without a declared voltage is bounded by the supplies of the parts on it. A check may
    pass with that bound; a shortfall that rests on it is UNKNOWN and names `SetNetVoltage`.
  - DRC-029 measures pads, tracks, vias and zone fills and reports the closest two objects of each pair of
    nets and layer. The `clearances` gate reads it.
  - A zone fill keeps the whole DRC-002 rule (net classes, net-pair rules, matrix cells, voltage and
    insulation) to pads, tracks and vias as well as its own clearance, and DRC-002 measures the filled
    copper. Before, it kept only its own clearance and DRC said nothing.
  - Across a barrier with a test voltage, an isolating part needs an `isolation_voltage` rating: a lower
    one is an error, none is UNKNOWN. An ordinary capacitor across a declared safety barrier is an error.
  - ERC-012: the declared ground of a domain is a ground; one net on both sides of an isolating part is
    an error. ERC-005: labels of two domains on one net are an error; two grounds of one
    circuit (`AGND` and `GND`) stay a warning.
- **Consequences:**
  - A board with isolating parts and no domains keeps DRC-029 UNKNOWN, which blocks a release.
  - An opto-isolated input that deliberately shares its ground is an ERC-012 error; the rule's severity can
    be lowered with `SetRuleConfig`.
  - Not evaluated: slots and cut-outs (creepage is the straight distance, so a slot never helps), paths
    round the board edge or between sides, solid insulation, part bodies, bonded inner layers,
    recurring peak voltages, copper without a net. Creepage for pollution degrees 3 and 4 is UNKNOWN.
  - A net has one voltage. Two nets that swing against each other but are declared alike count as 0 V
    apart; minimum and maximum voltages per net are still to be added. The smallest distance across a
    barrier is reported only where it is too small.
  - No table is verified against the standard text. The IEC clearance tables and the printed-wiring
    column are from general knowledge; every cell is PROVISIONAL (ADR-0090).
  - The KiCad export writes the distances pair by pair and lists the domains as a loss.
- **Source requirement:** AGENTS.md ("unknown or unimplemented checks are never reported as passing"); board
  audits of 2026-12-26.
