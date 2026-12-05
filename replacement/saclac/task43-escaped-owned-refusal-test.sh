#!/usr/bin/env bash
set -euo pipefail
generator=$1 jq=$2 escaped_stack=$3 transfers=$4 check=$5 stage=$6 elf=$7 symbols=$8 fields=$9 declaration=${10}
work=${TEST_TMPDIR:?}
# refused DESCRIPTION EXPECTED_TEXT SYMBOLS FIELDS DECLARATION
refused() {
  local status=0
  bash "$generator" "$jq" "$escaped_stack" "$transfers" "$check" "$stage" "$elf" "$3" "$4" "$5" "$work/out.jsonl" 2> "$work/refusal.log" || status=$?
  [[ $status != 0 ]] || { echo "accepted $1"; exit 1; }
  awk -v text="$2" 'index($0, text) {seen = 1} END {exit !seen}' "$work/refusal.log" || { echo "refusal of $1 does not say: $2"; cat "$work/refusal.log"; exit 1; }
}
declared() { "$jq" --indent 2 "$1" "$declaration" > "$work/declaration.json"; }
callback=$(awk -F '\t' 'NR == 2 {split($3, names, ","); print names[1]}' "$fields")

awk -v name="$callback" '$NF != name' "$symbols" > "$work/symbols"
refused "a link without a declared callback symbol" "callback symbol $callback is not in the link" "$work/symbols" "$fields" "$declaration"

awk -v name="$callback" '{print} $NF == name {print}' "$symbols" > "$work/symbols"
refused "a callback symbol with two symbol rows" "callback symbol $callback has 2 symbol rows" "$work/symbols" "$fields" "$declaration"

awk -F '\t' -v OFS='\t' 'index($3, ",") && !done {$3 = $3 ",xm1_saclac_driver"; done = 1} {print}' "$fields" > "$work/fields.tsv"
refused "callback aliases with different addresses" "have different addresses in the link" "$symbols" "$work/fields.tsv" "$declaration"

{ cat "$fields"; printf '0x0\tvalue\txm1_saclac_driver\n'; } > "$work/fields.tsv"
refused "a malformed callback field row" "has 3 fields, not 4" "$symbols" "$work/fields.tsv" "$declaration"

declared '.sites[0].symbol = "xm1_saclac_absent_transfer_function"'
refused "a transfer function the link lacks" "transfer table function xm1_saclac_absent_transfer_function is not in the link" "$symbols" "$fields" "$work/declaration.json"

first=$("$jq" -r '.sites[0].symbol' "$declaration")
declared '.sites[0].occurrence = 7'
refused "an occurrence past the site count" "$first word" "$symbols" "$fields" "$work/declaration.json"
awk 'index($0, "not occurrence 7") {seen = 1} END {exit !seen}' "$work/refusal.log"

declared '.sites[0].word = 0'
refused "a transfer word the function lacks" "transfer table function $first has no transfer word 0x0 in the link" "$symbols" "$fields" "$work/declaration.json"
group=$("$jq" -r '[.sites | group_by([.symbol, .word])[] | select(length > 1)][0][0].symbol' "$declaration")
"$jq" --indent 2 --arg s "$group" '.sites |= (([to_entries[] | select(.value.symbol == $s) | .key] | max) as $last | del(.[$last]))' "$declaration" > "$work/declaration.json"
refused "a same-word site without a row" "transfer table function $group has" "$symbols" "$fields" "$work/declaration.json"
awk 'index($0, "and the table declares") {seen = 1} END {exit !seen}' "$work/refusal.log"

swap=$("$jq" -r '[.sites | group_by([.symbol, .word])[] | map(select(.loads_target)) | select(length > 1 and .[0].targets != .[1].targets)][0][0].symbol' "$declaration")
"$jq" --indent 2 --arg s "$swap" '
  [.sites | to_entries[] | select(.value.symbol == $s and .value.loads_target) | .key][0:2] as [$a, $b]
  | .sites[$a].targets as $first | .sites[$a].targets = .sites[$b].targets | .sites[$b].targets = $first' "$declaration" > "$work/declaration.json"
refused "two same-word sites with swapped targets" "which is none of its declared targets" "$symbols" "$fields" "$work/declaration.json"
awk -v s="$swap" 'index($0, s) {seen = 1} END {exit !seen}' "$work/refusal.log"

declared '.counterexample.target = "^xm1_saclac_absent_counterexample$"'
refused "a counterexample target the link lacks" "counterexample target pattern ^xm1_saclac_absent_counterexample$ matches 0 escaped entries" "$symbols" "$fields" "$work/declaration.json"
