#!/usr/bin/env bash
# private-data/scratch/S1Stack/run-s1-stack.sh on an S1T image: same walkers, roots and premises; only the image and
# the local-read exclusion site differ.
# Usage: run-s1t-stack.sh [IMAGE_DIR LOCAL_READ_SITE LOCAL_READ_WORD] (default S1T c3bbe8e8, 11432904, 3958312023)
set -euo pipefail
my=private-data/scratch/S1Stack
p=private-data/scratch/OwnedPlainProgress
s=private-data/scratch/S1Integrate
r=$XM1_RUN_RESULT; w=$XM1_RUN_WORK
base=$p/inputs/whole-root-startup-task60-transactions
image=${1:-private-data/scratch/S2Bounds/inputs/c-s1t}
exclusion_site=${2:-11432904}
exclusion_word=${3:-3958312023}
src=private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin
elf=$image/cold-file-service.elf
owned=$image/ffboot.bin
known=$image/cold-file-service-sd.json
playback=$image/cold-playback-sd.json
trace=$s/runs/20261219T040355Z-s1-startup/result/startup-trace.json
play=$s/runs/20261219T035942Z-s1-play/result/file-completions.json
worker_stack=$s/runs/20261219T035942Z-s1-play/result/file-worker-stack.json
limit=$(jq -er .service_end "$known")
entry=120
irq=88
guard=16
stack=3072

printf '%s\n' "$base" "$image" "$trace" "$play" > "$r/sources.txt"
printf '%s  %s\n' \
  "$(jq -er .elf_sha256 "$known")" "$elf" \
  "$(jq -er .ffboot_sha256 "$known")" "$owned" \
  f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16 "$src" \
  "$(sha256sum "$known" | cut -d' ' -f1)" "$known" \
  "$(sha256sum "$playback" | cut -d' ' -f1)" "$playback" \
  "$(sha256sum "$trace" | cut -d' ' -f1)" "$trace" \
  "$(sha256sum "$play" | cut -d' ' -f1)" "$play" \
  "$(sha256sum "$worker_stack" | cut -d' ' -f1)" "$worker_stack" \
  "$(sha256sum "$base/ffboot.bin" | cut -d' ' -f1)" "$base/ffboot.bin" \
  > "$r/inputs.txt"
sha256sum --strict -c "$r/inputs.txt" > /dev/null

# Entry SP and the task stack from the PLAY sample and the startup trace.
jq -ce --argjson stack "$stack" --argjson entry "$entry" '
  . as $sample
  | select($sample.task==28 and $sample.bytes==$stack and $sample.entry==7470716
      and ($sample.base + $sample.bytes - $sample.top)==0)
  | {task:$sample.task,base:$sample.base,bytes:$sample.bytes,entry_instruction:$sample.entry,
     top:$sample.top,entry_sp:($sample.top-$entry)}
' "$worker_stack" > "$r/worker-stack.json"
jq -ce --argjson stack "$stack" --argjson entry "$entry" '
  def hex: ltrimstr("0x") | explode | reduce .[] as $c (0; .*16+($c-(if $c<=57 then 48 else 87 end)));
  [.[]|select(.site|test("worker$"))] as $workers
  | select(($workers|length)==6 and ($workers|all(.task.task_id==28 and .task.sp=="0x00a19d88"
      and .task.stack=={base:"0x00a19200",bytes:$stack} and .task.context_depth==0)))
  | ($workers[0].task.stack.base|hex) as $base
  | ("0x00a19d88"|hex) as $sp
  | {entry_sp:"0x00a19d88",entry_depth:($base+$stack-$sp),stack_base:$base,stack_bytes:$stack,
     worker_entries:($workers|map({site,address,lr,sp})|unique)}
' "$trace" > "$r/observed-entry.json"

# Observed callback targets: the callback and notification sites of the startup trace and every
# completion callback of the PLAY run.
jq -c 'def hex: ltrimstr("0x") | explode | reduce .[] as $c (0; .*16+($c-(if $c<=57 then 48 else 87 end)));
  [.[]|select(.site|test("callback$|notification$"))|.address|hex]|unique' "$trace" > "$r/startup-callbacks.json"
jq -c '[.[]|(.callback,.forwarded_callback)|select(.!=null)|tonumber]|unique' "$play" > "$r/play-callbacks.json"
jq -cn --slurpfile a "$r/startup-callbacks.json" --slurpfile b "$r/play-callbacks.json" \
  '{startup:$a[0],play:$b[0],union:($a[0]+$b[0]|unique)}' > "$r/observed-callbacks.json"

inventory_roots=xm1_file_service_volume_attach_worker,xm1_file_service_rebuild_catalog_worker,xm1_file_service_find_first_entry_worker,xm1_file_service_capacity_worker,xm1_file_service_open_worker,xm1_file_service_read_worker,xm1_file_service_close_worker,xm1_file_service_seek_worker,xm1_file_service_open_intercept,xm1_file_service_media_task
closure_roots=xm1_file_service_volume_attach_worker,xm1_file_service_rebuild_catalog_worker,xm1_file_service_find_first_entry_worker,xm1_file_service_capacity_worker,xm1_file_service_open_worker,xm1_file_service_read_worker,xm1_file_service_close_worker,xm1_file_service_seek_worker
ghc -i"$my/play-backend-ancestry" -j2 -O1 -ibazel-bin/host -XGHC2021 -ihost -ihost/firmware -outputdir "$w/owned-objects" -o "$w/owned" "$my/J002Stack.hs" > "$r/owned-build.log" 2>&1 || { tail -n 45 "$r/owned-build.log"; exit 1; }
"$w/owned" "$elf" "$limit" "$inventory_roots" > "$r/owned.json"

jq -ce --argjson limit "$limit" --argjson recovery "$((0x6f3dd4))" --slurpfile observed "$r/observed-callbacks.json" '
  [.direct[].target|select(.<11403264 or .>=$limit)] + [$recovery] + $observed[0].union | unique
' "$r/owned.json" > "$r/roots.json"

# Common carriers of the transactions parent, the playback carriers and the file-service carriers.
jq -ce '[.[]|{start,bytes}]' "$base/application-carriers.json" > "$w/common.json"
jq -ce '[.carriers[]|{start,bytes}]' "$playback" > "$w/playback.json"
jq -ce '[.carriers[]|{start,bytes}]' "$known" > "$w/published.json"
jq -cn --slurpfile a "$w/common.json" --slurpfile b "$w/playback.json" --slurpfile c "$w/published.json" \
  '{common:($a[0]|length),playback:($b[0]|length),published:($c[0]|length),carriers:($a[0]+$b[0]+$c[0])}' > "$w/carriers.json"
jq -ce .carriers "$w/carriers.json" > "$w/published-all.json"
printf '[]\n' > "$w/empty.json"

ghc -i"$my/play-backend-ancestry" -j2 -O1 -ibazel-bin/host -XGHC2021 -ihost -ihost/firmware -iemulation -ireplacement/startup_artifact -outputdir "$w/retained-objects" -o "$w/retained-stack" "$my/PlayRetainedStack.hs" > "$r/retained-build.log" 2>&1 || { tail -n 55 "$r/retained-build.log"; exit 1; }
"$w/retained-stack" "$src" "$base/ffboot.bin" "$owned" "$w/empty.json" "$w/published-all.json" "$r/roots.json" startup-attach catalog-callbacks > "$r/retained.json"

jq -s -ce --slurpfile roots "$r/roots.json" '
  (.[1][1].roots_with_both | to_entries | map({target:$roots[0][.key],bytes:.value.bytes,refusal:.value.refusal})) as $all
  | {bounds:[$all[]|select(.bytes!=null)],open:[$all[]|select(.bytes==null)]}
' "$r/owned.json" "$r/retained.json" > "$r/retained-summary.json"

jq -ce --slurpfile observed "$r/observed-callbacks.json" --slurpfile retained "$r/retained-summary.json" '
  ($observed[0].union) as $seen
  | def target($a): if ($seen|index($a))==null then error("callback \($a) was not observed") else {retained:$a} end;
    {schema:1,retained_reserve:null,
     sites:[
      {symbol:"_RNvXs_NtCslFoJdAgYj1v_16xm1_file_service12stock_volumeNtB4_11StockVolumeNtNtB6_6volume4Port8complete",
       offset:44,targets:[target(7586976),target(14586152)],
       evidence:"attach notifications entered 0x73c4a0 and 0xde9128 at LR 0xae0f6c"},
      {symbol:"_RNvXs_NtCslFoJdAgYj1v_16xm1_file_service13stock_catalogNtB4_12StockCatalogNtNtB6_7catalog4Port15complete_status",
       offset:44,targets:[target(7586436)],
       evidence:"catalog callback entered 0x73c284 at LR 0xae176c"},
      {symbol:"_RINvNtCslFoJdAgYj1v_16xm1_file_service6search6finishNtNtB4_12stock_search11StockSearchEB4_",
       offset:68,targets:[target(14586112)],
       evidence:"find-first callback entered 0xde9100 at LR 0xae0988"},
      {symbol:"_RNvXs_NtCslFoJdAgYj1v_16xm1_file_service14stock_media_ioNtB4_12StockStorageNtNtB6_8media_io4Port8complete",
       offset:52,targets:[target(14586028),target(18983140)],
       evidence:"capacity callback 0xde90ac and read completion 0x121a864 entered at LR 0xae35f4"},
      {symbol:"_RNvXs_NtCslFoJdAgYj1v_16xm1_file_service13stock_workersNtB4_11StockWorkerNtNtB6_7workers4Port8complete",
       offset:52,targets:[target(7477232)],
       evidence:"open completion callback 0x7217f0 entered at LR 0xae1f28"},
      {symbol:"_RNvXs_NtCslFoJdAgYj1v_16xm1_file_service13stock_workersNtB4_11StockWorkerNtNtB6_7workers4Port15complete_status",
       offset:44,targets:[target(18983304),target(18983252)],
       evidence:"close 0x121a988 and seek 0x121a954 completions entered at LR 0xae1c98"},
      {symbol:"xm1_file_service_open_intercept",offset:36,targets:[target(18983084)],
       evidence:"open interceptor forwarded 0x121a8ac at LR 0xae5d28"}],
     retained_bounds:[$retained[0].bounds[]|{target,bytes,
       evidence:"returning retained stack walk on the S1 composed image"}]}
' "$r/owned.json" > "$r/stack-table.json"

# Strict pass: the unmodified retained walk refuses at every stock path that reaches the published
# media_ready and translate veneers.
"$w/owned" "$elf" "$limit" "$closure_roots" "$r/stack-table.json" > "$r/closure-strict.json"
jq -ce --argjson entry "$entry" --argjson irq "$irq" --argjson guard "$guard" --argjson stack "$stack" '
  [.roots[]|{root,bytes:.closure.bytes,refusal:.closure.refusal,chain:.closure.chain,
    total:(if .closure.bytes==null then null else $entry+.closure.bytes+$irq+$guard end),
    margin:(if .closure.bytes==null then null else $stack-($entry+.closure.bytes+$irq+$guard) end)}] as $roots
  | {entry_depth:$entry,interrupted_task_irq_bytes:$irq,low_guard_bytes:$guard,stack_bytes:$stack,
     roots:$roots,
     peak:([$roots[]|select(.bytes!=null)|.bytes]|max),
     unbounded:[$roots[]|select(.bytes==null)|{root,refusal}]}
' "$r/closure-strict.json" > "$r/summary-strict.json"

# The two published veneers into the owned bank that the stock paths reach.
"$w/owned" "$elf" "$limit" xm1_file_service_media_ready,xm1_file_service_translate > "$r/veneer-owned.json"
jq -cne --argjson reserve "$(jq -er '.bounds[]|select(.target==7498868)|.bytes' "$r/retained-summary.json")" '
  {schema:1,retained_reserve:null,sites:[],
   retained_bounds:[{target:7498868,bytes:$reserve,evidence:"returning retained stack walk on the S1 composed image"}]}
' > "$w/veneer-table.json"
"$w/owned" "$elf" "$limit" xm1_file_service_media_ready,xm1_file_service_translate "$w/veneer-table.json" > "$r/veneer.json"
jq -ce --argjson media "$((0x71ddf0))" --argjson translate "$((0x71d450))" '
  {media_ready:(.roots[]|select(.root=="xm1_file_service_media_ready")|.closure.bytes),
   translate:(.roots[]|select(.root=="xm1_file_service_translate")|.closure.bytes)}
  | . + {supplied:{"\($media)":.media_ready,"\($translate)":.translate}}
' "$r/veneer.json" > "$r/veneer-depths.json"

ghc -i"$my/play-backend-ancestry" -j2 -O1 -ibazel-bin/host -XGHC2021 -ihost -ihost/firmware -iemulation -ireplacement/startup_artifact -outputdir "$w/supplied-objects" -o "$w/retained-supplied" "$my/PlayRetainedStackSupplied.hs" > "$r/supplied-build.log" 2>&1 || { tail -n 55 "$r/supplied-build.log"; exit 1; }
jq -ce .supplied "$r/veneer-depths.json" > "$w/supplied.json"
"$w/retained-supplied" "$src" "$base/ffboot.bin" "$owned" "$w/empty.json" "$w/published-all.json" "$r/roots.json" "$w/supplied.json" startup-attach catalog-callbacks > "$r/retained-supplied.json"

jq -ce --slurpfile roots "$r/roots.json" --slurpfile sites "$r/stack-table.json" '
  {schema:1,retained_reserve:null,sites:$sites[0].sites,
   retained_bounds:[.[1].roots_with_both|to_entries[]|{target:$roots[0][.key],bytes:.value.bytes,
     evidence:"returning retained stack walk on the S1 composed image with the media_ready and translate veneer entries supplied"}|select(.bytes!=null)]}
' "$r/retained-supplied.json" > "$r/final-table.json"
"$w/owned" "$elf" "$limit" "$closure_roots" "$r/final-table.json" > "$r/closure.json"

ghc -i"$my/play-backend-ancestry" -j2 -O1 -ibazel-bin/host -XGHC2021 -ihost -ihost/firmware -outputdir "$w/excluded-objects" -o "$w/owned-excluded" "$my/J002StackExcluded.hs" > "$r/excluded-build.log" 2>&1 || { tail -n 45 "$r/excluded-build.log"; exit 1; }
jq -cne --argjson site "$exclusion_site" --argjson word "$exclusion_word" '[[$site,$word]]' > "$w/exclusions.json"
"$w/owned-excluded" "$elf" "$limit" xm1_file_service_read_worker "$r/final-table.json" "$w/exclusions.json" > "$r/read-excluded.json"

jq -ce --argjson entry "$entry" --argjson irq "$irq" --argjson guard "$guard" --argjson stack "$stack" '
  def totals: [.roots[]|{root,bytes:.closure.bytes,refusal:.closure.refusal,chain:.closure.chain,
    total:(if .closure.bytes==null then null else $entry+.closure.bytes+$irq+$guard end),
    margin:(if .closure.bytes==null then null else $stack-($entry+.closure.bytes+$irq+$guard) end)}];
  ($entry + $irq + $guard) as $fixed
  | (totals) as $roots
  | ($roots|map(select(.bytes!=null))|max_by(.bytes)) as $peak
  | {entry_depth:$entry,interrupted_task_irq_bytes:$irq,low_guard_bytes:$guard,stack_bytes:$stack,
     roots:$roots,
     peak:{root:$peak.root,bytes:$peak.bytes,total:$peak.total,margin:$peak.margin},
     unbounded:[$roots[]|select(.bytes==null)|{root,refusal}]}
' "$r/closure.json" > "$r/summary.json"
jq -cne --slurpfile supplied "$r/summary.json" --slurpfile strict "$r/summary-strict.json" --slurpfile read "$r/read-excluded.json" --argjson entry "$entry" --argjson irq "$irq" --argjson guard "$guard" --argjson stack "$stack" '
  ($entry+$irq+$guard) as $fixed
  | {entry_depth:$entry,interrupted_task_irq_bytes:$irq,low_guard_bytes:$guard,stack_bytes:$stack,
     strict:$strict[0],supplied:$supplied[0],
     read_local_excluded:{bytes:($read[0].roots[0].closure.bytes),total:($read[0].roots[0].closure.bytes+$fixed),
       margin:($stack-($read[0].roots[0].closure.bytes+$fixed)),chain:$read[0].roots[0].closure.chain}}
' > "$r/final-summary.json"
cat "$r/final-summary.json"
