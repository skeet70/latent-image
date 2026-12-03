#!/usr/bin/env bash
set -euo pipefail
runner=$PWD/$1
judge=$PWD/$2
export PATH="$PWD/$(dirname "$3"):$PATH"
cd "${TEST_TMPDIR:?}"
mkdir -p emulation result
printf 'synthetic stock\n' > stock.bin
firmware=$(sha256sum stock.bin)
firmware=${firmware%% *}
cat > emulation/suite-audit.json <<'EOF'
{"schema":1,"suites":[{"name":"synthetic-a","bound":{"kind":"declared","source":"fixture","entries":[{"address":"0x10","size":"0x4"}]},"cases":"fixture"}]}
EOF
jq -n --arg fw "$firmware" '{firmware_sha256:$fw,owned_sha256:$fw,cases:[{id:"entry",entry:"0x10",stock_instructions_inside:1,differences:[]}],controls:[{name:"wrong",reported:true}]}' > result/judge-report-a.json
bash "$runner" "$judge" result synthetic stock.bin stock.bin nominal a
jq '.controls = []' result/judge-report-a.json > no-control.json
mv no-control.json result/judge-report-a.json
status=0
bash "$runner" "$judge" result synthetic stock.bin stock.bin nominal a || status=$?
[[ $status == 2 ]]
jq -e '.verdict == "no-verdict" and (.unmet|length) == 1' result/verdict-a.json > /dev/null
