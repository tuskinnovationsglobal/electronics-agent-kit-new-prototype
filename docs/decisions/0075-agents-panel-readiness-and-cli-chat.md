# ADR-0075: The Agents panel starts with the agent you already have, and CLIs answer in it
- **Date:** 2026-12-25
- **Status:** Accepted
- **Context:** Starting to work with an agent took about ten steps with an API key, seven with a
  signed-in coding-agent CLI and nine with a local model. The chat answered only through model
  providers, so a person signed in to Claude Code was still told to connect a provider. Launching a
  CLI worked without EAK's MCP server, and nothing said so. The same set-up was spread over the
  Agents panel, Settings › AI tools, a "Model provider" page with one button and Model settings.
- **Decision:**
  - **Readiness.** `agent_readiness` (`src-tauri/src/readiness.rs`) lists what can answer: installed
    CLIs and their sign-in, the providers set up in EAK, and Ollama and LM Studio on their default
    local ports. The slow part runs once in a background thread at start-up and is cached. Opening
    the panel reads the cache; *Check again* and a sign-in in progress probe anew.
  - **Preselection.** The agent chosen or used last on this computer (kept in the app's local
    storage, never guessed from old conversations), else a signed-in CLI, else a model provider,
    else a local model. A provider whose last test failed is never preselected, and "unknown"
    sign-in is never treated as signed in.
  - **One composer.** One chip chooses the agent and its model together. The role (Lead) and how
    changes are made (Propose) are under *Advanced*. With nothing ready there are at most three
    cards: sign in to the detected CLI, use the detected local model, paste an API key; *Other
    provider…* is the path with addresses, organisation ids, import and export.
  - **CLI turns.** Claude Code and Codex answer through their documented headless modes, one process
    per message, resuming the CLI's own session (`eak_agents::chat`, `src-tauri/src/cli_chat.rs`).
    `can_send_message` is true only for an adapter with a stream parser and a confirmed sign-in.
    Other installed agents are offered only as *Open in a terminal*.
  - **Model lists.** Only models that chat are offered: by what the provider's listing says, else by
    plain names (embedding, speech, image and so on). *Show all models* brings the rest back.
  - **EAK's tools need agreement.** Before the first message to a CLI a person reads what connecting
    does and agrees, once per CLI. EAK then registers `eak-mcp` through the CLI's own command. If
    registration cannot be confirmed, the message is not sent or stored and the reason is shown.
    The question names the file that changes and how to undo it. Without agreement a message can go
    to Claude Code with no tools at all (`--tools ""`, `--strict-mcp-config`); Codex has no
    documented equivalent. A registration that starts another install's `eak-mcp` is replaced.
  - **Key variables.** A CLI may use a variable such as `ANTHROPIC_API_KEY` instead of its sign-in.
    EAK checks only whether one is set and says so by name. After a refused key the person can
    choose the CLI's own sign-in: EAK then removes those variables from the environment of the
    programs it starts for that CLI's chat, never from the computer. The choice is kept per CLI. No
    value is used, stored or shown (ADR-0010, ADR-0017).
  - **The CLI only proposes.** Its session is in propose mode (ADR-0051), it gets read-only file
    tools of its own, and its changes are proposals reviewed in EAK's proposal review.
  - **A model without choosing one.** A connection test with no model tries one the provider lists
    and keeps it only when it answered.
- **Options considered:**
  1. A set-up wizard at first start. Rejected: it asks everybody questions most answers to which the
     computer already knows.
  2. Read API keys from environment variables or from the CLIs' credential files. Rejected: ADR-0010
     and ADR-0017 forbid it; a change there is an owner decision.
  3. Keep one CLI process open per conversation. Rejected for now: both CLIs document resuming a
     session by id, which also survives a restart of EAK.
  4. Register `eak-mcp` without asking. Rejected: it changes another program's settings.
  5. **Chosen:** a cached readiness check, one composer, and per-message headless turns.
- **Chosen option:** 5.
- **Consequences:**
  - Amends ADR-0054: the launch form and sessions table leave Settings › AI tools, which keeps the
    facts table with Connect, Disconnect and Sign in. Its rule stands that EAK stores no key for a
    CLI and reads no credential file.
  - Amends ADR-0058: the roster's Runtimes and the runtime launch form are removed. A running
    terminal session still cannot be sent a message; a conversation is how to talk to an agent.
  - `chat_runtime_capabilities` is replaced by `agent_readiness`; `chat_send_message` gains
    `connect_tools`, `without_tools` and `own_sign_in`; conversations store the CLI session id and the ids of its
    proposals.
  - A CLI needs a saved project, because it works in the project's folder.
  - The Claude Code flags were checked against `claude --help` (2.1.358) and its documentation. The
    Codex flags were checked against its documentation and source only. CI runs both against fake
    programs: no real account is used there.
  - `--tools`, `--permission-mode dontAsk` and `default_tools_approval_mode` need recent CLI
    versions; an older CLI's refusal is shown with the advice to update it.
- **Source requirement:** Product owner instruction of 2026-12 ("bring your own agent"); execution
  brief §9.4 (truthful availability) and §10; ADR-0010, ADR-0017, ADR-0051, ADR-0054, ADR-0058.
