#!/usr/bin/env bash
# Stages the FIFO guard on the S2 display image (owned) and on its stock-role twin (full stock twin).
set -euo pipefail
in=private-data/scratch/S2Bounds/inputs/c-s2t/owned
variant=${1:-}
out=private-data/scratch/S2Bounds/inputs/c-s2b$variant
stage=bazel-bin/replacement/root_task/stage-root-telemetry
g=bazel-bin/replacement/persistence_guard
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
sha256sum "$stage" "$g/guard-s2$variant.bin" "$g/guard-s2$variant.symbols" "$g/guard-s2$variant.elf" "$in/ffboot.bin" "$in/stock-role-ffboot.bin" > "$r/inputs.sha256"
rm -rf "$out"; mkdir -p "$out/owned" "$out/stock"
for role in owned stock; do
  parent=$in/ffboot.bin; [[ $role == stock ]] && parent=$in/stock-role-ffboot.bin
  mkdir -p "$w/$role" "$r/$role"
  XM1_RUN_WORK=$w/$role XM1_RUN_RESULT=$r/$role "$stage" cold-guard "$parent" "$in/ffsys.bin" "$g/guard-s2$variant.bin" "$g/guard-s2$variant.symbols"
  jq -c '{parent_ffboot_sha256,ffboot_sha256,stock_role_ffboot_sha256,build_id,unit_start,unit_end,bss}' "$r/$role/cold-guard-sd.json"
done
cp "$w/owned/ffboot.bin" "$w/owned/ffsys.bin" "$r/owned/cold-guard-sd.json" "$out/owned/"
cp "$w/stock/stock-role-ffboot.bin" "$out/owned/stock-role-ffboot.bin"
jq --arg twin "$(sha256sum "$w/stock/stock-role-ffboot.bin" | cut -d' ' -f1)" --arg display "$(jq -r .stock_role_ffboot_sha256 "$r/owned/cold-guard-sd.json")" \
  '.display_only_ffboot_sha256=$display | .stock_role_ffboot_sha256=$twin' "$r/owned/cold-guard-sd.json" > "$out/owned/cold-display-sd.json"
cp "$g/guard-s2$variant.elf" "$g/guard-s2$variant.symbols" "$g/guard-s2$variant.bin" "$out/owned/"
cp "$0" "$r/replay.sh"
