#!/usr/bin/env bash
# Stages the render unit on S2b (owned) and on its full stock twin.
set -euo pipefail
in=private-data/scratch/S2Bounds/inputs/c-s2b${1:-}/owned
out=private-data/scratch/S2Bounds/inputs/c-s2c${1:-}
stage=bazel-bin/replacement/root_task/stage-root-telemetry
u=bazel-bin/replacement/saclac
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
sha256sum "$stage" "$u/render-s2.bin" "$u/render-s2.symbols" "$u/render-s2.elf" "$in/ffboot.bin" "$in/stock-role-ffboot.bin" > "$r/inputs.sha256"
rm -rf "$out"; mkdir -p "$out/owned"
for role in owned stock; do
  parent=$in/ffboot.bin; [[ $role == stock ]] && parent=$in/stock-role-ffboot.bin
  mkdir -p "$w/$role" "$r/$role"
  XM1_RUN_WORK=$w/$role XM1_RUN_RESULT=$r/$role "$stage" cold-render "$parent" "$in/ffsys.bin" "$u/render-s2.bin" "$u/render-s2.symbols"
  jq -c '{parent_ffboot_sha256,ffboot_sha256,stock_role_ffboot_sha256,build_id,unit_start,unit_end,render_bss,rows}' "$r/$role/cold-render-sd.json"
done
cp "$w/owned/ffboot.bin" "$w/owned/ffsys.bin" "$r/owned/cold-render-sd.json" "$out/owned/"
cp "$w/stock/stock-role-ffboot.bin" "$out/owned/stock-role-ffboot.bin"
jq --arg twin "$(sha256sum "$w/stock/stock-role-ffboot.bin" | cut -d' ' -f1)" '.stock_role_ffboot_sha256=$twin' \
  "$r/owned/cold-render-sd.json" > "$out/owned/cold-display-sd.json"
cp "$in/scanout-contract.json" "$out/owned/"
cp "$u/render-s2.elf" "$u/render-s2.symbols" "$u/render-s2.bin" "$out/owned/"
cp "$0" "$r/replay.sh"
