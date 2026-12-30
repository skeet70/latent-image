#!/usr/bin/env bash
# Scanout IRQ-stack depths on the final K2 pair (agent/K2Queues 0d75c8968): K2's own bytes, its S2T display ELF and S1T manifests.
set -euo pipefail
k=private-data/scratch/K2Queues/inputs; i=$XM1_RUN_WORK/snapshot; p=private-data/scratch/OwnedPlainProgress/inputs/whole-root-startup-task60-transactions
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
mkdir -p "$i"
cp $k/k2/owned/{ffboot.bin,stock-role-ffboot.bin} $k/s2t/owned/{display-s2t-owned.elf,cold-display-sd.json} $k/s1t/{cold-playback-sd.json,cold-file-service-sd.json} "$i/"
src=private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin
printf '%s  %s\n' f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16 "$src" \
  95f7300ffb0b61ae4bd0252925c966a6222513bb7eecb396a50fb65f22eba284 "$i/ffboot.bin" \
  4b50be0efc7e5d3cdf5f2fe773e9d524934eab40447122bbb525ebf48d5f4274 "$i/stock-role-ffboot.bin" | sha256sum --strict -c > "$r/inputs.txt"
sha256sum "$i/display-s2t-owned.elf" "$i/cold-display-sd.json" "$i/cold-playback-sd.json" "$i/cold-file-service-sd.json" >> "$r/inputs.txt"
jq -sce 'map(if type=="array" then . else .carriers end)|add|map({start,bytes})' \
  "$p/application-carriers.json" "$i/cold-playback-sd.json" "$i/cold-file-service-sd.json" > "$w/carriers.json"
cp emulation/s2-bounds/ScanoutIrqStack.hs "$0" "$r/"
ghc -j2 -O1 -XGHC2021 -i/var/home/murph/Code/latent-image/bazel-bin/host -ihost -ihost/firmware -iemulation -ireplacement/startup_artifact -ireplacement/runtime_helpers -outputdir "$w" -o "$w/irq-stack" \
  emulation/s2-bounds/ScanoutIrqStack.hs > "$r/build.log" 2>&1 || { tail -n 40 "$r/build.log"; exit 1; }
"$w/irq-stack" "$src" "$i/stock-role-ffboot.bin" "$i/ffboot.bin" "$w/carriers.json" \
  "$i/display-s2t-owned.elf" "$i/cold-display-sd.json" > "$r/depths.json"
jq -c '.stock_returning_paths[]|select(.name|test("isr|commit"))|{name,entry,bytes,refusal}' "$r/depths.json"
jq -c '.composed_closure[]|{root,bytes,refusal}' "$r/depths.json"
