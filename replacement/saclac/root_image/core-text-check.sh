#!/usr/bin/env bash
# core-text-check.sh READELF ELF: refuses a function that crate `core` defines outside the span `call_into_core` skips,
# unless the linker folded it onto another crate's.
set -euo pipefail
"$1" -sW "$2" | awk '
  function value(text, digits, at, total) {
    digits = "0123456789abcdef"; total = 0
    for (at = 1; at <= length(text); at++) total = total * 16 + index(digits, substr(text, at, 1)) - 1
    return total
  }
  $NF == "__core_text_start" { low = value($2) }
  $NF == "__core_text_end" { high = value($2) }
  $4 == "FUNC" && $NF ~ /^_R/ && match($NF, /Cs[0-9A-Za-z]+_[0-9]+/) && substr($NF, RSTART + RLENGTH - 1) ~ /^4core/ { at[$NF] = value($2); next }
  $4 == "FUNC" { other[value($2)] = 1 }
  END {
    for (name in at) { count++; if ((at[name] < low || at[name] >= high) && !(at[name] in other)) { print name " lies outside the core text"; bad++ } }
    if (!count || !high) { print "no core functions read"; exit 1 }
    printf "%d core functions, all in the core text\n", count
    exit bad > 0
  }'
