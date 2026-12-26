# ADR-0124: Calls that do not wait for each other

Status: accepted, 2026-12-27. Extends ADR-0018 (the app's endpoint), ADR-0102 and ADR-0104 (the
project lock).

## Context

On a board of about 650 parts one `analyze_routing` ran for 15 minutes. In that time no call of any
agent was answered, `project_info` included. The same revision was checked three times in a row at
full cost, `design_stage` took over four minutes, and the call log showed only the time a call ran,
never the time it had waited.

What waited for what before this decision:

| Way in | Calls that shared one turn |
|---|---|
| The app's endpoint (every `eak` and `eak-mcp` call while the project is open in the app) | **All calls of all projects**, reads too: `harness_call` held the app's one engine mutex for the whole call. Commands of the window waited as well |
| `eak` without the app, category `read` | None: a snapshot from disk without the lock (ADR-0104) |
| `eak` without the app, everything else, checks and gates included | All calls of the project: the lock file, up to 5 s, then `project_locked` |
| One `eak-mcp` process | The calls of that one client, in the order sent |

Two more causes made each turn long:

- `analyze_routing` gave its dry run the time limit of AutoRoute: 0.4 s for every pad with a net.
- `design_stage` ran the DRC three times (for the reports, for the release gates and for the next
  step) and ERC, DFM and MECH two to five times.

## Decision

1. **Only edits take turns.** An engine publishes each committed state as an immutable snapshot
   (`Engine::reader`). Reads, checks, gates, renders, analysis and simulation run on the snapshot, in
   the app on the thread of their connection, without the app on the project file, never with the
   engine mutex or the lock. `tools::reads_only` is the one list. An edit commits while they run.
   The single writer and the lock are unchanged.
2. **A result belongs to the revision it was computed on.** The answer and the stored evidence name
   that revision; nothing is applied to a newer one. A snapshot refuses every commit.
3. **Time limits.** The long tools take `max_seconds` (default 120 to 300, at most 570). At the limit
   they return what was finished with `partial: true`, `complete: false`, `covered` and
   `not_covered`. `errors` is then `null`, a gate is not clear, and the CLI exits with 5: a stopped
   check is never a pass. The work stops at checkpoints in the long loops
   (`eak_core::budget`), so it may end somewhat after the limit.
4. **The dry run of `analyze_routing` has 60 s** unless the caller asks for more. AutoRoute keeps its
   own limit, because its result is kept.
5. **Checks are kept by the hash of their input** (`eak_validation::memo`): the project, the
   arguments, the check and the identity of the build. A second caller of a running check waits for
   that run. Results that took 250 ms or more are also kept on disk, at most 200 files
   and 64 MB for each project, in the person's local application data
   (`%LOCALAPPDATA%\EAK\cache\<project id>\`). They were first kept in the project folder; that one
   is often synchronised, and a sync client would upload them and hold them open. A `.eak-cache`
   left there is not used and not deleted; `project_info` and the call log name it. The answer says `cached`, `compute_ms` and `computed_at_ms`.
6. **Edits and exports do not read that folder.** Anybody can write a file there, and it must not
   release fabrication files. They use only results of their own process.
7. **Every answer and log line has the timing**: `queued_ms`, `exec_ms`, `queue_depth` and
   `blocked_by`. `ms` in the log stays the time of the work alone. The log also has the error message
   and a SHA-256 of the arguments, never the arguments themselves.
8. **Files held by another program for a moment** (a sync client, a virus scanner) are tried again
   for about 2.5 s. Writers of the same file use separate temporary files.
9. **Long tools can run as jobs.** The call blocks by default. With `wait_s` it returns a `job_id`
   when the time is over; `job_status` and `job_cancel` do the rest. The worker is one more client
   that makes the same call, so a job runs in the app or beside it and keeps every rule above. It is
   a thread of `eak mcp`, and a process of its own for a one-shot `eak`. Records are in
   `jobs/` of the same folder, at most 50, for a day. An edit (AutoRoute) can be a job but is not cancelled.
10. **One MCP client can ask again before a long read is answered.** Those answers may come out of
   order, matched by their id; edits stay in the order sent.

## Consequences

- Several checks can run at the same time and compete for processor time and memory.
- A read may answer for a revision that is no longer the newest. It says which.
- An MCP client that sends an edit while its check runs gets a check of the revision before or after
  the edit; the answer says which.
- A job that is a thread of `eak mcp` ends with it and is then reported as lost.
- A person's edit in the window that is waited for shows only as "the EAK app".
- `render_schematic`, `thermal_analysis`, `plan_fanout`, `plan_replication`, `analyze_length_matching` (default 120) and
  `design_validate` (300) take `max_seconds` too (added 2026-12-27). A `design_validate` whose checks were
  stopped evaluates no criterion and stores no result. A render
  that is stopped keeps the files it finished and names the others in `not_covered`; a file is written
  whole or not at all. A thermal analysis that is stopped gives no figures.
