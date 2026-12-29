#!/usr/bin/env bash
# G2Scan over K1's in-place extents on the K1 FFBOOT: both timer extents and the task-storage window. A reference
# from outside an extent is admitted only when it targets one of the four stock timer entries.
# Host-only. Usage: run-census-k1.sh EXPECTED_K1_FFBOOT_SHA256
set -euo pipefail
s=private-data/scratch/K1Timer; i=$s/inputs; x=private-data/scratch/S2Bounds/inputs/x70view; r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
p=private-data/scratch/OwnedPlainProgress/inputs/whole-root-startup-task60-transactions
ffboot=$i/k1/owned/ffboot.bin
printf '%s  %s\n' "$1" "$ffboot" | sha256sum --strict -c > "$r/inputs.txt"
sha256sum replacement/shim_check/G2Scan.hs replacement/shim_check/Replacement/ShimCheck/ReferenceCensus.hs "$x/function-ranges.json" "$i/k1/owned/cold-timer-sd.json" >> "$r/inputs.txt"
cat > "$w/rows.txt" <<'ROWS'
timer_a 0x0 0x44a50 0x44f2c word
timer_b 0x0 0xd4a10 0xd4eec word
task_storage 0x0 0x725cc4 0x725da8 word
ROWS
while read -r _ entry low high _; do printf '%d %d %d\n' "$((entry))" "$((low))" "$((high))"; done < "$w/rows.txt" > "$w/extents.txt"
while read -r base bytes name; do
  dd if="$ffboot" of="$w/$name.bin" bs=4096 iflag=skip_bytes,count_bytes skip="$((base))" count="$((bytes))" status=none
  printf '%d %s\n' "$((base))" "$w/$name.bin"
done > "$w/images.txt" <<'IMAGES'
0x40000 0xdae0 loader-a
0xd0000 0xdaa0 loader-b
0x61c400 0x282800 image4
0xaca400 0x127600 bank
0xbf1a00 0x4f1e60 image5
0x1100000 0x360000 plain
IMAGES
{ jq -r '.code_ranges[]|"\(.start) \(.end)"' replacement/stock-entries.json
  printf '%s\n' "0xacaa00 0xacf34c" "0xad3300 0xad5340" "0xae0000 0xae98a0"
  for elf in "$i/s2t/owned/display-s2t-owned.elf" "$i/s2b/owned/guard-s2.elf" "$i/s2c/owned/render-s2.elf"; do
    nix shell nixpkgs#llvmPackages_21.llvm -c llvm-objdump -h "$elf" | awk '$2 ~ /^\.text/ {print $4, $3}' | while read -r vma size; do printf '0x%s 0x%x\n' "$vma" "$((0x$vma + 0x$size))"; done
  done
} | while read -r st en; do printf '%d %d\n' "$((st))" "$((en))"; done > "$w/code.txt"
printf '%d\n' 0x44a50 0x44c60 0x44ca8 0x44d8c 0xd4a10 0xd4c20 0xd4c68 0xd4d4c > "$w/published.txt"
cp "$w/rows.txt" "$w/images.txt" "$w/code.txt" "$w/published.txt" "$0" emulation/s2-bounds/RowCensus.hs emulation/s2-bounds/RowCensusRules.hs "$r/"
ghc -XGHC2021 -Wall -Werror -O1 -ihost/firmware -ireplacement/shim_check -outputdir "$w/build" -o "$w/g2scan" replacement/shim_check/G2Scan.hs > "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
"$w/g2scan" "$w/extents.txt" "$w/code.txt" "$w/images.txt" "$r/refs.tsv" | tee "$r/counts.txt"
ghc -XGHC2021 -O1 -i/var/home/murph/Code/latent-image/bazel-bin/host -ihost -ihost/firmware -iemulation -iemulation/s2-bounds -ireplacement/startup_artifact \
  -outputdir "$w/build2" -o "$w/row-census" emulation/s2-bounds/RowCensus.hs >> "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
"$w/row-census" "$w/rows.txt" "$r/refs.tsv" "$w/images.txt" "$w/code.txt" "$x/function-ranges.json" "$w/published.txt" > "$r/census.json"
jq -c '{g2scan_rows, formations, total:(.references|length),
  live_code_refs:[.references[]|select(.site_in_code)|{row,site,target,class,kind,site_function}],
  hazards:[.references[]|select(.site_in_code and .class!="published-entry")|{row,site,target,class,kind}],
  by_class:(.references|group_by(.class)|map({(.[0].class):length})|add)}' "$r/census.json" | tee "$r/summary.json"
cp "$0" "$r/replay.sh"
