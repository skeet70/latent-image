#!/usr/bin/env bash
set -euo pipefail

fuji_af_shim_checker="$1"
fuji_af_ledger="$(readlink -f docs/evidence.jsonl)"
fuji_af_checkout="${fuji_af_ledger%/docs/evidence.jsonl}"

"$fuji_af_shim_checker" --catalog "$PWD" --build-root "$fuji_af_checkout" --images replacement/shim-images.json \
  --receipt-output "$TEST_TMPDIR/shim-admission.json" --check-render replacement/shims.md
