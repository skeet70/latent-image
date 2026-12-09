#!/usr/bin/env bash
# base-identity.sh ELF_SHA256: builds the base bank and requires its ELF digest, so a change that
# must leave the base bank unchanged (the C1 twins and hooks) is checked against main's link.
# Run from the checkout root under run-output exec.
set -euo pipefail
expected=${1:?usage: base-identity.sh ELF_SHA256}
: "${XM1_RUN_RESULT:?run under run-output exec}"
host-build build --lockfile_mode=error //replacement/saclac:saclac-image > "$XM1_RUN_RESULT/build.log" 2>&1
(cd bazel-bin/replacement/saclac && sha256sum saclac-image.elf saclac-image.bin) | tee "$XM1_RUN_RESULT/identities.sha256"
git rev-parse HEAD > "$XM1_RUN_RESULT/head"
actual=$(sha256sum bazel-bin/replacement/saclac/saclac-image.elf | awk '{print $1}')
[[ $actual == "$expected" ]] || { printf 'base bank ELF %s differs from %s\n' "$actual" "$expected" >&2; exit 1; }
