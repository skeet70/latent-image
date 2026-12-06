#!/usr/bin/env bash
# Usage: task43-escaped-owned.sh JQ ESCAPED_STACK TRANSFERS CHECK_FIXED_IMAGE FILE_SERVICE_STAGE ELF SYMBOLS CALLBACK_FIELDS TRANSFER_TABLE OUT
# Writes task43-escaped-owned.jsonl for the bank link ELF/SYMBOLS. CALLBACK_FIELDS names the staged symbols each
# OWNER callback cell holds; each cell's word is that symbol's address in this link. TRANSFER_TABLE's sites are
# bound to this link by `TRANSFERS bind`; its counterexample patterns name the recursion counterexample's target
# and the sites that call it.
set -euo pipefail
jq=$1 escaped_stack=$2 transfers=$3 check=$4 stage=$5 elf=$6 symbols=$7 fields=$8 declaration=$9 out=${10}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
table=$work/task43-partial-table.json
"$stage" body "$elf" "$work/body.bin" > /dev/null
"$jq" -Rrn --rawfile symbols "$symbols" '
  def hexnum: ltrimstr("0x") | explode | reduce .[] as $c (0; . * 16 + (if $c >= 97 then $c - 87 else $c - 48 end));
  ($symbols | split("\n") | map(select(length > 0) | split(" ")) | group_by(.[-1])
    | map({key: .[0][-1], value: map({address: .[0], bytes: (.[1] | hexnum)})}) | from_entries) as $rows |
  def only($name; $kind): ($rows[$name] // error($kind + " " + $name + " is not in the link"))
    | if length == 1 then .[0] else error($kind + " " + $name + " has \(length) symbol rows in the link") end;
  def word($names): [$names | split(",")[] | only(.; "callback symbol").address] | unique
    | if length == 1 then "0x" + .[0] else error("callback aliases " + $names + " have different addresses in the link") end;
  ([$rows | keys[] | select(test("^_RNvNtNtCs[0-9A-Za-z]+_15xm1_saclac_root5stock11composition5OWNER$"))]
    | if length == 1 then only(.[0]; "OWNER").bytes else error("the link has \(length) OWNER symbols") end) as $owner_bytes |
  def offset($text): if ($text | test("^0x[0-9a-f]+$")) | not then error("callback cell offset " + $text + " is not hexadecimal")
    else $text | hexnum | if . % 4 != 0 or . + 4 > $owner_bytes then error("callback cell offset " + $text + " is not a word inside OWNER") else . end end;
  (input | if . != "owner_offset\tfield\tstaged_symbols\ttarget_offset" then error("unexpected callback field header") else . end) as $header |
  [inputs | split("\t")] as $lines |
  ($lines | to_entries | map(if (.value | length) != 4 then error("callback field row \(.key + 2) has \(.value | length) fields, not 4")
    elif .value[3] != "0" then error("callback field row \(.key + 2) has target offset " + .value[3] + ", not 0")
    else .value end)) as $cells |
  if ($cells | map(offset(.[0])) | unique | length) != ($cells | length) then error("callback field offsets repeat")
  elif ($cells | map(.[1]) | unique | length) != ($cells | length) then error("callback fields repeat")
  else "owner_offset\tfield\tword\tstaged_symbols\ttarget_offset", ($cells[] | [.[0], .[1], word(.[2]), .[2], .[3]] | join("\t")) end' < "$fields" > "$work/callback-targets.tsv"
"$check" --stack-inventory "$elf" xm1_saclac_driver "$work/root-inventory.json" > /dev/null
"$transfers" bind "$elf" "$work/root-inventory.json" "$declaration" "$work/bound.json"
"$jq" --indent 2 --slurpfile bound "$work/bound.json" \
  'del(.counterexample) | .sites |= [to_entries[] | .value as $row | $bound[0][.key] as $site | {symbol: $row.symbol, offset: $site.offset, evidence: $site.evidence, targets: $row.targets}]' \
  "$declaration" > "$table"
"$escaped_stack" "$elf" "$work/body.bin" "$work/callback-targets.tsv" "$table" "$work/escaped.json"
"$check" --stack-inventory --stack-table "$table" "$elf" xm1_saclac_driver "$work/inventory.json" > /dev/null
target=$("$jq" -r --slurpfile d "$declaration" '$d[0].counterexample.target as $pattern | [.entries[] | .symbols[0] | select(test($pattern))]
  | if length == 1 then .[0] else error("the counterexample target pattern " + $pattern + " matches \(length) escaped entries") end' "$work/escaped.json")
"$jq" -n --arg symbol "$target" --slurpfile d "$declaration" --slurpfile p "$table" --slurpfile i "$work/inventory.json" '
  $d[0].counterexample.sites as $pattern | [$i[0].sites[] | select(.symbol | test($pattern))] as $enter
  | if ($enter | map(.symbol) | unique | length) != 1 then error("the counterexample site pattern " + $pattern + " matches sites in \($enter | map(.symbol) | unique | length) functions") else . end
  | $p[0] | reduce ($enter[] | {symbol, offset}) as $site (.;
      if any(.sites[]; .symbol == $site.symbol and .offset == $site.offset)
      then .sites |= map(if .symbol == $site.symbol and .offset == $site.offset then .targets += [{owned: $symbol}] else . end)
      else .sites += [$site + {evidence: "Conservative fallback counterexample", targets: [{owned: $symbol}]}] end)' \
  > "$work/counterexample-table.json"
"$escaped_stack" "$elf" "$work/body.bin" "$work/callback-targets.tsv" "$work/counterexample-table.json" "$work/counterexample.json"
"$jq" --arg s "$target" '[.entries[] | select(.symbols[0] == $s) | {address, symbols, evidence, strict_refusal}]
  | if length == 1 and (.[0].strict_refusal // "" | startswith("Recursion")) then .[0] else error("the counterexample target is not refused for recursion") end' \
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
