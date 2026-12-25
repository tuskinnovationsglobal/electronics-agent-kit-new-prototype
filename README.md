<p align="center">
  <img src="apps/desktop/src-tauri/icons/icon.png" alt="EAK logo" width="96" height="96">
</p>

<h1 align="center">EAK — Electronics Agent Kit</h1>

<p align="center"><strong>An Accelerated Development Environment (ADE) for electronics engineering.</strong></p>

<p align="center">
A local-first, Rust-native hardware engineering environment combining schematic capture, PCB layout, deterministic electrical/physical verification, manufacturing export, and conversational multi-agent orchestration on one canonical design model.
</p>

<p align="center">
  <a href="https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/workflows/ci.yml"><img src="https://github.com/NijoP/electronics-agent-kit-new-prototype/actions/workflows/ci.yml/badge.svg?branch=main" alt="CI status on main"></a>
  <a href="https://github.com/NijoP/electronics-agent-kit-new-prototype/releases"><img src="https://img.shields.io/github/v/release/NijoP/electronics-agent-kit-new-prototype?include_prereleases&label=release" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-O'Saasy-blue" alt="License: O'Saasy"></a>
  <img src="https://img.shields.io/badge/platforms-Windows%20x64%20%7C%20Linux%20x64%20%7C%20macOS-lightgrey" alt="Platforms">
</p>

---

## Contents

1. [What is EAK?](#what-is-eak)
2. [The Engineering Problem EAK Addresses](#the-engineering-problem-eak-addresses)
3. [How EAK Works](#how-eak-works)
4. [Key Capabilities and Feature Overview](#key-capabilities-and-feature-overview)
5. [Electronics Engineering Workflows](#electronics-engineering-workflows)
6. [Software Architecture and Technical Stack](#software-architecture-and-technical-stack)
7. [Agent System and Orchestration](#agent-system-and-orchestration)
8. [AI Provider and Model Configuration](#ai-provider-and-model-configuration)
9. [Installation and Prerequisites](#installation-and-prerequisites)
10. [Platform-Specific Setup Instructions](#platform-specific-setup-instructions)
11. [Set Up EAK with Your AI Coding Agent](#set-up-eak-with-your-ai-coding-agent)
12. [First-Time Usage and Getting Started](#first-time-usage-and-getting-started)
13. [Example Engineering Workflows](#example-engineering-workflows)
14. [Current Development Status](#current-development-status)
15. [Known Limitations and Troubleshooting](#known-limitations-and-troubleshooting)
16. [Roadmap](#roadmap)
17. [Contributing and Development Setup](#contributing-and-development-setup)
18. [License](#license)

---

## What is EAK?

**EAK (Electronics Agent Kit)** is an **Accelerated Development Environment (ADE)** for electronics engineering.

Rather than bolting a generic chat window onto an existing tool or wrapping an LLM around disconnected scripts, EAK unifies:

- **For electronics engineers:** multi-sheet schematic capture, 2–16 layer PCB layout, interactive push-and-shove routing, zone pours with thermal reliefs, 2D/3D board inspection, deterministic ERC/DRC/MECH/DFM/requirements verification, and revision-bound Gerber/Excellon/BOM/CPL/STEP/Specctra/KiCad outputs.
- **For software and AI engineers:** a pure-Rust, Python-free canonical intermediate representation (`EAK-IR`), a single revision-checked command engine (`eak_runtime::Engine::execute`), an embedded Tauri v2 + React/TypeScript desktop UI, a headless `eak` CLI, an `eak-mcp` stdio server, persistent project memory, and pluggable native LLM and external CLI agent orchestration.

Every participant—human engineer, desktop UI, CLI, MCP client, or AI agent—reads and mutates the exact same canonical project state.

---

## The Engineering Problem EAK Addresses

Hardware development typically fragments across incompatible tools:

- Schematic capture, PCB layout, BOM spreadsheets, datasheet PDFs, tolerance calculations, and simulation scripts live in separate silos with manual synchronization.
- Generic AI assistants operate outside the live design state: they hallucinate pin numbers, invent DRC/ERC passes, or emit unvalidated edits without revision control.
- Missing engineering inputs (undeclared net currents, unverified footprints, unknown component heights) are often silently defaulted to passing values.

EAK addresses these failure modes with four architectural guarantees:

1. **One canonical design model (`EAK-IR`).** Schematic, PCB, stack-up, constraints, requirements, and library definitions live in `crates/eak-core` and are stored in plain, inspectable project folders on disk.
2. **One mutation path (`Engine::execute`).** Every design edit—whether from a mouse drag in the UI, a CLI call, or an AI tool call—is a typed `Command` validated against `expected_revision` with full undo/redo and operation journaling.
3. **Deterministic, fail-closed verification.** AI models never certify their own engineering work. Rules in `eak-validation` and calculations in `eak-engineering` run deterministically in Rust; missing inputs yield `UNKNOWN` or `BLOCKED`, never `PASS`, and every report explicitly lists `not_implemented` and `limitations`.
4. **Local-first ownership.** No cloud account is required, no telemetry lock-in exists, and API keys stay in the operating system credential store.

---

## How EAK Works

```
User / UI / CLI / Agent
        │
        ▼  (Typed, revision-checked Command)
eak_runtime::Engine::execute
        │
        ├──► Updates canonical EAK-IR (crates/eak-core) + increments revision
        ├──► Records delta + actor in operation journal
        └──► Emits revision notification to Desktop / Agents
                │
                ├──► eak-engineering (netlist, copper, impedance, pathres, placer, router, scene3d, specctra)
                ├──► eak-validation  (ERC, DRC-001..033, MECH, DFM, FP/PP checks, requirements trace)
                ├──► eak-manufacturing (Gerber RS-274X, Excellon, BOM, CPL, IPC-D-356, STEP AP214)
                └──► eak-simulation  (ngspice netlist generation & simulation)
```

In **Propose mode** (`g4-proposal.json`), agent mutations run against an isolated sandbox copy of the project, compute affected object IDs and ERC/DRC deltas, and await explicit engineer approval before touching the authoritative project revision.

---

## Key Capabilities and Feature Overview

| Domain | Implemented Capabilities |
|---|---|
| **Requirements & Domain** | Structured `RequirementSet` (value, unit, status, owner, source, conflict tracking), deterministic domain classification (`eak-engineering::domain`), executable traceability (`DRC-031`) binding rails, voltages, currents, and `NetClass::target_z0_ohm` to validation rules |
| **Schematic Capture** | Multi-sheet editor, component placement, wires, junctions, net labels, power ports, buses and bus entries, off-page connectors, annotation, mirroring/rotation |
| **PCB Layout & Routing** | 2–16 layer stack-up, flattened arc outlines (`Board::outline_path()`), cutouts and keep-out/constraint regions, constructive auto-placer (4 rotations + cutout/region avoidance), multilayer grid router + coupled differential-pair routing, interactive push-and-shove/walkaround routing, adaptive copper zone fills with 45° thermal relief spokes and solid-connect mode |
| **2D / 3D & Mechanical** | 2D Canvas2D renderer, 3D Three.js board viewer with cross-probing and cutout rendering, explicit `height_unknown` fallback reporting, pure-Rust ISO-10303-21 AP214 `.step` assembly export (`eak-manufacturing::step`) |
| **Verification (Fail-Closed)** | ERC (`ERC-001..025`), DRC (`DRC-001..033` including IPC-2221 track/via current, `DRC-028` DC voltage drop, `DRC-029` IEC-style creepage/clearance, `DRC-030` thermal power density, `DRC-031` requirements traceability, `DRC-032` zone-to-zone clearance, `DRC-033` allowed via spans), MECH (`MECH-001..004`), DFM (`DFM-001..010`), footprint (`FP-001..010`) and pin-to-pad (`PP-001..`) checks |
| **Interchange & Ecosystem** | Pure-Rust Specctra `.dsn` export and `.ses` import (`eak-engineering::specctra` + `eak export-dsn` / `eak import-ses`), bidirectional KiCad `.kicad_sym`, `.kicad_mod`, `.kicad_pcb`, and `.kicad_sch` sync (`eak-library::kicad`, `kicad_project`), pluggable `LiveDistributorAdapter` & `DatasheetAdapter` |
| **Manufacturing Outputs** | Revision-bound draft packages: Gerber RS-274X (with X2 attributes), Excellon drill (`PTH`/`NPTH`), BOM (CSV/XLSX), CPL, IPC-D-356/JSON netlists, schematic PDF/SVG, SHA-256 manifest, and CI differential verification |
| **Agents, Files & Terminal** | Conversational multi-turn Agents workspace with live step-by-step execution timeline, VS Code-style project `Files` explorer, chat file/screenshot attachments, persistent project memory (`crates/eak-harness/src/memory.rs`), WEFT agent-to-agent bus, embedded PTY terminal (`eak-terminal`), `eak` CLI, and `eak-mcp` stdio server |

---

## Electronics Engineering Workflows

| Stage | Workflow | Current EAK State | Engineering Guarantee |
|---|---|---|---|
| 1. Requirements & intent | Capture rails, interfaces, mechanical bounds, and project brief | **Available** | Agents cannot mark requirements `CONFIRMED` or `NOT_APPLICABLE` |
| 2. Component & library | Search local SQLite/built-in/KiCad libraries, verify footprints & pin maps | **Available** (live distributor adapters pluggable via `LiveDistributorAdapter`) | Unverified footprints (`FP-001..010`) block release gates |
| 3. Schematic capture | Multi-sheet capture, power ports, buses, annotation | **Available** | UI, CLI, and agents mutate identical object IDs via `Engine::execute` |
| 4. Connectivity (ERC) | Unconnected pins, driver conflicts, undriven inputs, power/rating checks | **Available** | ERC gate guards PCB synchronization |
| 5. Placement & routing | Interactive push-and-shove, 2–16 layer routing, diff pairs, zone fills | **Available (with documented scope limits)** | Shared derived `BoardGeometry` feeds DRC, 2D, and 3D |
| 6. DRC & engineering checks | Clearance matrix, net-pair rules, current, DC drop, IEC clearance, thermal density | **Available** | Missing inputs yield `UNKNOWN` or `BLOCKED`, never `PASS` |
| 7. 2D / 3D & STEP | Board inspection, cross-probing, cutouts, `.step` AP214 export | **Available** | Unknown `body_height` parts are listed explicitly in `StepExportReport` |
| 8. Manufacturing export | Gerber, drill, BOM, CPL, IPC-D-356/JSON netlists, schematic PDF/SVG | **Available as DRAFT** | No physical board has been fabricated from EAK yet; treat exports as drafts |
| 9. Agent orchestration | Natural-language engineering via native providers or external CLIs | **Available** | Design files never change outside `Engine::execute`; propose mode gates edits |

---

## Software Architecture and Technical Stack

```mermaid
flowchart LR
  UI[Desktop UI: React + TypeScript in Tauri v2] --> CMD[Typed Commands: eak-runtime Engine]
  AGENT[Agents: Native Loop / eak CLI / eak-mcp] --> CMD
  CMD --> IR[(EAK-IR: eak-core)]
  IR --> ENG[eak-engineering: Geometry, Netlist, Placer, Router, Specctra]
  IR --> VAL[eak-validation: ERC / DRC-001..033 / MECH / DFM / Requirements]
  IR --> MFG[eak-manufacturing: Gerber / Excellon / BOM / CPL / STEP]
  IR --> SIM[eak-simulation: ngspice]
```

| Crate / App | Responsibility |
|---|---|
| `crates/eak-core` | Canonical `EAK-IR` design model, S-expression parser (`sexpr`), KiCad import, `RequirementSet`, schema migration (`v1` → `v11`) |
| `crates/eak-runtime` | `Engine::execute` command engine, deltas, undo/redo, revisioning, project store, property invariant tests |
| `crates/eak-engineering` | Deterministic physical/electrical calculations, netlist builder, constructive placer, multilayer/diff-pair router, zone copper fills, 3D scene, Specctra `.dsn`/`.ses` |
| `crates/eak-validation` | ERC, DRC (`DRC-001..033`), MECH, DFM, footprint/pin-pad checks, executable requirements traceability (`requirements.rs`) |
| `crates/eak-manufacturing` | Gerber RS-274X, Excellon, BOM/XLSX, CPL, IPC-D-356, ISO-10303-21 AP214 `.step`, SHA-256 manifest, distributor OpenAPI client |
| `crates/eak-simulation` | `ngspice` netlist generation and execution |
| `crates/eak-library` | Native SQLite part DB, `PartSource` resolver, KiCad `.kicad_sym`/`.kicad_mod`/`.kicad_pcb`/`.kicad_sch` sync, `LiveDistributorAdapter` |
| `crates/eak-terminal` | Embedded PTY terminal spaces and control API |
| `crates/eak-harness` | `eak` CLI, `eak-mcp` stdio server, persistent conversations, project memory, WEFT orchestration |
| `crates/eak-agents` | External coding-agent CLI adapters and capability probing |
| `crates/eak-intelligence` | Native LLM provider adapters, typed tool dispatch, approval gates |
| `apps/desktop` | Tauri v2 desktop application (`src-tauri` Rust backend, `src` React 19 + TypeScript + Three.js + xterm.js UI) |

### Architectural Invariants Enforced in CI

- **Headless SDK & crate-layering boundary (`scripts/check-engine-boundary.sh`):** Core crates (`eak-core`, `eak-engineering`, `eak-validation`, `eak-manufacturing`, `eak-runtime`) cannot depend on `tauri`, `eak-desktop`, `eak-terminal`, `eak-intelligence`, or `eak-agents`, and desktop IPC handlers cannot mutate project files outside `Engine::execute`. See [docs/architecture/HEADLESS_SDK_BOUNDARY.md](docs/architecture/HEADLESS_SDK_BOUNDARY.md).
- **Python-free policy (`scripts/check-no-python.sh`):** Pure Rust + TypeScript stack with zero Python runtime dependencies.
- **Real-window UI evidence (`.github/workflows/ui-evidence.yml`):** 39 scenarios drive the app in a real window under Xvfb ([docs/qa/UI_EVIDENCE.md](docs/qa/UI_EVIDENCE.md)).
- **Golden-corpus & differential verification (`.github/workflows/golden-corpus.yml`):** Fuzzes 660+ randomized commands, checks golden validation latency budgets, and cross-checks Gerber/Excellon/IPC-D-356 outputs against an independent clean-room reference parser.

---

## Agent System and Orchestration

EAK distinguishes between two agent integration models via a unified capability contract:

1. **Native model providers (`eak-intelligence` + `eak-harness`):**
   - Multi-turn persistent conversations stored outside authoritative EDA design files, surviving app restarts.
   - Live step-by-step execution timeline showing tool calls, design proposals, approvals, and revision updates.
   - Project-wide persistent memory (`crates/eak-harness/src/memory.rs`) and project `Files` explorer + chat attachment context.
   - Modes: **Propose (manual apply)** (default safe mode) and **Autonomous (scoped)** (non-destructive engineering commands applied through `Engine::execute` with live revision sync).
2. **External coding-agent runtimes (`eak-agents`):**
   - Probes installed CLIs (**Claude Code**, **Codex**, **OpenCode**, **Gemini CLI**, **Kimi Code**) and reports honest installation, authentication, MCP, and interactive send capabilities without faking unsupported controls.

---

## AI Provider and Model Configuration

Configured in **Model settings** or directly from the **Agents** workspace header. API keys are stored in the OS credential store and are never written to project files, conversation journals, or logs.

Implemented provider adapters in `crates/eak-intelligence/src/provider/catalog.rs`:

- **Cloud (API key):** OpenAI, Anthropic, Google Gemini, OpenRouter, Mistral, Groq, xAI, DeepSeek, Cerebras, Together AI, Fireworks AI, NVIDIA NIM.
- **Local:** Ollama (`http://localhost:11434`), LM Studio (`http://localhost:1234/v1`).
- **Custom endpoints:** Custom OpenAI-compatible (`/chat/completions`), Custom Anthropic-compatible (`/v1/messages`).
- **Not yet implemented (explicitly marked unavailable in UI):** Google Vertex AI, Amazon Bedrock, Azure OpenAI.

---

## Installation and Prerequisites

### A. Prerequisites (Verified Against Repository Manifests and CI)

If you install a **prebuilt GitHub release**, you only need the OS desktop runtime (WebView2 on Windows, WebKitGTK 4.1 on Linux, standard macOS on macOS). To **build or develop from source**, install the prerequisites below first:

| Dependency | Required Version | Why It Is Needed | Platform |
|---|---|---|---|
| **Git** | Any recent 2.x | Cloning source repository and submodules/history | Windows, Linux, macOS |
| **Rust toolchain (`rustup`, `cargo`, `rustc`)** | `1.80+` (`rust-version = "1.80"` in `Cargo.toml`; CI uses `stable` with `rustfmt`, `clippy`) | Compiles all 12 Rust crates and Tauri backend | Windows (MSVC host), Linux, macOS |
| **Node.js & npm** | `20.19+`, `22.12+`, or `24.x` (`21.x` rejected by `scripts/build.ps1`; CI uses `24`) | Builds React 19 / Vite 8 frontend (`apps/desktop`) | Windows, Linux, macOS |
| **VS Build Tools (C++ workload) + Windows SDK** | VS 2022 / Build Tools with MSVC v143+ & Windows 10/11 SDK | Native Rust/C++ linking and Tauri Windows build | Windows 10/11 x64 |
| **Microsoft Edge WebView2 Runtime** | Evergreen Runtime | Renders Tauri v2 desktop window on Windows (auto-fetched by NSIS installer if missing) | Windows 10/11 x64 |
| **Linux Tauri system libraries** | `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, `libdbus-1-dev`, `pkg-config` (plus `libssl-dev` if needed) | Compiles and runs Tauri v2 + WebKitGTK on Linux | Linux x86_64 (Debian/Ubuntu) |
| **Xcode Command Line Tools** | Current for macOS version | Apple Clang linker, SDKs, and `.app`/`.dmg` bundling | macOS (Apple Silicon `aarch64` & Intel `x86_64`) |
| **ngspice** *(optional)* | Any system `ngspice` binary on `PATH` | Runs circuit simulation (`eak-simulation`); EAK works without it | Windows, Linux, macOS |

### B. `git clone` Clarification

Cloning the repository (`git clone ...`) **only downloads the source code**. It does **not**:
- Install Rust, Node.js, C++ toolchains, or WebKitGTK/WebView2 prerequisites.
- Install npm packages (`apps/desktop/node_modules`).
- Compile `eak-desktop` or `eak` / `eak-mcp`.
- Configure shortcuts or desktop integrations.

Choose one of two paths:
1. **End-user packaged release (fastest, no compiler needed):** Download the verified GitHub release binary for your OS, verify its `SHA256SUMS` hash, and run it.
2. **Developer / source build:** Install prerequisites from Section A, run `npm ci` in `apps/desktop`, and run `scripts/build.ps1` (Windows) or `scripts/build.sh` (Linux/macOS) or `npm run tauri dev`.

### C. Existing Installation Scripts Reference

All existing scripts are preserved in the repository. Inspect their status and constraints before running them:

| Script | Platform | Purpose | Prerequisites | Current Status & Known Behavior |
|---|---|---|---|---|
| `install.ps1` | Windows 10/11 x64 | Root entry point (`auto` / `prebuilt` / `source`) | PowerShell 5.1+ | `auto` installs the newest GitHub release (release candidates included) through `scripts/install.ps1`; it builds from source only when no release is published. `$env:EAK_STABLE='1'` takes final releases only; `$env:EAK_INSTALL_MODE='source'` forces a source build. |
| `install.sh` | Linux x86_64, macOS | Root entry point (`auto` / `prebuilt` / `source`) | `bash`, `curl` | Same behaviour through `scripts/install.sh`; `--stable` takes final releases only, `--source` forces a source build. |
| `scripts/install.ps1` | Windows 10/11 x64 | Downloads the newest release's NSIS installer, checks SHA-256, installs to `%LOCALAPPDATA%\EAK`, puts `eak` and `eak-mcp` on `PATH`, removes the older copy a source install left in `%LOCALAPPDATA%\Programs\EAK` | PowerShell 5.1+, internet access | **Verified in CI** (behaviour in `ci.yml`, real assets smoke-tested in `release.yml`). Unsigned build triggers SmartScreen prompt on first run. |
| `scripts/install.sh` | Linux x86_64, macOS | Downloads the newest release's AppImage/deb/dmg, checks SHA-256, puts `eak` and `eak-mcp` in `~/.local/bin`, removes an older source install | `bash`, `curl`, `sha256sum`/`shasum` | **Verified in CI** (behaviour in `ci.yml`, real assets smoke-tested in `release.yml`). |
| `scripts/install.cmd` | Windows CMD | Wrapper invoking `scripts/install.ps1` | Windows CMD + PowerShell | **Partially verified** (delegates to `scripts/install.ps1`). |
| `scripts/install-source.ps1` | Windows 10/11 x64 | Clones/fetches source and runs `scripts/build.ps1` | ≥12 GB free disk, ≥3 GB RAM+pagefile, VS Build Tools + WebView2 (prompts UAC if missing) | **Known issues:** First Rust compile takes 10–25+ min; fails on <3 GB RAM+pagefile unless `EAK_ALLOW_LOW_MEMORY=1`; requires UAC approval if installing Build Tools/WebView2. |
| `scripts/install-source.sh` | Linux, macOS | Clones/fetches source and runs `scripts/build.sh` | ≥10 GB free disk, `sudo` for apt packages on Linux (unless `EAK_SKIP_SYSTEM_DEPS=1`) | **Known issues:** Fails on non-Debian/non-Homebrew setups if `EAK_SKIP_SYSTEM_DEPS=1` is not set and Tauri libs are missing. |
| `scripts/build.ps1` | Windows 10/11 x64 | Builds `eak-desktop.exe` (and optional NSIS bundle) from a local clone | Rust `1.80+` MSVC, Node `20.19+`/`22.12+`/`24`, VS Build Tools C++ | **Verified** (used by `install-source.ps1`). Rejects Node 21.x and non-AMD64 Windows. |
| `scripts/build.sh` | Linux, macOS | Builds `eak-desktop` (and optional `.deb`/`.AppImage`/`.dmg`) from a local clone | Rust `1.80+`, Node `20.19+`/`22.12+`/`24`, Tauri OS libs | **Verified** (used by `install-source.sh` and `release.yml`). |

---

## Platform-Specific Setup Instructions

### Prebuilt Release Artifacts (Recommended for Users)

**Quickest:** one command installs the latest release, release candidates included, after checking its SHA-256:

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/NijoP/electronics-agent-kit-new-prototype/main/install.ps1 | iex
```
```bash
# Linux and macOS
curl -fsSL https://raw.githubusercontent.com/NijoP/electronics-agent-kit-new-prototype/main/install.sh | bash
```

Every desktop package contains the app, the `eak` command line and the `eak-mcp` server; the CLI archive is for machines without the desktop app. `eak --version` and **Help > About EAK** show the release, commit and build date. All packaged binaries are **unsigned**: always verify `SHA256SUMS` before running. The manual steps below look up the latest release first ([all releases](https://github.com/NijoP/electronics-agent-kit-new-prototype/releases)).

| Platform | Desktop Package | CLI & MCP Archive |
|---|---|---|
| Linux x86_64 (Debian/Ubuntu) | `eak-linux-x86_64.deb` | `eak-cli-linux-x86_64.tar.gz` |
| Linux x86_64 (AppImage) | `eak-linux-x86_64.AppImage` | `eak-cli-linux-x86_64.tar.gz` |
| Windows 10/11 x64 | `eak-windows-x86_64-setup.exe` | `eak-cli-windows-x86_64.zip` |
| macOS Apple Silicon | `eak-macos-aarch64.dmg` | `eak-cli-macos-aarch64.tar.gz` |
| macOS Intel | `eak-macos-x86_64.dmg` | `eak-cli-macos-x86_64.tar.gz` |

#### Windows 10/11 x64

1. **Install prerequisites (for prebuilt):** Ensure PowerShell 5.1+ is available (built into Windows 10/11). WebView2 Runtime is installed automatically by the NSIS setup if absent.
2. **Download, verify SHA-256, and install:**
   ```powershell
   cd $env:TEMP
   $tag = (Invoke-RestMethod 'https://api.github.com/repos/NijoP/electronics-agent-kit-new-prototype/releases?per_page=1')[0].tag_name
   Invoke-WebRequest "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$tag/eak-windows-x86_64-setup.exe" -OutFile eak-windows-x86_64-setup.exe
   Invoke-WebRequest "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$tag/SHA256SUMS" -OutFile SHA256SUMS
   $want = ((Select-String -Path SHA256SUMS -Pattern '[ *]eak-windows-x86_64-setup\.exe$').Line -split '\s+')[0]
   if ((Get-FileHash .\eak-windows-x86_64-setup.exe -Algorithm SHA256).Hash -ne $want) { throw 'checksum mismatch: do not run this file' }
   .\eak-windows-x86_64-setup.exe
   ```
   Installs per-user into `%LOCALAPPDATA%\EAK`. Uninstall via **Settings > Apps > EAK**.
3. **Or build from source:**
   ```powershell
   # Verify prerequisites:
   rustc --version; cargo --version; node --version; npm --version
   git clone https://github.com/NijoP/electronics-agent-kit-new-prototype.git
   cd electronics-agent-kit-new-prototype
   powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1
   ```
   Start the built app: `.\target\release\eak-desktop.exe`.

#### Linux x86_64 (Debian / Ubuntu)

1. **Install system prerequisites:**
   ```bash
   sudo apt-get update
   sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev pkg-config
   ```
2. **Install prebuilt `.deb`:**
   ```bash
   cd "$(mktemp -d)"
   TAG=$(curl -fsSL 'https://api.github.com/repos/NijoP/electronics-agent-kit-new-prototype/releases?per_page=1' | grep -o '"tag_name": *"[^"]*"' | cut -d'"' -f4)
   curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/eak-linux-x86_64.deb"
   curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/SHA256SUMS"
   grep ' eak-linux-x86_64.deb$' SHA256SUMS | sha256sum -c -
   sudo apt install --reinstall ./eak-linux-x86_64.deb
   eak-desktop
   ```
   Or **AppImage**:
   ```bash
   mkdir -p ~/Applications && cd ~/Applications
   TAG=$(curl -fsSL 'https://api.github.com/repos/NijoP/electronics-agent-kit-new-prototype/releases?per_page=1' | grep -o '"tag_name": *"[^"]*"' | cut -d'"' -f4)
   curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/eak-linux-x86_64.AppImage"
   curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/SHA256SUMS"
   grep ' eak-linux-x86_64.AppImage$' SHA256SUMS | sha256sum -c -
   chmod +x eak-linux-x86_64.AppImage
   ./eak-linux-x86_64.AppImage
   ```
3. **Or build from source:**
   ```bash
   rustc --version && cargo --version && node --version && npm --version
   git clone https://github.com/NijoP/electronics-agent-kit-new-prototype.git
   cd electronics-agent-kit-new-prototype
   ./scripts/build.sh
   ./target/release/eak-desktop
   ```

#### macOS (Apple Silicon `aarch64` or Intel `x86_64`)

1. **Install prerequisites (for source builds):** `xcode-select --install`, Rust (`rustup`), Node.js (`20.19+`, `22.12+`, or `24`).
2. **Install prebuilt `.dmg`:**
   ```bash
   cd "$(mktemp -d)"
   TAG=$(curl -fsSL 'https://api.github.com/repos/NijoP/electronics-agent-kit-new-prototype/releases?per_page=1' | grep -o '"tag_name": *"[^"]*"' | cut -d'"' -f4)
   ARCH=$(uname -m | sed 's/arm64/aarch64/')
   curl -fLo eak.dmg "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/eak-macos-$ARCH.dmg"
   curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/SHA256SUMS"
   echo "$(grep " eak-macos-$ARCH.dmg$" SHA256SUMS | cut -d' ' -f1)  eak.dmg" | shasum -a 256 -c -
   mkdir mnt && hdiutil attach eak.dmg -nobrowse -readonly -mountpoint ./mnt
   ditto ./mnt/EAK.app /Applications/EAK.app
   hdiutil detach ./mnt
   xattr -dr com.apple.quarantine /Applications/EAK.app 2>/dev/null || true
   open -a EAK
   ```
3. **Or build from source:**
   ```bash
   git clone https://github.com/NijoP/electronics-agent-kit-new-prototype.git
   cd electronics-agent-kit-new-prototype
   ./scripts/build.sh
   open ./target/release/bundle/macos/EAK.app
   ```

#### `eak` CLI and `eak-mcp` Server

```bash
mkdir -p ~/.local/bin && cd "$(mktemp -d)"
TAG=$(curl -fsSL 'https://api.github.com/repos/NijoP/electronics-agent-kit-new-prototype/releases?per_page=1' | grep -o '"tag_name": *"[^"]*"' | cut -d'"' -f4)
curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/eak-cli-linux-x86_64.tar.gz"
curl -fLO "https://github.com/NijoP/electronics-agent-kit-new-prototype/releases/download/$TAG/SHA256SUMS"
grep ' eak-cli-linux-x86_64.tar.gz$' SHA256SUMS | sha256sum -c -
tar -xzf eak-cli-linux-x86_64.tar.gz -C ~/.local/bin eak eak-mcp
eak --version
```

---

## Set Up EAK with Your AI Coding Agent

If you already use an AI coding agent (such as **Claude Code**, **Codex**, **Antigravity**, or **OpenCode**), you can ask it to inspect the repository, verify prerequisites, and set up EAK using the single-line prompt below:

```text
Read the EAK README and repository setup documentation, inspect the current environment, identify and install all required prerequisites for this operating system, configure the project using the appropriate verified installation procedure, preserve existing user data and settings, run the available setup checks, and report any remaining manual steps or installation failures without skipping them.
```

> **Note:** Coding agents cannot silently bypass OS security prompts. Installing system packages (`apt`, Xcode CLT, Visual Studio Build Tools, WebView2) or modifying system paths may require your explicit administrator/UAC/sudo approval.

---

## First-Time Usage and Getting Started

1. **Launch EAK** (`eak-desktop` / Start Menu / `/Applications/EAK.app`).
2. **Create or open a project folder** from **Home**. Projects are stored as plain folders on disk (`project.eak.json` + companion artifacts).
3. **Manage project files** in the left sidebar **Files** explorer (folders, notes, datasheets, PDFs, images, source files).
4. **Configure an AI provider** in **Model settings** (or directly from the **Agents** header): pick a provider (e.g., OpenAI, Anthropic, Google Gemini, NVIDIA NIM, Ollama), enter your API key (saved in the OS keyring), and select a model.
5. **Use the Agents workspace** (`m3-conversational-agents.json`):
   - Describe your engineering goal in natural language and attach datasheets or screenshots if needed.
   - Follow the live step-by-step execution timeline as the agent inspects the project, checks requirements, and executes read-only tools.
   - Review proposed design mutations in **Propose (manual apply)** mode (or run non-destructive steps in **Autonomous (scoped)** mode).
6. **Capture and verify the design** across **Schematic**, **Checks (ERC)**, **PCB**, **3D**, and **Manufacturing**.

---

## Example Engineering Workflows

### 1. Guided Schematic-to-PCB Flow
1. Record supply rails and safety voltage in **Home / Requirements** (`SetRequirementField`) and run `ClassifyDomain`.
2. Place components and wire nets in **Schematic** (`PlaceSymbol`, `AddWire`, `AddLabel`), then run **ERC** (`eak check erc`).
3. Synchronize schematic to PCB (`SyncSchematicToPcb`) after ERC passes.
4. Define the board outline, place footprints, route tracks/differential pairs, pour zones, and run **DRC** (`eak check drc`).
5. Inspect the 3D view and export draft Gerber, Excellon, BOM, CPL, and `.step` outputs.

### 2. External Specctra & KiCad Interoperability
```bash
# Export current PCB revision to Specctra .dsn for an external router
eak --project /path/to/project export-dsn board.dsn

# Import routed .ses tracks and vias back through Engine::execute at revision REV
eak --project /path/to/project import-ses 12 board.ses
```

---

## Current Development Status

| Capability | Status | Notes |
|---|---|---|
| Canonical `EAK-IR`, `Engine::execute`, undo/redo, schema v1–v11 | **Available** | Verified in CI + property-based fuzzer (`property_invariants.rs`) |
| Schematic capture, ERC (`ERC-001..025`), ECO sync | **Available** | Verified in CI + real-window Xvfb tests |
| PCB layout, interactive routing, zone fills, DRC (`DRC-001..033`) | **Available** | Verified in CI + real-window Xvfb tests |
| Executable requirements traceability, IEC clearance (`DRC-029`), thermal density (`DRC-030`) | **Available** | Verified in CI (`eak-validation::requirements::tests`) |
| 2D Canvas2D + 3D board viewer + STEP AP214 export (`step.rs`) | **Available** | Unknown `body_height` parts reported in `StepExportReport` |
| Manufacturing exports (Gerber, Excellon, BOM, CPL, IPC-D-356) | **Available as DRAFT** | Differential verification in CI; no physical board fabricated yet |
| Specctra `.dsn`/`.ses`, bidirectional KiCad `.kicad_pcb`/`.kicad_sch` | **Available** | Pure-Rust S-expression export/import; losses reported explicitly |
| Conversational Agents workspace, live timeline, project memory, Files explorer, attachments | **Available** | Verified in CI + real-window Xvfb tests |
| Pluggable live distributor/datasheet adapter (`LiveDistributorAdapter`) | **Experimental** | Tested with deterministic mocks in CI; requires user API credentials |
| External CLI agent runtimes (Claude Code, Codex, OpenCode, Gemini CLI, Kimi Code) | **Experimental** | Capability-probed per host; tested with mock binaries in CI |
| Multilayer via-transition autorouter across split planes | **In Development** | Basic multilayer/diff-pair routing works; advanced split-plane optimization ongoing |
| Code-signed / notarized installers & Windows/Linux ARM64 builds | **Planned** | Current releases are unsigned x86_64 (and macOS `aarch64`) |
| Google Vertex AI, Amazon Bedrock, Azure OpenAI providers | **Planned** | Explicitly marked unimplemented in provider catalog |

---

## Known Limitations and Troubleshooting

- **Unsigned installers (Windows SmartScreen / macOS Gatekeeper):** Pre-release binaries are unsigned. Always verify `SHA256SUMS` before executing, and review OS security prompts rather than bypassing them blindly.
- **Node.js version errors (`scripts/build.ps1` / `npm ci`):** Vite 8 requires Node.js `20.19+`, `22.12+`, or `24.x`. Node `21.x` is not supported.
- **Windows source build failures:** Ensure Visual Studio Build Tools with **Desktop development with C++** and a **Windows 10/11 SDK** are installed, and at least **12 GB** of free disk space is available. Low-memory machines (<3 GB RAM+pagefile) need `EAK_BUILD_JOBS=1` and `EAK_ALLOW_LOW_MEMORY=1`.
- **Linux WebKitGTK build errors:** Run `sudo apt-get install -y libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libdbus-1-dev pkg-config` before building.
- **Which version do I have?** Run `eak --version` or open **Help > About EAK**. An old `eak` on `PATH` usually means an EAK that no installer recorded: the installer names it and leaves it for you to remove.
- **Missing `ngspice`:** Simulation tools report `SimulatorUnavailable` cleanly without affecting schematic, PCB, or ERC/DRC workflows.

---

## Roadmap

| Horizon | Focus |
|---|---|
| **Short-term** | Expand differential verification corpus, refine multilayer split-plane autorouting |
| **Medium-term** | Signed/notarized installers, Linux/Windows ARM64 packages, live distributor credentials UI, Vertex AI / Bedrock / Azure OpenAI adapters |
| **Long-term** | Physical hardware bring-up validation against EAK manufacturing packages |

Detailed tracking: [ROADMAP_EXECUTION.md](ROADMAP_EXECUTION.md), [ROADMAP.md](ROADMAP.md), [STATUS.md](STATUS.md), [FEATURE_MATRIX.md](FEATURE_MATRIX.md), [CHANGELOG.md](CHANGELOG.md).

---

## Contributing and Development Setup

1. Fork or branch from `main` (never commit directly to `main`).
2. Run the verification suite (all PRs are verified on GitHub Actions):
   ```bash
   cargo fmt --all -- --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   cargo test --workspace --locked
   (cd apps/desktop && npm ci && npm run typecheck && npm test)
   bash scripts/check-no-python.sh
   bash scripts/check-engine-boundary.sh --self-test
   bash scripts/check-engine-boundary.sh
   bash scripts/check-release-docs.sh
   bash scripts/check-status-evidence.sh
   ```
3. See [CONTRIBUTING.md](CONTRIBUTING.md), [AGENTS.md](AGENTS.md), [docs/DEVELOPMENT.md](docs/DEVELOPMENT.md), and [TESTING.md](TESTING.md).

---

## License

Licensed under the [O'Saasy License](LICENSE) (`LicenseRef-OSaasy` — free to use, modify, and self-host; commercial SaaS resale of EAK itself is restricted). Third-party notices: [third_party/licenses/](third_party/licenses/), [LICENSING.md](LICENSING.md).
