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
jq '.cases[0].differences = ["r0"]' result/judge-report-a.json > result/wrong-judge-report-a.json
bash "$runner" "$judge" result synthetic stock.bin stock.bin with-control a
cp result/judge-report-a.json result/wrong-judge-report-a.json
status=0
bash "$runner" "$judge" result synthetic stock.bin stock.bin with-control a || status=$?
[[ $status != 0 ]]
cat > carriers.json <<'EOF'
{"domains":{"a":{"entries":[{"address":"0x10","symbol":"xm1_s3b_activate","group":"s3b"},{"address":"0x20","symbol":"xm1_s3b_wake","group":"s3b"}]}}}
EOF
jq '.suites += [{"name":"split-a","bound":{"kind":"carriers","source":"carriers.json","domain":"a","groups":["s3b"]},"cases":"fixture"}]' emulation/suite-audit.json > suites.json
mv suites.json emulation/suite-audit.json
status=0
bash "$runner" "$judge" result split stock.bin stock.bin nominal a || status=$?
[[ $status == 2 ]]
JUDGE_BOUND_SYMBOLS_a=xm1_s3b_activate bash "$runner" "$judge" result split stock.bin stock.bin nominal a
jq '.controls = []' result/judge-report-a.json > no-control.json
mv no-control.json result/judge-report-a.json
status=0
bash "$runner" "$judge" result synthetic stock.bin stock.bin nominal a || status=$?
[[ $status == 2 ]]
jq -e '.verdict == "no-verdict" and (.unmet|length) == 1' result/verdict-a.json > /dev/null
