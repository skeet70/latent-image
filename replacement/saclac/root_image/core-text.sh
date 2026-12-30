#!/usr/bin/env bash
# core-text.sh NM ARCHIVE: the input sections of ARCHIVE's functions that crate `core` defines, for `root-image.ld`. The
# first crate in a v0 symbol name is the one that defines it.
set -euo pipefail
"$1" --defined-only "$2" | awk '
  $2 ~ /^[tTwW]$/ && $3 ~ /^_R/ && match($3, /Cs[0-9A-Za-z]+_[0-9]+/) && substr($3, RSTART + RLENGTH - 1) ~ /^4core/ && !seen[$3]++ {
    # The compiler puts cold functions, the panic paths among them, in `.text.unlikely`.
    printf "*(.text.%s .text.unlikely.%s)\n", $3, $3
    count++
  }
  END { exit count == 0 }'
