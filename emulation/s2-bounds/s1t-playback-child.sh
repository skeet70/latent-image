#!/usr/bin/env bash
# Recovers S1T's playback child (e8541c52): the transactions parent's bytes over every span the S1T file-service
# manifest declares, then the bank record for the playback body, checked against the manifest's parent digest.
set -euo pipefail
c=private-data/scratch/S2Bounds/inputs/c-s1t; o=private-data/scratch/S2Bounds/inputs/s1t-playback-child
base=private-data/scratch/OwnedPlainProgress/inputs/whole-root-startup-task60-transactions/ffboot.bin
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
f=$c/cold-file-service-sd.json
want=$(jq -er .parent_ffboot_sha256 "$f")
jq -r '"\(.service_start) \(.service_end)",
  "\(.file_receipt.base) \(.file_receipt.base+.file_receipt.bytes)",
  "\(.journal_probe.base) \(.journal_probe.base+.journal_probe.bytes)",
  (.carriers[]|"\(.start) \(.start+.bytes)")' "$f" > "$r/file-service-spans.txt"
p=$c/cold-playback-sd.json
bank=$((0xaca400)); end=$(jq -er .playback_end "$p"); build=$(jq -er .build_id "$p")
cp "$c/ffboot.bin" "$w/restored.bin"
while read -r lo hi; do
  dd if="$base" of="$w/restored.bin" bs=4096 iflag=skip_bytes,count_bytes oflag=seek_bytes conv=notrunc \
    skip="$lo" seek="$lo" count="$((hi - lo))" status=none
done < "$r/file-service-spans.txt"
crc=$(dd if="$w/restored.bin" bs=4096 iflag=skip_bytes,count_bytes skip=$((bank + 32)) count=$((end - bank - 32)) status=none \
  | gzip -c | tail -c8 | od -An -tu4 -N4 | tr -d ' ')
word() { printf '%08x' "$1" | sed 's/\(..\)\(..\)\(..\)\(..\)/\\x\4\\x\3\\x\2\\x\1/'; }
trace=$(jq -er .playback_trace_storage.base "$p")
for bss_end in $((trace + 0x6f20)) $(jq -er '.playback_trace_storage|.base+.bytes+4' "$p"); do
  cp "$w/restored.bin" "$w/candidate.bin"
  printf "$(word $((0x584d314f)))$(word $bank)$(word $((end - bank)))$(word "$crc")$(word "$build")$(word "$trace")$(word "$bss_end")$(word 0)" \
    | dd of="$w/candidate.bin" bs=32 oflag=seek_bytes conv=notrunc seek="$bank" status=none
  got=$(sha256sum "$w/candidate.bin" | cut -d' ' -f1)
  printf '%s bss_end=%x\n' "$got" "$bss_end" | tee -a "$r/candidates.txt"
  if [[ $got == "$want" ]]; then mkdir -p "$o"; cp "$w/candidate.bin" "$o/ffboot.bin"; echo "recovered $want" | tee "$r/verdict.txt"; exit 0; fi
done
exit 1
