#!/usr/bin/env bash
set -euo pipefail
# Optional VARIANT `c1`: the C1 bank's allowances (`saclac-extents task43-stack-allowances c1`).
extents=$1 jq=$2 elf=$3 platform=$4 escapes=$5 variant=${6:-}
budget=$("$extents" task43-stack-allowances ${variant:+"$variant"})
sha=$(sha256sum "$elf" | cut -d' ' -f1)
"$jq" -e --arg sha "$sha" --argjson budget "$budget" '
    .bank_elf_sha256 == $sha and
    ([.a, .b] | all(.interrupt_overhead.bytes == $budget.interrupt_bytes and
        (.entries | length > 0 and all(.[]; (.stack_bytes | type) == "number" and .stack_bytes <= $budget.kernel_bytes))))
' "$platform"
"$jq" -se --arg sha "$sha" --argjson budget "$budget" '
    def task_entry: any(.symbols[]; . == "xm1_saclac_driver_entry" or . == "xm1_loading_task");
    .[0].elf_sha256 == $sha and
    (.[0].candidate_count == length - 1) and
    ([.[1:][] | select(task_entry)] | length == 2) and
    ([.[1:][] | select(task_entry | not)] | length > 0 and all(.[];
        (.direct_bytes | type) == "number" and .direct_bytes <= $budget.callback_bytes))
' "$escapes"
