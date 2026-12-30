#!/usr/bin/env bash
# root-state-check.sh READELF ELF STATE: refuses a writable object the state list does not name, and eight or more
# writable bytes no symbol covers.
set -euo pipefail
readelf=$1 elf=$2 state=$3
{ "$readelf" -S -W "$elf"; "$readelf" -s -W --demangle "$elf"; } | awk -v state="$state" '
  function hex(text,  value, i) {
    value = 0
    text = tolower(text)
    for (i = 1; i <= length(text); i++) value = value * 16 + index("0123456789abcdef", substr(text, i, 1)) - 1
    return value
  }
  BEGIN { while ((getline line < state) > 0) if (line != "" && line !~ /^#/) { allowed[line] = 1; names++ } }
  /^ *\[ *[0-9]+\]/ {
    sub(/^ *\[ */, ""); sub(/\]/, " ")
    if ($2 != ".data" && $2 != ".bss") next
    low[$1] = hex($4); high[$1] = low[$1] + hex($6); section[$1] = $2; sections++
    next
  }
  $1 ~ /^[0-9]+:$/ && ($7 in section) && $4 != "SECTION" && $3 != "0" {
    name = $8
    for (i = 9; i <= NF; i++) name = name " " $i
    sub(/ \(\.[^)]*\)$/, "", name); sub(/ \[clone .*\]$/, "", name); sub(/\.[0-9]+$/, "", name)
    if (!(name in allowed)) { print "Root holds state it does not own: " name " (" $3 " bytes)"; bad++ }
    count++
    start[count] = hex($2); size = $3 ~ /^0x/ ? hex(substr($3, 3)) : $3 + 0
    stop[count] = start[count] + size; at[count] = $7
  }
  END {
    if (sections != 2 || !names || !count) { print "no writable sections, state list or objects read"; exit 1 }
    for (s in section) {
      cursor = low[s]
      while (cursor < high[s]) {
        reach = 0; next_start = high[s]
        for (i = 1; i <= count; i++) if (at[i] == s) {
          if (start[i] <= cursor && stop[i] > cursor && stop[i] > reach) reach = stop[i]
          if (start[i] > cursor && start[i] < next_start) next_start = start[i]
        }
        if (reach) { cursor = reach; continue }
        if (next_start - cursor >= 8) { printf "%d unnamed bytes in %s at 0x%x\n", next_start - cursor, section[s], cursor; bad++ }
        cursor = next_start
      }
    }
    printf "%d writable objects\n", count
    exit bad > 0
  }'
