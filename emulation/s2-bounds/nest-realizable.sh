#!/usr/bin/env bash
# Realizable strict-priority IRQ nest for the K1 twin and K1 (S2Bounds report section 10): each level below the innermost
# contributes its interruptible depth plus a 32 B nested entry frame; the outermost entry frame lands on the task stack.
set -euo pipefail
r=$XM1_RUN_RESULT
c1=private-data/scratch/C1GuardedCompact/runs/20261215T054231Z-c1-r14-irq-discriminated-composition/result/verdict.json
k1=private-data/scratch/K1Timer/runs/20261219T233038Z-k1-depth/result/depths.json
scan=private-data/scratch/K1Timer/runs/20261219T233103Z-k1-irq-stack/result/depths.json
sha256sum "$c1" "$k1" "$scan" > "$r/inputs.sha256"
jq -n --slurpfile c1 "$c1" --slurpfile k1 "$k1" --slurpfile scan "$scan" '
  ($c1[0].terms|INDEX(.priority|tostring)) as $t |
  ($k1[0].stock.domains[]|select(.domain=="a")|.tick_callback.bytes) as $insert_twin |
  ($k1[0].owned.domains[]|select(.domain=="a")|.tick_callback.bytes) as $insert_k1 |
  ($scan[0].stock_returning_paths[]|select(.name=="isr_one")|.bytes) as $p11_twin |
  ($scan[0].composed_closure[]|select(.root=="xm1_scanout_isr_one")|.bytes) as $p11_k1 |
  # User cyclic handler below its entry 0x72337c: C1 r14 P1 paths less their 8 + 56 + 24 B C1 kernel frames.
  {local:($t["1"].local - 88), enabled:($t["1"].enabled - 88)} as $handler |
  def p1($tick): {priority:1, local:([8 + $tick + 16 + $handler.local, if $tick == 24 then $insert_twin else $insert_k1 end]|max),
                  enabled:(8 + $tick + 16 + $handler.enabled)};
  def terms($tick; $p11): [{priority:0, local:32, enabled:32}, p1($tick),
     {priority:8, local:$t["8"].local, enabled:$t["8"].enabled}, {priority:10, local:$t["10"].local, enabled:$t["10"].enabled},
     {priority:11, local:$p11, enabled:$p11}, {priority:12, local:$t["12"].local, enabled:$t["12"].enabled},
     {priority:13, local:$t["13"].local, enabled:$t["13"].enabled}];
  def compose: reduce .[1:][] as $l ({chain:.[0].local, levels:[.[0] + {chain:.[0].local}]};
     .chain = ([$l.local, $l.enabled + 32 + .chain]|max) | .levels += [$l + {chain:.chain}]) | .margin = 4092 - .chain;
  {handler:$handler, twin:(terms(24; $p11_twin)|compose), k1:(terms(56; $p11_k1)|compose)}
  | .growth = (.k1.chain - .twin.chain)
  | .passes = (.growth <= 32 or .k1.margin >= 100)' | tee "$r/nest.json"
cp "$0" "$r/replay.sh"
