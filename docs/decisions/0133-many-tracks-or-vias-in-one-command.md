# ADR-0133: Many tracks or vias in one command
- **Date:** 2026-12-27
- **Context:** An agent that lays a route it planned itself sends one `AddTrack` for each segment and one `AddVia`
  for each via, inside a `Batch`. A `Batch` takes 1000 steps, so a dense bus or a fan-out of a large part does not
  fit. Each step repeats its net, layer and width, and the limit was in the description of the tool only, not in its
  schema.
- **Options considered:**
  1. Raise the limit of `Batch`. Rejected: the calls stay as long, and every other command would get the higher limit.
  2. A list form of `AddTrack` itself. Rejected: one name with two shapes is what agents get wrong most.
  3. **Chosen:** two commands that take lists.
- **Decision:**
  - `AddTracks {tracks: [{net, layer, width?, points}]}`: each entry is a path; every pair of neighbouring points
    becomes one straight track. At most 2000 paths, 1000 points in a path and 5000 tracks in all. Arcs stay with
    `AddTrack`.
  - `AddVias {vias: [{position, net?, drill?, diameter?, from?, to?}], net?, drill?, diameter?, from?, to?}`: a value
    beside `vias` holds for each via that does not give its own; what neither gives comes from the net class. At most
    5000 vias.
  - Each entry is applied as the single command would be, so the two cannot differ: the same refusals, the same
    objects, the same warnings. One bad entry refuses all and is named (`tracks[3], points[0] to points[1]`). A
    warning that many entries share is given once, with the first entry and the number of others.
  - One revision, one undo step. The class is that of `AddTrack`. The author of the objects is the caller, as the
    journal records every object. The delta after an edit and `reject_if_new` of a `Batch` compare the board before
    and after, so they see this copper like any other.
  - The harness checks each entry's net name and position like a call of the single form.
  - The routing gate treats both as it treats `AddTrack` and `AddVia`: copper at coordinates the caller gives (ADR-0122).
  - `minItems` and `maxItems` of a tool schema are now enforced with the rest of it, and `Batch.commands` publishes
    its 1000. A refusal quotes at most 30 problems and gives their number.
- **Consequences:**
  - A planned route of thousands of tracks is one step of a `Batch`, beside its vias.
  - The commands are 123. No schema change: the project file holds the same tracks and vias.
- **Source requirement:** code audit of 2026-12-27.
