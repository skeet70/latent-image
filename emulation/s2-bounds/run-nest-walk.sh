#!/usr/bin/env bash
# IRQ-root depths with the extended stock walker on K1, its twin, K2 and K2's twin (S2Bounds §14).
set -euo pipefail
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK; s=emulation/s2-bounds
p=private-data/scratch/OwnedPlainProgress/inputs/whole-root-startup-task60-transactions
k1=private-data/scratch/K1Timer/inputs; k2=private-data/scratch/K2Queues/inputs/k2/owned
src=private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin
printf '%s  %s\n' \
  f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16 "$src" \
  fca144bad12ddba8ba52507b3cfa82e323608cbcc3e622be98a5ceca69327419 "$k1/k1/owned/ffboot.bin" \
  109717c88ea3f10188762964c568c8df169b9977cf09be90feb52ab52469ae28 "$k1/k1/owned/stock-role-ffboot.bin" \
  95f7300ffb0b61ae4bd0252925c966a6222513bb7eecb396a50fb65f22eba284 "$k2/ffboot.bin" \
  4b50be0efc7e5d3cdf5f2fe773e9d524934eab40447122bbb525ebf48d5f4274 "$k2/stock-role-ffboot.bin" | sha256sum --strict -c > "$r/inputs.txt"
sha256sum "$s/NestWalk.hs" "$s/nest-sites.txt" "$s/nest-sites-enabled.txt" "$s/nest-entries.txt" host/firmware/StockStack.hs >> "$r/inputs.txt"
# Enabled depths stop at the stock reporter's critical interval (C1 r14's contraction of 0x726658 to 104 B).
awk 1 "$s/nest-sites.txt" "$s/nest-sites-enabled.txt" > "$w/sites-enabled.txt"
jq -sce 'map(if type=="array" then . else .carriers end)|add|map({start,bytes,owned_sha256})' \
  "$p/application-carriers.json" "$k1/s1t/cold-playback-sd.json" "$k1/s1t/cold-file-service-sd.json" > "$w/all-carriers.json"
# A carrier guards owned code only where the image holds its owned bytes.
applied() {
  jq -r '.[]|"\(.start) \(.bytes) \(.owned_sha256 // "")"' "$w/all-carriers.json" | while read -r start bytes owned; do
    got=$(dd if="$1" bs=4096 iflag=skip_bytes,count_bytes skip="$start" count="$bytes" status=none | sha256sum | cut -d' ' -f1)
    if [[ -z $owned || $got == "$owned" ]]; then printf '{"start":%d,"bytes":%d}\n' "$start" "$bytes"; fi
  done | jq -s . > "$2"
}
ghc -XGHC2021 -Wall -O1 -i/var/home/murph/Code/latent-image/bazel-bin/host -ihost -ihost/firmware -iemulation -ireplacement/startup_artifact \
  -outputdir "$w/build" -o "$w/nest-walk" "$s/NestWalk.hs" > "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
for role in k1:$k1/k1/owned/ffboot.bin:yes twin:$k1/k1/owned/stock-role-ffboot.bin:no k2:$k2/ffboot.bin:yes k2-twin:$k2/stock-role-ffboot.bin:no; do
  IFS=: read -r name image owned <<< "$role"
  applied "$image" "$r/$name-carriers.json"
  "$w/nest-walk" "$src" "$image" "$r/$name-carriers.json" "$owned" "$s/nest-sites.txt" "$s/nest-entries.txt" > "$r/$name.txt"
  "$w/nest-walk" "$src" "$image" "$r/$name-carriers.json" "$owned" "$w/sites-enabled.txt" "$s/nest-entries.txt" > "$r/$name-enabled.txt"
done
cp "$0" "$s/NestWalk.hs" "$s/nest-sites.txt" "$s/nest-sites-enabled.txt" "$s/nest-entries.txt" "$w/all-carriers.json" "$r/"
