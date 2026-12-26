# ADR-0111: Board checks that design audits found missing
- **Date:** 2026-12-26
- **Context:** Senior engineers audited stress-test boards that ERC, DRC and both gates had passed or
  nearly passed. Bulk capacitors stood 17 to 25 mm from their ground via, an SDRAM had no ground via at
  all, a row of 18 vias cut a 21 mm slot into the ground plane, a screw head lay over a switching node,
  regulator tabs had no thermal vias, and 250 V terminals had no word on the silkscreen. Connectivity
  and clearance are satisfied by all of that.
- **Decision:** six DRC rules and one DFM rule. All thresholds are EAK defaults from common practice and
  from the audits, not figures of a standard.

  | Rule | Checks | Levels |
  |---|---|---|
  | DRC-042 | Copper length from ground and supply pads of ICs and from capacitor pads to a via that reaches a pour of the net on another layer, where such a pour lies under the pad. A pour on the pad's own layer leads to a via but is not the plane. | ICs and capacitors up to 1 µF: warning above 1.5 mm, error above 2.5 mm. Larger capacitors: 3 mm, an error on a net above 2 A, where a 1210 or larger case also needs two vias a pad (warning). |
  | DRC-042 | A pour under a surface-mount pad that carries 2 A or more, on another layer, with no via within 3 mm of the pad: it takes no share of the current. | Warning |
  | DRC-043 | Webs under 0.3 mm between the clearance holes of foreign vias and plated pads, over more than 5 mm, on plane layers and on ground pours over half the board. | Warning with the number of webs. Error when the plane is in pieces of 10 mm² or more, or a via of the plane has no web of 0.2 mm left. |
  | DRC-044 | Copper of another net on the outer layers under the screw head and washer of a mounting hole or bolted lug. | Error |
  | DRC-045 | Four thermal vias in or within 0.5 mm of the exposed pad of a part above 1 W, or a declared heatsink. | Error. UNKNOWN for a regulator or transistor whose dissipation is not declared. |
  | DRC-046 | A hazard warning beside connectors above 60 V, and terminal text beside connectors that are wired by hand. | Warning |
  | DRC-047 | 90 % of a via pad on the pour it joins, unless a track or pad joins it too. | Warning, an error on a net declared above 0.5 A |
  | DFM-012 | A 1 mm test pad or a through-hole pin on every supply rail and every bus, reset and programming net. | Warning |

- **Slivers of a pour:** the fill drops copper narrower than the minimum track width, for connectivity and
  for the Gerber files alike, because a fab may etch it away. Widths count in raster cells of 0.1 mm. The
  necks that remain are measured by DRC-008 (ADR-0088), which now names the track that cuts the pour.
- **Hardware keep-out:** `eak_engineering::hardware` is the one source. The pours of other nets, the
  autorouter (holes without a net) and DRC-044 read it. It replaces the square around bare holes that
  only pours kept. Diameters: M2 4.5 mm, M2.5 5.5 mm, M3 7 mm, M4 9 mm, M5 11 mm, for a pan head with a
  plain washer. It applies to the outer layers, and the copper of the hole's own net may stay.
- **Data, without a schema change:** physical facts of a part are library ratings, which carry a source:
  `hardware_keepout_diameter` (mm) and `heatsink_thermal_resistance` (°C/W). Decisions of a project are
  project properties (`SetProjectProperty`): `check.pin_via_max_mm`, `check.bulk_capacitor_via_max_mm`,
  and `check.test_access_waived`, a list of nets that the DFM report repeats in its limitations.
- **Options considered:** new IR fields for these. Rejected for now: ratings and properties already
  have typed commands, and a rating names its source.
- **Consequences:**
  - Boards that passed can fail. That is the purpose; the findings name the pad, the distance and the
    command that repairs it.
  - A rule that lacks an input is UNKNOWN: no plane under the ground pads, a hole size without a
    default, an undeclared dissipation, an undeclared voltage at a connector.
  - `StitchZones` gives every surface-mount pad of a poured net a via of its own when none is joined to
    it within 1.5 mm, also when a pour on its layer or a longer track already joins it, and when the
    net has one plane only. The via lands in that net's pour on another layer and goes through no
    pour it would cut. Where none fits, DRC-042 reports the pad. A board that is poured after
    `AutoRoute` needs `StitchZones` for this.
  - Not covered: via inductance, slots made by tracks or cut-outs, junction temperature (ERC-025),
    hexagon spacers and spring washers, whether a text names the right terminal, whether a probe can
    reach a test pad. The autorouter can still lay foreign tracks under the screw of a netted hole;
    DRC-044 reports them.
- **Source requirement:** AGENTS.md ("unknown or unimplemented checks are never reported as passing");
  audits of the stress-test boards of 2026-12-26.
