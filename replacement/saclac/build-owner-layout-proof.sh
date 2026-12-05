#!/usr/bin/env bash
set -euo pipefail

if [[ $# != 1 ]]; then
  printf 'usage: bash build-owner-layout-proof.sh STAGED_ELF\n' >&2
  exit 2
fi
if [[ -n $(git status --porcelain) ]]; then
  printf 'OWNER layout proof requires a clean source commit\n' >&2
  exit 1
fi
staged=$1
R=${XM1_RUN_RESULT:?run under run-output exec} W=${XM1_RUN_WORK:?run under run-output exec}
run=${R%/result}
suffix=xm1-type-sizes-${run##*/}

host-build build //replacement/saclac:saclac-image-debug --define=xm1_rust_debuginfo=2 --platform_suffix=xm1-debuginfo \
  > "$R/debug-build.log" 2>&1
sidecar=$(realpath bazel-bin/replacement/saclac/saclac-image-debug.elf)
host-build build //replacement/saclac:saclac-image //replacement/saclac:owner-rustc-path --define=xm1_rust_debuginfo=layout --platform_suffix="$suffix" \
  --experimental_ui_max_stdouterr_bytes=8000000 > "$W/release-build.log" 2>&1
release=$(realpath bazel-bin/replacement/saclac/saclac-image.elf)
read -r rustc < bazel-bin/replacement/saclac/owner-rustc.path
cmp "$staged" "$release"
awk '/^print-type-size /' "$W/release-build.log" > "$R/rust-layout.txt"
[[ -s $R/rust-layout.txt ]]
sha() { sha256sum "$1" | cut -d' ' -f1; }
jq -n --arg release "$(sha "$release")" --arg debug "$(sha "$sidecar")" --arg layout "$(sha "$R/rust-layout.txt")" \
  --arg sidecar "$sidecar" --arg rustc "$rustc" --arg compiler "$(sha "$rustc")" \
  '{release_elf_sha256:$release,debug_elf_sha256:$debug,release_layout_sha256:$layout,debug_elf_path:$sidecar,rustc_path:$rustc,rustc_sha256:$compiler}' > "$R/rust-layout.txt.json"
