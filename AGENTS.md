# EAK — agent working rules

These rules are subordinate to the three PDFs in `docs/source-of-truth/` (product spec, then
execution instructions, then reference-repository guide). New explicit product-owner
instructions override all of them.

## Non-negotiables
- One canonical EAK-IR (`crates/eak-core`). Never create a second design representation.
- Every design mutation goes through `eak_runtime::Engine::execute` with a typed `Command`.
  UI, CLI and AI use the same commands; no code writes project files directly.
- No Python anywhere (files, scripts, tests, build steps). `scripts/check-no-python.sh` enforces it.
- No EasyEDA/KiCad as engine or source of truth; no mandatory Freerouting.
- Unknown or unimplemented checks are never reported as passing. Verification reports must list
  `not_implemented` and `limitations`. Nothing is ever called "manufacturing-ready".
- AI never self-certifies: engineering numbers are recomputed by `eak-engineering`, and
  verification runs in `eak-validation`.
- Windows, Linux and macOS are equal targets: no platform-specific assumptions outside `cfg` blocks.

## Working loop
1. Read the affected code first. Make the smallest complete change and reuse existing modules.
2. Work on a branch and open a pull request. Never push to `main`.
3. Add a test; every bug fix needs a regression test. Builds, lint and tests run on **GitHub Actions**,
   not on your machine: push, read the CI result, and fix until every check is green.
4. Do not edit `STATUS.md` or `ROADMAP.md` in a feature pull request; maintainers update them. Put
   what changed and what is unverified in the pull request description.
5. Take rule IDs, ADR numbers and schema versions from `docs/decisions/REGISTRY.md`, and update that
   file in the same pull request.
6. Write an ADR only for a decision that changes a shared contract (below).

## Module ownership
| Area | Crate / path |
|---|---|
| IR, schema, persistence contracts | `eak-core`, `eak-runtime/{command,delta,engine,store}.rs` |
| Electronics engines | `eak-engineering`, `eak-validation`, `eak-manufacturing`, `eak-simulation` |
| Desktop app (IDE shell, EDA workspace, Terminal workspace UI) | `apps/desktop` |
| Terminal engine (PTY sessions, status, control API) | `crates/eak-terminal` |
| Agent harness (`eak` CLI, MCP server, app endpoint) | `crates/eak-harness` |
| Optional model providers, typed tools, approvals | `eak-intelligence` |
Shared-contract changes (IR types, `Command`, `CommandResponse`, report types, harness tool
envelope) need an ADR. Third-party source goes only under `third_party/licenses/` with its notices.

## Safety
Never push to anything other than `origin` (tuskinnovationsglobal/electronics-agent-kit-new-prototype), never
force-push, never commit secrets, datasheets under copyright, or API keys.
