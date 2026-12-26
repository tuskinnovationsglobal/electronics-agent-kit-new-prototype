# ADR-0129: Coding agents are launched, named and watched through one documented interface

Status: accepted (2026-12-27). Extends ADR-0053 (WEFT), ADR-0054 (AI tools) and the terminal API.

## Context

Agents had no documented way to start another agent. They found `terminal-api.json`, guessed its methods
from error messages, and created sessions by trying. Unknown fields were ignored. A command sent before
the shell was ready was lost. Some sessions never came up and could not be restarted. One agent had up to
three names: the tab, the WEFT card and the journal actor. Its state was guessed from its screen.

Causes found in the code:

- Dead shell: on Windows, ConPTY asks where the cursor is and starts the shell only after an answer. Only
  the terminal view answered, so a session that no view showed stayed dead.
- Restart: closing a ConPTY waits until its output is read to the end. The reader of the replaced session
  had stopped, so the close never returned.
- Command line: npm installs a tool on Windows as a `.cmd` file, whose command processor changes quotes,
  percent signs and line ends in the first message. EAK now starts the program that file points at.
- Two identities: the MCP registration of a tool passes `--agent <tool>`, which replaced the name of the
  session.

## Decision

- **`eak agent`** and the `agent_*` tools launch, list, message, read, wait for and stop agents. They are a
  client of the existing terminal API: same loopback port, same token file, nobody new can connect.
- **A launch is whole or nothing.** It returns when the tool runs, or fails and removes session and name.
- **One registry** in `eak-terminal` holds session, name, tool and state. `EAK_SESSION_AGENT` carries the
  name into every call of the session and wins over `--agent`. The WEFT card lists the tool's default
  identity as an alias, so older mail still arrives.
- **State from facts first:** the process, then the tool's hooks, then the screen, and the answer says
  which. For Claude Code, EAK writes hook settings into its own data folder and passes them with
  `--settings` for that session. No user setting, credential or sign-in file is read or changed (ADR-0010,
  ADR-0017). Codex runs hooks only after a person trusted them; EAK does not bypass that, so its state is
  a guess.
- **Proposals by default.** `apply` has to be asked for, and a caller in propose mode cannot give it.
- **A program cannot answer for a person.** The app marks every session that a program started or typed
  into, and every agent's session. Commands only a person may give refuse there, and refuse when the app
  of the terminal does not answer. The session is found by its processes, not by the environment alone.
- **The API is strict.** One table describes every method, `describe` prints it and each call is checked
  against it.
- **WEFT:** `wait_s` on `weft_inbox`, `unread_messages` on every answer to a registered agent,
  `weft_milestone`, and `details.try` when a refused message has one sensible reading. A wait holds
  neither the project lock nor the app's engine. A milestone is a statement, never evidence for a gate.

## Consequences

- Clients that sent unknown fields to the terminal API are refused now. The protocol number stays 1.
- The roster lives as long as the app. After a restart of EAK the agents are gone, as their processes are.
- An agent can start other agents. They run with the person's rights in visible tabs, like any program the
  agent could start from its shell.
- The check for a person covers EAK's own terminals and agents that run below them. A process with the
  person's rights can open a pseudo-terminal outside EAK, detach from its parents, or write the record
  file. Only a decision in the app window, with a record a process cannot write, would close that.
- CI uses a stand-in script. Real Claude Code and Codex sessions are not covered by a test.
