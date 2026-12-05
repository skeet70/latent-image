# Timer sampler: kernel-timer range (U1) and CPU-to-timer rate (U14)

RAM-push experiment for [the fidelity audit's section 4.1](emulator-device-fidelity-audit.md#41-proposed-combined-camera-session-fixes-3-4-and-6-with-u1-u6-and-u14), parts C and D, plus CP14/CP15 identity reads, for body B (stock X-M1 1.50, stored `0xf7 = 1`). Source: [`experiments/timer_sampler`](../experiments/timer_sampler/). Class H2 (RAM payload, new mechanism bytes): it needs one independent review, the owner's per-run go and the owner's check of the emulator receipt. Nothing here has run on a camera.

## 1. What the bytes do

The experiment reuses the reviewed decode-test hook: one observe hook on the stock dispatcher `0x00bfb028` (stock words `e92d4ff0`, `e28db020`), ABI 7, allocation `0x8000`, two publications (setup `0x00bfb02c` → trampoline at the base, activation `0x00bfb028` → `e51ff004`). The handler `timer_sampler_on_dispatch` counts every call; only the first does the following, writing every result through the uncached alias into `TIMER_SAMPLER_RECORD` (18,128 bytes, layout in [`record.rs`](../experiments/timer_sampler/record.rs)):

1. Reads the CPSR. In User mode it stores state 3 and returns: no CP14, CP15, PMU access or IRQ mask is executed.
2. Records placement: handler, record, sample buffer, load buffer (the first 256 bytes of the sample buffer, read only through the cached alias) and the caller's SP.
3. Identity: CP14 `c2,c0,0`; CP15 MIDR, MPIDR, MPUIR, SCTLR, ACTLR, CLIDR, BTCM and ATCM region registers. Then, with IRQ masked: CSSELR saved, set to 0 and 1 to read both CCSIDRs (ISB after each write), restored and read back, then IRQ restored to the caller's state.
4. Part C: with IRQ masked, `0xfff91004` once, then `0xfff91000` 4,096 times into the buffer.
5. Part D: four fixed A32 classes in [`classes.S`](../experiments/timer_sampler/classes.S) at K = 64 and 1024: a SUBS/BNE loop of K iterations; blocks of 64 dependent ADDs; blocks of 32 independent `MOV #imm`/`ADD` pairs (dual-issue case C, DDI 0363E 14.23); blocks of 64 LDRs over the warmed buffer. Each variant runs one discarded warm-up span and 8 recorded spans. A span masks IRQ, reads the CPSR back, saves PMNC, CNTENS, FLAG, PMSELR, CCNT and event counters 0/1 with their types, programs events `0x08` and `0x5e` and enables CCNT and both counters with PMNC.D = 0 and no counter reset, reads the counters and `0xfff91000`, calls the body, reads both again, restores every saved PMU register, reads PMNC, CNTENS and PMSELR back, and restores the caller's I bit. A readback that differs from the saved value increments `restore_mismatches`.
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
| `+0x368..+0x5f8` | `span`: the only PMU accesses and the D-span mask/unmask |
| `+0x604..+0x87c` | `timer_sampler_on_dispatch` |
| `+0x630..+0x644` | Privilege guard: `mrs r2, apsr`; `and r3, r2, #31`; `cmp r3, #16`; `beq` to the state-3 store and return |
| `+0x6a0..+0x6e0` | First CP14/CP15 access onward (identity reads), reachable only past the guard |
| `+0x6e8`, `+0x738` | `cpsid i` for the CSSELR window and part C; `span` is called only after both |

The relink's `kernel.disasm` is retained with the e2e result. Every MRC/MCR, CPS and PMU access lies after the guard's `beq`; the class bodies contain none.

## 2. Identities

| Item | Value |
| --- | --- |
| Commit (code) | `d722be9835f6bf09b43dade51dab8bc2e0e2cfb5` on `agent/TimerSampler` |
| Payload object `libexperiment.a` (base-independent) | `f90fca7f98cb7962d13c461ead8c6e812d4555a35c1499afcbcc4a31b59839af` |
| `lib.rs` / `classes.S` / `record.rs` / `hooks.json` | `7393acd0…4a69` / `647ab248…1864` / `efb0d918…ad8e` / `b9a67baa…27eb` |
| Runtime at e2e base `0x00a81be0` | `7c4f596d10509f08f22f5876949a12f4bfed5e445af42e54565b00788fd13071` |
| e2e manifest | `e6991258e0f794279288bb3329c0e34b96572e3ff44f7eb7e57a14e46468e158` |
| Camera `bazel-bin/transport/camera` | `bb435ed6d05e0f13cb12b3a9abb2062a2c8d8984fc1c26bba9b4a310720d357e` |
| Decoder `timer-sampler-decode` | `e742b8a01d9bf1c7c957e8e455ddda335c27bd8dfa705fb4e2b905868793d811` |

The camera relinks at its returned base; the reviewer compares the live manifest's `source_identity` (including `libexperiment.a`) and publication words with the e2e manifest's.

## 3. Emulator e2e

Run `private-data/scratch/TimerSampler/runs/20261205T035337Z-timer-sampler-e2e` (passed, commit `d722be98`): `//emulation:emulator-slot` around `xm1-viewer --ram-push-e2e --experiment timer_sampler --cardless --fujimod`, stock DAT, `stored-f7` NAND, cold start, `XM1_EMULATOR_SLOTS` unset, `XM1_R4F_SUBSTITUTION=1`. Receipt `e2e-result.json` SHA-256 `eccb53cc4dafd1ccb5d8224f295e67dffc1ed923755e905be5670838d2d84c17`: install, trajectory and unload PASS, outcome `candidate-qualified`, `emulator_start.r4f_substitution` present with the declared values.

The figures check plumbing only. Decoded: state Complete, verdict pass, entry mode `0x13`, core `0x4003`, MIDR/MPUIR/MPIDR `0x5a5a0000/04/05` (synthetic), CSSELR restored, PMU used with 0 restore mismatches, events `0x08`/`0x5e` 0 (the engine counts nothing), 64 of 64 spans valid. The sampler read reload `0x7530` and 4,096 values `20209..20465` rising by 0 or 1. The tight loop gives 96 instructions per counter step, FujiMod's declared 24 per board tick times 4 ticks per step; the block classes give 90-99, the block overhead resolved at the step granularity. None of this is a silicon value.

The engine substitution is [`fujimod-rprofile-substitution.patch`](../build-support/README.md), off unless the R4F guard sets it; its regressions passed in the engine check phase (run `20261205T031541Z-fujimod-substitution-build`), and the guard's default refusal and opt-in are tested in `r4f::tests` (run `20261205T035253Z-timer-sampler-host-tests`, with `//experiments/timer_sampler:timer-sampler-decode-tests` and the `r4f_guard` integration suite).

## 4. Read plan and rehearsal

`timer-sampler-decode plan LINK/experiment.json NEW_PLAN` writes 74 `read-ram` windows (73 × 248 + 24 bytes) over the record's uncached alias; `read` decodes a one-pass `read-ram` output directory against the same `experiment.json`. Exit 0 pass, 1 stop (state not Complete, CSSELR or PMU not restored), 2 unusable. Rehearsal `private-data/scratch/TimerSampler/runs/20261205T035447Z-timer-sampler-rehearsal` (script `private-data/scratch/TimerSampler/rehearse.sh`): the G1 pre-read plan `body-b-decode-preread.json` (`ccb7c935…a8643`, same hook words and callback slot) rehearses as 11 read requests and the record plan as 74, both with no write; the e2e record decodes as pass, state Running and a CSSELR mismatch stop, and a short window is unusable.

## 5. Residual risks

1. The dispatcher's mode on the camera is unknown. User mode makes the run void (state 3) without executing a privileged instruction.
2. Every CP15/CP14 register read exists in the Cortex-R4 r1p3 TRM (DDI 0363E; MPIDR reads as zero). The X-M1 core is R4F-class by inference (E-CPU-PROFILE); a core lacking one of them takes an undefined-instruction exception in the UI task, which needs a battery pull.
3. FIQ is not masked. An FIQ during a span inflates it, and an FIQ handler would see the programmed PMU state.
4. Two cores entering the dispatcher at once could both pass the state check and interleave the record; the core identity is recorded.
5. IRQ stays masked for part C's 4,096 reads (about 256 counter steps in the emulator; unmeasured on silicon) and for each span. A span longer than one 30,000-count period would alias undetectably; the longest span is about 1,060 instructions.
6. If stock had the PMU counting, its counters lose the masked spans (they are restored to the saved values). Ordinary boot leaves the PMU disabled (transport README).
7. The two-word suspended-PC hazard at `0x00bfb02c` is the decode test's mechanism risk 3, unchanged.
8. The parked-peer rate variant is not measured.
9. The emulator run executes the exact camera bytes, but its identity, cache-geometry and PMU-event values are synthetic or model-declared.

## 6. Review request

Review `d722be9835` for: the payload bytes above against [`lib.rs`](../experiments/timer_sampler/lib.rs), [`classes.S`](../experiments/timer_sampler/classes.S) and the e2e `kernel.disasm`; the privilege guard's coverage; the PMU and CSSELR save/restore; confinement of writes to the allocation; the record layout against the decoder; the engine patch and the `r4f::Guard` flag (default refusal unchanged).

## 7. Go text

> **Gates:** independent review of `d722be9835` recorded; the owner has inspected the e2e receipt above; G1 pre-read passed in this boot.
>
> **Operation:** one H2 `ram-session experiment timer_sampler` on body B (stock X-M1 1.50, stored `0xf7 = 01`) from the TimerSampler worktree (camera `bb435ed6…d357e`). ABI 7, allocation `0x8000`, setup `0x00bfb02c` (old `e28db020`), activation `0x00bfb028` (old `e92d4ff0`, new `e51ff004`); payload object `libexperiment.a` `f90fca7f98cb7962d13c461ead8c6e812d4555a35c1499afcbcc4a31b59839af`. Then one key press reaching the dispatcher, the record plan from that run's `link/experiment.json` rehearsed offline, one `read-ram` of its 74 windows and `timer-sampler-decode read`.
>
> **Owner:** camera at the idle shooting root, no menu, no card activity, AUTO POWER OFF off. **Model:** the single command, then the reads.
>
> **Residual risks accepted by name:** section 5, items 1-9.
>
> **Stop rules:** any refusal, timeout, freeze, unexpected reply, disconnect or decoder stop ends camera use; no retry or reinstall.
>
> **Ending:** USB unplugged, battery out at least ten seconds, normal boot, then the G1 pre-read again under a fresh read grant.
