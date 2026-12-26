# ADR-0019: Terminal workspace on EAK's own PTY engine

Status: accepted (Phase 1)

## Context
EAK needs a first-class Terminal workspace with real PTYs, spaces bound to project roots,
tabs, splits, process status and a control API, on Windows, macOS and Linux, without copying
or bundling another terminal product.

## Decision
- A new crate `crates/eak-terminal` (portable-pty, MIT) owns all sessions; the Tauri backend
  holds one `Manager` for the app's lifetime and streams output as events; the UI uses xterm.js.
- Status comes from process facts first, agent self-reports second, labelled heuristics last.
- A token-authenticated loopback API (and `eak-term` CLI) exposes the same operations to
  agents; it is separate from the engineering harness CLI.
- No `Command`, IR or `CommandResponse` change: terminal processes are user programs outside
  the design engine.

## Consequences
Processes end with the app; the saved layout lists them as ended so they can be restarted.
## Amendment (2026-12-26): how an agent starts here
A live test of 0.2.0-rc.10 showed that an agent in an EAK terminal did not know about `eak`, was
recorded as "external-agent" and was shown as idle while it worked.
- **Notes in the project.** EAK writes `AGENTS.md`, and a `CLAUDE.md` that points to it, into a
  project folder when it creates or opens the project (`eak_harness::agent_files`). A marker holds the
  hash of the text. EAK updates a file only while that hash fits, so an edited file is never changed.
- **Start is a user action.** Start opens a shell and types the agent's plain command. EAK adds no
  flags. It never installs an agent: for a missing one it shows the vendor's install command.
- **Variables are withheld by name.** A session gets an allowlist of variables, and never one whose
  name looks like a credential (`TOKEN`, `SECRET`, `PASSWORD`, `API_KEY`, `_KEY`, ...): the secrets of
  whatever started EAK must not reach every program run in a terminal. Agent CLIs use their own
  sign-in. The rule is unchanged, and the welcome text of a shell now states it with the names.
  `EAK_TERMINAL_PASSTHROUGH_ENV` still lets a named variable through.
- **The journal name follows the terminal.** The app replaces "external-agent", or the name the
  session was started with, by the agent CLI it sees in front of the calling terminal. A name given
  with `--agent` is kept. This labels work; it is not authentication.
- **An agent in front is never idle.** One-shot runs (`claude -p`) are running until they end. A
  conversation whose screen stands still is waiting for input, labelled as a heuristic.

See `docs/TERMINAL_ARCHITECTURE.md` and `docs/terminal-api.md`.
