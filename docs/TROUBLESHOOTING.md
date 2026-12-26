# Troubleshooting

Short fixes for problems in the running app, the `eak` CLI and agents. Install and build problems
are in [INSTALL.md](INSTALL.md#troubleshooting). Each entry names the code that produces the
message, so you can check it. These procedures were written from the code on `main` (e0822c0) and
**have not been run as a checked procedure** on any platform.

## Projects

**"project is locked: it is already open in this EAK app" / "... open in another EAK window or process"**
Only one writer per project is allowed. The lock is the `.lock` file in the project folder
(`crates/eak-runtime/src/store.rs`). Close the other window or process. EAK never overrides a
live holder, and it never overrides one it cannot check ("cannot be taken over safely").

**"project is locked: the previous session was interrupted; recover and open to continue"**
The previous holder is proven gone, for example after a crash. In the app choose recover and open; the
`eak` CLI does it by itself, and `eak recover` shows the result. EAK removes the stale lock and reconciles the journal (next entry).

**"interrupted operation(s) ... have an unknown outcome; inspect the project and acknowledge recovery before editing"**
A write was interrupted, and the revision on disk matches neither side of it (UNKNOWN_OUTCOME,
[ARCHITECTURE.md](ARCHITECTURE.md#crash-safety)). Writes stay blocked, and the block survives a
reopen (`recovery.blocked` in the project folder). Inspect the project, then acknowledge recovery
in the app. Diagnostics lists each interrupted operation as committed, rolled back or unknown. Do
not delete `recovery.blocked` by hand: that skips the check.

**A project from a newer EAK will not open**
The IR is at schema v16. `eak-core::migrate` upgrades older files and refuses unknown or newer
ones rather than guess. Open the project with the EAK version that wrote it.

## Agents and the `eak` CLI / MCP server

| Error code | Meaning | What to do |
|---|---|---|
| `stale_revision` (exit 4) | The project changed since you read it | Send the call in `details.try`: it adds `planned_at_revision`, and EAK compares what changed. |
| `conflict` (exit 4) | Objects the call rests on or draws over changed since it was planned | Look at the objects in `details.conflicts` and plan that part again. |
| `project_locked` | A running process holds the lock (often a long AutoRoute), or the holder cannot be checked | Wait, then `eak stage`. If nothing is running, a person runs `eak recover`. The lock of a process that is gone is taken over without asking |
| `app_unreachable` | The app has the project open (`<project>/.harness.json`), but its endpoint returned an error | Restart the app. A record left by an app that has exited is skipped without an error. |
| `auth_failed` | The harness token was rejected | Use a shell from the app's Terminal workspace, which exports `EAK_HARNESS_TOKEN_FILE`, or restart the app |
| `project_mismatch` | `EAK_PROJECT_ID` / `--project-id` names a different project | Point `EAK_PROJECT_DIR` at the right folder |
| `approval_required` | An agent wants to delete something that is not its own | Approve or deny the request in the EAK app (the bar at the top, ADR-0131). For many deletions a person can run `eak allow-destructive` in a terminal (ADR-0104) |

All codes are listed in [AGENT_HARNESS.md](AGENT_HARNESS.md#errors). In propose mode
(`EAK_HARNESS_APPLY_MODE=propose`) the project never changes, so a reply that nothing changed is
expected there.

**Settings › AI tools shows a tool as not found, not signed in, unknown or unsupported**
`crates/eak-agents` looks for installed CLIs (Claude Code, Codex, ...) and asks each one for its
sign-in state with the tool's own command.
- Not found: press *Install* in the list above the table, or install the tool and put it on `PATH`.
- Not signed in: press *Sign in with …*. It runs the tool's own sign-in in the Terminal workspace; EAK stores no key for it.
- Unknown: the tool did not say, and EAK does not guess.
- Unsupported: EAK has no confirmed flag for that action with that tool, so it does not try one.

**Sign in with OpenRouter does not finish**
The browser comes back to `http://localhost:<port>/callback`, which EAK answers for five minutes.
- No page opened: use *Copy the address* and open it yourself, on the same computer.
- The browser shows an error for `localhost`: a proxy or security program blocks it. Sign in again, or use an API key.
- Signed in, but the test failed: the row says why, for example an account without credit.

**Terminal sessions have no harness variables**
Sessions get `EAK_HARNESS_SOCKET` and `EAK_HARNESS_TOKEN_FILE` only when the app's harness
endpoint started (`apps/desktop/src-tauri/src/lib.rs`). Without them, the CLI still finds an open
app through `<project>/.harness.json`, or it works on the project directly under the lock.

## Simulation

**"ngspice is not installed or not on PATH"**
Simulation is optional. Install ngspice (Debian/Ubuntu: `sudo apt install ngspice`, macOS:
`brew install ngspice`, Windows: ngspice.sourceforge.io), or set `EAK_NGSPICE` to the executable.
The harness reports this as `simulator_unavailable`.

## Platform notes

- **Windows:** a terminal session's idle state is a heuristic based on quiet output, because
  Windows has no foreground process group ([TERMINAL_ARCHITECTURE.md](TERMINAL_ARCHITECTURE.md)).
- **Windows and macOS:** builds are unsigned, so SmartScreen and Gatekeeper warn on first launch
  ([INSTALL.md](INSTALL.md#troubleshooting)).
- **Checks are green but the board still looks wrong:** every report lists `not_implemented` and
  `limitations`. An unknown check is never a pass, and no output is manufacturing-ready. Read the
  limitations before you trust a result.

## Imported KiCad footprints

**A footprint imported from KiCad is a mirror image of the real part**
KiCad imports before 2026-12-25 kept KiCad's downward Y axis, so pads came in mirrored top to bottom.
New imports are correct. Stored parts are not changed, because nothing in them tells a mirrored one
from a correct one: import the library again, and check boards that already use such a part.

## Reporting a problem

Include the EAK commit (the installer prints it), the exact message, and what Diagnostics shows. Do
not attach API keys, `.harness.json` tokens or copyrighted datasheets.
