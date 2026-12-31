#!/usr/bin/env bash
# thumb-float-check.sh READELF ELF DISASM: refuses a Thumb function that holds a floating-point instruction. The lazy
# float trap (loader A 0x40100, `rtos_exception/stage/carrier.S`) retries at `lr - 4`, which is right in ARM state only.
set -euo pipefail
readelf=$1 elf=$2 disasm=$3
"$readelf" -s -W "$elf" | awk -v disasm="$disasm" '
  $4 == "FUNC" && $7 != "ABS" && $2 ~ /[13579bdf]$/ { thumb[$8] = 1; functions++ }
  END {
    while ((getline line < disasm) > 0) {
      if (line ~ /^[0-9a-f]+ <.*>:$/) { name = line; sub(/^[0-9a-f]+ </, "", name); sub(/>:$/, "", name); lines++ }
      else if (name in thumb && line ~ /:[ \t]+(v[a-z]|f(ld|st)m)/) { print "float instruction in Thumb function " name ": " line; bad++ }
    }
    if (!lines) { print "no disassembly"; exit 1 }
    printf "%d Thumb functions, %d float instructions in them\n", functions, bad
    exit bad > 0
  }'
