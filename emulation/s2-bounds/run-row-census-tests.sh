#!/usr/bin/env bash
# Compiles and runs RowCensusTests. Usage (from the repository root, under run-output): run-row-census-tests.sh
set -euo pipefail
w=$XM1_RUN_WORK; r=$XM1_RUN_RESULT
ghc -XGHC2021 -Wall -Werror -O1 -ihost/firmware -iemulation/s2-bounds -outputdir "$w/build" -o "$w/row-census-tests" \
  emulation/s2-bounds/RowCensusTests.hs > "$r/build.log" 2>&1 || { tail -n 30 "$r/build.log"; exit 1; }
"$w/row-census-tests" | tee "$r/tests.txt"
