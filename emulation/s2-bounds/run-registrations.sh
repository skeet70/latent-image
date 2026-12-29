#!/usr/bin/env bash
# KD1's registration composition check, then the nest walk and the floating-point census with the lists' roots.
# Usage: run-registrations.sh STAGE_DIR REGISTRATIONS_JSON...
#   STAGE_DIR holds the composed FFBOOT and its unit ELFs (KD1Compose/inputs/kd1/owned); each REGISTRATIONS_JSON is
#   one route's scanout-pair registration record (run-registration-route.sh).
# Owned extents: each unit ELF's code sections, the root and resident bank bodies, and every carrier span whose image
# bytes are the owned ones. Lists: emulation/s2-bounds/kd1-registrations.txt.
set -euo pipefail
stage=$1; shift
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK; s=emulation/s2-bounds; S=private-data/scratch
src=private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin
p=$S/OwnedPlainProgress/inputs/whole-root-startup-task60-transactions; s1t=$S/KD1Compose/inputs/s1t
s2t=${XM1_S2T_INPUTS:-$S/KD1Compose/inputs/s2t/owned}; display=$s2t/display-s2t-owned.elf
check=bazel-bin/host/firmware/registration-check
image=$stage/ffboot.bin
# A stage with `cold-loader` holds its report and `resident-task60.symbols`.
loader_end=$((0xacf350)) loader_symbols=$p/resident-task60.symbols
if [[ -f $stage/cold-loader-sd.json ]]; then
  loader_end=$(jq .unit_end "$stage/cold-loader-sd.json") loader_symbols=$stage/resident-task60.symbols
  printf '%s  %s\n' "$(jq -r .symbols_sha256 "$stage/cold-loader-sd.json")" "$loader_symbols" | sha256sum --strict -c > /dev/null
fi
printf '%s  %s\n' f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16 "$src" | sha256sum --strict -c > "$r/inputs.txt"
units=()
for elf in "$stage"/*.elf "$s1t/cold-playback.elf" "$display"; do
  case $(basename "$elf") in k5-a.elf) continue ;; esac
  units+=("$elf")
done
sha256sum "$image" "$check" "$s/NestWalk.hs" "$s/kd1-registrations.txt" "${units[@]}" "$@" >> "$r/inputs.txt"
applied() {
  jq -r '.[]|"\(.start) \(.bytes) \(.owned_sha256 // "")"' "$1" | while read -r start bytes want; do
    got=$(dd if="$image" bs=4096 iflag=skip_bytes,count_bytes skip="$start" count="$bytes" status=none | sha256sum | cut -d' ' -f1)
    [[ -n $want && $got != "$want" ]] || printf '%s 0x%x 0x%x\n' "$2" "$start" "$((start + bytes))"
  done
}
carrier_unit() {
  case $1 in
    0x89[cde]*|0xbf1c1c) echo general-heap ;;
    0x6a96c0|0x6a9844) echo image5-load ;;
    0x73ac*|0xac[a-f]*) echo resident-task60 ;;
    0xbfb124|0xc22f60) echo task1-actor ;;
    0xbfbd20) echo application-pump ;;
    0xd9856c) echo image5-init ;;
    *) echo task-constructors ;;
  esac
}
{
  for elf in "${units[@]}"; do
    llvm-objdump -h "$elf" | awk -v unit="$(basename "$elf" .elf)" '$1 ~ /^[0-9]+$/ && $NF == "TEXT" {
      size = strtonum("0x" $3); vma = strtonum("0x" $4); if (size > 0) printf "%s:%s 0x%x 0x%x\n", unit, $2, vma, vma + size }'
  done
  printf 'root:.text 0xaca420 0xacaa00\nresident-task60:.text 0xacaa00 0x%x\n' "$loader_end"
  jq -r '"witness-k:.bank \(.unit_start) \(.unit_end)"' "$stage/cold-witness-sd.json" | awk '{ printf "%s 0x%x 0x%x\n", $1, $2, $3 }'
  jq -sce 'map(if type=="array" then . else .carriers end)|add|map({start,bytes,owned_sha256})' "$p/application-carriers.json" > "$w/application-carriers.json"
  applied "$w/application-carriers.json" application | while read -r _ start end; do printf '%s:carrier %s %s\n' "$(carrier_unit "$start")" "$start" "$end"; done
  jq '.carriers|map({start,bytes,owned_sha256})' "$s1t/cold-playback-sd.json" > "$w/playback-carriers.json"
  applied "$w/playback-carriers.json" cold-playback:carrier
  jq '.carriers|map({start,bytes,owned_sha256})' "$s1t/cold-file-service-sd.json" > "$w/file-service-carriers.json"
  applied "$w/file-service-carriers.json" cold-file-service:carrier
  jq -r '.publications[]|"display-s2t-owned:carrier \(.address) \(.address + 4)"' "$s2t/cold-display-sd.json" | awk '{ printf "%s 0x%x 0x%x\n", $1, $2, $3 }'
} | awk '!seen[$0]++' > "$r/kd1-ranges.txt"
{
  for elf in "${units[@]}"; do llvm-nm "$elf" | awk -v unit="$(basename "$elf" .elf)" '$2 ~ /^[Tt]$/ { print $1, unit, $3 }'; done
  awk '$3 ~ /^[Tt]$/ { print $1, "root", $4 }' "$p/root-startup-receipt.symbols"
  awk '$3 ~ /^[Tt]$/ { print $1, "resident-task60", $4 }' "$loader_symbols"
  awk '$3 ~ /^[Tt]$/ { print $1, "witness-k", $4 }' "$stage/witness-k.symbols"
} | sort -u > "$r/kd1-symbols.txt"
status=0
"$check" compare "$r/kd1-ranges.txt" "$r/kd1-symbols.txt" "$s/kd1-registrations.txt" "$@" > "$r/check.txt" || status=$?
awk '$1 != "listed" && $1 != "observed"' "$r/check.txt"
"$check" roots "$r/kd1-ranges.txt" "$r/kd1-symbols.txt" "$s/kd1-registrations.txt" > "$r/roots.txt"
# The lists' cyclic handlers join dispatch_event's declared call; their timer-entry callbacks join each domain's tick.
cyclic=$(awk '$1 == "site" && $2 == "0x723390" { $1 = ""; $2 = ""; print }' "$r/roots.txt")
{ awk -v extra="$cyclic" '$1 == "0x723390" { $0 = $0 extra } 1' "$s/nest-sites.txt"
  awk 1 "$s/k8-nest-sites.txt" replacement/rtos_scheduler/k7b-a-sites.txt
  [[ ! -f $stage/k10-a.elf ]] || awk 1 "$s/kd2-nest-sites.txt"
  awk '$1 ~ /^timer-callbacks-/' "$r/roots.txt"; } > "$r/sites.txt"
awk 1 "$r/sites.txt" "$s/nest-sites-enabled.txt" > "$w/sites-enabled.txt"
{ awk 1 "$s/nest-entries.txt" "$s/vfp-census-entries.txt"; awk '$1 ~ /^root_/' "$r/roots.txt"; } | awk '!seen[$1]++' > "$r/entries.txt"
{ awk 1 "$r/kd1-ranges.txt"; printf 'gate %s\n' 0x43640 0x43688 0xd3640 0xd3688; } > "$r/census-units.txt"
ghc -XGHC2021 -Wall -O1 -i/var/home/murph/Code/latent-image/bazel-bin/host -ihost -ihost/firmware -iemulation -ireplacement/startup_artifact \
  -outputdir "$w/build" -o "$w/nest-walk" "$s/NestWalk.hs" > "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
applied "$w/application-carriers.json" x | awk '{ printf "{\"start\":%d,\"bytes\":%d}\n", strtonum($2), strtonum($3) - strtonum($2) }' > "$w/walk-carriers.jsonl"
applied "$w/playback-carriers.json" x | awk '{ printf "{\"start\":%d,\"bytes\":%d}\n", strtonum($2), strtonum($3) - strtonum($2) }' >> "$w/walk-carriers.jsonl"
applied "$w/file-service-carriers.json" x | awk '{ printf "{\"start\":%d,\"bytes\":%d}\n", strtonum($2), strtonum($3) - strtonum($2) }' >> "$w/walk-carriers.jsonl"
jq -s . "$w/walk-carriers.jsonl" > "$w/walk-carriers.json"
"$w/nest-walk" "$src" "$image" "$w/walk-carriers.json" yes "$r/sites.txt" "$r/entries.txt" "$r/census-units.txt" > "$r/walk.txt"
"$w/nest-walk" "$src" "$image" "$w/walk-carriers.json" yes "$w/sites-enabled.txt" "$r/entries.txt" > "$r/walk-enabled.txt"
awk '$1 ~ /^(p1_40b24|dispatch_event|root_)/ { print "depth", $1, $3 } /^vfp_root/ && $2 ~ /^root_/ { print }' "$r/walk.txt"
awk '/^vfp_unit/ { split($5, q, "="); split($6, m, "="); if (q[2] > 0) printf "%s floating=%s reached=%s\n", $2, q[2], m[2] }' "$r/walk.txt"
cp "$0" "$r/replay.sh"
exit "$status"
