#!/usr/bin/env bash
# One scanout-pair role on the native SD body route (boot, MENU, down, BACK, PLAY).
# Usage: run-scanout-menu.sh SNAPSHOT_DIR ROLE(stock|owned|register-order|skipped-drain) S1_DIR NAND RUN_JSON [STOCK_DIR]
#        [ROUTE(menu|menu-engine-zero)]
# stock boots SNAPSHOT_DIR/stock-role-ffboot.bin; the others boot SNAPSHOT_DIR[-ROLE]/ffboot.bin and replay STOCK_DIR, the
# observation/ of a stock role's result.
set -euo pipefail
i=$1 role=$2 card=$3 nand=$4 fixture=$5 stock=${6:-} route=${7:-menu}
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK; b=bazel-bin
export TMPDIR=$w
sectors=15126528
firm=private-data/firmware/x-m1-1.50/FWUP0002.DAT
rom=private-data/analysis/x-m1-1.50/bootrom/bootrom-0x80000000-4000.bin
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
[[ $mode == owned-sd ]] && schedule=("$stock")
status=0
"$b/emulation/emulator-slot" "$observer" "$mode" "$route" "$contract" private-data/analysis/x-m1-1.50 "$fixture" "$rom" "$firm" \
  "$nand" "$w/card.img" "$length" "${schedule[@]}" "$w/observation" > "$r/role.log" 2>&1 || status=$?
mkdir "$r/observation"
for file in receipt.json calls.json unattributed.json fetches.json rom-to-vector.json; do
  [[ ! -f $w/observation/$file ]] || cp "$w/observation/$file" "$r/observation/"
done
cp "$0" "$r/replay.sh"
tail -n 3 "$r/role.log"
exit "$status"
