#!/usr/bin/env bash
# G2Scan over S2c's 9 published scanout entries, 23 render rows, Task 1's 0xbfb124 carrier and the 0x64c5e0 guard
# site on the S2c FFBOOT (dbc31b57), then classification of every hit by bytes. Host-only.
set -euo pipefail
s=private-data/scratch/S2Bounds; i=$s/inputs; r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
p=private-data/scratch/OwnedPlainProgress/inputs/whole-root-startup-task60-transactions
ffboot=$i/c-s2c/owned/ffboot.bin
printf '%s  %s\n' dbc31b5713b38a2085ef573c61929489b8204d2cca75425279a50484c12ac58f "$ffboot" \
  9fed561b9b7c4250d57be1a21812a1ea255da78212fcd6d014c5ade5ff92868e "$i/c-s2c/owned/cold-render-sd.json" \
  c775d578707b866f25e0949621b4bbf1f1a807ed1a8219627db5c8badec7b1e1 "$i/c-s2t/owned/cold-display-sd.json" \
  0d15c94864838153ff8c88013ccec458feaf5865121b6e74c8a2c568f595e5e8 "$i/c-s2b/owned/cold-guard-sd.json" | sha256sum --strict -c > "$r/inputs.txt"
sha256sum replacement/shim_check/G2Scan.hs replacement/shim_check/Replacement/ShimCheck/ReferenceCensus.hs "$s/inputs/x70view/function-ranges.json" >> "$r/inputs.txt"
# Rows: name entry low high kind. Entry extents are x70view function-ranges rows (55436fc85c); a word row
# is the replaced word alone, with no entry excluded.
cat > "$w/rows.txt" <<'ROWS'
isr_one 0x6c6eb0 0x6c6eb0 0x6c70e4 entry
isr_zero 0x6c70e4 0x6c70e4 0x6c7318 entry
scheduler_register 0x6c7318 0x6c7318 0x6c75f0 entry
item_configuration 0x6c9cf4 0x6c9cf4 0x6c9d44 entry
range_packet 0x6c9d44 0x6c9d44 0x6c9e7c entry
range_enabled 0x6c9e7c 0x6c9e7c 0x6c9f70 entry
group_options 0x6c9f70 0x6c9f70 0x6ca04c entry
commit_zero 0x6cb0c4 0x6cb0c4 0x6cb0d8 entry
commit_one 0x6cb0d8 0x6cb0d8 0x6cb0ec entry
rb_modal_entry 0xbfb028 0xbfb028 0xbfb124 entry
rb_menu_engine_entry 0xbf95c8 0xbf95c8 0xbf95f4 entry
rb_render_tree_entry 0x1164e1c 0x1164e1c 0x1165aa0 entry
rb_render_picker_entry 0x1163f2c 0x1163f2c 0x1164e1c entry
rb_render_pane_entry 0x11662a0 0x11662a0 0x11675ec entry
rb_render_draw_root 0x115815c 0x115815c 0x1158188 entry
rb_render_frame_entry 0x6d7920 0x6d7920 0x6d7e00 entry
task1_once_duty 0xbfb124 0xbfb124 0xbfb1b8 entry
fifo_guard 0x0 0x64c5e0 0x64c5e4 word
ROWS
for site in 0xc32404 0xca02c0 0xca030c 0xca4824 0xca5070 0xcc464c 0xd152a4 0xd449ac 0xd44d24 0xc2eba0 \
            0xc2da10 0xc2eb6c 0xc2f368 0xc2f39c 0xc32298 0xc32360; do
  printf 'present_%x 0x0 %s 0x%x word\n' "$site" "$site" "$((site + 4))" >> "$w/rows.txt"
done
while read -r _ entry low high _; do printf '%d %d %d\n' "$((entry))" "$((low))" "$((high))"; done < "$w/rows.txt" > "$w/extents.txt"
while read -r base bytes name; do
  dd if="$ffboot" of="$w/$name.bin" bs=4096 iflag=skip_bytes,count_bytes skip="$((base))" count="$((bytes))" status=none
  printf '%d %s\n' "$((base))" "$w/$name.bin"
done > "$w/images.txt" <<'IMAGES'
0x40000 0xdae0 loader-a
0xd0000 0xdaa0 loader-b
0x61c400 0x282800 image4
0xaca400 0x127600 bank
0xbf1a00 0x4f1e60 image5
0x1100000 0x360000 plain
IMAGES
{ jq -r '.code_ranges[]|"\(.start) \(.end)"' replacement/stock-entries.json
  printf '%s\n' "0xacaa00 0xacf34c" "0xad3300 0xad5340" "0xae0000 0xae8ebc" "0xae9580 0xaecd50" "0xaef000 0xaf03fc" "0xaf2600 0xb015e4"
} | while read -r st en; do printf '%d %d\n' "$((st))" "$((en))"; done > "$w/code.txt"
{ jq -r '.publications[].address' "$i/c-s2t/owned/cold-display-sd.json" "$i/c-s2b/owned/cold-guard-sd.json" "$i/c-s2c/owned/cold-render-sd.json"
  jq -r '.[]|.start' "$p/application-carriers.json"
  jq -r '.carriers[]|.start' "$i/c-s1t/cold-playback-sd.json" "$i/c-s1t/cold-file-service-sd.json"
  awk '$5=="entry" {print $2}' "$w/rows.txt"
  awk '$5=="word" {print $3}' "$w/rows.txt"
} | while read -r a; do printf '%d\n' "$((a))"; done | sort -un > "$w/published.txt"
cp "$w/rows.txt" "$w/images.txt" "$w/code.txt" "$w/published.txt" emulation/s2-bounds/run-census-s2c.sh emulation/s2-bounds/RowCensus.hs emulation/s2-bounds/RowCensusRules.hs "$r/"
ghc -XGHC2021 -Wall -Werror -O1 -ihost/firmware -ireplacement/shim_check -outputdir "$w/build" -o "$w/g2scan" replacement/shim_check/G2Scan.hs > "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
"$w/g2scan" "$w/extents.txt" "$w/code.txt" "$w/images.txt" "$r/refs.tsv" | tee "$r/counts.txt"
ghc -XGHC2021 -O1 -i/var/home/murph/Code/latent-image/bazel-bin/host -ihost -ihost/firmware -iemulation -iemulation/s2-bounds -ireplacement/startup_artifact \
  -outputdir "$w/build2" -o "$w/row-census" emulation/s2-bounds/RowCensus.hs >> "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
"$w/row-census" "$w/rows.txt" "$r/refs.tsv" "$w/images.txt" "$w/code.txt" "$s/inputs/x70view/function-ranges.json" "$w/published.txt" > "$r/census.json"
jq -c '{g2scan_rows, formations, total:(.references|length), hazards:([.references[]|select(.hazard)]|length),
  by_class:(.references|group_by(.class)|map({(.[0].class):length})|add)}' "$r/census.json" | tee "$r/summary.json"
