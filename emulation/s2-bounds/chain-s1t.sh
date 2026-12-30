#!/usr/bin/env bash
# Restages S1's cold media on the resident transactions parent with the BOOTJ003 file service, into bundle/ of the result.
# Usage: chain-s1t.sh TRANSACTIONS_PARENT_DIR S1_DIR [SUFFIX]
set -euo pipefail
parent=$1 s1=$2 suffix=${3:-probe}
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK; b=bazel-bin
out=$r/bundle
src=private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin
elf=$b/replacement/file_service/cold-file-service-journal-startup-$suffix.elf
prep=$b/recovery/prepare-sd-boot-card
stage=$b/replacement/root_task/stage-root-telemetry
sectors=15126528
sha256sum "$elf" "$prep" "$stage" "$parent/ffboot.bin" "$s1/cold-playback.bin" "$s1/cold-playback.elf" > "$r/tools.txt"
"$prep" journal-image "$sectors" "$parent/ffboot.bin" "$parent/ffsys.bin" "$s1/seed.bin" "$w/planned.img" "963_FUJI/DSCF3095.JPG=$s1/DSCF3095.JPG" > "$r/planned-layout.json"
"$stage" cold-media "$parent/ffboot.bin" "$parent/ffsys.bin" "$src" "$s1/cold-playback.bin" "$s1/cold-playback.elf" "$elf" "$w/planned.img"
mkdir "$out"
cp "$w/ffboot.bin" "$w/ffsys.bin" "$r/cold-file-service-sd.json" "$r/cold-playback-sd.json" "$out/"
cp "$elf" "$out/cold-file-service.elf"
cp "$s1/cold-playback.bin" "$s1/cold-playback.elf" "$s1/seed.bin" "$s1/DSCF3095.JPG" "$out/"
cp "$0" "$r/replay.sh"
jq -c '{ffboot_sha256,build_id,service_end,journal_probe}' "$r/cold-file-service-sd.json"
