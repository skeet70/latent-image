# Timer sampler: kernel-timer range (U1) and CPU-to-timer rate (U14)

RAM-push experiment for [the fidelity audit's section 4.1](emulator-device-fidelity-audit.md#41-proposed-combined-camera-session-fixes-3-4-and-6-with-u1-u6-and-u14), parts C and D, plus CP14/CP15 identity reads, for body B (stock X-M1 1.50, stored `0xf7 = 1`). Source: [`experiments/timer_sampler`](../experiments/timer_sampler/). Class H2 (RAM payload, new mechanism bytes): it needs one independent review, the owner's per-run go and the owner's check of the emulator receipt. It ran on body B on 2026-12-05 (E-BODY-B-CPU-IDENTITY-150, E-BODY-B-TIMER-CPU-RATE-150).

## 1. What the bytes do

The experiment reuses the reviewed decode-test hook: one observe hook on the stock dispatcher `0x00bfb028` (stock words `e92d4ff0`, `e28db020`), ABI 7, allocation `0x8000`, two publications (setup `0x00bfb02c` → trampoline at the base, activation `0x00bfb028` → `e51ff004`). The handler `timer_sampler_on_dispatch` counts every call; only the first does the following, writing every result through the uncached alias into `TIMER_SAMPLER_RECORD` (18,128 bytes, layout in [`record.rs`](../experiments/timer_sampler/record.rs)):

1. Reads the CPSR. If its mode field reads User it stores state 3 and returns before any CP14, CP15, PMU access or IRQ mask.
2. Records placement: handler, record, sample buffer, load buffer (the first 256 bytes of the sample buffer, read only through the cached alias) and the caller's SP.
3. Identity: CP14 `c2,c0,0`; CP15 MIDR, MPIDR, MPUIR, SCTLR, ACTLR, CLIDR, BTCM and ATCM region registers. Then, with IRQ masked: CSSELR saved, set to 0 and 1 to read both CCSIDRs (ISB after each write), restored and read back, then IRQ restored to the caller's state.
4. Part C: with IRQ masked, `0xfff91004` once, then `0xfff91000` 4,096 times into the buffer.
5. Part D: four fixed A32 classes in [`classes.S`](../experiments/timer_sampler/classes.S) at K = 64 and 1024: a SUBS/BNE loop of K iterations; blocks of 64 dependent ADDs; blocks of 32 independent `MOV #imm`/`ADD` pairs (dual-issue case C, DDI 0363E 14.23); blocks of 64 LDRs over the warmed buffer. Each variant runs one discarded warm-up span and 8 recorded spans. A span:
   - masks IRQ and reads the CPSR back;
   - saves PMNC, CNTENS, FLAG, PMSELR, CCNT and event counters 0/1 with their types;
   - programs events `0x08` and `0x5e`, disables through CNTENC every counter CNTENS held outside CCNT and counters 0/1, enables those three, and sets PMNC.E with PMNC.D = 0 and no counter reset;
   - reads the counters and `0xfff91000`, calls the body, reads both again;
   - disables the three counters it enabled that were off, restores PMNC, re-enables the other counters CNTENS held, restores both event types and counts, CCNT, the overflow bits it raised and PMSELR, reads PMNC, CNTENS and PMSELR back (a difference from the saved value increments `restore_mismatches`), and restores the caller's I bit.
6. State 2.

No MPU or TCM register is written. Outside its allocation it writes only CSSELR and the PMU registers above, each restored inside the same masked window; the hook words are the push framework's.

Peer core: the handler runs on the core that calls the dispatcher, recorded from CP14; the peer runs stock code (`peer = 1`, not parked). The audit's parked-peer variant needs a mechanism that runs payload code inside the push rendezvous and stays open.

### Instruction ranges (e2e relink at base `0x00a81be0`; offsets are base-relative)

| Range | Content |
| --- | --- |
| `+0x000..+0x030` | Generated trampoline |
| `+0x030..+0x03c` | `timer_sampler_tight`: 2 instructions per iteration |
| `+0x03c..+0x14c` | `timer_sampler_dependent_add`: MOV, then 66 per block |
| `+0x14c..+0x25c` | `timer_sampler_independent_mix`: MOV, then 66 per block |
| `+0x25c..+0x368` | `timer_sampler_warm_loads`: 66 per block |
| `+0x368..+0x61c` | `span`: the only PMU accesses and the D-span mask/unmask |
| `+0x628..+0x8a0` | `timer_sampler_on_dispatch` |
| `+0x654..+0x66c` | Privilege guard: `mrs r2, apsr`; `and r3, r2, #31`; `cmp r3, #16`; `beq` to the state-3 store and return |
| `+0x6c4` onward | First CP14/CP15 access (`ee121e10`, the stock loader's CP14 word), reachable only past the guard |
| `+0x70c`, `+0x75c` | `cpsid i` for the CSSELR window and part C; `span` is called only after both |

The relink's `kernel.disasm` is retained with the e2e result. Every MRC/MCR, CPS and PMU access lies after the guard's `beq`; the class bodies contain none.

## 2. Identities

| Item | Value |
| --- | --- |
| Commit (code) | `e9ce8062b0b393c6f1225fee1935953fa9d3f991` on `agent/TimerSampler` |
| Payload object `libexperiment.a` (base-independent) | `a4868dc2f28a6cec729826b8fd075d4756fff17a427a73783bdf76a849698ff6` |
| `lib.rs` / `classes.S` / `record.rs` / `hooks.json` | `ba61f2be…cf89` / `647ab248…1864` / `efb0d918…ad8e` / `b9a67baa…27eb` |
| Runtime at e2e base `0x00a81be0` | `7c891a19649b104283426f22c99c51a39e0702d9b56a3ff876c67f57264d78af` |
| e2e manifest | `35e37d89748999241cdc674add719fa1577d5cb96da7aca8302313fce67a5549` |
| Camera `bazel-bin/transport/camera` | `bb435ed6d05e0f13cb12b3a9abb2062a2c8d8984fc1c26bba9b4a310720d357e` |
| Decoder `timer-sampler-decode` | `e742b8a01d9bf1c7c957e8e455ddda335c27bd8dfa705fb4e2b905868793d811` |

`ram-session experiment` relinks from the worktree at the camera's returned base and pushes at once, so the bytes are bound before the session by `private-data/scratch/TimerSampler/payload-gate.sh REVIEWED_HEAD a4868dc2…98ff6`: HEAD equals the reviewed head, `git status --short` is empty, and `lib.rs` compiled exactly as `build-experiment-ram.sh` compiles it gives the reviewed `libexperiment.a`. Run `20261205T042236Z-timer-sampler-payload-gate` reproduced the e2e manifest's object digest this way.

## 3. Emulator e2e

Run `private-data/scratch/TimerSampler/runs/20261205T042159Z-timer-sampler-e2e` (passed, commit `e9ce8062`): `//emulation:emulator-slot` around `xm1-viewer --ram-push-e2e --experiment timer_sampler --cardless --fujimod`, stock DAT, `stored-f7` NAND, cold start, `XM1_EMULATOR_SLOTS` unset, `XM1_R4F_SUBSTITUTION=1`. Receipt `e2e-result.json` SHA-256 `a772fe6e5b67e8a54a67e479bf6e33e870e834c0583b879a20ddeaa83c38316f`: install, trajectory and unload PASS, outcome `candidate-qualified`, `emulator_start.r4f_substitution` present with the declared values.

The figures check plumbing only. Decoded: state Complete, verdict pass, entry CPSR `0x60000153` (SVC, F set), core `0x4003`, MIDR/MPUIR/MPIDR `0x5a5a0000/04/05` (synthetic), CSSELR restored, PMU used with 0 restore mismatches, events `0x08`/`0x5e` 0 (the engine counts nothing), 64 of 64 spans valid. The tight loop gives 96 instructions per counter step, FujiMod's declared 24 per board tick times 4 ticks per step; the block classes give 99 by median, the block overhead resolved at the step granularity. None of this is a silicon value.

The engine substitution is [`fujimod-rprofile-substitution.patch`](../build-support/README.md), off unless the R4F guard sets it, and the guard refuses the flag in every process but the RAM-push bridge. Its regressions passed in the engine check phase (run `20261205T031541Z-fujimod-substitution-build`); the guard's default refusal and opt-in are tested in `r4f::tests` (run `20261205T042147Z-timer-sampler-host-tests`, with `//experiments/timer_sampler:timer-sampler-decode-tests` and the `r4f_guard` integration suite).

## 4. Read plan and rehearsal

`timer-sampler-decode plan LINK/experiment.json NEW_PLAN` writes 74 `read-ram` windows (73 × 248 + 24 bytes) over the record's uncached alias; `read` decodes a one-pass `read-ram` output directory against the same `experiment.json`. Exit 0 pass, 1 stop (state not Complete, CSSELR or PMU not restored), 2 unusable. Rehearsal `private-data/scratch/TimerSampler/runs/20261205T042237Z-timer-sampler-rehearsal` (script `private-data/scratch/TimerSampler/rehearse.sh`): the G1 pre-read plan `body-b-decode-preread.json` (`ccb7c935…a8643`, same hook words and callback slot) rehearses as 11 read requests and the record plan as 74, both with no write; the e2e record decodes as pass, state Running and a CSSELR mismatch stop, and a short window is unusable.

## 5. Residual risks

1. In User mode `MRS CPSR` returns UNKNOWN mode, E, A, I and F bits (DDI 0406C.b B9.3.9), so the guard is not architecturally guaranteed to see User mode. Evidence that the dispatcher runs privileged: the e2e entry CPSR is SVC (`0x60000153`), and stock code masks interrupts itself in task context (`rtos-platform-options.md`).
2. Every CP15/CP14 register read exists in the Cortex-R4 r1p3 TRM (DDI 0363E; MPIDR reads as zero). The core has VFPv3-D16 (E-CPU-PROFILE), which exists from r1p0, so the reviewer finds no read that can be undefined on an R4F; r0px is not covered by the public manuals. An undefined-instruction exception in the UI task would need a battery pull.
3. FIQ is not masked by the payload. The e2e caller already had F set, and no stock source routes to FIQ (`xm1-timer-interrupt-laws.md`). An FIQ during a span would inflate it, and an FIQ handler would see the modified CSSELR and PMU state.
4. Two cores entering the dispatcher at once could both pass the state check and interleave the record; the core identity is recorded.
5. IRQ stays masked for part C's 4,096 reads and for each span. At 3 counts per µs, part C covers one full 30,000-count period only above 2.44 µs per iteration; at an assumed 0.5 µs it takes about 2 ms (about 6,100 counts), delaying one kernel tick without losing it. Each D span is under about 20 µs. A span longer than one period would alias undetectably. These are inferences; nothing was measured on silicon.
6. Writing back a saved PMSELR value above 2 is UNPREDICTABLE (DDI 0363E 6.3.6), and PMSELR resets to an unpredictable value. The payload restores whatever it read.
7. If stock had the PMU counting, its counters lose the masked spans (they are restored to the saved values). Ordinary boot leaves the PMU disabled (transport README).
8. The two-word suspended-PC hazard at `0x00bfb02c` is the decode test's mechanism risk 3, unchanged.
9. The parked-peer rate variant is not measured.
10. The emulator run executes the exact camera bytes, but its identity, cache-geometry and PMU-event values are synthetic or model-declared.

## 6. Review request

Review the diff from `dd603530a` for: the CNTENC/CNTENS handling in `span` against the reviewed payload; the `r4f::Guard` refusal outside the RAM-push bridge; the session gates and stop rule in section 7; the restated residual risks.

## 7. Go text

> **Gates:** independent review of the head named in the review record; the owner has inspected the e2e receipt above; `payload-gate.sh` passed in this session against that head and `libexperiment.a` `a4868dc2f28a6cec729826b8fd075d4756fff17a427a73783bdf76a849698ff6`, with nothing changed in the worktree afterwards; camera binary `bb435ed6d05e0f13cb12b3a9abb2062a2c8d8984fc1c26bba9b4a310720d357e` and decoder `e742b8a01d9bf1c7c957e8e455ddda335c27bd8dfa705fb4e2b905868793d811` hash as named; G1 pre-read passed in this boot.
>
> **Operation:** one H2 `ram-session experiment timer_sampler` on body B (stock X-M1 1.50, stored `0xf7 = 01`) from the TimerSampler worktree. ABI 7, allocation `0x8000`, setup `0x00bfb02c` (old `e28db020`), activation `0x00bfb028` (old `e92d4ff0`, new `e51ff004`). Then, host only, the live `link/ram-push-manifest.json` compared with e2e manifest `35e37d89…5549` in `source_identity` and publication addresses and old words; then one key press reaching the dispatcher, the record plan from that run's `link/experiment.json` rehearsed offline, one `read-ram` of its 74 windows and `timer-sampler-decode read`.
>
> **Owner:** camera at the idle shooting root, no menu, no card activity, AUTO POWER OFF off. **Model:** the single command, then the comparison and reads.
>
> **Residual risks accepted by name:** section 5, items 1-10.
>
> **Stop rules:** if the live manifest differs from the e2e manifest in `source_identity` or publication words, press no key and take the battery out. Any refusal, timeout, freeze, unexpected reply, disconnect or decoder stop ends camera use; no retry or reinstall.
>
> **Ending:** USB unplugged, battery out at least ten seconds, normal boot, then the G1 pre-read again under a fresh read grant.
