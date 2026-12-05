# Timer sampler 2: per-core firmware CPI and the parked-peer rate

Second revision of [the timer sampler](timer-sampler.md) for body B (stock X-M1 1.50, stored `0xf7 = 1`), following TS1 (E-BODY-B-CPU-IDENTITY-150, E-BODY-B-TIMER-CPU-RATE-150). Source: [`experiments/timer_sampler2`](../experiments/timer_sampler2/). Class H2 with new mechanism bytes: one independent review, the owner's per-run go and the owner's check of the emulator receipt. Nothing here has run on a camera.

Time figures below are given at both 50 and 165 instructions per counter step, with 3 counter steps per µs (30,000 counts per 10 ms tick).

## 1. What the bytes do

Seven observe hooks, 14 publications, allocation `0x8000`, ABI 7. Every handler reads the CPSR first and returns, touching nothing else, when its mode field reads User. Record `TIMER_SAMPLER2_RECORD` (6,924 bytes, layout in [`record.rs`](../experiments/timer_sampler2/record.rs)) is written only through the uncached alias, because both cores write it.

### 1.1 Dispatcher hook `0x00bfb028` (first call only, the core that calls it)

1. Records entry CPSR, CP14 core identity and placement.
2. Peer-free pass: the TS1 classes ([`classes.S`](../experiments/timer_sampler2/classes.S), unchanged) at K = 64 and 1024, one discarded warm-up and 8 recorded spans each. A span masks IRQ, saves PMNC, CNTENS, FLAG, PMSELR, CCNT and event counters 0-2 with their types, disables through CNTENC any other counter CNTENS held, counts events `0x08` (instructions), `0x09` (exceptions taken) and `0x5e` (dual-issued pairs) with CCNT, runs the body between two reads of `0xfff91000`, restores every saved register and the caller's I bit. Each span also records the peer state before and after it.
3. Park: posts one `0x6800` job to channel `0x58` through stock `0x0072503c`, with the installer's `worker_inner`/`worker_outer` layout (origin `0x24`, phase 6). The receiver `0x006c6b5c` (bytes) waits on its queue, accepts only command `0x6800`, calls `action(argument, length)` on core 1 and then `completion(cookie, origin, result)` in the same worker task; `origin` is passed through unused. Core 0 then waits, IRQ as the caller had it, up to `0x40000` uncached loads for the peer's PARKED word.
4. Park-requested pass: the same classes again.
5. Release: writes the release nonce and waits up to `0x40000` uncached loads for the peer's exit word.

The park action on core 1 returns at once if its CPSR reads User or the release is already written; otherwise it masks IRQ, writes PARKED, and spins on one uncached load per iteration until the release nonce or `0x40000` iterations, then writes its exit reason and the exit word and restores its I bit. That bound is at least 1.3M instructions: 8.7 ms at 50 or 2.6 ms at 165 instructions per step, plus the unmeasured uncached-load latency.

### 1.2 Pair hooks: firmware CPI per core

At A, inside one IRQ-masked window, the handler saves the PMU, programs it as in a span, reads `0xfff91000` and the counters, stores them in its core's slot (CP14 `0x4003` is slot 0, any other identity slot 1) and restores the caller's I bit. At the next B on the same core it masks, reads the counters and the timer, restores the saved PMU and stores the interval. One interval per core can be open; an A that finds its core's slot busy is counted and skipped. Each pair keeps 8 valid intervals per core and opens at most 64. An interval is void if any exception was counted, if either timer value is out of `0..30000`, or if B's timer value is below A's (a tick reload crossed).

| Pair | A → B | Core | Survey (emulated, idle shooting screen) | Between A and B, from the bytes |
| --- | --- | --- | --- | --- |
| 0, copy | `0x00ff7c54` → `0x00746834` | 0 | 45 entries, 30 of 30 intervals 15,174 instructions | three calls to kernel byte copy `0x4357c` (`ldrb/strb/subs/bne`), 1,260 bytes each, then A's own call to B; no other call, no SVC, WFI, CP15 or peripheral access |
| 1, array walk | `0x00f53a50` → `0x00f53850` | 1 | 22 entries, 14 of 14 intervals 10,369 instructions | 256-step loop over a byte mask and halfword array, one call to `0x00ee9ab0` per set element, 64-bit accumulate, tail call to B |
| 2, mixed | `0x00f53498` → `0x00ee99f0` | 1 | 12 intervals, 12,701-12,749 instructions | 183 instructions in A before its call to B: 14 conditional branches, two loops, 11 calls into `0x0069f8fc`, `0x0069fec8`, `0x0069ff7c`, `0x0069fffc`, `0x00ee9ab0`; the reach of those callees holds no SVC, WFI, CP15, indirect call or peripheral address |

No core-0 mixed pair passed: every within-function core-0 candidate the survey found either reaches peripheral addresses or indirect calls between A and B, or its recorded count does not come from A's own call (static window of about 10 instructions against 10,000-50,000 measured). Core 1 therefore has two compute pairs and core 0 the copy pair. The survey, `private-data/scratch/TimerSampler2/runs/20261205T070142Z-core-entry-survey`, armed 26,066 BL targets and covered about 34.7M aggregate instructions of the idle shooting screen before it was stopped; its hits are `private-data/scratch/TimerSampler2/partial-idle-hits.jsonl` (SHA-256 `f68b3806accae739a98a0af2d0b5851e0b755148168c04b2c0bd1803dc53c486`). Emulated core-1 scheduling is a hint only: the core-1 sites run inside channel-45 bursts posted from core 0 (`0x00f49b24` receive loop, senders `0x00f49ba4` and `0x00f49c18`), whose trigger was not traced. If they never run on the body, their slots stay empty.

The bracket counts the trampoline's tail at A (two displaced instructions and the return jump) and B's trampoline entry, about 20 instructions, not removed from the figures.

### 1.3 Instruction ranges (e2e relink at base `0x00a81be0`, base-relative)

| Range | Content |
| --- | --- |
| `+0x000..+0x488` | Seven generated trampolines, then the TS1 class bodies |
| `+0x488..+0x5a0` | `park_action`: guard `mrs` at `+0x494`, `cmp #16` at `+0x4ac`; CP14 at `+0x4d0`, `cpsid` at `+0x510` |
| `+0x5a0..+0x6c0` | `pmu_program`, `pmu_restore`: the only PMU writes |
| `+0x6fc..+0x8f4` | `span` |
| `+0x8f4..+0x9b0` | `pmu_read`, `pmu_save` |
| `+0xb38..+0x104c` | `timer_sampler2_a0..a2`: guard `mrs`/`cmp #16` at `+0xb4c/+0xb58`, `+0xd00/+0xd0c`, `+0xeb0/+0xebc`, before `core_slot` (CP14) and `cpsid` |
| `+0x104c..+0x180c` | `timer_sampler2_b0..b2`: guard at `+0x105c/+0x1064`, `+0x12f4/+0x12fc`, `+0x1588/+0x1590` |
| `+0x180c..` | `timer_sampler2_on_dispatch`: guard `mrs` at `+0x1844`, `cmp #16` at `+0x1858`; first CP14 at `+0x18b4`; the `blx` to `0x0072503c` at `+0x1918` |

Every MRC/MCR, CPS and the worker post lie after their handler's guard; the class bodies contain none. The relink's `kernel.disasm` is kept with the e2e result.

## 2. Identities

| Item | Value |
| --- | --- |
| Code commit | `9c0a6e7eb290349e9d9c54d078737819aad4d18e` on `agent/TimerSampler2` (TS1 branch merged) |
| `libexperiment.a` | `6b11875ceae1216f97f3a47ca471bb8edba18f365add9a929164a81965d1ea55` |
| Runtime at e2e base `0x00a81be0` | `e427742da04ebfb75a75f45d57f0e1f78e0c502eab69392a1896d51a26401568` |
| e2e manifest | `dff8899fc1821d3d3799c6211a3641e332de71cb08383bce9dba6fad3a1f035d` |
| Camera `bazel-bin/transport/camera` | `bb435ed6d05e0f13cb12b3a9abb2062a2c8d8984fc1c26bba9b4a310720d357e` |
| Decoder `timer-sampler2-decode` | `ee7ab1cde6a1b22ff727300f83c852f92513d77f8514435316b43184abf63651` |

Publication old words (all stock `push`/`add r11` prologues): `0x00bfb028/2c` `e92d4ff0/e28db020`, `0x00ff7c54/58` `e92d48f0/e28db014`, `0x00746834/38` `e92d4818/e28db00c`, `0x00f53a50/54` `e92d4bf0/e28db01c`, `0x00f53850/54` `e92d4800/e28db004`, `0x00f53498/9c` `e92d4ff0/e28db020`, `0x00ee99f0/f4` `e92d4810/e28db008`. The builder's position-independence and branch-into-second-word checks passed on all seven at relink.

`private-data/scratch/TimerSampler2/payload-gate.sh REVIEWED_HEAD 6b11875c…a55` binds the bytes before the session; run `20261205T162439Z-ts2-payload-gate` passed at the code commit.

## 3. Emulator e2e and host tests

Run `private-data/scratch/TimerSampler2/runs/20261205T162413Z-ts2-e2e` (passed, commit `9c0a6e7e`), `//emulation:emulator-slot`, `XM1_EMULATOR_SLOTS` unset, `XM1_R4F_SUBSTITUTION=1`, stock DAT, `stored-f7` NAND. Receipt `e2e-result.json` SHA-256 `9d1a41c2d7e685d81e4777685dc4d27c9baa5aff0afc735bfcfc420fc7e5dc4e`: install, trajectory and unload PASS, `candidate-qualified`.

Plumbing only, not silicon values: state Complete, verdict pass, entry CPSR `0x60000153`, core `0x4003`. Park: post 0, parked after 216 core-0 loads, peer `0x8003` entered SVC, masked CPSR `0x800001d3`, 9,975 spins, released, exit and completion seen; all 64 park-requested spans parked throughout. The model's shared instruction budget shows: the tight class gives 96 instructions per step with the peer idle and 47 with it parked and runnable. Pairs: 8 of 8 valid intervals for pair 0 on slot 0 and pairs 1 and 2 on slot 1, timer spans 161, 110 and 135 steps; the engine's event counters read 0, so CPI is null in the emulator.

Host tests `//experiments/timer_sampler2:timer-sampler2-decode-tests` and `//experiments/timer_sampler:timer-sampler-decode-tests` passed (run `20261205T162411Z-ts2-host-tests`).

## 4. Read plan and rehearsal

`timer-sampler2-decode plan LINK/experiment.json NEW_PLAN` writes 28 `read-ram` windows over the uncached record; `read` decodes them. Exit 1 (stop) on a state other than Complete, a PMU restore mismatch, a parked peer with no exit word, or a core slot still holding an interval open (its PMU is still programmed). Rehearsal `20261205T162440Z-ts2-rehearsal` (`private-data/scratch/TimerSampler2/rehearse.sh`): G1 pre-read 11 and record plan 28 read requests, no write; the e2e record passes, state Running and a missing peer exit stop, a short window is unusable.

## 5. Residual risks

1. In User mode `MRS CPSR` returns UNKNOWN mode bits (DDI 0406C.b B9.3.9). TS1's dispatcher entry on body B was SVC; the pair sites and the worker action have no body observation of their mode.
2. Between A and B the PMU stays programmed with IRQ unmasked: stock code and handlers on that core see it, and an exception or task switch voids the interval. If B never runs on that core, the PMU stays programmed until the battery pull ends the session. The decoder stops when a slot is still open.
3. Six more hook sites than TS1 widen the two-word suspended-PC hazard: a task preempted between the first two instructions of `0x00ff7c54`, `0x00746834`, `0x00f53a50`, `0x00f53850`, `0x00f53498` or `0x00ee99f0` at publication would execute the trampoline address as an instruction. `0x00746834` has 42 static callers and `0x00f53850` 29.
4. The B handlers run on every entry of `0x00746834`, `0x00f53850` and `0x00ee99f0`, about 80 instructions when no interval is open on that core.
5. The park posts one job through stock `0x0072503c` from the UI task, which the installer does from the USB task. A full channel-`0x58` queue would make the post fail (recorded, pass 2 then runs with the peer free). Core 1 is IRQ-masked for the parked pass (emulated 9,975 spins) and at most `0x40000` iterations; core 0 waits at most `0x40000` loads twice.
6. FIQ is not masked; TS1's caller had F set. A writing back a saved PMSELR above 2 is UNPREDICTABLE (DDI 0363E 6.3.6).
7. Both cores entering the dispatcher at once, or the same pair on both cores, write separate slots; the dispatcher's first-call check is not atomic between cores.
8. Core-1 pair sites may not run on the body (section 1.2); emulated scheduling differs from silicon.
9. The interval includes about 20 trampoline instructions; the decoder does not subtract them.
10. The emulator run executes the exact bytes, but its PMU events and cycle counts are model-declared.

## 6. Review request

Review `9c0a6e7eb` (the diff from the TS1 merge `021d1d302`) for: the pair hooks' PMU save at A and restore at B, slot handling and void rules; the park job's layout, its stock call and both bounds; the privilege guards in every handler (section 1.3); writes confined to the allocation apart from the worker queue message the post enqueues; the decoder against the record layout.

## 7. Go text

> **Gates:** independent review of the head named in the review record; the owner has inspected the e2e receipt above; `payload-gate.sh` passed in this session against that head and `libexperiment.a` `6b11875ceae1216f97f3a47ca471bb8edba18f365add9a929164a81965d1ea55`, with nothing changed in the worktree afterwards; camera `bb435ed6d05e0f13cb12b3a9abb2062a2c8d8984fc1c26bba9b4a310720d357e` and decoder `ee7ab1cde6a1b22ff727300f83c852f92513d77f8514435316b43184abf63651` hash as named; G1 pre-read passed in this boot.
>
> **Operation:** one H2 `ram-session experiment timer_sampler2` on body B (stock X-M1 1.50, stored `0xf7 = 01`) from the TimerSampler2 worktree: ABI 7, allocation `0x8000`, the 14 publications of section 2. Then, host only, the live `link/ram-push-manifest.json` compared with e2e manifest `dff8899f…035d` in `source_identity` and publication addresses and old words; then one key press reaching the dispatcher, at least 30 s at the idle shooting screen, the record plan from that run's `link/experiment.json` rehearsed offline, one `read-ram` of its 28 windows and `timer-sampler2-decode read`.
>
> **Owner:** camera at the idle shooting root, no menu, no card activity, AUTO POWER OFF off.
>
> **Residual risks accepted by name:** section 5, items 1-10.
>
> **Stop rules:** if the live manifest differs from the e2e manifest in `source_identity` or publication words, press no key and take the battery out. Any refusal, timeout, freeze, unexpected reply, disconnect or decoder stop ends camera use; no retry or reinstall.
>
> **Ending:** USB unplugged, battery out at least ten seconds, normal boot, then the G1 pre-read again under a fresh read grant.
