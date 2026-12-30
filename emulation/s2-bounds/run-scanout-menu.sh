#!/usr/bin/env bash
# One scanout-pair role on the native SD body route (boot, MENU, down, BACK, PLAY).
# Usage: run-scanout-menu.sh SNAPSHOT_DIR ROLE(stock|owned|register-order|skipped-drain) OUTPUT_NAME [STOCK_NAME] [ROUTE(menu|menu-engine-zero)]
# stock boots SNAPSHOT_DIR/stock-role-ffboot.bin; the others boot SNAPSHOT_DIR[-ROLE]/ffboot.bin and replay inputs/STOCK_NAME.
set -euo pipefail
snap=$1 role=$2 name=$3 stock=${4:-} route=${5:-menu}
s=private-data/scratch/S2Bounds; i=$s/inputs/$snap; card=private-data/scratch/S1Integrate/inputs/s1-d9711132
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK; b=bazel-bin
export TMPDIR=$w
sectors=15126528
firm=private-data/firmware/x-m1-1.50/FWUP0002.DAT
nand=private-data/scratch/ScenarioV4/inputs/c1-scenario-v4-d400k-lens-present/nand-scenario.nand.gz
rom=private-data/analysis/x-m1-1.50/bootrom/bootrom-0x80000000-4000.bin
fixture=private-data/scratch/Task1SdArtifact/inputs/fixed-probe-native-fixture/run.json
case $role in
  stock) ffboot=$i/stock-role-ffboot.bin; mode=stock-sd ;;
  owned) ffboot=$i/ffboot.bin; mode=owned-sd ;;
  register-order|skipped-drain) ffboot=$i-$role/ffboot.bin; mode=owned-sd ;;
  *) echo "unknown role $role" >&2; exit 2 ;;
esac
contract=$i/scanout-contract.json
"$b/recovery/prepare-sd-boot-card" journal-image "$sectors" "$ffboot" "$card/ffsys.bin" "$card/seed.bin" "$w/card.img" "963_FUJI/DSCF3095.JPG=$card/DSCF3095.JPG" > "$r/layout.json"
truncate -s $((sectors*512)) "$w/card.img"
chmod 0400 "$w/card.img"
length=$(stat -c %s "$ffboot")
observer=$(realpath "$b/emulation/scanout-pair")
sha256sum "$ffboot" "$contract" "$observer" "$firm" "$nand" "$rom" "$fixture" > "$r/inputs.txt"
schedule=()
[[ $mode == owned-sd ]] && schedule=("$s/inputs/$stock")
status=0
"$b/emulation/emulator-slot" "$observer" "$mode" "$route" "$contract" private-data/analysis/x-m1-1.50 "$fixture" "$rom" "$firm" \
  "$nand" "$w/card.img" "$length" "${schedule[@]}" "$w/$name" > "$r/role.log" 2>&1 || status=$?
mkdir -p "$s/inputs/$name"
for file in receipt.json calls.json unattributed.json fetches.json rom-to-vector.json; do
  [[ ! -f $w/$name/$file ]] || cp "$w/$name/$file" "$s/inputs/$name/"
done
[[ ! -f $w/$name/receipt.json ]] || cp "$w/$name/receipt.json" "$r/receipt.json"
cp "$0" "$r/replay.sh"
tail -n 3 "$r/role.log"
exit "$status"
