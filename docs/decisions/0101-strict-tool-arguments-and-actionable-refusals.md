# ADR-0101: Strict tool arguments and refusals that say what to send
- **Date:** 2026-12-26
- **Status:** Accepted. Extends the tool envelope of ADR-0018 and ADR-0083.
- **Context:** Every tool publishes a schema with `additionalProperties: false`, but nothing checked
  a call against it. Serde ignores a field it does not know, so `PlaceSymbol` with `valu` placed a
  part without its value, `search_parts` with `q` returned the whole library, and a 50 x 40 nm board
  outline was accepted. Errors named Rust types ("expected i64") and not what to send. Tracks were
  accepted 0.9 m off the board on nets that do not exist.

## Options
1. Accept what can be guessed. A wrong guess changes the design without anyone noticing.
2. Better error texts per command. The mistakes are the same for every tool.
3. One check of every call against the published schema and the project, before the tool runs.
   Chosen.

## Decision
- `eak_intelligence::tools::arguments` checks a call against the tool's own schema: unknown and
  missing fields, types, lists of values, ranges, and lengths that cannot be nanometres. Batch steps,
  plan steps and circuit blocks are checked like a direct call. `decode_command` uses it, so the
  app's agent has the same rules as the CLI and MCP.
- `eak_harness::intake` runs it for every tool, then checks the revision, and that symbols,
  footprints, sheets, pins, parts and nets exist and new copper is on the board.
- **Refusals.** `error.details.next` always names the call to make next. `details.problems` lists each
  field and what is wrong. `details.try` holds the corrected call (`tool`, `arguments`) when there is
  one sensible reading. EAK never sends it itself. `missing_expected_revision` and `stale_revision`
  carry the current revision; a stale call is offered again only when nobody else changed the project
  and the same command has not run since.
- **Filled in:** a designator, sheet name or pin name that belongs to exactly one object may stand
  where its id or number belongs, and a net name may differ in case. The result lists each under
  `resolved`. Null for an optional field counts as omitted.
- **One rectangle, three forms** (added 2026-12-27). `render_board` drew `[x0, y0, x1, y1]`, `run_check` took
  `{min, max}` and a routing run `{rect: {min, max}}`. `render_board`, `run_check`, `AutoRoute` and `StitchZones` (also in
  a batch or a plan) and `analyze_unrouted` now take all three. Only the last three take `outline` and `layers`.
- **Long answers.** `affected` and `created` list 20 ids when there are more than 40, with the count
  in `affected_total` and `created_total`.

## Consequences
- A client that sent extra fields is now refused. That is the point: the field never did anything.
- `SetNetCurrent` and `SetNetVoltage` need a net that exists, or one that the same batch draws.
- The unit check is a plausibility check. It cannot see a wrong length that is a possible length.

## Source requirement
Execution Instructions §7.2 (typed tools); Spec §6.1.
