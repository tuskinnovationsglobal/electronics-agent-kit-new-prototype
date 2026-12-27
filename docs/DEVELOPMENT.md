# Development

Rules: `AGENTS.md`. Tests by level: `TESTING.md`. Decisions: `docs/decisions/`. Problems: `docs/TROUBLESHOOTING.md`.

## Prerequisites
- Stable Rust 1.80+ (the locked dependencies may need a newer stable), Node.js 20.19+ or 22.12+ with npm (Vite 8).
- Linux (Debian/Ubuntu): `build-essential pkg-config libwebkit2gtk-4.1-dev libgtk-3-dev libdbus-1-dev libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev curl wget file`.
  Other distributions: <https://v2.tauri.app/start/prerequisites/#linux> (`docs/INSTALL.md` lists the names the installer uses).
- macOS: Xcode command-line tools. Windows: WebView2 and, for `scripts/build.ps1` and the installer, the **MSVC** toolchain
  (Visual Studio Build Tools, "Desktop development with C++", Windows SDK, rustup `x86_64-pc-windows-msvc`). The older GNU/MinGW setup
  (`source scripts/env.sh` in Git Bash) is only for testing the core crates; it cannot build the desktop app.
- No Python anywhere (`scripts/check-no-python.sh`).

## Build the desktop app
```bash
./scripts/build.sh       # Linux / macOS
.\scripts\build.ps1      # Windows PowerShell
```
Checks the prerequisites, runs `npm ci` (lockfile), then **one** `npm run tauri -- build` (Tauri's `beforeBuildCommand`
builds the frontend, then cargo `--release --locked`), and prints the artifact path (Linux `target/release/eak-desktop`,
Windows `target\release\eak-desktop.exe`, macOS `target/release/bundle/macos/EAK.app`). `EAK_BUNDLES=deb,appimage`
(Linux) or `-Bundles nsis` (Windows) also produce packages; `EAK_BUILD_JOBS` limits cargo parallelism (default from RAM).
Do not use a bare `cargo build --release` for the app: it skips the frontend build. The one-command installers
(`install.sh`, `install.ps1`) run these same scripts on a fresh checkout; `scripts/release-build.sh` is the separate
Linux `.deb`/AppImage release build. Both are **code-reviewed only, never run**.

## Run and check (optional; pull requests are judged by CI)
```bash
cd apps/desktop && npm ci && npm run tauri dev
cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace --release
bash scripts/check-no-python.sh && (cd apps/desktop && npm test)
```
Low-memory machines: `docs/dev/LOW_MEMORY_DEVELOPMENT.md`, `scripts/ci-local.sh`.

## CI (GitHub Actions)
Builds and tests run on GitHub Actions, not on developer machines. CI is the evidence that counts.
- `windows.yml` (every pull request and push to `main`): the only automatic check for now, by the owner's
  instruction of 2026-12-26. It runs the policy scripts, frontend typecheck, tests and build, fmt, clippy and the
  workspace tests on Windows. The Linux and macOS workflows below start by hand only.
- `ci.yml` (by hand for now): `linux` (Python-free check, engine-boundary check,
  release-doc and status-evidence checks, frontend typecheck and tests, UI inventory diff, frontend
  build, fmt, clippy, workspace tests), `render-qa` (PCB canvas pixel-diff snapshots, picking, a large-board benchmark and pictures of the 3D view, in Chrome under Xvfb) and `cross-platform`
  (frontend build, clippy and workspace tests on Windows; also macOS arm64 and x64 on `main`).
- `ui-evidence.yml` (by hand for now): builds the app, drives data-driven
  scenarios in a real window under Xvfb and uploads screenshots. Not a required check. How to add a
  scenario: `docs/qa/UI_EVIDENCE.md`. `STATUS.md` and `README.md` may cite only
  scenarios it runs (`scripts/check-status-evidence.sh`).
- `release.yml` (version tag or manual): builds unsigned bundles and the `eak` CLI from a commit whose
  `ci` run is green, checksums them and publishes a GitHub Release with a provenance file.

Add or change a workflow only as part of a reviewed goal; never weaken a check to make it pass.

## Adding a workspace
Drop `apps/desktop/src/workspaces/<name>.workspace.tsx` that calls `registerWorkspace`
(`apps/desktop/src/workspaces/README.md`). The Terminal, Agents and 3D viewer workspaces are
registered this way.

## Third-party code
Only under `third_party/licenses/` with notices; see `docs/LICENSES_AND_ATTRIBUTION.md`.
