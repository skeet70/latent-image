#!/usr/bin/env bash
set -euo pipefail
jq=$PWD/$1
check=$PWD/$2
cd "${TEST_TMPDIR:?}"
printf '%s\n' '{"site":"fresh-body","core":0,"instructions":10}' '{"site":"fresh-return","core":0,"instructions":20}' > sites.jsonl
printf '%s\n' '{"write_ranges":[[4592,4596]]}' > spec.json
printf '%s\n' '{"violation":null,"context_writes":[{"core":0,"instructions":12,"size":4,"value":1073745920}],"field":[{"core":0,"instructions":13,"source":"cpu-write","physical":4592,"size":4,"pc":7399084,"value":0}]}' > control.json
"$jq" '.field += [(.field[0] | .instructions=20 | .value=9 | .pc=12322192)]' control.json > nominal.json
"$jq" '.field[-1].pc=7414372' nominal.json > stock.json
qualify() { "$jq" -ne --arg lane "$1" --argjson store "$3" --slurpfile segments "$2" --slurpfile sites sites.jsonl --slurpfile spec spec.json -f "$check"; }
qualify file-stock stock.json 7414372 > /dev/null
qualify nominal nominal.json 12322192 > /dev/null
qualify control control.json null > /dev/null
status=0
qualify nominal nominal.json 7414372 > /dev/null 2> store-refusal.log || status=$?
[[ $status == 5 ]]
awk 'index($0,"fresh attach did not publish kind 9") {seen=1} END {exit !seen}' store-refusal.log
status=0
qualify nominal control.json 12322192 > /dev/null 2> refusal.log || status=$?
[[ $status == 5 ]]
awk 'index($0,"fresh attach did not publish kind 9") {seen=1} END {exit !seen}' refusal.log
status=0
qualify control nominal.json null > /dev/null 2> control-refusal.log || status=$?
[[ $status == 5 ]]
awk 'index($0,"control did not omit the kind publication") {seen=1} END {exit !seen}' control-refusal.log
for lane in nominal file-stock; do
  status=0
  qualify "$lane" nominal.json null > /dev/null 2> null-store-refusal.log || status=$?
  [[ $status == 5 ]]
  awk 'index($0,"a publishing lane needs its declared store address") {seen=1} END {exit !seen}' null-store-refusal.log
done
