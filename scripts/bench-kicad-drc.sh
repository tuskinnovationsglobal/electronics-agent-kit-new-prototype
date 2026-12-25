#!/usr/bin/env bash
# Run KiCad's DRC on every board.kicad_pcb below a directory and write one summary table.
# Usage: scripts/bench-kicad-drc.sh BOARDS_DIR OUT_DIR   (needs kicad-cli and jq)
set -euo pipefail
boards=$1
out=$2
mkdir -p "$out"
summary="$out/summary.md"
{
  echo "## KiCad cross-check (informational)"
  echo
  echo "| Board | Violations by type | Unconnected items |"
  echo "|---|---|---|"
} > "$summary"
find "$boards" -name board.kicad_pcb | sort | while read -r file; do
  name=$(basename "$(dirname "$file")")
  report="$out/$name.json"
  if ! timeout 180 kicad-cli pcb drc --format json --severity-error --units mm \
    --output "$report" "$file" > "$out/$name.log" 2>&1; then
    echo "| \`$name\` | KiCad could not check it: $(tail -n 1 "$out/$name.log" | tr '|' '/') | – |" >> "$summary"
    continue
  fi
  types=$(jq -r '[.violations[].type] | group_by(.) | map("\(.[0]) \(length)") | join(", ")' "$report")
  open=$(jq -r '.unconnected_items | length' "$report")
  echo "| \`$name\` | ${types:-none} | $open |" >> "$summary"
done
cat "$summary"
