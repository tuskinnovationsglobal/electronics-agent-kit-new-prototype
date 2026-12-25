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
