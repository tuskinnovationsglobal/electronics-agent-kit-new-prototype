# ADR-0126: What a routing run may touch, and how long it takes

Status: accepted (2026-12-27). Extends ADR-0080.

## Context

`AutoRoute` worked on the whole board or on named nets. It could not be kept to one area, moved tracks
that were already there without being asked, and said why a connection was open only after a run that
the routing gate allowed. A run given 20 s took twice that: the pair router and the last try of each net
did not look at the clock, and nothing was set aside for the analysis that follows the search. A run
whose process was killed kept nothing, because the project is written once, when the command ends.

## Decision

- **`region`**: a rectangle or polygon, with an optional set of layers. A pad belongs to the region when
  its centre is inside. Only connections between such pads are routed. Of a net that crosses the
  boundary the part inside is joined, and the net is listed in `crossing_region`; what is open outside is
  not a failure of the run. New tracks and vias lie wholly inside. A through via still passes every layer.
  Power pours are planned only for a run without `nets` and without `region`.
- **`keep_existing`** (default true): copper that is there never moves. Before, less important tracks
  could be pushed aside as a last resort; that now needs `keep_existing: false`.
- **`allow_partial`** (default true, as before): false refuses the command and writes nothing unless every
  connection asked for is routed.
- **`dry_run`**: the same run and the same `route` report, with nothing written, no new revision and
  nothing to undo. Its class is `ReadOnly`, it needs no open gate and no lock, and it is refused inside a
  `Batch`.
- **`analyze_unrouted`** (read tool): each open net tried alone against the copper on the board. Nets it had
  no time for are listed as not evaluated, never as blocked.
- **Tracks in the way have names.** An open connection that only existing tracks or vias close is
  `blocked_by_routes` with their nets. Before, it was `no_path` through "fixed copper".
- **`max_seconds` covers the whole run.** The time the analysis afterwards needs is estimated from the first
  analysis and kept back: one for what is open, one for the proof of connectivity, one if pairs are
  declared, one if there are pours, and half as much again for the new copper. (Six were kept back at
  first, so a run of 20 s ended after 12.) `route.timing` has `limit_ms`, `search_ms`, `reserved_ms` and
  `closing_ms`. The `delta` of the edit is worked out after the run and has its own limit (ADR-0123). New negotiation ends at five sixths of the rest, and every search stops at its end.
  Declared pairs may use two fifths of it. A run gets one second of searching at least.
- **A killed run keeps its finished nets.** While `AutoRoute` runs, the engine writes the nets that are
  complete and conflict with nothing to `route-checkpoint.json`, at most every two seconds, and deletes the
  file when the command ends. If it is still there and the parts, layers and rules are the same, the next
  `AutoRoute` takes over each saved net that passes the exact check and names them in `resumed`. The project
  file is still written only by a command that ended.

`router::with_hooks` hands a run its stop flag, its seed and a place to save. A job runner sets the stop flag
to end a run early with what it has.

`StitchZones` takes `region` and `dry_run` with the same shapes and meaning. It looks only at pads whose centre
is inside and at pour islands that reach inside; new vias and tracks lie wholly inside, tracks on the layers of
the region. What stays open outside is not reported. A dry run says how many vias and tracks it would place and
where the first vias are.

## Alternatives

1. Commit after every pass. Rejected: one command would make many revisions and undo steps, and a pass can
   take a net out again.
2. Write the saved nets when a project is opened. Rejected: opening would change the design.
3. Cut a crossing net at the boundary and end it there. Rejected: a loose end is not a connection, and the
   place for it depends on what is routed outside later.

## Consequences

- No change to the IR. `AutoRoute` files and journals without the new fields read as before, but a replay
  no longer pushes tracks aside.
- `analyze_routing` runs its preview for 60 s at most, or half of its `max_seconds`.
- A result that used its time up depends on the machine, as before.

## Fan-out of a ball grid

The router places vias under a ball grid one net at a time and says afterwards which balls it could not
reach. What stands under the grid is decided earlier, at placement. So there is a plan of its own:

- **`plan_fanout`** (read tool) gives every connected ball a ring, a way out (its own layer, a via beside it,
  or a via in it when `vias_filled_capped` is declared), the exact position of the via and an estimated layer.
  Positions are checked with the exact rules of `route_rules`, so parts on the other side and existing copper
  count. The middle between four balls comes first, then the nearest legal place up to a quarter of the
  pitch beside it. Which ball takes which gap is a matching, so one ball does not shut out another needlessly.
- Every ball that cannot escape is listed with what stands in the way.
- When two-pad parts under the grid block balls, they are tried on every second row or column of balls. The
  plan is made again with them there, and the placement is offered only if fewer balls stay blocked.
- **`ApplyFanout`** (command) lays the plan as `AddTrack` and `AddVia` steps in one edit.
- The layer of a ball is an estimate from the tracks that fit between vias, and the plan says so.

## One pair, one net

A person routes the critical pairs first and by intent. `AutoRoute` offered no way to say where, and length
matching ran only as a by-product of a run. Both use the router's own pair and serpentine code:

- **`RouteDiffPair`** (command) routes one declared pair coupled or refuses with the reason; it never falls back
  to two single nets. `layer` holds the coupled part to one layer, `via_points` say where it changes to that
  layer and back. `match_to` gives it the length of a routed net or pair with bumps in the common centreline,
  so both members grow alike. It is a routing run, so the routing gate holds it.
- **`TuneLength`** (command) adds bumps to the tracks of a routed net or a length group, up to a target and
  within a tolerance, both measured from driver to receiver as DRC-040 does. A net that stays outside is
  reported with how far off it is and how much would fit. Nothing is shortened, and one member of a pair is
  never lengthened alone.
- **`analyze_length_matching`** (read tool) works from pin positions before routing: which pairs arrive with their
  members swapped (also the placement finding `PLACE-PAIR-SWAPPED`), and whether a length group is likely to
  fit. The area its bumps need is compared with the free room round its pins; the limits (35 % and 70 %) are
  EAK defaults and the answer is an estimate, never a passed check.
