#!/usr/bin/env bash
# S1's g1 method on the restaged chain: every byte of S2c's FFBOOT that differs from S1T lies in a span one of the
# S2T, S2b or S2c manifests declares.
set -euo pipefail
s=private-data/scratch/S2Bounds/inputs; r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
parent=$s/c-s1t/ffboot.bin; child=$s/c-s2c/owned/ffboot.bin
printf '%s  %s\n' c3bbe8e85b6bcd82e8f9f77ce501a55dfcaba915ac98cb504e47e1ece7654ddf "$parent" \
  dbc31b5713b38a2085ef573c61929489b8204d2cca75425279a50484c12ac58f "$child" | sha256sum --strict -c > "$r/inputs.txt"
for f in c-s2t/owned/cold-display-sd.json c-s2b/owned/cold-guard-sd.json c-s2c/owned/cold-render-sd.json; do
  jq -r --arg f "$f" '.changed_spans[] | "\(.start) \(.end) \($f)"' "$s/$f"
done | sort -n -u > "$r/declared-extents.txt"
cmp -l "$child" "$parent" > "$w/diff.txt" || true
awk '{print $1-1}' "$w/diff.txt" | awk '
  { if (NR==1 || $1!=prev+1) { if (NR>1) printf "%d %d\n", start, prev+1; start=$1 } prev=$1 }
  END { if (NR>0) printf "%d %d\n", start, prev+1 }' > "$r/changed-ranges.txt"
awk -v allowed="$r/declared-extents.txt" '
  BEGIN { n=0; while ((getline line < allowed) > 0) { split(line, p, " "); lo[n]=p[1]; hi[n]=p[2]; n++ } }
  { at=$1-1; inside=0; for (i=0;i<n;i++) if (at>=lo[i] && at<hi[i]) { inside=1; break }
    if (!inside) print at }' "$w/diff.txt" > "$r/outside.txt"
awk -v changed="$r/changed-ranges.txt" '
  BEGIN { m=0; while ((getline line < changed) > 0) { split(line, p, " "); clo[m]=p[1]; chi[m]=p[2]; m++ } }
  { hit=0; for (i=0;i<m;i++) if (clo[i] < $2 && $1 < chi[i]) { hit=1; break } if (!hit) print }' "$r/declared-extents.txt" > "$r/declared-unchanged.txt"
jq -nc --argjson changed "$(grep -c '' "$w/diff.txt" || true)" --argjson ranges "$(grep -c '' "$r/changed-ranges.txt" || true)" \
  --argjson outside "$(grep -c '' "$r/outside.txt" || true)" --argjson unchanged "$(grep -c '' "$r/declared-unchanged.txt" || true)" \
  '{parent:"c3bbe8e8",child:"dbc31b57",changed_bytes:$changed,changed_ranges:$ranges,outside_declared:$outside,declared_spans_with_no_change:$unchanged}' | tee "$r/verdict.json"
cp "$0" "$r/replay.sh"
test ! -s "$r/outside.txt"
