# Terminal control API

EAK's terminal sessions are controlled through this API (and the `eak-term` CLI). It is
separate from the engineering harness CLI (`eak`), whose tools are listed in
[`ENGINEERING_API.md`](ENGINEERING_API.md); an agent in a session looks at its schematic with
`eak render` and `eak readability` (see [`AGENT_HARNESS.md`](AGENT_HARNESS.md)).

## Transport and authentication
- Newline-delimited JSON over TCP on `127.0.0.1`, ephemeral port.
- The desktop app writes `terminal-api.json` (`{protocol, port, token, pid}`) to its data
  directory (`dev.eak.desktop`), mode `0600` on Unix; on Windows it sits in the user's own
  profile. Every request carries the token.
- Inside every EAK terminal session `EAK_TERMINAL_API_FILE` points at that file.

Request `{"token": "...", "method": "session.run", "params": {"id": 1, "command": "ls"}}` ->
`{"ok": true, "result": ...}` or `{"ok": false, "error": "..."}`.

## Methods
| Method | Params | Result |
|---|---|---|
| `methods` | - | method names |
| `describe` | `method?` | every method with the schema of its parameters; creates nothing |
| `shells.list` | - | installed shells, default first |
| `session.list` | - | `{spaces, tabs, sessions, focused, layout_seq}` |
| `space.create` / `space.rename` / `space.close` | `root`, `name?` / `id`, `name` / `id` | space; close terminates its sessions |
| `tab.move` | `id` (tab), `index` | - |
| `tab.rename` | `id` (tab), `name` (empty restores the default) | - |
| `session.create` | `space?`, `cwd?`, `shell?`, `command?` (argv), `name?`, `env?` (`{"NAME": "value"}`), `run?` (a command typed once the shell shows its prompt), `cols?`, `rows?`, `wait_ready_ms?`, `dry_run?` | session; with `wait_ready_ms` a shell that shows no prompt in time is closed and the call fails |
| `session.split` | `id`, `direction` (`row`/`column`), create params | session |
| `session.get` | `id` | session with `status` |
| `session.send_input` | `id`, `text` (exact bytes; `\r` is Enter) | -. Waits up to 20 s for a new Windows shell to print something; if it does not come up, it fails and types nothing |
| `session.run` | `id`, `command`, `timeout_ms?` (20 s) | `{since}` output cursor. Waits for a new shell's prompt; without one it fails and types nothing |
| `session.read` | `id`, `lines?`, `clean?`, `since?` | `{text}` (escape codes removed); with `clean` what the screen showed, without overdrawn frames, plus `cursor` |
| `session.wait` | `id`, `until` = `exit`/`idle`/`output`, `pattern?`, `since?`, `timeout_ms?` (max 10 min) | `{met, status}` |
| `session.focus` / `session.rename` / `session.close` | `id` (+`name`) | - |
| `session.restart` | `id` | session, or the reason it did not start |
| `session.report_state` | `id`, `source`, `state` = `idle`/`working`/`blocked`, `agent?`, `message?` | - |
| `session.release` | `id`, `source` | - |
| `agent.tools`, `agent.launch`, `agent.list`, `agent.send`, `agent.read`, `agent.wait`, `agent.stop` | see `describe` | what `eak agent` uses (see "Agents") |
| `agent.hook` | `id`, `event`, `kind?`, `message?` | `{known}`; for the hooks EAK gives a launched tool |

`session.typed` (`pids`, `id?`) answers `{why}`: why that terminal does not show that a person typed, or null.
A session that a program started or typed into through this API, and the session of a launched agent,
never counts as a person's again. `eak allow-destructive`, `eak gate waive`, `eak approvals deny`,
`eak recover`, `eak design approve` and `eak rework approve` ask it before the question and after the
answer, and refuse.

An unknown method, an unknown parameter or a missing one is refused with the valid names (ADR-0129).
Nothing has to be guessed: call `describe`, or `session.create` with `dry_run`.

Status: `{state, source, detail, foreground, agent, exit_code}`. `state` is `running`, `idle`,
`waiting_for_input`, `blocked`, `completed`, `failed` or `ended`; `source` is `process`
(alive/exit code, Unix foreground process group, Linux kernel wait state), `integration`
(an agent's own report) or `heuristic` (output timing/text; never authoritative).
`ended` means the session was open when EAK last exited; its process is gone, restart it.
Pass `since` from `session.run` to `session.wait` so output arriving before the wait counts.

## Agents
Use `eak agent` or the `agent_*` tools, not this API: they are described in
[`AGENT_HARNESS.md`](AGENT_HARNESS.md#starting-other-agents-adr-0129). An agent launched there is one
entry with one name: its tab, its actor in the project journal and its WEFT identity.

Its state comes from the process (`state_source: process`), from the tool's own hooks (`hook`) or, for
a tool without hooks, from the screen (`guess`). For Claude Code EAK writes a settings file into its own
data folder (`agent-hooks/claude-code.json`) and passes it with `--settings`, for that session only. The
hooks run `eak agent hook`, which sends the event name, the notification text, the tool's name or the
last message; never a tool's input or the transcript. The person's own settings are not changed.

A Windows shell starts only after somebody answers the terminal's question for the cursor position. EAK
answers it when no terminal view does, so a session created or restarted in the background comes up too,
at 80 x 24 unless `cols` and `rows` say otherwise. A view that shows it later gives it its own size.

## `eak-term` CLI
`eak-term describe | list | new | split | get | send | run | read | wait | focus | rename | restart |
close | report | release` (`eak-term --help`). Exit code 2 when `wait` times out.

## Extending without core changes
- Agents report their own state with `session.report_state` and hand back with `session.release`.
- Extra agent CLIs: `terminal-agents.json` in the app config dir,
  `[{"name": "my-agent", "command": "my-agent --flag"}]`; installed ones are recognised in
  status and get a Start button in the Terminal workspace, which types `command` into a new shell.
- Settings › AI tools (ADR-0054) can open Claude Code, Codex, OpenCode or Gemini CLI, or their
  own sign-in, as a new tab here; such sessions also get `EAK_AGENT_NAME` and `EAK_TASK_ID`. A shell
  opened with a Start button gets `EAK_AGENT_NAME`.

## Session context contract
Every session exports `EAK_SESSION_ID`, `EAK_PROJECT_DIR` (its space root) and, for project
spaces, `EAK_PROJECT_ID`; a session of a launched agent also `EAK_SESSION_AGENT`, its one name. A harness call that names no agent is recorded under the agent CLI in
front of its terminal (ADR-0019, amendment).

These come from the session's space at every start, so a session listed again after EAK was closed gets
them when it is restarted. Variables given in `env` are kept for a restart while EAK runs, but are never
saved: after EAK was closed they are gone.

## Session environment

Each terminal session starts from an explicit allowlist, not the full launching environment:
`PATH`, `HOME`, `USER`/`USERNAME`/`LOGNAME`, `SHELL`, `TERM`, `LANG`/`LC_*`, `TZ`, temp dirs, display and
session variables (`DISPLAY`, `WAYLAND_DISPLAY`, `DBUS_SESSION_BUS_ADDRESS`, `SSH_AUTH_SOCK`), `XDG_*`,
the Windows system variables, and `EAK_*`. Variables that look like credentials (`*_TOKEN`, `*_KEY`,
`*_SECRET`, `*PASSWORD*`, ...) are dropped even under an allowed prefix. Agent CLIs keep their native
auth because their config files live under `HOME`.

New shells print a short welcome text: the project and its revision, how to start an agent, and the
names (never the values) of the credential variables that were withheld. On Windows the shell prints
it itself (Command Prompt, PowerShell, Git Bash; other shells start without it).

The user's own install folders (`~/.local/bin`, npm's global folder, ...) are added at the end of `PATH`.

Opt-in passthrough: set `EAK_TERMINAL_PASSTHROUGH_ENV=NAME1,NAME2` in the environment that launches EAK
to pass those named variables to every session. Variables given explicitly in a session spec or by the
app are always applied.

Installed CLI: when an `eak` binary sits next to the app executable (Linux/Windows source install) or in
`~/.local/bin` (launchers written by the installer), its directory is put first on the session `PATH` and
`EAK_CLI` points at it, so agents can run `eak` / `eak-mcp`. The source installers build both binaries
(`cargo build --release --locked -p eak-harness --bin eak --bin eak-mcp`), install them, record `cli=` in the
install record, and remove them (and the Windows user-PATH entry) on uninstall.
