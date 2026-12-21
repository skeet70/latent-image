#!/usr/bin/env bash
# k7b-a-sites.txt names exactly the register calls in k7b-a's disassembly, and each targets loader A's lock acquire
# 0x439d8 or release 0x43a14. Usage: check-k7b-sites.sh SITES DISASM
set -euo pipefail
sites=$1 disasm=$2
listed=$(awk '{print $1}' "$sites" | sort)
found=$(awk -F'\t' '$2 == "blx" {s = $1; gsub(/[ :]/, "", s); print "0x" s}' "$disasm" | sort)
[[ $listed == "$found" ]] || { echo "listed and disassembled register calls differ"; diff <(echo "$listed") <(echo "$found"); exit 1; }
awk 'NF != 2 || ($2 != "0x439d8" && $2 != "0x43a14") {print "bad target: " $0; bad = 1} END {exit bad}' "$sites"
