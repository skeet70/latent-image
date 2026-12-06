#!/usr/bin/env bash
set -euo pipefail
generator=$1 jq=$2 escaped_stack=$3 transfers=$4 check=$5 stage=$6 elf=$7 symbols=$8 fields=$9 declaration=${10} objcopy=${11}
work=${TEST_TMPDIR:?}
# refused DESCRIPTION EXPECTED_TEXT SYMBOLS FIELDS DECLARATION
refused() {
  local status=0
  bash "$generator" "$jq" "$escaped_stack" "$transfers" "$check" "$stage" "$elf" "$3" "$4" "$5" "$work/out.jsonl" 2> "$work/refusal.log" || status=$?
  [[ $status != 0 ]] || { echo "accepted $1"; exit 1; }
  awk -v text="$2" 'index($0, text) {seen = 1} END {exit !seen}' "$work/refusal.log" || { echo "refusal of $1 does not say: $2"; cat "$work/refusal.log"; exit 1; }
}
declared() { "$jq" --indent 2 "$@" "$declaration" > "$work/declaration.json"; }
edited_fields() { awk -F '\t' -v OFS='\t' "$1" "$fields" > "$work/fields.tsv"; }
callback=$(awk -F '\t' 'NR == 2 {split($3, names, ","); print names[1]}' "$fields")

awk -v name="$callback" '$NF != name' "$symbols" > "$work/symbols"
refused "a link without a declared callback symbol" "callback symbol $callback is not in the link" "$work/symbols" "$fields" "$declaration"

awk -v name="$callback" '{print} $NF == name {print}' "$symbols" > "$work/symbols"
refused "a callback symbol with two symbol rows" "callback symbol $callback has 2 symbol rows" "$work/symbols" "$fields" "$declaration"

edited_fields 'NR == 2 {$3 = $3 ",xm1_saclac_driver"} {print}'
refused "callback aliases with different addresses" "have different addresses in the link" "$symbols" "$work/fields.tsv" "$declaration"

{ cat "$fields"; printf '0x0\tvalue\txm1_saclac_driver\n'; } > "$work/fields.tsv"
refused "a malformed callback field row" "has 3 fields, not 4" "$symbols" "$work/fields.tsv" "$declaration"

edited_fields 'NR == 2 {$1 = "0x10000"} {print}'
refused "a callback offset outside OWNER" "callback cell offset 0x10000 is not a word inside OWNER" "$symbols" "$work/fields.tsv" "$declaration"

edited_fields 'NR == 2 {$1 = "3de0"} {print}'
refused "a callback offset that is not hexadecimal" "callback cell offset 3de0 is not hexadecimal" "$symbols" "$work/fields.tsv" "$declaration"

edited_fields 'NR == 2 {print; $2 = $2 ".again"} {print}'
refused "a repeated callback offset" "callback field offsets repeat" "$symbols" "$work/fields.tsv" "$declaration"

edited_fields '{print} END {$1 = "0x0"; print}'
refused "a repeated callback field" "callback fields repeat" "$symbols" "$work/fields.tsv" "$declaration"

edited_fields 'NR == 2 {$4 = "4"} {print}'
refused "a nonzero callback target offset" "has target offset 4, not 0" "$symbols" "$work/fields.tsv" "$declaration"

declared '.sites[0].symbol = "xm1_saclac_absent_transfer_function"'
refused "a transfer function the link lacks" "transfer table function xm1_saclac_absent_transfer_function is not in the link" "$symbols" "$fields" "$work/declaration.json"

first=$("$jq" -r '.sites[0].symbol' "$declaration")
declared '.sites[0].occurrence = 7'
refused "an occurrence past the site count" "$first word" "$symbols" "$fields" "$work/declaration.json"
awk 'index($0, "not occurrence 7") {seen = 1} END {exit !seen}' "$work/refusal.log"

declared '.sites[0].word = 0'
refused "a transfer word the function lacks" "transfer table function $first has no transfer word 0x0 in the link" "$symbols" "$fields" "$work/declaration.json"

other=$(awk '$3 ~ /^[tT]$/ && $2 != "00000000" && $4 ~ /core3fmt/ {print $4; exit}' "$symbols")
"$objcopy" --redefine-sym "$other=$first" "$elf" "$work/duplicated.elf"
elf=$work/duplicated.elf refused "a transfer function with several symbol rows" "transfer table function $first has 2" "$symbols" "$fields" "$declaration"
awk 'index($0, "symbol rows in the link") {seen = 1} END {exit !seen}' "$work/refusal.log"

declared '(.sites[] | select(.evidence | startswith("focus_search/src/contrast/peak_search.rs")) | .loads_target) = true'
refused "an untraceable site on a loads_target row" "loads no value computable from the link" "$symbols" "$fields" "$work/declaration.json"

"$check" --stack-inventory "$elf" xm1_saclac_driver "$work/inventory.json" > /dev/null
"$jq" -r '.sites[].symbol' "$declaration" > "$work/declared-symbols"
read -r untraced word < <("$transfers" describe "$elf" "$work/inventory.json" | sort | awk -F '\t' '
  FNR == NR {declared[$0] = 1; next}
  $2 in declared {key = $2 " " $3; total[key]++; if ($5 == "unresolved") unresolved[key]++}
  END {for (key in total) if (total[key] >= 2 && unresolved[key] == total[key]) {print key; exit}}' "$work/declared-symbols" -)
declared --arg s "$untraced" --argjson w "$((word))" '
  [.sites | to_entries[] | select(.value.symbol == $s and .value.word == $w) | .key][0:2] as [$a, $b]
  | .sites[$a] += {evidence: "a", targets: [{retained: 16018464}]} | .sites[$b] += {evidence: "b", targets: [{retained: 16018468}]}'
refused "two untraceable sites with different targets" "has rows with different targets, and more than one binds a site whose loaded value cannot be computed" "$symbols" "$fields" "$work/declaration.json"

declared '[.sites | to_entries | group_by([.value.symbol, .value.word])[] | select(length == 2 and .[0].value.targets == .[1].value.targets)][0] as [$a, $b] | .sites[$b.key].occurrence = $a.value.occurrence'
refused "two rows binding one site" "two transfer rows bind the same site" "$symbols" "$fields" "$work/declaration.json"

declared '(.sites[] | select(.symbol | contains("12StockEntries11header_byte")) | .targets) |= map(select(.retained != 7668716))'
refused "a join where one path loads an undeclared target" "loads 0x7503ec, which is none of its declared targets" "$symbols" "$fields" "$work/declaration.json"

declared '.sites[0].evidence += " {unknown}"'
refused "an unknown evidence placeholder" "evidence placeholder {unknown} for $first" "$symbols" "$fields" "$work/declaration.json"
awk 'index($0, "unknown placeholder") {seen = 1} END {exit !seen}' "$work/refusal.log"

declared '(.sites[] | select(.evidence | startswith("config/src/profile.rs")) | .evidence) |= sub("\\{slots:0\\}"; "{slot:0}")'
refused "a slot held by two data words" "2 data words hold" "$symbols" "$fields" "$work/declaration.json"

declared '(.sites[] | select(.evidence | startswith("focus_search/src/contrast/peak_search.rs")) | .evidence) += " {literal}"'
refused "a literal on an untraceable site" "the site's paths do not all load one literal" "$symbols" "$fields" "$work/declaration.json"

declared '(.sites[] | select(.evidence | startswith("focus_search/src/contrast/peak_search.rs")) | .evidence) += " {join}"'
refused "a join with no preceding branch target" "no branch target precedes the site" "$symbols" "$fields" "$work/declaration.json"

declared '(.sites[] | select(.symbol | contains("8settings14capture_window")) | select(.occurrence == 1) | .evidence) += " {join}"'
refused "a join with one incoming path" "has one incoming path" "$symbols" "$fields" "$work/declaration.json"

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
