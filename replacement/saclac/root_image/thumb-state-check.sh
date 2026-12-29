#!/usr/bin/env bash
# thumb-state-check.sh READELF ELF DISASM: what stock assumes of ARM code. Refused: a trap word that a branch reaches or
# whose predecessor is not a branch to itself; an entry stock calls (`xm1_saclac_root_*`, the frame and file handlers, the
# bridges) in Thumb state; and an address of an interrupt controller, `[0xfffb3000, 0xfffb5000)`. Register arithmetic is
# not followed.
set -euo pipefail
readelf=$1 elf=$2 disasm=$3
"$readelf" -sW "$elf" | awk '
  $4 == "FUNC" && ($NF ~ /^xm1_saclac_root_/ || $NF ~ /^(frame_handler|file_opened|file_done)$/ || $NF ~ /_bridge$/) {
    entries++
    if ($2 ~ /[13579bdf]$/) { print $NF " is a Thumb entry"; bad++ }
  }
  END { if (entries < 50) { print entries + 0 " stock-called entries read"; exit 1 } printf "%d stock-called entries, all ARM\n", entries; exit bad > 0 }'
awk -F '\t' '
  /^ *[0-9a-f]+:/ {
    at = $1; sub(/:.*/, "", at); sub(/^ +/, "", at)
    operation = $2; sub(/\.[nw]$/, "", operation)
    target = $3; sub(/ .*/, "", target); sub(/^0x/, "", target)
    if (operation ~ /^(trap|udf|bkpt)$/) { traps++; trap[at] = 1; if (!parked) { print operation " at 0x" at " follows no branch to itself"; bad++ } }
    if (operation ~ /^(b|bl|blx|cbz|cbnz)(eq|ne|hs|lo|mi|pl|vs|vc|hi|ls|ge|lt|gt|le)?$/) {
      if (operation ~ /^cb/) { target = $3; sub(/^[^,]*, */, "", target); sub(/ .*/, "", target); sub(/^0x/, "", target) }
      reached[target] = at
    }
    if ($0 ~ /#0xfffb([^0-9a-f]|$)/ || (operation == ".word" && tolower($3) ~ /^0xfffb[34]/)) { print "interrupt controller address at 0x" at; bad++ }
    parked = operation == "b" && target == at
  }
  END {
    for (at in trap) if (at in reached) { print "trap at 0x" at " is reached from 0x" reached[at]; bad++ }
    if (!traps) { print "no trap words read"; exit 1 }
    printf "%d trap words, none reachable\n", traps
    exit bad > 0
  }' "$disasm"
