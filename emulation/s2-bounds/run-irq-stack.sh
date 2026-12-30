#!/usr/bin/env bash
# Stock and owned scanout IRQ-stack depths on an S2 snapshot directory (default inputs/s2-latest).
set -euo pipefail
s=private-data/scratch/S2Bounds; i=$s/inputs/${1:-s2-latest}; p=private-data/scratch/OwnedPlainProgress/inputs/whole-root-startup-task60-transactions
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
src=private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin
printf '%s  %s\n' f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16 "$src" | sha256sum --strict -c > "$r/inputs.txt"
jq -er '.ffboot_sha256' "$i/cold-display-sd.json" > /dev/null
sha256sum "$i/ffboot.bin" "$i/stock-role-ffboot.bin" "$i/display-s2t-owned.elf" "$i/cold-display-sd.json" >> "$r/inputs.txt"
jq -sce 'map(if type=="array" then . else .carriers end)|add|map({start,bytes})' \
  "$p/application-carriers.json" "$i/cold-playback-sd.json" "$i/cold-file-service-sd.json" > "$w/carriers.json"
cp emulation/s2-bounds/ScanoutIrqStack.hs emulation/s2-bounds/run-irq-stack.sh "$r/"
ghc -j2 -O1 -XGHC2021 -i/var/home/murph/Code/latent-image/bazel-bin/host -ihost -ihost/firmware -iemulation -ireplacement/startup_artifact -ireplacement/runtime_helpers -outputdir "$w" -o "$w/irq-stack" \
  emulation/s2-bounds/ScanoutIrqStack.hs > "$r/build.log" 2>&1 || { tail -n 40 "$r/build.log"; exit 1; }
"$w/irq-stack" "$src" "$i/stock-role-ffboot.bin" "$i/ffboot.bin" "$w/carriers.json" \
  "$i/display-s2t-owned.elf" "$i/cold-display-sd.json" > "$r/depths.json"
jq -c '.stock_returning_paths[]|{name,entry,bytes,refusal}' "$r/depths.json"
jq -c '.composed_closure[]|{root,bytes,refusal}' "$r/depths.json"
