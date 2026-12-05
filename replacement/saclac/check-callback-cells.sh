#!/usr/bin/env bash
# Usage: bash replacement/saclac/check-callback-cells.sh OWNER_COMPARE STAGED_ELF CAPTURE_RESULT OUTPUT_JSON
# CAPTURE_RESULT is an owner-capture result directory: owner.bin with its owner.bin.json receipt, and
# rust-layout.txt with the rust-layout.txt.json receipt from build-owner-layout-proof.sh. Refuses unless the
# OWNER layout's StockCallbackWord cells are exactly task43-callback-fields.tsv and each captured word is its
# declared symbol's address in STAGED_ELF.
set -euo pipefail
compare=$1 elf=$2 capture=$3 output=$4
layout=$capture/rust-layout.txt
cells=$(dirname "${BASH_SOURCE[0]}")/task43-callback-fields.tsv
debug=$(jq -er .debug_elf_path "$layout.json")
OWNER_RUSTC=$(jq -er .rustc_path "$layout.json") "$compare" callback-cells --elf "$elf" --debug "$debug" \
  --snapshot "$capture/owner.bin" --release-layout "$layout" --symbol OWNER --cells "$cells" > "$output"
