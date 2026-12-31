#!/usr/bin/env bash
# Classifies every movw/movt formation of a K1 census run by how the formed value is used.
# Usage: run-k1-formations.sh CENSUS_JSON
set -euo pipefail
k=private-data/scratch/K1Timer; r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
census=$1
ffboot=$k/inputs/k1/owned/ffboot.bin
printf '%s  %s\n' fca144bad12ddba8ba52507b3cfa82e323608cbcc3e622be98a5ceca69327419 "$ffboot" | sha256sum --strict -c > "$r/inputs.txt"
sha256sum "$census" emulation/s2-bounds/FormationUse.hs >> "$r/inputs.txt"
ghc -XGHC2021 -Wall -Werror -O1 -ihost/firmware -outputdir "$w/build" -o "$w/formation-use" emulation/s2-bounds/FormationUse.hs > "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
"$w/formation-use" "$ffboot" "$census" 0x44a50,0x44c60,0x44ca8,0x44d8c,0xd4a10,0xd4c20,0xd4c68,0xd4d4c > "$r/uses.json"
jq -c 'group_by([.row, .class]) | map({row: .[0].row, class: .[0].class, count: length})' "$r/uses.json" | tee "$r/counts.json"
cp "$0" emulation/s2-bounds/FormationUse.hs "$r/"
