#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 8 ]]; then
  printf 'usage: bash capture-owner.sh BRIDGE RUN BOOT_ROM NAND GUARD STAGED_DAT ELF PLAN_JSON\n' >&2
  exit 2
fi
if [[ -n $(git status --porcelain) ]]; then
  printf 'OWNER capture requires a clean source commit\n' >&2
  exit 1
fi
bridge=$1 run=$2 rom=$3 nand=$4 guard=$5 dat=$6 elf=$7 plan=$8
R=${XM1_RUN_RESULT:?run under run-output exec} W=${XM1_RUN_WORK:?run under run-output exec}
source "$guard"
bind_loader_guard "$dat"
printf '%s  %s\n' "$(jq -er '.elf_sha256' "$plan")" "$elf" | sha256sum -c -
sha256sum "$bridge" "$run" "$rom" "$nand" "$guard" "$dat" "$dat.json" "$elf" "$plan" "$0" > "$R/inputs.sha256"

owner=$(jq -er '.owner_address' "$plan")
size=$(jq -er '.owner_bytes' "$plan")
entry=$(printf '0x%x' "$(jq -er '.initialize' "$plan")")
returned=$(printf '0x%x' "$(jq -er '.initialize_return' "$plan")")
jq -n --arg entry "$entry" --arg returned "$returned" --argjson base "$owner" --argjson size "$size" '
  [range(0;$size;4096) as $offset | [$base+$offset, ([4096,$size-$offset]|min)]] as $chunks
  | {schema:1,sites:{($entry):"initialize",($returned):"initialize-return"},reads:{($returned):$chunks},
     hit_limit:1024,write_ranges:[[$base,$base+1]],watch_limit:128}
' > "$R/spec.json"

coproc BRIDGE { exec "$bridge" --run "$run" --boot-rom "$rom" --installed-dat "$dat" --adjustment-nand "$nand" --output "$W/bridge" --ram-push-checkpoints "$W/checkpoints" --fresh-boot --reset-observation "$R/spec.json" 2> "$R/stderr.log"; }
pid=$BRIDGE_PID
exec {from}<&"${BRIDGE[0]}" {to}>&"${BRIDGE[1]}"
trap 'kill "$pid" 2>/dev/null || :; wait "$pid" 2>/dev/null || :' EXIT
recv() { IFS= read -r reply <&"$from"; }
send() {
  printf '%s\n' "$1" >&"$to"
  recv
  if ! jq -e '.ok == true' <<<"$reply" > /dev/null; then
    printf '%s\n%s\n' "$1" "$reply" > "$R/refused.txt"
    return 1
  fi
}
recv
printf '%s\n' "$reply" > "$R/bridge-ready.json"
send '{"command":"start","installed":null}'
send '{"command":"key","key":"ok"}'
for ((i=0;i<4;i++)); do send '{"command":"idle","instructions":20000000}'; done
printf '%s\n' "$reply" > "$R/menu.json"
send '{"command":"trace-hits","from":0,"limit":1024}'
jq -e --arg returned "$returned" --slurpfile spec "$R/spec.json" '
  .hits as $hits | if .count != ($hits|length) then error("trace incomplete") else . end
  | [$hits[]|select(.site == "initialize")] as $entries
  | if ($entries|length) != 1 or $entries[0].lr != $returned then error("unexpected initializer caller") else . end
  | $entries[0] as $entry
  | first($hits[]|select(.site == "initialize-return" and .core == $entry.core and .instructions > $entry.instructions)) as $hit
  | ($spec[0].reads[$returned]|map(.[1]*2)) as $lengths
  | if ($hit.memory|map(length)) != $lengths or any($hit.memory[]; test("^[0-9a-f]+$")|not)
    then error("malformed snapshot chunks") else {entry:$entry,return:$hit} end
' <<<"$reply" > "$W/hits.json"
jq -er '.return.memory|join("")' "$W/hits.json" | xxd -r -p > "$R/owner.bin"
[[ $(wc -c < "$R/owner.bin") -eq $size ]]
sha256sum "$R/owner.bin" > "$R/owner.sha256"
jq 'del(.return.memory)' "$W/hits.json" > "$R/hits.json"
jq -n --arg elf "$(sha256sum "$elf" | cut -d' ' -f1)" \
  --arg snapshot "$(cut -d' ' -f1 < "$R/owner.sha256")" --arg bridge "$(sha256sum "$bridge" | cut -d' ' -f1)" \
  --slurpfile plan "$plan" \
  '{elf_sha256:$elf,snapshot_sha256:$snapshot,bridge_sha256:$bridge} +
   ($plan[0] | with_entries(select(.key == "prior_bridge_sha256")))' > "$R/owner.bin.json"
