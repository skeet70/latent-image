#!/usr/bin/env bash
set -euo pipefail
generator=$1 jq=$2 escaped_stack=$3 check=$4 stage=$5 elf=$6 symbols=$7 fields=$8 transfers=$9
work=${TEST_TMPDIR:?}
refused() {
  local name=$1 symbols=$2 fields=$3 transfers=$4 status=0
  bash "$generator" "$jq" "$escaped_stack" "$check" "$stage" "$elf" "$symbols" "$fields" "$transfers" "$work/out.jsonl" 2> "$work/refusal.log" || status=$?
  [[ $status != 0 ]] || { echo "accepted a link without $name"; exit 1; }
  awk -v name="$name" 'index($0, name) {seen = 1} END {exit !seen}' "$work/refusal.log" || { echo "refusal does not name $name"; cat "$work/refusal.log"; exit 1; }
}
# A link without the first declared callback symbol.
callback=$(awk -F '\t' 'NR == 2 {split($3, names, ","); print names[1]}' "$fields")
awk -v name="$callback" '$NF != name' "$symbols" > "$work/symbols"
refused "$callback" "$work/symbols" "$fields" "$transfers"
# A transfer table naming a function this link lacks.
"$jq" --indent 2 '.sites[0].symbol = "xm1_saclac_absent_transfer_function"' "$transfers" > "$work/transfers.json"
refused xm1_saclac_absent_transfer_function "$symbols" "$fields" "$work/transfers.json"
