#!/usr/bin/env bash
# c1-contents.sh: renders the C1 bank's owned contents (`bank-contents render`) into
# replacement/saclac/c1-contents.md and $XM1_RUN_RESULT/c1-contents.json. Run from the checkout
# root under run-output exec.
set -euo pipefail
: "${XM1_RUN_RESULT:?run under run-output exec}"
host-build build --lockfile_mode=error //replacement/saclac:bank-contents //replacement/saclac:c1-stage-inputs \
  > "$XM1_RUN_RESULT/build.log" 2>&1
symbols=$(host-build cquery --output=files //replacement/saclac:c1-stage-inputs 2>> "$XM1_RUN_RESULT/build.log" \
  | awk '/\/saclac-image-c1\.symbols$/')
bazel-bin/replacement/saclac/bank-contents render replacement/saclac/bank-contents.json "$symbols" \
  "$XM1_RUN_RESULT/c1-contents.json" replacement/saclac/c1-contents.md
cp replacement/saclac/c1-contents.md "$XM1_RUN_RESULT/"
