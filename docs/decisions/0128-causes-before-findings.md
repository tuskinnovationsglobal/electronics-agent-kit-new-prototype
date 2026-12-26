# ADR-0128: A check report starts with causes and says where findings come from
- **Date:** 2026-12-27
- **Status:** Accepted
- **Context:** On a large board one mistake gives many findings: a frame stored as a filled body
  overlaps every part inside it, one careless route shorts a dozen vias, a missing current is
  repeated for hundreds of nets. A flat list hides this, is too long for an agent, and does not say
  whose edit brought a finding when several agents work on one board. Some fix texts were empty or
  named the wrong object.
- **Decision:**
  - **Causes.** `Report.causes` comes before `findings`. A cause has a stable id (`C-` and 8 hex
    digits), a title, counts, the gates it blocks, a kind of fix, a fix and, where one call settles
    it, that call. Each finding names its cause in `cause`; the causes add up to the report.
  - **Grouping by structure**, first match wins: a `cause_key` the rule set itself; stitching
    pending; parts not placed yet; silkscreen per side with pin-1 marks apart; a part that three or
    more overlaps share; the edit that brought three or more copper conflicts; copper that three
    or more conflicts share; rule and net; the rule. A rule that could not be judged is a cause
    without findings, one for each reason.
  - **Origin.** `net` and `zone` (the name of the schematic sheet)
    follow from the project, and so does `floor_zone`, the floorplan zone (ADR-0132) at the place of a finding
    of DRC, DFM or MECH, or of the part, via or track it names. The two never stand for each other. `owner`, `introduced_at_revision` and `introduced_by` come from the
    journal and the newest saved report of the same check at an earlier revision. A finding that
    report had keeps its origin; a new one belongs to the last edit of its objects since then, or to
    the only edit since then. Otherwise only `introduced_after_revision` is given. Without an
    earlier report the last edit is given and marked `introduced_estimated`. No check runs twice.
    `owner` is the author of the object as ADR-0131 defines it, so a report and an approval request
    never disagree about whose a part is; of several objects, the one edited last counts.
  - **Small by default.** `run_check`, and `run_erc` and `run_drc` in the app, print the causes, the
    first findings of each, and cut lists of more than 20 names to six and a count. `cause`, `rules`,
    `net`, `owner`, `zone`, `floor_zone`, `introduced_since`, `not_evaluated` and `full` give the rest. The saved
    evidence holds every finding and the whole lists (`full_lists`). A partial DRC (ADR-0123) is
    printed the same way, with its coverage; `rules` narrows a DRC and filters the other checks.
  - **Summarising never changes a verdict.** Severities, counts, rule states and gates are computed
    from the findings as before. The rules of each gate are one table that the gate and the causes
    both read. The fingerprint of a release waiver covers the uncut lists.
  - **A short names the edit that made it.** ERC-005 lists the wires on the way and accuses none. The
    harness walks the journal back to the edit that joined the names, and proposes a repair only
    after a copy shows that it parts them and leaves every pin on the net it had.
  - **Journal.** The entry of a batch lists the commands in it (`commands`), so that a batched
    `StitchZones` is seen. Entries of older journals lack it.
- **Consequences:** Fields are added, none removed; old reports still load. The findings an agent sees
  are no longer the whole list, and the report says so. Origin is unknown in propose mode, where the
  copy has no journal. In a batch written before `commands`, a stitch goes unseen until the next one.
  Waivers of a release whose texts are cut need a new decision once. `eak-validation` stays free of the
  journal: a caller that has one calls `eak_harness::provenance::annotate`.
