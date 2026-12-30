#!/usr/bin/env bash
# Stages the owned scanout, its stock-role twin and the two defect controls on a parent bundle.
# Usage: stage-s2a.sh [PARENT_DIR DISPLAY_PREFIX OUTPUT_DIR]
set -euo pipefail
s1=${1:-private-data/scratch/S1Integrate/inputs/s1-d9711132}
prefix=${2:-display-s2}
out=${3:-private-data/scratch/S2Build/inputs/s2a}
variants=${4:-owned register-order skipped-drain}
src=private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin
stage=bazel-bin/replacement/root_task/stage-root-telemetry
b=bazel-bin/replacement/display_scanout
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
sha256sum "$stage" "$b/$prefix"-*.bin "$b/$prefix"-*.symbols "$b/$prefix"-*.elf "$s1/ffboot.bin" "$s1/ffsys.bin" > "$r/inputs.sha256"
for variant in $variants; do
  mkdir -p "$w/$variant" "$r/$variant"
  XM1_RUN_WORK=$w/$variant XM1_RUN_RESULT=$r/$variant "$stage" cold-display "$s1/ffboot.bin" "$s1/ffsys.bin" "$src" \
    "$b/$prefix-$variant.bin" "$b/$prefix-$variant.symbols"
  rm -rf "$out/$variant"
  mkdir -p "$out/$variant"
  cp "$w/$variant/ffboot.bin" "$w/$variant/stock-role-ffboot.bin" "$w/$variant/ffsys.bin" "$r/$variant/cold-display-sd.json" "$out/$variant/"
  cp "$b/$prefix-$variant.elf" "$b/$prefix-$variant.symbols" "$b/$prefix-$variant.bin" "$out/$variant/"
  jq '.contract' "$r/$variant/cold-display-sd.json" > "$out/$variant/scanout-contract.json"
  jq -c '{ffboot_sha256,stock_role_ffboot_sha256,build_id,display_start,display_end}' "$r/$variant/cold-display-sd.json"
done
cp "$0" "$r/replay.sh"
