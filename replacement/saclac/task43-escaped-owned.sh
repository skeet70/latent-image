#!/usr/bin/env bash
# Usage: task43-escaped-owned.sh JQ ESCAPED_STACK CHECK_FIXED_IMAGE FILE_SERVICE_STAGE ELF SYMBOLS CALLBACK_FIELDS TRANSFERS OUT
# Writes task43-escaped-owned.jsonl for the bank link ELF/SYMBOLS. CALLBACK_FIELDS names the staged symbols each
# OWNER callback cell holds; each cell's word is that symbol's address in this link, and every alias must agree.
# TRANSFERS names each register-transfer site by function, instruction word and occurrence among that function's
# sites with that word; its offset is bound from this link's driver stack inventory.
set -euo pipefail
jq=$1 escaped_stack=$2 check=$3 stage=$4 elf=$5 symbols=$6 fields=$7 transfers=$8 out=$9
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
table=$work/task43-partial-table.json
"$stage" body "$elf" "$work/body.bin" > /dev/null
"$jq" -Rrn --rawfile symbols "$symbols" '
  ($symbols | split("\n") | map(select(length > 0) | split(" ")) | map({key: .[-1], value: .[0]}) | from_entries) as $address |
  def word($names): [$names | split(",")[] | $address[.] // error("symbol " + . + " is not in the link")] | unique
    | if length == 1 then "0x" + .[0] else error("aliases " + $names + " have different addresses") end;
  (input | if . != "owner_offset\tfield\tstaged_symbols\ttarget_offset" then error("unexpected callback field header") else "owner_offset\tfield\tword\tstaged_symbols\ttarget_offset" end),
  (inputs | split("\t") | select(length == 4) | [.[0], .[1], word(.[2]), .[2], .[3]] | join("\t"))' < "$fields" > "$work/callback-targets.tsv"
"$check" --stack-inventory "$elf" xm1_saclac_driver "$work/root-inventory.json" > /dev/null
"$jq" --indent 2 --slurpfile i "$work/root-inventory.json" '.sites |= map(. as $s
  | ([$i[0].sites[] | select(.symbol == $s.symbol and .word == $s.word) | .offset] | sort) as $offsets
  | if $offsets == [] then error("transfer table function " + $s.symbol + " has no transfer word \($s.word) in the link")
    elif $s.occurrence >= ($offsets | length) then error("transfer table function " + $s.symbol + " has \($offsets | length) sites with word \($s.word), not \($s.occurrence + 1)")
    else {symbol, offset: $offsets[$s.occurrence], evidence, targets} end)' "$transfers" > "$table"
"$escaped_stack" "$elf" "$work/body.bin" "$work/callback-targets.tsv" "$table" "$work/escaped.json"
"$check" --stack-inventory --stack-table "$table" "$elf" xm1_saclac_driver "$work/inventory.json" > /dev/null
target=$("$jq" -er '.entries[] | select(.symbols[0] | contains("adjusted_valuesINt") and contains("EEs0_0Csd")) | .symbols[0]' "$work/escaped.json")
"$jq" -n --arg symbol "$target" --slurpfile p "$table" --slurpfile i "$work/inventory.json" \
  '$p[0] | .sites += [$i[0].sites[] | select(.symbol | contains("Machine5enter")) | {symbol, offset} + {evidence: "Conservative fallback counterexample", targets: [{owned: $symbol}]}]' \
  > "$work/counterexample-table.json"
"$escaped_stack" "$elf" "$work/body.bin" "$work/callback-targets.tsv" "$work/counterexample-table.json" "$work/counterexample.json"
"$jq" -e --arg s "$target" '.entries[] | select(.symbols[0] == $s) | {address, symbols, evidence, strict_refusal} | select(.strict_refusal | startswith("Recursion"))' \
  "$work/counterexample.json" > "$work/cycle.json"
"$jq" -c --slurpfile cycle "$work/cycle.json" --slurpfile table "$table" '
  def task: any(.symbols[]; . == "xm1_saclac_driver_entry" or . == "xm1_loading_task");
  (.entries as $e | del(.entries,.interior_relocations) + {
    record:"summary",status:"strict_refused",candidate_count:($e|length),relocation_count:([$e[]|select(.has_address_relocation)]|length),
    direct_count:([$e[]|select(has("direct_bytes"))]|length),strict_count:([$e[]|select(has("strict_bytes"))]|length),
    direct_callback_basis:{excludes:[$e[]|select(task)|{address,symbol:.symbols[0],direct_bytes,reason:"This is an RTOS task entry, not a callback."}],
      maximum:($e|map(select(task|not))|max_by(.direct_bytes)|{address,symbol:.symbols[0],direct_bytes}),
      debug_entries:[$e[]|select(any(.symbols[]; contains("TryFromIntError") or contains("TryFromSliceError")))|{address,symbol:.symbols[0],direct_bytes}]},
    global_bound:null,cycle:$cycle[0],base_table:$table[0]}),
  (.entries[]|del(.worst_direct_path)|. + {record:"escaped_entry"})' "$work/escaped.json" > "$out"
