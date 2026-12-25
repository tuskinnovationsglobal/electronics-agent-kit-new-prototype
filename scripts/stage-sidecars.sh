#!/usr/bin/env bash
# Put the built `eak` CLI and `eak-mcp` server where the Tauri bundler picks them up as sidecars, so every
# desktop installer carries them beside eak-desktop (where Settings > AI tools > Connect looks first).
#   cargo build --release -p eak-harness --bins && bash scripts/stage-sidecars.sh [release|debug]
#   then: (cd apps/desktop && npm run tauri -- build --config src-tauri/tauri.bundle.conf.json ...)
# The sidecars are declared in tauri.bundle.conf.json, not tauri.conf.json, because tauri-build refuses to
# compile the desktop crate (even for clippy and tests) while a declared sidecar is missing.
set -euo pipefail
profile="${1:-release}"
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
from="${CARGO_TARGET_DIR:-$repo/target}/$profile"
to="$repo/apps/desktop/src-tauri/binaries"
host="$(rustc -vV | sed -n 's/^host: //p')"
[ -n "$host" ] || { echo "stage-sidecars: could not read the host triple from rustc -vV" >&2; exit 1; }
case "$host" in *windows*) ext=.exe ;; *) ext="" ;; esac
mkdir -p "$to"
for b in eak eak-mcp; do
  [ -s "$from/$b$ext" ] || { echo "stage-sidecars: $from/$b$ext is missing; build eak-harness first" >&2; exit 1; }
  cp "$from/$b$ext" "$to/$b-$host$ext"
  echo "staged $b-$host$ext"
done
