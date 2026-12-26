# ADR-0088: Signing in comes first, an API key last
- **Date:** 2026-12-26
- **Status:** Accepted
- **Context:** The product owner found that agents could only be connected with an API key. The
  code offered "Sign in" only for a coding-agent CLI that was already installed and signed out. On a
  computer without one, the Agents panel's only card was "Paste an API key", nothing said that Claude
  Code or Codex could be installed, no hosted provider had a sign-in, and Model settings began with
  a key. Once one agent was ready, the panel no longer showed how to connect another.
- **Decision:**
  - **One list, one order.** `SignInList` is shown in the Agents workspace when nothing is ready,
    under its *Sign in or connect…* button, and in Settings › AI tools: sign in with an account,
    then local models (*No sign-in needed*), then the closed disclosure *Use an API key instead*.
  - **Coding-agent CLIs use their own sign-in.** *Sign in with X* runs the vendor's documented command in
    a tab of the Terminal workspace: `claude auth login`, `codex login`, `opencode auth login`,
    `kimi login`. Gemini CLI documents no login command, so EAK starts `gemini`, which asks. The CLI
    opens the vendor's page and keeps its credentials; EAK never sees them.
  - **A missing CLI can be installed.** *Install X* runs the vendor's documented one-line command, a
    constant of the adapter shown beside the button, in a visible terminal tab. Nothing from the UI
    reaches the shell. The install page is one click away.
  - **States come from checks.** `agent_setup_check` combines the state of the tab with the CLI's own
    status command, run without its key variables, so a key variable is never taken for a sign-in.
    *Connected* needs `claude auth status` or `codex login status` to say so. OpenCode, Gemini CLI
    and Kimi Code have no status command EAK relies on: they read *Installed* or *Not confirmed*.
    An install is done only when EAK finds the program.
  - **OpenRouter signs in on its web page.** It documents OAuth with PKCE for third-party apps, without a
    client id. `src-tauri/src/signin.rs` listens on a random port on the loopback addresses only,
    opens the page in the system browser, accepts one callback with the right `Host`, path and
    `state`, exchanges the code with the S256 verifier, and stops after five minutes. The key goes
    into the OS credential store like a pasted one. The code, the verifier and the key are not
    logged, returned to the UI or put in an error. *Connected* is said only after a connection test.
  - **Other providers keep the key form**, with a button to the page where a key is made. Anthropic does
    not permit third-party apps to offer Claude.ai login. Google's flow needs an OAuth client that
    belongs to the app's owner. No documented flow for third-party desktop apps was found for the
    others. EAK does not reuse another product's client id.
  - **Opening pages.** `open_web_page` opens an `https` page in the system browser only on hosts EAK
    itself names (`SITES`), without a shell. Other addresses stay text to copy.
- **Options considered:**
  1. Reuse the OAuth client of Claude Code or Codex to get tokens for EAK. Rejected: it impersonates
     another product and breaks the vendors' terms.
  2. Read the CLIs' credential files after their sign-in. Rejected: ADR-0010 and ADR-0017.
  3. A custom `eak://` callback. Rejected: it needs registration with each operating system, and
     OpenRouter documents a localhost callback.
  4. Only show install commands to copy. Rejected: the terminal is already in the app, and a visible
     tab is one step instead of four.
  5. **Chosen:** the CLIs' own logins, OpenRouter's documented flow, and a key as the last way.
- **Chosen option:** 5.
- **Consequences:**
  - Amends ADR-0075: the three cards with nothing ready become this list. Amends ADR-0054: *Sign in*
    moves from the facts table of Settings › AI tools to the list above it.
  - ADR-0010 and ADR-0017 stand: no credential file and no value of a key variable is read.
  - New IPC: `provider_sign_in_start`, `provider_sign_in_finish`, `provider_sign_in_cancel`,
    `open_web_page`, `agent_tool_install`, `agent_setup_check`. `agent_readiness` gains `tools`.
  - `sha2` and `getrandom`, both already in the lockfile, become direct dependencies of the app.
  - CI has no accounts. The flow is tested against a local stand-in for OpenRouter, and the CLIs
    against fake programs and recorded status lines; a real sign-in is not tested there.
  - Google says Gemini CLI was replaced by Antigravity CLI for free and Google One accounts. EAK
    says so in the row and does not support Antigravity CLI yet.
  - Sign-in with Google for the Gemini API needs an OAuth client registered by the product owner.
- **Source requirement:** Product owner instruction of 2026-12 ("sign in directly … without having to
  manually hunt for and paste API keys"); ADR-0010, ADR-0017, ADR-0054, ADR-0075.
- **Vendor documentation (read 2026-12-26):**
  <https://code.claude.com/docs/en/cli-reference>, <https://code.claude.com/docs/en/setup>,
  <https://code.claude.com/docs/en/legal-and-compliance>, <https://learn.chatgpt.com/docs/auth>,
  <https://github.com/openai/codex>, <https://geminicli.com/docs/get-started/authentication/>,
  <https://opencode.ai/docs/cli/providers>,
  <https://moonshotai.github.io/kimi-code/en/reference/kimi-command.html>,
  <https://openrouter.ai/docs/guides/overview/auth/oauth>, <https://aistudio.google.com/docs/oauth>.
