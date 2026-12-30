#!/usr/bin/env bash
# kernel-stack-test.sh JQ KERNEL_STACK_JSON KERNEL_BYTES INTERRUPT_BYTES
set -euo pipefail
"$1" -e --argjson kernel "$3" --argjson interrupt "$4" '
  .interrupt_overhead.bytes == $interrupt and (.entries | length > 0 and all(.[]; .stack_bytes <= $kernel))' "$2"
