<p align="center">
  <img src="apps/desktop/src-tauri/icons/icon.png" alt="EAK logo" width="96" height="96">
</p>

<h1 align="center">EAK — Electronics Agent Kit</h1>

<p align="center"><strong>An Accelerated Development Environment (ADE) for electronics engineering.</strong></p>

<p align="center">
  <a href="https://github.com/tuskinnovationsglobal/electronics-agent-kit-new-prototype/actions/workflows/ci.yml"><img src="https://github.com/tuskinnovationsglobal/electronics-agent-kit-new-prototype/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status on main"></a>
  <a href="https://github.com/tuskinnovationsglobal/electronics-agent-kit-new-prototype/releases"><img src="https://img.shields.io/github/v/release/tuskinnovationsglobal/electronics-agent-kit-new-prototype?include_prereleases&label=release" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-O'Saasy-blue" alt="License: O'Saasy"></a>
  <img src="https://img.shields.io/badge/platforms-Windows%20x64%20%7C%20Linux%20x64%20%7C%20macOS-lightgrey" alt="Platforms">
</p>

---

EAK is a desktop application for electronics engineers: schematic capture, PCB layout, checks, 3D and
manufacturing files. The user and AI agents work on the same design through the same checked commands.

**EAK is a pre-release.** Its manufacturing files are drafts, and no board made with it is on record as
fabricated. [STATUS.md](STATUS.md) lists what works, the known limitations and what is not implemented.

[Install](#install) · [First steps](#first-steps) · [Agents](#agents-and-models) · [How it works](#how-it-works) · [Development](#development) · [License](#license)

## What it does

- **Schematic:** multi-sheet editor with buses, power ports and annotation.
- **PCB:** 2–16 copper layers, interactive push-and-shove routing, autorouter with differential pairs,
  copper zones with thermal reliefs, 3D view.
- **Checks:** electrical (ERC), design (DRC), mechanical (MECH), fabrication (DFM), sourcing,
  footprint and readability rules. A check without its input reports UNKNOWN, never PASS.
- **Outputs:** Gerber, Excellon, BOM, CPL, netlists and schematic PDF, bound to one design revision.
- **Exchange:** KiCad symbol and footprint import; Specctra `.dsn` export and `.ses` import.
- **Agents:** a built-in Agents workspace, the `eak` command line and the `eak-mcp` server.

The rule list is in the code (`RULE_FAMILIES` in `crates/eak-core/src/ir.rs`), and each report names the
rules it ran and those it does not implement: `eak check all --json`.

## Install

Every [release](https://github.com/tuskinnovationsglobal/electronics-agent-kit-new-prototype/releases)
has packages for Windows 10/11 x64, Linux x64 (Debian/Ubuntu, AppImage) and macOS (Apple Silicon and
Intel). They are **unsigned**, so Windows and macOS show a warning; check the SHA-256 before you run one.
These commands take the newest release, release candidates included.

**One command** downloads it, checks its SHA-256, installs it for your user and replaces an older EAK that an
EAK installer put there:
```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/NijoP/electronics-agent-kit-new-prototype/main/install.ps1 | iex
```
```bash
# Linux and macOS
curl -fsSL https://raw.githubusercontent.com/NijoP/electronics-agent-kit-new-prototype/main/install.sh | bash
```

Or step by step:

**Windows (PowerShell)**
```powershell
cd $env:TEMP
$tag = (Invoke-RestMethod 'https://api.github.com/repos/NijoP/electronics-agent-kit-new-prototype/releases?per_page=1')[0].tag_name
Invoke-WebRequest "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$tag/eak-windows-x86_64-setup.exe" -OutFile eak-windows-x86_64-setup.exe
Invoke-WebRequest "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$tag/SHA256SUMS" -OutFile SHA256SUMS
$want = ((Select-String -Path SHA256SUMS -Pattern '[ *]eak-windows-x86_64-setup\.exe$').Line -split '\s+')[0]
if ((Get-FileHash .\eak-windows-x86_64-setup.exe -Algorithm SHA256).Hash -ne $want) { throw 'checksum mismatch: do not run this file' }
.\eak-windows-x86_64-setup.exe
```

**Linux (Debian/Ubuntu)**
```bash
cd "$(mktemp -d)"
TAG=$(curl -fsSL 'https://api.github.com/repos/NijoP/electronics-agent-kit-new-prototype/releases?per_page=1' | grep -o '"tag_name": *"[^"]*"' | cut -d'"' -f4)
curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/eak-linux-x86_64.deb"
curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/SHA256SUMS"
grep ' eak-linux-x86_64.deb$' SHA256SUMS | sha256sum -c - && sudo apt install --reinstall ./eak-linux-x86_64.deb
```

**macOS**
```bash
cd "$(mktemp -d)"
TAG=$(curl -fsSL 'https://api.github.com/repos/NijoP/electronics-agent-kit-new-prototype/releases?per_page=1' | grep -o '"tag_name": *"[^"]*"' | cut -d'"' -f4)
ARCH=$(uname -m | sed 's/arm64/aarch64/')
curl -fLo eak.dmg "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/eak-macos-$ARCH.dmg"
curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/SHA256SUMS"
echo "$(grep " eak-macos-$ARCH.dmg$" SHA256SUMS | cut -d' ' -f1)  eak.dmg" | shasum -a 256 -c - && open eak.dmg
```
Then drag EAK to Applications.

**`eak` and `eak-mcp`** come with the desktop packages from v0.2.0-rc.8 on. Without the desktop app, take the
`eak-cli-<os>-<arch>` archive of the same release and put both files in a folder on your `PATH`.
`eak --version` and **Help > About EAK** show the version, commit and build date.

Installer scripts, source builds, uninstalling and install problems: [docs/INSTALL.md](docs/INSTALL.md).

## First steps

1. Start EAK and create a project. A project is an ordinary folder on your disk.
2. Record what you know in **Requirements**: supply voltages, currents, limits.
3. Draw the schematic, or ask an agent to propose one. Run **ERC**.
4. Update the PCB from the schematic, place, route and run **DRC**.
5. Look at the board in **3D**, then export the draft manufacturing files.

From the command line:
```bash
eak new ./my-board "My board"
eak --project ./my-board info
eak --project ./my-board check all
eak --project ./my-board export-dsn board.dsn
```

## Agents and models

- **Your own coding agent.** If Claude Code or Codex is installed and signed in, it is already chosen in the
  **Agents** panel: type and send. EAK asks once before it adds its tools to that agent. OpenCode, Gemini CLI
  and Kimi Code open in a terminal. Any MCP client can use `eak-mcp`.
- **A model provider.** Sign in with OpenRouter in the browser, use a local model through Ollama or
  LM Studio, or add an API key in **Model settings** (keys stay in the operating system's credential
  store).
- **You decide.** In Propose mode an agent works on a copy and its changes wait for your review. In
  Autonomous mode it can apply non-destructive commands itself. No agent can certify its own work.

Guide for agents: [docs/AGENT_HARNESS.md](docs/AGENT_HARNESS.md). Tool reference:
[docs/ENGINEERING_API.md](docs/ENGINEERING_API.md).

## How it works

```mermaid
flowchart LR
  UI[Desktop UI] --> CMD[Engine::execute: typed, revision-checked commands]
  AGENT[Agents: eak CLI, eak-mcp] --> CMD
  CMD --> IR[(EAK-IR: one design model)]
  IR --> ENG[Engineering: netlist, placement, routing]
  IR --> VAL[Checks]
  IR --> MFG[Manufacturing files]
```

There is one design model and one way to change it. The interface, the command line and agents all send
the same commands, and every change is journalled and can be undone. Checks and calculations are plain
Rust code and give the same result every time. More: [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md);
crates: [docs/DEVELOPER_OVERVIEW.md](docs/DEVELOPER_OVERVIEW.md#repository-map).

## Development

Work on a branch and open a pull request. Builds and tests run on GitHub Actions, and 40 scenarios drive
the app in a real window there ([docs/qa/UI_EVIDENCE.md](docs/qa/UI_EVIDENCE.md)).
Rules: [AGENTS.md](AGENTS.md). Setup: [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md).
Direction: [ROADMAP.md](ROADMAP.md). Changes: [CHANGELOG.md](CHANGELOG.md).

## License

[O'Saasy License](LICENSE): free to use, modify and self-host; selling EAK itself as a hosted service is
restricted. Third-party notices: [LICENSING.md](LICENSING.md), [third_party/licenses](third_party/licenses/).
