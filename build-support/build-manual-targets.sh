#!/usr/bin/env bash
# build-manual-targets.sh [BAZEL_OPTION...]: build every target tagged manual, which //... leaves out, except those
# reading the caller's --repo_env synthetic inputs.
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"
list="$(mktemp "${TMPDIR:?run inside devenv shell}/manual-targets.XXXXXX")"
trap 'rm -f "$list"' EXIT
host-build query --output=label \
  'attr(tags, "\bmanual\b", //...) except rdeps(//..., @candidate_synthetic_inputs//...)' > "$list"
host-build build --keep_going --skip_incompatible_explicit_targets "$@" --target_pattern_file="$list"
