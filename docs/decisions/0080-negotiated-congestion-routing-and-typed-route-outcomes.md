# ADR-0080: Single nets are routed by negotiated congestion on exact grids; AutoRoute returns typed outcomes
- **Date:** 2026-12-25
- **Status:** Accepted
- **Context:** The autorouter left many connections of dense boards open, and never ripped anything
  up on them. Two causes:
  1. **Fine-pitch pads could not be left.** One 0.25 mm ownership grid was inflated by the largest
     clearance, half the widest track and half a grid step as a margin. With 0.3 mm pads on a
     0.5 mm pitch the inflated neighbours cover a pad's own centre, so the search had no legal
     start. A 0.25 mm track is legal there only within 0.025 mm of the pad's axis, which the grid
     does not hit.
  2. **Rip-up needed a path to find its victims.** It searched a grid with only the fixed copper
     and ripped up what lay on that path. When the fixed pads themselves closed the grid, there was
     no path, no victim and no rip-up.
  In addition, callers got failures as sentences only.
- **Options considered:**
  1. A finer grid with the same inflation. Rejected: the margin stays, and memory and time grow with
     the square of the resolution.
  2. A shape-based (gridless) router. Rejected for now: a new engine with new geometry risks.
  3. **Chosen:** exact grids per rule set, off-grid pad stubs, and negotiated congestion (PathFinder).
- **Decision:**
  - **Exact grids** (`router::negotiate`): nets with the same widths, vias and spacing share a
    profile. A cell is closed for a profile only if copper centred on it would break a rule, with
    the exact rule distance and no margin. The pitch is 0.05 to 0.25 mm, chosen by board size and
    layer count, or given by the caller. A pad is entered by a short straight stub from its centre
    to an open grid point, each stub checked with exact geometry.
  - **Negotiation:** in early passes nets may cross at a price. The price rises from pass to pass and
    contested places keep a history cost; only nets in conflict are ripped up and routed again. What
    still conflicts at the end is routed with the other routes as hard obstacles, and each net is
    then routed again alone to remove detours.
  - **Layers:** signal layers have a preferred direction as a small extra cost (alternating unless
    given). Plane layers are never routed on; a pad of a plane's or pour's net is joined to it by a
    via. Blind and buried vias are used only for spans in `Constraints::via_spans`.
  - **Order of work:** declared pairs coupled (ADR-0056) first, then the negotiation, then
    push-and-shove of pre-existing tracks for what is left.
  - **Proof:** every segment and via passes the exact check of the DRC rules before it is returned,
    and the open connections reported are those `copper::analyse` finds on the resulting board.
  - **Limits are counted, not timed:** `effort` is a number of grid steps, so a result does not
    depend on the machine. Ties are broken by geometry and net name, never by object id.
  - **Contract:** `AutoRoute` takes the optional fields `grid`, `max_passes`, `effort`, `layers` and
    `directions`; `{"type":"AutoRoute","nets":null}` stays valid. `CommandResponse` gains the
    optional field `route` (`RouteReport`): totals, and per net the length, vias and each open
    connection with a reason (`no_path`, `blocked_by_routes`, `pad_not_escapable`,
    `layer_not_allowed`, `budget_exhausted`, `pour_split`), the nets in the way and the place.
    A refused `AutoRoute` (nothing could be routed) names every connection in its error instead.
- **Consequences:**
  - No IR change and no schema bump. The warning texts of `AutoRoute` keep their form.
  - Routes of all boards change. A pair found by name only is routed as two independent nets.
  - Connections of a net with a pour are now joined by vias to the pour where that is cheapest.
  - Limitations: a track cannot neck down inside a fine-pitch field, so a net whose width does not
    fit between pads fails with `pad_not_escapable`. No via-in-pad is planned as such, no length
    matching of net groups, no layer assignment by impedance for single nets. The router remains a
    heuristic: an open connection is not proof that no route exists.
- **Source requirement:** product-owner instruction of 2026-12-25 (routing completion).
- **Addition of 2026-12-26, after the stress test of release candidate 10:**
  - **No via on an SMD pad** unless the project declares filled and capped vias
    (`SetManufacturing`, `vias_filled_capped`, schema v13). DRC-036 is an error then too, not a warning. The runs that allowed them as a last resort are gone; a note names the option when
    connections stay open. The balls of a grid without room for a via between them are exempt.
  - **When connections stay open, their nets are routed first** and the others around them, up to two
    more runs with a quarter of the effort each, unless the first used its effort up. The run with the fewest open connections is kept.
    The same is done when a coupled pair was given up because it left other nets open: those go first,
    and the run with fewer pairs given up is kept if it leaves no more connections open.
  - **`max_seconds`** (default 120, or 0.4 for each pad with a net if that is more): the search then stops, routes what is left once around the rest
    and returns, with the open connections named. A board that needs less time routes the same on every
    machine; a slower one may not. The `eak` CLI prints a line for each pass to stderr.
  - **Pushing tracks aside** takes one pass over the copper for each connection. Before, it asked
    every copper item at every cell under the tracks in the way, inflated by half the widest track of
    the board: with 20 A declared that ran for more than ten minutes, outside every limit.
  - **Nets with a plane** get a via of its own at every surface-mount pad, within 1.5 mm where there
    is room: the router leaves their pours on signal layers out of account while it routes, and
    prefers the via to a track that ends at the next pad. Balls of one grid
    may share a via: one for each ball closes the channels of a large grid.
  - **`pour_needed`:** a net whose declared current needs more copper than a track from its pad can
    have is reported with the `AddZone` arguments and the number of vias. The router lays no pours.
- **Addition of 2026-12-26, declared pairs after the test of release candidate 9:**
  - **Short hops of a pair net are not coupled**: a connection between two pads of one part,
    or under 2 mm, of a net that also goes farther. The two D+ pads of a USB-C receptacle are one. The coupled part may
    end on any pad such hops join, and the cheapest choice of end pads is kept.
  - **A pair is completed and length matched before other nets are routed**, and they route around
    it. It is given up only where it costs a connection.
  - **`RouteReport.pairs`** lists every declared pair with its coupled fraction, skew, layers and
    impedance estimate, also a pair the run had nothing to route for. `unmet` names the limits it
    misses (`skew`, `impedance`, `coupling`), measured as DRC-024, DRC-026 and DRC-037 do, and
    `not_evaluated` those that could not be judged. `fully_routed` is what the copper of the
    finished board connects. The fields are additive.
- **Addition of 2026-12-25, after the engineer test of release candidate 8:**
  - **No via on an SMD pad**, of its own net either. If connections stay open that way, the
    board is routed again with such vias allowed, first for the nets left open, then for all nets,
    and a run that leaves fewer connections open is kept: the strict rule alone lost connections on
    two benchmark boards. A board that cannot be completed therefore takes up to three runs.
    Two kinds of pad are left out: balls of a ball grid, where a via on the ball stays possible at
    a high price, and exposed pads and tabs, which need thermal vias. **DRC-036** (warning) reports
    every other via on an SMD pad, balls included, whoever placed it. There is no setting per net
    class or fabricator yet; the rule can be re-graded or switched off in the project (ADR-0046).
  - **The gap of a declared pair replaces the net-class clearance between its members.** Before, a
    pair with a gap below that clearance was refused and routed as two nets. The board minimum,
    voltage, net-pair and matrix rules still apply between them.
  - **DRC-037** (warning) reports a declared pair with less than 60 % of its length coupled, by the
    measure of `coupled_fraction`.
  - **A net that new routes cut apart is reported as failed**, also when it was whole before the run.
    Only nets with an open connection before the run were looked at.
- **Addition of 2026-12-25, quick grid:** a board small enough for the 0.05 mm pitch is first routed
  at 0.1 mm. If that leaves something open, the board is also routed at 0.05 mm, and the result with
  fewer open connections is used. A pitch given by the caller is used as it is.
- **Addition of 2026-12-25, declared pairs out of ball grids and fine-pitch rows:** a declared pair
  was coupled only if both members could leave their pads side by side on one layer.
  - If they cannot, `router::negotiate::pair` first searches a common part, as wide as both members
    and their gap, on the layers in the pair's impedance band. Each member then escapes alone from
    its pads to that part, with vias where needed. All of it passes the same exact check.
  - DRC-024 measures length skew over the whole net. The shorter member, coupled or not, gets
    serpentine bumps where there is room.
  - A pair is never kept at the price of a connection. If connections stay open, the board is also
    routed with these pairs as single nets, and the more complete result is kept. The pairs then try
    once more in the room that is left.
  - `PairReport` gains `coupled_fraction` and `not_coupled` (`no_layer_in_band`, `no_corridor`,
    `no_escape`, `costs_connections`). Both have defaults, so older reports still load.
