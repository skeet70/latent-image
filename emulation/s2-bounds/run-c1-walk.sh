#!/usr/bin/env bash
# Interrupt-path depths on the Body B C1 image (FFBOOT 4c327e30, bundle sd-c1ld) with C1's own kernel (S2Bounds §13).
set -euo pipefail
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK; s=emulation/s2-bounds; a=private-data/analysis/x-m1-1.50/decode
ffboot=private-data/scratch/C1Bind/inputs/release-1e536f0a/binding/bundle/sd-c1ld/ffboot.bin
printf '%s  %s\n' 4c327e308b25656c9cd6dc803abb545d8a2547e16f001bea78a82555e237bd0b "$ffboot" | sha256sum --strict -c > "$r/expected.txt"
sha256sum "$ffboot" "$a/loader-40000.bin" "$a/loader-d0000.bin" "$s/C1Walk.hs" "$s/c1-sites.txt" host/firmware/StockStack.hs > "$r/inputs.txt"
ghc -XGHC2021 -Wall -O1 -i/var/home/murph/Code/latent-image/bazel-bin/host -ihost -ihost/firmware -iemulation -ireplacement/startup_artifact \
  -outputdir "$w/build" -o "$w/c1-walk" "$s/C1Walk.hs" > "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
for list in entries chain; do
  "$w/c1-walk" "$ffboot" "$a/loader-40000.bin" "$a/loader-d0000.bin" "$s/c1-sites.txt" "$s/c1-$list.txt" > "$r/$list.txt"
done
awk '!/^(slot|restore|end|literal-call) /' "$r/entries.txt"
cp "$0" "$s/C1Walk.hs" "$s/c1-sites.txt" "$s/c1-entries.txt" "$s/c1-chain.txt" "$r/"
