#!/usr/bin/env bash
# Floating-point census (host/firmware/VfpCensus.hs) from the handler roots of KD1's slice stages, through NestWalk,
# and of C1's specimen FFBOOT 4c327e30, through C1Walk. Roots: nest-entries.txt (C1: c1-entries.txt),
# vfp-census-entries.txt, each stage's owned render scanout bridge and delivery, and on the witness stage the witness
# entries. Units: every executable section of the stage's owned ELFs and the S2T display ELF, each manifest's unit
# extent and loader runs. Gates: the dispatcher entries. Each image is walked twice: as is, and with the gates supplied
# (not entered), which leaves the floating-point words reachable without passing a dispatcher entry.
# Run from the repository root under run-output exec.
set -euo pipefail
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK; s=emulation/s2-bounds; a=private-data/analysis/x-m1-1.50/decode; S=private-data/scratch
src=private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin
p=$S/OwnedPlainProgress/inputs/whole-root-startup-task60-transactions; s1t=$S/K7aTasks/inputs/s1t
display=$S/CombineK6T/inputs/s2t/owned/display-s2t-owned.elf
c1=$S/C1Telemetry/inputs/specimen-4c327e30
stages=(k6t:$S/CombineK6T/inputs/k6t/owned k7a:$S/K7aTasks/inputs/k7a/owned k7b:$S/K7bS3d/inputs/k7b/owned
  k8:$S/K8Cyclic/inputs/k8/owned witness:$S/WitnessStage/inputs/kw5/owned c1r:$S/Core1Regions/inputs/c1r/owned)
# Stock save and no-save dispatch, both domains; C1's owned save, no-save and select and its veneers.
stock_gates=(0x43640 0x43688 0xd3640 0xd3688)
c1_gates=(0x43640 0xd3640 0x42b84 0x42bcc 0x42be8 0xd2600 0xd2648 0xd2664)
printf '%s  %s\n' f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16 "$src" \
  4c327e308b25656c9cd6dc803abb545d8a2547e16f001bea78a82555e237bd0b "$c1/ffboot.bin" | sha256sum --strict -c > "$r/inputs.txt"
sha256sum "$s/NestWalk.hs" "$s/C1Walk.hs" host/firmware/VfpCensus.hs host/firmware/StockStack.hs "$s/nest-sites.txt" \
  "$s/nest-entries.txt" "$s/c1-sites.txt" "$s/c1-entries.txt" "$s/vfp-census-entries.txt" "$display" \
  "$a/loader-40000.bin" "$a/loader-d0000.bin" >> "$r/inputs.txt"
for stage in "${stages[@]}"; do sha256sum "${stage#*:}/ffboot.bin" >> "$r/inputs.txt"; done
for tool in NestWalk C1Walk; do
  ghc -XGHC2021 -Wall -O1 -i/var/home/murph/Code/latent-image/bazel-bin/host -ihost -ihost/firmware -iemulation -ireplacement/startup_artifact \
    -outputdir "$w/build-$tool" -o "$w/$tool" "$s/$tool.hs" > "$r/build-$tool.log" 2>&1 || { tail -n 30 "$r/build-$tool.log"; exit 1; }
done
jq -sce 'map(if type=="array" then . else .carriers end)|add|map({start,bytes,owned_sha256})' \
  "$p/application-carriers.json" "$s1t/cold-playback-sd.json" "$s1t/cold-file-service-sd.json" > "$w/all-carriers.json"
# A carrier guards owned code only where the image holds its owned bytes.
applied() {
  jq -r '.[]|"\(.start) \(.bytes) \(.owned_sha256 // "")"' "$w/all-carriers.json" | while read -r start bytes owned; do
    got=$(dd if="$1" bs=4096 iflag=skip_bytes,count_bytes skip="$start" count="$bytes" status=none | sha256sum | cut -d' ' -f1)
    if [[ -z $owned || $got == "$owned" ]]; then printf '{"start":%d,"bytes":%d}\n' "$start" "$bytes"; fi
  done | jq -s . > "$2"
}
# An ELF as "elf PATH", which the census refuses if it holds Thumb code, and its executable sections as "ELF:SECTION START END".
# The runtime-helper check's Thumb probe is declared as "thumb PATH START END", from its Thumb body to its section's end.
sections() {
  if [[ $(basename "$1") == thumb-probe.elf ]]; then
    { llvm-nm "$1"; llvm-objdump -h "$1"; } | awk -v elf="$1" '$3 == "thumb_body" { start = strtonum("0x" $1); start -= start % 2 }
      $2 == ".probe" { end = strtonum("0x" $4) + strtonum("0x" $3) } END { printf "thumb %s 0x%x 0x%x\n", elf, start, end }'
    return
  fi
  printf 'elf %s\n' "$1"
  llvm-objdump -h "$1" | awk -v elf="$(basename "$1" .elf)" '$1 ~ /^[0-9]+$/ && $NF == "TEXT" {
    size = strtonum("0x" $3); vma = strtonum("0x" $4); if (size > 0) printf "%s:%s 0x%x 0x%x\n", elf, $2, vma, vma + size }'
}
units() {
  local dir=$1
  for elf in "$dir"/*.elf "$display"; do if [[ -f $elf ]]; then sections "$elf"; fi; done
  for manifest in "$dir"/cold-*-sd.json; do
    jq -r --arg m "$(basename "$manifest" -sd.json)" '
      (select(.unit_start != null) | "\($m):unit \(.unit_start) \(.unit_end)"),
      (.runs // [] | .[] | "\($m):run-\(.name) \(.start) \(.end)")' "$manifest" |
      awk '{ printf "%s 0x%x 0x%x\n", $1, $2, $3 }'
  done
}
for stage in "${stages[@]}"; do
  name=${stage%%:*} dir=${stage#*:}
  { units "$dir"; [[ $name != witness ]] || units "$S/K7aTasks/inputs/k7a/owned"; } | sort -u > "$r/$name-units.txt"
  printf 'gate %s\n' "${stock_gates[@]}" >> "$r/$name-units.txt"
  { awk 1 "$s/nest-entries.txt" "$s/vfp-census-entries.txt"
    for root in rb_render_frame_scanout_bridge rb_render_frame_scanout_delivery; do
      awk -v n="$root" '$4 == n { print n, "0x" $1 }' "$dir/render-s2.symbols"
    done
    [[ $name != witness ]] || awk 1 "$S/WitnessStage/witness-nest-entries.txt"
  } | awk '!seen[$1]++' > "$r/$name-entries.txt"
  applied "$dir/ffboot.bin" "$w/$name-carriers.json"
  awk 1 "$s/nest-sites.txt" > "$w/$name-cut-sites.txt"
  printf '%s supply 0\n' "${stock_gates[@]}" >> "$w/$name-cut-sites.txt"
  "$w/NestWalk" "$src" "$dir/ffboot.bin" "$w/$name-carriers.json" yes "$s/nest-sites.txt" "$r/$name-entries.txt" \
    "$r/$name-units.txt" > "$r/$name.txt"
  "$w/NestWalk" "$src" "$dir/ffboot.bin" "$w/$name-carriers.json" yes "$w/$name-cut-sites.txt" "$r/$name-entries.txt" \
    "$r/$name-units.txt" > "$r/$name-cut.txt"
done
{ for elf in "$c1"/*.elf; do sections "$elf"; done | sort -u; printf 'gate %s\n' "${c1_gates[@]}"; } > "$r/c1-units.txt"
awk 1 "$s/c1-entries.txt" "$s/vfp-census-entries.txt" | awk '!seen[$1]++' > "$r/c1-entries.txt"
{ awk 1 "$s/c1-sites.txt"; printf '%s supply 0\n' "${c1_gates[@]}"; } > "$w/c1-cut-sites.txt"
"$w/C1Walk" "$c1/ffboot.bin" "$a/loader-40000.bin" "$a/loader-d0000.bin" "$s/c1-sites.txt" "$r/c1-entries.txt" \
  "$r/c1-units.txt" > "$r/c1.txt"
"$w/C1Walk" "$c1/ffboot.bin" "$a/loader-40000.bin" "$a/loader-d0000.bin" "$w/c1-cut-sites.txt" "$r/c1-entries.txt" \
  "$r/c1-units.txt" > "$r/c1-cut.txt"
for name in "${stages[@]%%:*}" c1; do
  for walk in "$name" "$name-cut"; do
    awk -v n="$walk" '
      /^vfp_root/ { roots++; if ($4 == "refused") refused++; split($0, h, "hits="); split(h[2], k, " "); hits += k[1] }
      /^skipped / { skipped++ }
      /^vfp_hit/ { words[$3] = 1 }
      /^vfp_unit/ { split($5, q, "="); if (q[2] > 0) floating++; split($6, m, "="); reached += m[2] }
      END { distinct = 0; list = ""; for (word in words) { distinct++; list = list " " word }
            printf "%s roots=%d refused=%d root_hits=%d distinct_words=%d [%s ] skipped_register_calls=%d units_with_floating_words=%d unit_words_reached=%d\n",
              n, roots, refused, hits, distinct, list, skipped, floating, reached }' "$r/$walk.txt"
  done
done | tee "$r/summary.txt"
cp "$0" "$r/"
