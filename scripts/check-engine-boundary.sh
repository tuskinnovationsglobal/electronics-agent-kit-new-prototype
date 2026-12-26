#!/usr/bin/env bash
# Engine-boundary scan (AGENTS.md "no code writes project files directly"; ADR-0039).
# The desktop IPC layer may write a project folder only through `Engine::execute`,
# `Engine::save_evidence` or `Engine::write_project_record`. This scan fails when:
#   1. a desktop or harness source writes a sourcing/assembly record directly
#      (`sourcing::write_record` / `assembly::write_record` are for non-project folders);
#   2. a desktop source file that is not listed below uses a filesystem write primitive.
# Listed files write outside project folders (app config, the library store, caches) or are
# the file explorer, which refuses every engine-owned path. Adding a file here needs a reason.
# Run with `--self-test` to check that the scan itself still detects a violation.
set -euo pipefail
cd "$(dirname "$0")/.."

desktop=apps/desktop/src-tauri/src
primitives='fs::write|atomic_write|File::create|OpenOptions|fs::rename|fs::copy|remove_file|remove_dir_all|create_dir_all|create_dir\('
# file : reason
allowed="
catalogue.rs:distributor catalogue cache in the app config folder
export_save.rs:exports to the place the person picks in the OS dialog (engine-owned project paths are refused), their copy in the project's output folder, and the last-folder setting (ADR-0120)
kicad.rs:KiCad import into the user's library store (outside any project)
libcatalog.rs:enabled/disabled state beside the library store
libstore.rs:personal and imported library store (outside any project)
models.rs:model-provider settings in the app config folder
resources.rs:resource-policy settings in the app config folder
terminal.rs:test fixtures only
turn_tests.rs:test fixtures only
workspace.rs:project file explorer; engine-owned names are refused (ENGINE_OWNED)
"

scan() {
  local root=$1 fail=0
  local direct
  direct=$(grep -rnE '(sourcing|assembly)::write_record\(' "$root" crates/eak-harness/src 2>/dev/null || true)
  if [ -n "$direct" ]; then
    echo "Direct sourcing/assembly record writes (use Engine::write_project_record):"
    echo "$direct"
    fail=1
  fi
  local f name
  while IFS= read -r f; do
    name=${f#"$root"/}
    if ! grep -q "^${name}:" <<<"$allowed"; then
      echo "Filesystem write outside the engine in $f (not on the allow list):"
      grep -nE "$primitives" "$f"
      fail=1
    fi
  done < <(grep -rlE "$primitives" "$root" --include='*.rs' | sort)
  return $fail
}

check_crate_layering() {
  local root=${1:-crates} fail=0
  local core_crates="eak-core eak-engineering eak-validation eak-manufacturing eak-runtime"
  local forbidden='^(tauri|eak-desktop|eak-terminal|eak-intelligence|eak-agents)[[:space:]]*='
  local c toml hits
  for c in $core_crates; do
    toml="$root/$c/Cargo.toml"
    [ -f "$toml" ] || continue
    hits=$(grep -nE "$forbidden" "$toml" || true)
    if [ -n "$hits" ]; then
      echo "Forbidden crate dependency in $toml (violates headless SDK boundary):"
      echo "$hits"
      fail=1
    fi
  done
  if [ -f "$root/eak-harness/Cargo.toml" ]; then
    hits=$(grep -nE '^(tauri|eak-desktop)[[:space:]]*=' "$root/eak-harness/Cargo.toml" || true)
    if [ -n "$hits" ]; then
      echo "Forbidden desktop/UI dependency in $root/eak-harness/Cargo.toml:"
      echo "$hits"
      fail=1
    fi
  fi
  return $fail
}

if [ "${1:-}" = "--self-test" ]; then
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  printf 'fn f(d:&Path){ std::fs::write(d.join("sourcing/x.json"), "{}").unwrap(); }\n' >"$tmp/parts.rs"
  if scan "$tmp" >/dev/null; then echo "self-test: an unlisted direct write was not detected"; exit 1; fi
  printf 'fn f(d:&Path,r:&R){ sourcing::write_record(d, r).unwrap(); }\n' >"$tmp/parts.rs"
  if scan "$tmp" >/dev/null; then echo "self-test: a direct record write was not detected"; exit 1; fi
  mkdir -p "$tmp/crates/eak-core"
  printf '[dependencies]\ntauri = "2"\n' >"$tmp/crates/eak-core/Cargo.toml"
  if check_crate_layering "$tmp/crates" >/dev/null; then echo "self-test: forbidden crate layering dependency was not detected"; exit 1; fi
  echo "Engine-boundary self-test: OK"
  exit 0
fi

if ! scan "$desktop"; then exit 1; fi
if ! check_crate_layering crates; then exit 1; fi
echo "Engine boundary & crate layering: OK"
