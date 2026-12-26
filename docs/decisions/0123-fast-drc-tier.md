# ADR-0123: A fast DRC tier, partial runs, and a delta after every edit
- **Date:** 2026-12-27
- **Status:** Accepted
- **Context:** On a large board every edit answered `delta: not_computed`, and a whole DRC took over a
  minute. Agents routed without feedback and shorts stayed in. The time grew with parts parked beside
  the board and with the number of zones: pairs were found by a sweep along x, which a column of parked
  parts defeats, and every zone was filled again, cell by cell, for every check.
- **Decision:**
  - **Rules that compare things that lie near each other ask a grid** (`eak-engineering::spatial`). It only
    narrows the choice; the rule applies its own test, so the findings do not change.
  - **A fill depends on its inputs only** (`fill::FillInputs`). A fill with equal inputs is reused, whatever
    else changed. The memory is bounded and compares the inputs, not a hash.
  - **The fast tier** is DRC-002, 003, 004, 005, 006, 009, 016, 018, 019, 032, 033, 034, 035, 036 and 043. The full DRC
    runs the same functions, so a finding has the same id in both.
  - **A partial run is not a DRC.** `run_check` for `drc` takes `tier`, `rules`, `nets`, `objects`, `region` and
    `since_revision`. Such a report is named `DRC-PARTIAL`, has the outcome `INCOMPLETE` when it found no
    error, carries `coverage`, and holds every rule that did not run, or ran for a part of the board only, as
    UNKNOWN. It is not stored as evidence. No gate looks for that name.
  - **`delta` is always there.** Above a size of 1,200 it is the fast tier for the objects that changed and
    what lies near them, in the state before and after. The size is the number of tracks and vias, plus 4 for
    each part and 20 for each zone. A change of the rules, the layers, the outline or a part in use means
    the whole board.
  - **One limit of 5 s covers all checks around an edit**: the state before, the state after and the
    comparison, on a board of any size. It is a budget (ADR-0124), so work stops in the middle of a rule, and
    a rule that was not finished gives no finding. A small board whose whole checks take more than half of
    the time gets the fast tier in the other half. When something was left out, `partial` is true,
    `summary` says INCOMPLETE and `coverage.rules_not_run_for_time` names it, ERC included.
  - **A rule about a group** (DRC-043, rows of vias that perforate a plane) looks at the groups near where the
    changed copper is or was: a row that lost a via is another row.
  - **`Batch` takes `reject_if_new`**, rules of the fast tier. When the batch would bring a new finding of one of
    them, it is refused whole. **It is off by default:** a batch may be one step of a rebuild that passes through a
    bad state, and existing callers would start to fail. The guide tells agents to send
    `["DRC-002","DRC-003"]` with every batch that draws copper.
  - **Parts beside the board** (`Project::unplaced()`, ADR-0132) are left out of the geometry rules
    and reported by one DRC-005 error that names them. Connectivity, netlist, current and requirement
    rules still see them, so their nets stay unrouted and the gates stay closed.
- **Options considered:**
  1. Keep the last report and patch it after every edit. Rejected: an error in the patching would stay
     and grow. Comparing two states near the change has nothing to go stale.
  2. Put the guard on by default for shorts. Rejected for the reasons above.
  3. Return the fast tier as a `DRC` report with the other rules missing. Rejected: a gate that looks for
     `DRC` could take it for a whole one.
  4. Count tracks and vias only, and limit only the start of further rules (the first version). Rejected: a
     placed and poured board with little routing got every check twice after every edit without a limit, and
     reading the board was not in the limit.
- **Consequences:** `Report` has the optional field `coverage` and `Outcome` the value `INCOMPLETE`; `Command::Batch` has the
  optional field `reject_if_new`; `CommandError` has `NewFindings`. The IR schema does not change.
