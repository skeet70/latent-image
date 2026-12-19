#!/usr/bin/env bash
# S1's g1 method for S1T (c3bbe8e8) against its playback child (e8541c52), with per-span changed-byte counts.
set -euo pipefail
s=private-data/scratch/S2Bounds/inputs; r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
parent=$s/s1t-playback-child/ffboot.bin; child=$s/c-s1t/ffboot.bin
f=$s/c-s1t/cold-file-service-sd.json; p=$s/c-s1t/cold-playback-sd.json
printf '%s  %s\n' e8541c52a64f1f14c888196abe515bce8f7196295ee8b1cfe52b7e97c8d37d1d "$parent" \
  c3bbe8e85b6bcd82e8f9f77ce501a55dfcaba915ac98cb504e47e1ece7654ddf "$child" | sha256sum --strict -c > "$r/inputs.txt"
{ echo "11314176 11314208 header"
  jq -r '"\(.service_start) \(.service_end) file-service-bank",
    "\(.file_receipt.base) \(.file_receipt.base+.file_receipt.bytes) file-receipt",
    "\(.journal_probe.base) \(.journal_probe.base+.journal_probe.bytes) journal-extent",
    (.carriers[]|"\(.start) \(.start+.bytes) file-service-carrier")' "$f"
  jq -r '"\(.playback_trace_storage.base) \(.playback_trace_storage.base+.playback_trace_storage.bytes+4) playback-trace",
    "\(.preserved_zero_storage[0]) \(.preserved_zero_storage[1]) playback-preserved-zero",
    (.carriers[]|"\(.start) \(.start+.bytes) jpeg-publication")' "$p"
} | sort -n > "$r/declared-extents.txt"
cmp -l "$child" "$parent" > "$w/diff.txt" || true
awk -v allowed="$r/declared-extents.txt" '
  BEGIN { n=0; while ((getline line < allowed) > 0) { split(line, p, " "); lo[n]=p[1]; hi[n]=p[2]; kind[n]=p[3]; n++ } }
  { at=$1-1; inside=0; for (i=0;i<n;i++) if (at>=lo[i] && at<hi[i]) { inside=1; count[kind[i]]++; break }
    if (!inside) print at > "/dev/stderr" }
  END { for (k in count) print k, count[k] }' "$w/diff.txt" 2> "$r/outside.txt" | sort > "$r/changed-by-kind.txt"
awk '{print $1-1}' "$w/diff.txt" | awk '
  { if (NR==1 || $1!=prev+1) { if (NR>1) printf "%d %d\n", start, prev+1; start=$1 } prev=$1 }
  END { if (NR>0) printf "%d %d\n", start, prev+1 }' > "$r/changed-ranges.txt"
jq -nc --argjson changed "$(grep -c '' "$w/diff.txt" || true)" --argjson ranges "$(grep -c '' "$r/changed-ranges.txt" || true)" \
  --argjson outside "$(grep -c '' "$r/outside.txt" || true)" --rawfile kinds "$r/changed-by-kind.txt" \
  '{parent:"e8541c52",child:"c3bbe8e8",changed_bytes:$changed,changed_ranges:$ranges,outside_declared:$outside,
    by_kind:($kinds|split("\n")|map(select(.!="")|split(" ")|{(.[0]):(.[1]|tonumber)})|add)}' | tee "$r/verdict.json"
test ! -s "$r/outside.txt"
