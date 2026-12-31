#!/usr/bin/env bash
# overlay-check.sh READELF ELF DISASM WORDS: refuses a value in the guarded overlay window `[0x1100000, 0x1460000)` that
# WORDS does not list, and a listed one the link lacks. Register arithmetic is followed in straight-line code only.
set -euo pipefail
readelf=$1 elf=$2 disasm=$3 list=$4
"$readelf" -x .rodata -x .data -W "$elf" | awk -v disasm="$disasm" -v list="$list" '
  function hex(text,  value, i) {
    value = 0
    text = tolower(text)
    sub(/^0x/, "", text)
    for (i = 1; i <= length(text); i++) value = value * 16 + index("0123456789abcdef", substr(text, i, 1)) - 1
    return value
  }
  function number(text) { sub(/^#/, "", text); return text ~ /^-/ ? -number(substr(text, 2)) : text ~ /^0x/ ? hex(text) : text + 0 }
  function names(value, where) {
    if (value < 17825792 || value >= 21364736) return
    if (value in allowed) { seen[value] = 1; return }
    printf "undeclared overlay value 0x%x in %s\n", value, where
    bad++
  }
  function set(register, value) { held[register] = value; names(value, name) }
  BEGIN { while ((getline line < list) > 0) if (line ~ /^0x/) { split(line, field, " "); allowed[hex(field[1])] = 1 } }
  /^0x[0-9a-f]+ / {
    for (i = 2; i <= 5 && $i ~ /^[0-9a-f]+$/ && length($i) == 8; i++) {
      names(hex(substr($i, 7, 2) substr($i, 5, 2) substr($i, 3, 2) substr($i, 1, 2)), "data at " $1)
      words++
    }
  }
  END {
    while ((getline line < disasm) > 0) {
      if (line ~ /^[0-9a-f]+ <.*>:$/) { name = line; sub(/^[0-9a-f]+ </, "", name); sub(/>:$/, "", name); delete held; continue }
      if (split(line, column, "\t") < 3) continue
      operation = column[2]; operands = column[3]
      if (operation == ".word") { names(hex(operands), "a literal of " name); literals++; continue }
      sub(/ *@.*/, "", operands); sub(/\.w$/, "", operation)
      parts = split(operands, operand, /, */)
      target = operand[1]; last = operand[parts]
      if (operation == "movw" && last ~ /^#/) held[target] = number(last)
      else if (operation == "movt" && target in held) { set(target, held[target] % 65536 + number(last) * 65536); pairs++ }
      else if (operation ~ /^ldr$/ && column[3] ~ /@ 0x[0-9a-f]+ </) { delete held[target] }
      else if (operation ~ /^(add|adds|addw|sub|subs|subw)$/ && last ~ /^#/ && (from = parts == 3 ? operand[2] : target) in held)
        set(target, held[from] + (operation ~ /^add/ ? 1 : -1) * number(last))
      else if (operation ~ /^(bl|blx)$/) { delete held["r0"]; delete held["r1"]; delete held["r2"]; delete held["r3"]; delete held["r12"] }
      else if (operation !~ /^(str|cmp|cmn|tst|teq|b|cb|it|push|pop)/) delete held[target]
    }
    for (value in allowed) if (!(value in seen)) { printf "the link lacks declared overlay value 0x%x\n", value; bad++ }
    if (!words || !literals || !pairs) { print "no data, literals or address pairs read"; exit 1 }
    printf "%d data words, %d literals and %d address pairs read\n", words, literals, pairs
    exit bad > 0
  }'
