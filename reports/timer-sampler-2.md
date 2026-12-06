# Timer sampler 2: per-core firmware CPI and the parked-peer rate

Second revision of [the timer sampler](timer-sampler.md) for body B (stock X-M1 1.50, stored `0xf7 = 1`), following TS1 (E-BODY-B-CPU-IDENTITY-150, E-BODY-B-TIMER-CPU-RATE-150). Source: [`experiments/timer_sampler2`](../experiments/timer_sampler2/). Class H2 with new mechanism bytes: one independent review, the owner's per-run go and the owner's check of the emulator receipt. It ran on body B on 2026-12-06 at `09985ae02` (E-BODY-B-FIRMWARE-CPI-150): verdict pass, state Complete, all three pairs valid on silicon, and no valid span in the park-requested pass.

Time figures below are given at both 50 and 165 instructions per counter step, with 3 counter steps per µs (30,000 counts per 10 ms tick).

## 1. What the bytes do

Seven observe hooks, 14 publications, allocation `0x8000`, ABI 7. Every handler reads the CPSR first and returns, touching nothing else, when its mode field reads User. Record `TIMER_SAMPLER2_RECORD` (6,944 bytes, layout 3 in [`record.rs`](../experiments/timer_sampler2/record.rs)) is written only through the uncached alias, because both cores write it.

### 1.1 Dispatcher hook `0x00bfb028` (first call only, the core that calls it)

1. Records entry CPSR, CP14 core identity and placement.
2. Peer-free pass: the TS1 classes ([`classes.S`](../experiments/timer_sampler2/classes.S), unchanged) at K = 64 and 1024, one discarded warm-up and 8 recorded spans each. A span masks IRQ, saves PMNC, CNTENS, FLAG, PMSELR, INTENS, CCNT and event counters 0-2 with their types, disables overflow interrupts for its four counters through INTENC, disables through CNTENC any other counter CNTENS held, counts events `0x08` (instructions), `0x09` (exceptions taken) and `0x5e` (dual-issued pairs) with CCNT, runs the body between two reads of `0xfff91000`, restores every saved register including INTENS and the caller's I bit. Each span also records the peer state before and after it.
3. Park: posts one `0x6800` job to channel `0x58` through stock `0x0072503c`, with the installer's `worker_inner`/`worker_outer` layout (origin `0x24`, phase 6). The receiver `0x006c6b5c` (bytes) waits on its queue, accepts only command `0x6800`, calls `action(argument, length)` on core 1 and then `completion(cookie, origin, result)` in the same worker task; `origin` is passed through unused. Core 0 then waits, IRQ as the caller had it, up to `0x40000` uncached loads for the peer's PARKED word.
4. Park-requested pass: the same classes again.
5. Release: writes the release nonce; if the post succeeded, waits up to `0x40000` uncached loads for the peer's exit word, otherwise returns at once.

The park action on core 1 returns at once, without masking, if its CPSR reads User, if its CP14 identity equals the dispatcher's (exit code 5, as the installer refuses its service core), or if the release is already written (exit code 4). Otherwise it masks IRQ, writes PARKED and loops until the release nonce: each iteration is 17 instructions with one uncached load of the release word, one read of `0xfff91000` and one stack store, and adds the timer delta modulo 30,000. It leaves when the accumulated delta reaches 20,000 counts (6.7 ms, inside one 10 ms tick, so at most one tick edge is held pending and none is lost) or, as a backstop for a stalled timer, after `0x80000` iterations (8.9M instructions: 59 ms at 50 or 18 ms at 165 instructions per step, plus the load latency). It then records its spins, the counts seen and its exit reason, writes the exit word and restores its I bit.

### 1.2 Pair hooks: firmware CPI per core

At A the handler masks IRQ first, then reads its core's slot (CP14 `0x4003` is slot 0, any other identity slot 1). If the slot is free and the pair is under its limits, it saves the PMU as a span does (including INTENS) into the slot, disables the four counters' overflow interrupts through INTENC, programs the counters, reads `0xfff91000` and the counters, and only then marks the slot open; every path restores the caller's I bit. At the next B on the same core it masks, checks the slot holds its pair (unmasking and returning otherwise), reads the counters and the timer, restores the saved PMU including INTENS, stores the interval, then frees the slot and unmasks. One interval per core can be open; an A that finds its core's slot busy is counted and skipped. Each pair keeps 8 valid intervals per core and opens at most 64. An interval is void if any exception was counted, if either timer value is out of `0..30000`, or if B's timer value is below A's (a tick reload crossed).

| Pair | A → B | Core | Survey (emulated, idle shooting screen) | Between A and B, from the bytes |
| --- | --- | --- | --- | --- |
| 0, copy | `0x00ff7c54` → `0x00746834` | 0 | 45 entries, 30 of 30 intervals 15,174 instructions | three calls to kernel byte copy `0x4357c` (`ldrb/strb/subs/bne`), 1,260 bytes each, then A's own call to B; no other call, no SVC, WFI, CP15 or peripheral access |
| 1, array walk | `0x00f53a50` → `0x00f53850` | 1 | 22 entries, 14 of 14 intervals 10,369 instructions | 256-step loop over a byte mask and halfword array, one call to `0x00ee9ab0` per set element, 64-bit accumulate, then `bl 0x00f53850` followed by a pop |
| 2, mixed | `0x00f53498` → `0x00ee99f0` | 1 | 12 intervals, 12,701-12,749 instructions | 183 instructions in A before its call to B: 14 conditional branches, two loops, 11 calls into `0x0069f8fc`, `0x0069fec8`, `0x0069ff7c`, `0x0069fffc`, `0x00ee9ab0`; the reach of those callees holds no SVC, WFI, CP15, indirect call or peripheral address |

No core-0 mixed pair passed: every within-function core-0 candidate the survey found either reaches peripheral addresses or indirect calls between A and B, or its recorded count does not come from A's own call (static window of about 10 instructions against 10,000-50,000 measured). Core 1 therefore has two compute pairs and core 0 the copy pair. The survey, `private-data/scratch/TimerSampler2/runs/20261205T070142Z-core-entry-survey`, armed 26,066 BL targets and covered about 34.7M aggregate instructions of the idle shooting screen before it was stopped; its hits are `private-data/scratch/TimerSampler2/partial-idle-hits.jsonl` (SHA-256 `f68b3806accae739a98a0af2d0b5851e0b755148168c04b2c0bd1803dc53c486`). Emulated core-1 scheduling is a hint only: the core-1 sites run inside channel-45 bursts posted from core 0 (`0x00f49b24` receive loop, senders `0x00f49ba4` and `0x00f49c18`), whose trigger was not traced. If they never run on the body, their slots stay empty.

The bracket counts the trampoline's tail at A (two displaced instructions and the return jump) and B's trampoline entry, about 20 instructions, not removed from the figures.

Stack at the six new sites, measured from the object's prologues and call graph: the trampoline pushes 64 bytes; an A handler's deepest path is 64 bytes (48 in its frame, 16 in `pmu_program`) and a B handler's 84 (72 in its frame, 12 in `pmu_restore`, `core_slot` or `restored_as_saved`). The worst case per entry is therefore 128 bytes at an A site and 148 at a B site, against about 344 and 300 at `446f9fa99`; the saved PMU now lives in the record slot instead of the stack. The dispatcher site (TS1's) takes 64 + 316 bytes; the park job takes 36 bytes of the worker's stack.

### 1.3 Instruction ranges (e2e relink at base `0x00a81be0`, base-relative)

| Range | Content |
| --- | --- |
| `+0x000..+0x150` | Seven generated trampolines (64-byte frame each) |
| `+0x150..+0x488` | TS1 class bodies |
| `+0x488..+0x5f0` | `park_action`: guard `mrs` at `+0x494`, `cmp #16` at `+0x4ac`; CP14 at `+0x4d0`, same-core and late checks before `cpsid` at `+0x52c`; park loop `+0x568..+0x5ac`; `cpsie` at `+0x5e8` |
| `+0x5f8..+0x768` | `pmu_program` (INTENC first, at `+0x608`), `pmu_restore` (INTENS write at `+0x734`): the only PMU writes outside `select` in `pmu_read`/`pmu_save` |
| `+0x814..+0xa18` | `span` |
| `+0xa20..+0xb1c` | `pmu_read`, `pmu_save` |
| `+0xca0..+0x10c4` | `timer_sampler2_a0..a2`: guard `mrs`/`cmp #16` at `+0xcb4/+0xcc0`, `+0xe18/+0xe24`, `+0xf7c/+0xf88`; `cpsid` at `+0xce8`, `+0xe4c`, `+0xfb0`, then `core_slot` (CP14) |
| `+0x10cc..+0x173c` | `timer_sampler2_b0..b2`: guard at `+0x10dc/+0x10e4`, `+0x1304/+0x130c`, `+0x152c/+0x1534`; `cpsid` at `+0x110c`, `+0x1338`, `+0x1560`, then `core_slot` |
| `+0x1744..+0x192c` | `timer_sampler2_on_dispatch`: guard `mrs` at `+0x177c`, `cmp #16` at `+0x1790`; first CP14 at `+0x17ec`; the `blx` to `0x0072503c` at `+0x1850` |

Every MRC/MCR, CPS and the worker post lie after their handler's guard; the class bodies contain none. The relink's `kernel.disasm` is kept with the e2e result.

## 2. Identities

| Item | Value |
| --- | --- |
| Code commit | `59a44b59fff1c470018019ae2e9dcb4cfcf2b1ff` on `agent/TimerSampler2` (TS1 branch merged; review fixes on `446f9fa99`) |
| `libexperiment.a` | `67aa506b04a925c85357e92359f2f47c7d9a19de4ac53cfd84c3562179030e24` |
| Runtime at e2e base `0x00a81be0` | `a6b527c1427517861d0cfcfe03f5a7a93f4a0b3b402f8c0abb650fe47632a80c` |
| e2e manifest | `1ec4a36cf44ab8648d760462d8d41ea07a4442e37c82785aab74d07203beb7c8` |
| e2e `kernel.disasm` | `c5c3069109c2ac13212bd4244397ea907ee53661dc681009fd98d89aa6d600c9` |
| Camera `bazel-bin/transport/camera` | `bb435ed6d05e0f13cb12b3a9abb2062a2c8d8984fc1c26bba9b4a310720d357e` |
| Decoder `timer-sampler2-decode` | `a3e75d55eac5e9247d175fdf1ebdd74d9abab1ee826776beb809af0a01e4b69e` |

Publication old words (all stock `push`/`add r11` prologues): `0x00bfb028/2c` `e92d4ff0/e28db020`, `0x00ff7c54/58` `e92d48f0/e28db014`, `0x00746834/38` `e92d4818/e28db00c`, `0x00f53a50/54` `e92d4bf0/e28db01c`, `0x00f53850/54` `e92d4800/e28db004`, `0x00f53498/9c` `e92d4ff0/e28db020`, `0x00ee99f0/f4` `e92d4810/e28db008`. The builder's position-independence and branch-into-second-word checks passed on all seven at relink.

`private-data/scratch/TimerSampler2/payload-gate.sh REVIEWED_HEAD 67aa506b…0e24` binds the bytes before the session; run `20261205T164809Z-ts2-payload-gate` passed at the code commit.

## 3. Emulator e2e and host tests

Run `private-data/scratch/TimerSampler2/runs/20261205T164725Z-ts2-e2e` (passed, commit `59a44b59f`, clean), `//emulation:emulator-slot`, `XM1_EMULATOR_SLOTS` unset, `XM1_R4F_SUBSTITUTION=1`, stock DAT, `stored-f7` NAND. Receipt `e2e-result.json` SHA-256 `0058d066d235234dff18f234f1ea13cf504db955d220f684e21d29bec64a98f1`: install, trajectory and unload PASS, `candidate-qualified`. The run reads the record once; the decoder is given that read twice.

Plumbing only, not silicon values: state Complete, verdict pass, entry CPSR `0x60000153`, core `0x4003`. Park: post 0, parked after 207 core-0 loads, peer `0x8003` entered SVC, masked CPSR `0x800001d3`, 4,988 spins and 1,758 timer counts, released (exit 1), release wait 86 loads, exit and completion seen; all 64 park-requested spans parked throughout. The model's shared instruction budget shows: the tight class gives 96 instructions per step with the peer idle and 47-48 with it parked and runnable. INTENS saved and restored as `0x00000000`, no restore mismatch. Pairs: 8 of 8 valid intervals, none void, for pair 0 on slot 0 and pairs 1 and 2 on slot 1, median timer spans 160, 109 and 134 steps; no slot open, no busy skip; the engine's event counters read 0, so CPI is null in the emulator.

Host tests `//experiments/timer_sampler2:timer-sampler2-decode-tests` and `//experiments/timer_sampler:timer-sampler-decode-tests` passed (run `20261205T164723Z-ts2-host-tests`), including a slot caught mid-interval in the first read and closed or reopened in the second (pass) against the same interval open in both (stop).

## 4. Read plan and rehearsal

`timer-sampler2-decode plan LINK/experiment.json NEW_PLAN` writes 28 `read-ram` windows of 248 bytes over the uncached record. The camera reads them twice with `read-ram PLAN --repeat 2 --interval-ms 1000` (56 requests), and `read` decodes passes `000` and `001`, judging the second. Exit 1 (stop) on a state other than Complete, a PMU restore mismatch, a parked peer with no exit word, or a core slot holding the same interval open in both reads with no interval of that pair opened in between (its PMU is still programmed). An interval open in only one read was caught mid-flight and does not stop. Rehearsal `20261205T164759Z-ts2-rehearsal` (`private-data/scratch/TimerSampler2/rehearse.sh`): G1 pre-read 11 and two-pass record plan 56 read requests, no write; the e2e record passes, state Running and a missing peer exit stop, a slot open in the first read only passes and the same slot open in both stops, a short window is unusable.

## 5. Residual risks

1. In User mode `MRS CPSR` returns UNKNOWN mode bits (DDI 0406C.b B9.3.9). TS1's dispatcher entry on body B was SVC; the pair sites and the worker action have no body observation of their mode.
2. Between A and B the PMU stays programmed with IRQ unmasked and the four counters' overflow interrupts disabled: stock code and handlers on that core see it, and an exception voids the interval. The exception-void path was not exercised in emulation, where the event counters read 0; it is verified from the bytes only. A voluntary task switch counts no exception, and the three windows hold no kernel call (section 1.2). If B never runs on that core, the PMU stays programmed until the battery pull ends the session; CCNT wraps about every 14 s and sets FLAG without an interrupt. The decoder stops when a slot holds the same interval in both reads.
3. Six more hook sites than TS1 widen the two-word suspended-PC hazard: a task preempted between the first two instructions of `0x00ff7c54`, `0x00746834`, `0x00f53a50`, `0x00f53850`, `0x00f53498` or `0x00ee99f0` at publication would execute the trampoline address as an instruction. `0x00746834` has 42 static callers and `0x00f53850` 29.
4. The B handlers run on every entry of `0x00746834`, `0x00f53850` and `0x00ee99f0`, about 50 instructions with the trampoline when no interval is open on that core, IRQ-masked for about 20 of them.
5. The park posts one job through stock `0x0072503c` from the UI task, which the installer does from the USB task. A full message pool makes the post fail at once (recorded; pass 2 runs with the peer free and the release wait is skipped). If worker 88 is busy, core 0 stops waiting for PARKED after `0x40000` loads and runs pass 2 with the peer free; a job that starts before the release parks during pass 2 and is released, one that starts after the release exits LATE without masking, and one on the dispatcher's core exits SAME_CORE without masking. Core 1 is IRQ-masked at most 20,000 timer counts (6.7 ms), with the `0x80000`-iteration backstop of section 1.1 only if the timer stalls; core 0 waits at most `0x40000` loads twice, IRQ as the caller had it.
6. FIQ is not masked; TS1's caller had F set. A writing back a saved PMSELR above 2 is UNPREDICTABLE (DDI 0363E 6.3.6).
7. Both cores entering the dispatcher at once, or the same pair on both cores, write separate slots; the dispatcher's first-call check is not atomic between cores.
8. Core-1 pair sites may not run on the body (section 1.2); emulated scheduling differs from silicon.
9. The interval includes about 20 trampoline instructions; the decoder does not subtract them.
10. The emulator run executes the exact bytes, but its PMU events and cycle counts are model-declared.
11. Each entry at a new site takes at most 128 bytes (A) or 148 bytes (B) of the caller's stack (section 1.2); the headroom of their 42 and 29 static callers' stacks is not established. The e2e ran both cores without a fault.

## 6. Review request

Narrow re-review of `59a44b59f` (the diff from `446f9fa99`) against `private-data/scratch/TimerSampler/review-446f9fa99.md`: P2-1 the timer-bounded park loop and its backstop; P2-2 the same-core refusal before the mask; P2-3 INTENC at A and the INTENS restore and check at B and in spans; P3-1 mask before the slot check, with every early return unmasking; P3-2 the two-read verdict and its test; P3-3 the skipped release wait; P3-4 the corrections in sections 1.1, 1.2 and 5 and the stack figures.

## 7. Go text

> **Gates:** independent review of the head named in the review record; the owner has inspected the e2e receipt above; `payload-gate.sh` passed in this session against that head and `libexperiment.a` `67aa506b04a925c85357e92359f2f47c7d9a19de4ac53cfd84c3562179030e24`, with nothing changed in the worktree afterwards; camera `bb435ed6d05e0f13cb12b3a9abb2062a2c8d8984fc1c26bba9b4a310720d357e` and decoder `a3e75d55eac5e9247d175fdf1ebdd74d9abab1ee826776beb809af0a01e4b69e` hash as named; G1 pre-read passed in this boot.
>
> **Operation:** one H2 `ram-session experiment timer_sampler2` on body B (stock X-M1 1.50, stored `0xf7 = 01`) from the TimerSampler2 worktree: ABI 7, allocation `0x8000`, the 14 publications of section 2. Then, host only, the live `link/ram-push-manifest.json` compared with e2e manifest `1ec4a36c…b7c8` in `source_identity` and publication addresses and old words; then one key press reaching the dispatcher, at least 30 s at the idle shooting screen, the record plan from that run's `link/experiment.json` rehearsed offline with `--repeat 2 --interval-ms 1000`, one `read-ram` of its 28 windows with those flags (56 requests) and `timer-sampler2-decode read`.
>
> **Owner:** camera at the idle shooting root, no menu, no card activity, AUTO POWER OFF off.
>
> **Residual risks accepted by name:** section 5, items 1-11.
>
> **Stop rules:** if the live manifest differs from the e2e manifest in `source_identity` or publication words, press no key and take the battery out. Any refusal, timeout, freeze, unexpected reply, disconnect or decoder stop ends camera use; no retry or reinstall.
>
> **Ending:** USB unplugged, battery out at least ten seconds, normal boot, then the G1 pre-read again under a fresh read grant.
