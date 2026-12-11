#!/usr/bin/env bash
# bank-contents-test.sh TOOL MANIFEST EXPECTED_MD SUFFIX INPUT...: checks EXPECTED_MD against the
# contents `bank-contents` reads from saclac-image$SUFFIX.symbols among INPUT (the files of
# `:c1-stage-inputs`, built under the c1 layout).
set -euo pipefail
tool=$1 manifest=$2 expected=$3 suffix=$4
shift 4
symbols=
for input in "$@"; do
  [[ $input == */saclac-image$suffix.symbols ]] && symbols=$input
done
[[ -n $symbols ]] || { echo "no saclac-image$suffix.symbols among the inputs" >&2; exit 1; }
"$tool" check "$manifest" "$symbols" "$expected"
