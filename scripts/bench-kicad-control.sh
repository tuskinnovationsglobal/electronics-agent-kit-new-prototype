#!/usr/bin/env bash
# Prove that KiCad reads and applies the .kicad_dru EAK writes: it ignores a file it cannot parse
# and says nothing. A copy of one board gets its differential pair gaps raised to 5 mm, so every
# pair must be reported under its own rule, and the board as exported must report none.
# Usage: scripts/bench-kicad-control.sh BOARD_DIR DRC_DIR   (needs kicad-cli and jq)
# DRC_DIR is the output of scripts/bench-kicad-drc.sh, with the report of the board as exported.
set -euo pipefail
board=$1
out=$2
name=$(basename "$board")
copy=$(mktemp -d)
cp "$board"/board.kicad_pcb "$board"/board.kicad_pro "$copy"/
awk '/^\(rule "/ { pair = /^\(rule "differential pair / }
  pair { sub(/\(min [0-9.]+mm\)/, "(min 5mm)") }
  { print }' "$board/board.kicad_dru" > "$copy/board.kicad_dru"
report="$out/control-$name.json"
timeout 180 kicad-cli pcb drc --format json --severity-all --units mm \
  --output "$report" "$copy/board.kicad_pcb"

# Clearance violations that name rule $2 in report $1.
hits() {
  jq --arg rule "'$2'" \
    '[.violations[] | select(.type == "clearance" and (.description | contains($rule)))] | length' "$1"
}
{
  echo
  echo "## KiCad control: \`$name\` with the pair gaps raised to 5 mm"
  echo
  echo "| Rule | Violations as exported | Violations when raised |"
  echo "|---|---|---|"
} | tee -a "$out/summary.md"
rules=0
bad=0
while read -r rule; do
  before=$(hits "$out/$name.json" "$rule")
  after=$(hits "$report" "$rule")
  echo "| $rule | $before | $after |" | tee -a "$out/summary.md"
  rules=$((rules + 1))
  if [ "$before" -ne 0 ] || [ "$after" -eq 0 ]; then bad=$((bad + 1)); fi
done < <(sed -n 's/^(rule "\(differential pair [^"]*\)"$/\1/p' "$board/board.kicad_dru")
if [ "$rules" -eq 0 ] || [ "$bad" -ne 0 ]; then
  echo "::error::KiCad does not apply board.kicad_dru as EAK means it ($bad of $rules pair rules)"
  jq -r '.violations[].description' "$report" | sort | uniq -c | sort -rn | sed -n 1,10p
  exit 1
fi
