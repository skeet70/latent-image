#!/usr/bin/env bash
# One owned scanout-pair role on the native SD cold route with the registration observer (XM1_SCANOUT_REGISTRATIONS),
# replaying a stock role's schedule. Writes registrations.json and the receipt to the run result.
# Usage: run-registration-route.sh ROUTE(play|menu|menu-engine-zero) STAGE_DIR STOCK_SCHEDULE_DIR
set -euo pipefail
route=$1 stage=$2 stock=$3
s1=${XM1_S1_INPUTS:-private-data/scratch/KD1Compose/inputs/s1t}
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK; b=bazel-bin
export TMPDIR=$w XM1_SCANOUT_REGISTRATIONS=1
sectors=15126528
firm=private-data/firmware/x-m1-1.50/FWUP0002.DAT
nand=private-data/scratch/ScenarioV4/inputs/c1-scenario-v4-d400k-lens-present/nand-scenario.nand.gz
rom=private-data/analysis/x-m1-1.50/bootrom/bootrom-0x80000000-4000.bin
fixture=private-data/scratch/Task1SdArtifact/inputs/fixed-probe-native-fixture/run.json
ffboot=$stage/ffboot.bin; contract=$stage/scanout-contract.json
"$b/recovery/prepare-sd-boot-card" journal-image "$sectors" "$ffboot" "$s1/ffsys.bin" "$s1/seed.bin" "$w/card.img" "963_FUJI/DSCF3095.JPG=$s1/DSCF3095.JPG" > "$r/layout.json"
truncate -s $((sectors*512)) "$w/card.img"
chmod 0400 "$w/card.img"
observer=$(realpath "$b/emulation/scanout-pair")
sha256sum "$observer" "$ffboot" "$contract" "$firm" "$nand" "$rom" "$fixture" "$stock/receipt.json" > "$r/inputs.sha256"
status=0
"$b/emulation/emulator-slot" "$observer" owned-sd "$route" "$contract" private-data/analysis/x-m1-1.50 "$fixture" "$rom" "$firm" \
  "$nand" "$w/card.img" "$(stat -c %s "$ffboot")" "$stock" "$w/out" > "$r/role.log" 2>&1 || status=$?
for file in registrations.json receipt.json; do [[ ! -f $w/out/$file ]] || cp "$w/out/$file" "$r/"; done
cp "$0" "$r/replay.sh"
tail -n 3 "$r/role.log"
[[ -f $r/registrations.json ]] || exit 1
jq -r 'map("\(.api) \(.target) \(.registrant) \(.count)")[]' "$r/registrations.json" | awk 'END { print NR " registration rows" }'
exit "$status"
