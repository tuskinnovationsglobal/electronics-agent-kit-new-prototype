# ADR-0104: Agents survive a killed process, and only a person lets them delete other work

Status: accepted (2026-12-26). Changes ADR-0018 (destructive opt-in) and ADR-0029 (lock takeover).

## Context

An agent's client stopped a ten minute AutoRoute. The lock named a process that no longer existed, the
CLI had no way to release it, and the project was lost to the agent. Agents asked for a deletion set
`EAK_HARNESS_ALLOW_DESTRUCTIVE=1` themselves. Removing the declared currents turned 204 DRC errors into
none and opened the release export. A package around a part that does not exist named only its footprint.

## Decision

- **Lock.** The CLI and the MCP server take over a lock when the holder is provably gone: same computer,
  and the process id is not running or belongs to another program (the lock now names the program). The
  journal is reconciled as before and the answer has a `recovered` note that says whether the last edit
  was saved. One process at a time may remove a stale lock. A live or unverifiable holder is never
  overridden. This also covers a killed process, which cannot run a signal handler.
- **Reading.** Tools of the `read` category open the last saved revision without the lock and never commit, so
  a long or killed analysis keeps nobody out. The answer has a `busy` note while another process works.
- **`eak recover`** says who holds the project and does the same by hand. Only a person at an interactive
  terminal can remove a lock that cannot be verified, or accept an edit whose outcome is unknown.
- **Long calls.** The CLI writes a line to stderr every 15 seconds. A call of a minute or more is repeated
  by `design_stage` as `last_long_call`.
- **Deleting.** The flag and the environment variable are gone. An agent may delete objects it created
  itself and nobody else changed since. Calls without a session id count as one agent for 12 hours.
  Anything else needs `eak allow-destructive [MINUTES]`, typed by a person in an interactive terminal, for
  one project and at most 8 hours.
- **Package.** While ERC, DRC, MECH or DFM reports an error no package is written, draft or not. A draft (checks
  that could not run) goes to `output/rev-N-DRAFT-not-for-fabrication/`; `output/rev-N/` holds release
  candidates only. The app keeps its own export folder.
- **Release.** The declared current or voltage of a net that was removed again holds the release until it
  is declared or a person accepts it. A BOM line without an orderable part number, and a pinout that is
  recorded as typed from memory, hold the release and are named in the manifest.

## Consequences

- An agent that runs as the user and drives a pseudo terminal could type the phrase, or write the file.
  This is a policy with a record, not a sandbox (`docs/SECURITY.md`).
- A lower figure in place of a true one is not detected.
- Boards with generic resistors and capacitors stay DRAFT until each has a part number.
