# ADR-0083: Agent playbook, stage gates before the PCB, and a small default tool list
- **Date:** 2026-12-25
- **Status:** Accepted. For agents it replaces the rule of ADR-0036 (PCB sync gate) that ERC errors
  do not block the synchronisation. People working in the app are not affected.
- **Context:** An agent that joined EAK received three lines of instructions and about 204 KB of
  tool schemas. The 12-step procedure was optional, the schema of `design_plan` did not show
  `intent`, and a schematic with ERC errors or parts off the page could go straight to the board.

## Options
1. Better documentation only. Agents that do not read it still skip the checks.
2. One fixed pipeline tool. It hides the typed commands and does not fit rework.
3. The same tools with a playbook delivered at launch, computed gates at the two points where a
   mistake becomes expensive, and a short list with search. Chosen.

## Decision
- **Playbook.** `docs/agents/PLAYBOOK.md` is embedded in the binary. It is the MCP `instructions`,
  part of the in-app agent's system prompt, `guide` with topic `playbook`, and `eak playbook`.
  Its short version comes first because Claude Code cuts server instructions at 4,096 characters
  (2,048 in older versions). `eak-agents` also adds a one-paragraph brief to the tool's own prompt:
  Claude Code with `--append-system-prompt`, Codex with `-c developer_instructions=...` for that run
  (this takes the place of a `developer_instructions` value the user set). OpenCode, Gemini and
  Kimi have no mechanism we could confirm, so they get the MCP instructions only.
- **Gate `pcb_sync`.** For an agent, `SyncSchematicToPcb` and `SyncSchematicToPcbSelected`, alone, in
  a batch, in `design_apply`, `rework_apply` or a proposal, need ERC evidence for the current
  schematic (ADR-0036), zero ERC errors and zero error-level readability findings. The checks are
  computed at that moment at their default severities, so `SetRuleConfig` cannot open the gate. A
  batch may not edit the schematic before it synchronises, and a proposal's schematic edits are
  applied by a person first.
- **Gate `release`.** `export_manufacturing` takes `draft`. With `draft: false` it is refused until
  ERC and DRC have no error. Otherwise the package is compiled as before and marked DRAFT when a
  release check fails.
- **Refusals** are `precondition` with `details`: `gate`, `stage`, the checks with their error counts
  and the tool to `run`, the findings, and a `fingerprint`. `design_stage` (`eak stage`) shows the
  stage and both gates at any time.
- **Waiver.** Only a person can pass `pcb_sync`: `eak gate waive <FINGERPRINT> <REASON>` in an
  interactive terminal with a typed phrase, the mechanism of `eak design approve`. It is stored in
  `design-flow/stage-waivers.jsonl` and names the exact findings, so a new or changed error needs
  a new decision. No tool records one. In the app, a scoped pre-authorisation does not cover a
  synchronisation the gate holds: the person is asked, and sees the findings in the preview. The
  release gate has no waiver; such an export is a draft.
- **Tool list.** An MCP client is shown a core set within 40,000 bytes. `find_tools` searches all
  tools, `describe_tool` returns a schema and adds the tool to the listing
  (`notifications/tools/list_changed`), and `call_tool` runs any tool for clients that call only
  listed ones; the inner call is gated and logged under its own name. No tool was removed, and an
  unlisted tool still answers to its name. `--all-tools` or `EAK_MCP_TOOLS=full` lists everything.
- `design_plan` publishes `intent`. `save_checkpoint` saves a named snapshot.

## Consequences
- The step from requirements to schematic stays advisory: `design_stage` reports it, nothing blocks.
- Zero errors is not proof of a good design. The gates read deterministic checks and nothing else.
- The waiver file is as strong as the existing approval records: a process that can write to the
  project folder can forge it. Tools and MCP offer no way to write it.
- A client that ignores `list_changed` still reaches every tool through `call_tool`.

## Source requirement
Execution Instructions §7.2 (typed tools), Spec §5.1 and §6.1 (approval, validation after a change);
AGENTS.md ("AI never self-certifies").
