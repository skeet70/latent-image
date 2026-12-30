#!/usr/bin/env bash
set -euo pipefail
printf 'started\n' >> "${AF_BATCH_STUB_LOG:?AF_BATCH_STUB_LOG must name a log file}"
exit 0
