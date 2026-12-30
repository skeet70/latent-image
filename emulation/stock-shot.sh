#!/usr/bin/env bash
# stock-shot.sh SDK FFBOOT PLAN DOCUMENT NAME: one native run of FFBOOT with a card that holds the photos DSCF3093 to 3095.
# The run's result directory gets native-run.json, the frames, the card's changes, the files the run left in DCIM and fsck.txt.
# XM1_SHOT_INPUTS names another directory with the photos, the NAND scenario and the card's loader files.
set -uo pipefail
[[ $# == 5 ]] || { sed -n 2,4p "$0" >&2; exit 2; }
if [[ -z ${XM1_RUN_WORK:-} ]]; then
  export XM1_EMULATOR_MEMORY_MAX=${XM1_EMULATOR_MEMORY_MAX:-3G}
  exec devenv shell -- run-output exec --label "stock-shot-$5" -- bash "$0" "$@"
fi
sdk=$1 image=$2 plan=$3 document=$4 w=$XM1_RUN_WORK r=$XM1_RUN_RESULT sectors=15126528
i=${XM1_SHOT_INPUTS:-private-data/scratch/Trunk/shot}; export TMPDIR=$w MTOOLS_SKIP_CHECK=1
bazel-bin/recovery/prepare-sd-boot-card journal-image $sectors "$image" "$i/card/ffsys.bin" "$i/card/seed.bin" "$w/card.img" \
  "963_FUJI/DSCF3093.JPG=$i/jpeg/a.jpg" "963_FUJI/DSCF3094.JPG=$i/jpeg/b.jpg" "963_FUJI/DSCF3095.JPG=$i/jpeg/c.jpg" > "$r/layout.json" || exit 1
truncate -s $((sectors * 512)) "$w/card.img"; chmod 0600 "$w/card.img"
sha256sum "$image" "$plan" "$document" "$sdk/bin/fujimod-xm1-ram-push" > "$r/inputs.sha256"
bazel-bin/emulation/emulator-slot "$sdk/bin/fujimod-xm1-ram-push" observe-native-run "$document" private-data/analysis/x-m1-1.50/bootrom/bootrom-0x80000000-4000.bin \
  private-data/firmware/x-m1-1.50/FWUP0002.DAT "$i/card/nand-scenario.nand.gz" "$w/card.img" "$(stat -c %s "$image")" "$plan" "$w/out"
status=$?
[[ -d $w/out ]] || exit "$status"
"$sdk/bin/fujimod-xm1-ram-push" apply-card-changes "$w/card.img" "$w/out" || status=1
offset=$(($(od -An -tu4 -j454 -N4 "$w/card.img") * 512))
mcopy -s -n -i "$w/card.img@@$offset" ::/DCIM "$w/out/" || status=1
dd if="$w/card.img" of="$w/part.img" bs=512 skip=$((offset / 512)) conv=sparse status=none
fsck.fat -n "$w/part.img" > "$w/out/fsck.txt" || status=1
cp -r "$w/out/." "$r/"
exit "$status"
