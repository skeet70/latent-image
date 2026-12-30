#!/usr/bin/env bash
# lens-entry-check.sh READELF ELF DISASM: refuses an address of `XM1_ROOT_LENS_ENTRIES` anywhere else in the link, in either
# state's form. Register arithmetic is not followed.
set -euo pipefail
readelf=$1 elf=$2 disasm=$3
table=$("$readelf" -sW "$elf" | awk '$NF == "XM1_ROOT_LENS_ENTRIES" { print $2, $3 }')
{ "$readelf" -x .rodata -x .data -W "$elf"; } | awk -v disasm="$disasm" -v table="$table" '
  function hex(text,  value, i) {
    value = 0
    text = tolower(text)
    sub(/^0x/, "", text)
    for (i = 1; i <= length(text); i++) value = value * 16 + index("0123456789abcdef", substr(text, i, 1)) - 1
    return value
  }
  function number(text) { sub(/^#/, "", text); return text ~ /^0x/ ? hex(text) : text + 0 }
  function names(value, where) {
    if (!(value in entry) && !((value % 2) && (value - 1) in entry)) return
    printf "lens entry 0x%x outside the lens rule in %s\n", value, where
    bad++
  }
  BEGIN { split(table, at, " "); start = hex(at[1]); bytes = at[2] + 0; end = start + bytes }
  /^0x[0-9a-f]+ / {
    address = hex($1)
    for (i = 2; i <= 5 && $i ~ /^[0-9a-f]+$/ && length($i) == 8; i++) {
      value = hex(substr($i, 7, 2) substr($i, 5, 2) substr($i, 3, 2) substr($i, 1, 2))
      if (address >= start && address < end) { if (!(value in entry)) entries++; entry[value] = 1 }
      else { word[++words] = value; place[words] = address }
      address += 4
    }
  }
  END {
    if (!bytes || entries * 4 != bytes) { print "the link has no whole lens entry table"; exit 1 }
    for (i = 1; i <= words; i++) names(word[i], sprintf("data at 0x%x", place[i]))
    while ((getline line < disasm) > 0) {
      if (line ~ /^[0-9a-f]+ <.*>:$/) { name = line; sub(/^[0-9a-f]+ </, "", name); sub(/>:$/, "", name); delete held; continue }
      if (split(line, column, "\t") < 3) continue
      operation = column[2]; operands = column[3]
      if (operation == ".word") { names(hex(operands), "a literal of " name); literals++; continue }
      sub(/ *@.*/, "", operands); sub(/\.w$/, "", operation)
      parts = split(operands, operand, /, */)
      if (operation == "movw" && operand[parts] ~ /^#/) held[operand[1]] = number(operand[parts])
      else if (operation == "movt" && operand[1] in held) { names(held[operand[1]] % 65536 + number(operand[parts]) * 65536, name); pairs++ }
      else if (operation ~ /^(b|bl|blx)$/ && operand[1] ~ /^0x/) names(hex(operand[1]), name)
    }
    if (!words || !literals || !pairs) { print "no data, literals or address pairs read"; exit 1 }
    printf "%d lens entries, held only by their table\n", entries
    exit bad > 0
  }'
