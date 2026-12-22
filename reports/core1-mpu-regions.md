# Core 1's MPU regions on X-M1 1.50

This report answers which code programs core 1's MPU regions, when, and with what values. It also describes the run-1 passenger that reads them on core 1. Stock behaviour is from bytes and x70view `55436fc85c0560dd252b0410af6f2427fe198cd3` (reports/xm1-decomp.md). Region encodings follow ARMv7-R PMSA: DRSR bit 0 enables, bits 5:1 give size 2^(n+1), bits 15:8 disable subregions; DRACR bits 2:0 are S/C/B, 5:3 TEX, 10:8 AP, 12 XN.

## 1. Writers

The only unconditional `MCR/MRC p15, *, *, c6, *` sites in the boot ROM, both boot records, both loaders, image 4, image 5 and the plain image are listed below. This is an A32 word scan; the conditional hits in image 5 and the plain image have opc1 other than 0 and are data.

| Writer | Sites | Regions | Runs on core 1 |
| --- | --- | --- | --- |
| Boot ROM reset | `0x80000040`-`0x800000cc`, RGNR from `mov r0, #0..#4` | 0-4 | Not settled by bytes. The stores run straight from reset with no CP14 test; in FujiMod core 1's first configured stop is record 2's reset `0x11800` (E-PEER-NATURAL-RESET-BASELINE-150). |
| Boot record 2 (`boot-50048.bin`, base `0x10000`) | setter `0x119e4`, writer `0x11a84`-`0x11a98` (RGNR = r1, DRACR = r2, DRBAR = r3 << 16, DRSR = r4 \| 1) | 0-4 | Yes, before anything else on core 1 (emulated: E-XM1-MPU-CORE1-REGION1-150). Region 4 only when `0x11aa0` reads CP14 != 0x4003. Then SCTLR \|= 0x1005 (`0x11a5c`-`0x11a7c`). |
| Image 4 `cpu_configure_protection_region` `0x61c700`, `cpu_disable_protection_region` `0x61c724` | called by `memory_configure_range_regions` `0x73badc` with region constants 5, 6, 7 | 5-7 | Yes, through the cpu worker tasks 88-90 (worker table `0x89e9f8`: channels 0x58-0x5a have core 1; ids 88, 89, 90 are class 2): `0x73bd04` `cpu_submit_call(1, 0x73bc14)` once at flashloader start, and after each `0x6f00` step the core-1 wait job begun at `0x73bdc8` (`0x6b0c6c`) runs completion `0x73bc34` `elfloader_restore_range` (set at `0x73bdf8`). |

No writer selects a region above 7.

## 2. Values core 1 holds

Regions 0-4, from record 2's bytes:

| Region | DRBAR | DRSR | DRACR | Meaning |
| --- | --- | --- | --- | --- |
| 0 | `0x00000000` | `0x3b` (1 GiB) | `0x303` | Normal WB no write-allocate, AP full, XN 0 |
| 1 | `0x40000000` | `0x3b` | `0x30c` | Normal non-cacheable shareable, XN 0 |
| 2 | `0x80000000` | `0x3d` (2 GiB) | `0x305` | Shareable Device, XN 0 |
| 3 | `0xfff00000` | `0x17` (4 KiB) | `0x30c` | |
| 4 | `0xffff0000` | `0x1f` (64 KiB) | `0x303` | core 1 only |

Regions 5-7 depend on how far the plain image has loaded. For the full window (`0x1100000`, `0x360000`): R5 `0x1000000` / `0xf12d` / 3, R6 `0x1100000` / `0x27` / 3, R7 `0x1400000` / `0xf827` / 3. DRACR 3 is AP 000, so the guards cover exactly `[0x1100000,0x1460000)`. Once the last extent has loaded, a length of 0 makes `0x61c724` write 0 to DRSR, DRACR and DRBAR of R5-R7, on core 0 directly and on core 1 through the restore completion. Before the first submit, no byte writes R5-R7 on core 1.

So, from bytes alone, the bank (from `0xaca400`) and the task pool lie in core 1's region 0, XN clear, with no guard over them. This is the same reading as core 0 (sd-boot-ram-image.md §4.3). The eight-region reading rests on core 0's MPUIR 0x800 (E-BODY-B-CPU-IDENTITY-150), on stock programming R5-R7 on core 1 itself, and on no writer selecting a region above 7. The passenger does not read MPUIR: FujiMod's R4F guard refuses that read in every driver except the RAM-push bridge.

## 3. Passenger

- Code: `replacement/rtos_own_first/src/core1_regions.rs`, linked by `core1-regions-a.ld`. The hook word at `0x411d0` replaces K6's `xm1_k6_core_index` first word `movne r0, #1` with `bne xm1_core1_regions`, so core 0 runs K6's words unchanged. The passenger occupies K2's retired `udf` run `[0x48ffc,0x49308)` in loader A, in place. Core 1 already executes loader A's `+0x1618` path. There is no bank execution and no bank write from core 1.
- Stage: `stage-root-telemetry cold-core1-regions PARENT FFSYS PREFIX` over a K7a image checks both runs' parent bytes and changes them plus the record's build id. The twin is the record change alone. `core1RegionsParents` is empty until the integration admits a K7a digest.
- Contract: r0-r3 and r12 only, no stack, returns 1. It returns the CPSR it was entered with, flags included: r3 holds the entry `mrs` value and is not written again, and every exit goes through `msr cpsr_fc, r3`. The walker refuses any other `msr` source.
- Page, `xm1_trace_wire::core1_regions`: domain B's timer arena tail `[0xa5afc0,0xa5b0f0)`, through alias `0x40a5afc0`. The arena is `[0x40a5aa00,0x40a5b200)`; K1's owned B timer uses only its 184 nodes `[0x40a5aa00,0x40a5afc0)`.

| Page offset | Word |
| --- | --- |
| `+0x00`-`+0x7f` | reserved, zero (the dropped first record) |
| `+0x80`-`+0xff` | settled record, below |
| `+0x100` | SEEN: one more than the tick at which core 1 first read the saved window as settled |
| `+0x104` | ANCHOR: the tick of the first settled sample |
| `+0x108 + 8n` | LOG row n (n = 0..2): tick and CRC of settled sample n+1 |
| `+0x120` | DUE: calls before this tick only compare; 0 while a CRC is in progress |
| `+0x124`, `+0x128`, `+0x12c` | PENDING done value, CRC register, CRC_POS (record offset of the next input word, 0 when idle) |

| Settled record offset | Word |
| --- | --- |
| `+0x00` | done: 0 while the sample and its CRC are in progress, then `C1R2`, `C1R3`, `C1R4` for samples 1-3 |
| `+0x04` | tick cell `0x400c0800` at the sample |
| `+0x08` | CP14 c2 identity |
| `+0x0c` | CRC32 (zlib) of the done value followed by `[+0x10,+0x78)`, as little-endian bytes; holds the done value until the CRC completes |
| `+0x10` | RGNR at the sample |
| `+0x14` | MPUIR word, written 0 |
| `+0x18 + 12n` | region n: DRBAR, DRSR, DRACR (n = 0..7) |
| `+0x78` | CPSR at entry |
| `+0x7c` | RGNR read back after its restore |

- When: settled sample 1 on the first task-context call (domain B handler context `0x400e4564` = 0) at least 2 ticks after core 1 first read image 4's saved window `0x40a6c7e0` as nonzero base with length 0, meaning after the last extent load has cleared R5-R7. Samples 2 and 3 on the first task-context calls at least 256 and 1,024 ticks after sample 1. A call that runs the checks and samples nothing sets DUE 16 ticks ahead.
- Sampling pass: zero the done word (DMB), then with IRQ masked store the identity and entry CPSR, read RGNR, store the MPUIR word 0 and the tick, select and read regions 0-7, restore and read back RGNR. It then parks the done value in the CRC word, sets PENDING, CRC register `0xffffffff`, CRC_POS `+0x0c` and DUE 0, and returns.
- CRC: each later call folds one record word (CRC_POS `+0x0c`, then `+0x10` to `+0x74`) into the CRC register with IRQ masked, 27 calls in all. After the last word it stores the CRC in the record and in the LOG row, sets CRC_POS idle, then after a DMB writes the done word. So the done word reaches `C1Rn` only after the CRC is complete, and a journal copy never shows a done tag beside a half-computed CRC. DUE then moves to the next repeat's tick, or 2^30 ticks ahead after sample 3.
- Journal: `state::CORE1_REGIONS` (16 B, currently `0x5d4`) copies the settled record's `[+0x00,+0x10)` verbatim. `recovery/StartupJournal.hs` decodes it as `core1_regions` with the sample number and `matches_body_prediction`.
- USB: compact PLAY windows 8 (settled record, `0x80` B) and 9 (`[+0x100,+0x130)`).

Expected settled CRCs on the body: `0xfa6c641c` (`C1R2`), `0x24db4419` (`C1R3`), `0x504daec1` (`C1R4`): each done value, then RGNR 7 (image 4's last select, region 7), MPUIR word 0, regions 0-4 as in §2 and regions 5-7 all zero. The prediction is `core1PredictedWords` in StartupJournal.hs; the test literals were computed independently with zlib.

The MPUIR word is 0 because FujiMod's R4F guard refuses the MPUIR read outside the RAM-push bridge. Selecting regions 5-7 on core 1 needs no MPUIR read: stock programs them on core 1 itself, through `cpu_submit_call(1, 0x73bc14)` and `elfloader_restore_range`, and no writer selects a region above 7.

## 4. Emulated results

All runs are FujiMod emulation on the K7a chain restaged from S1T on this branch, and the register values in them are FujiMod's stored values: FujiMod enforces no MPU protection but returns what stock wrote. This is not a silicon reading.

Current build (FFBOOT `cf809d4a…`, build 398181668; no-sample control build 3432716193):

| Path | Instructions per call, entry `mrs` to exit `bx` | Calls and total, watched PLAY scanout run |
| --- | --- | --- |
| not due (also after sample 3) | 12 (the hook's `bne` adds 1; K6 runs `movne`, `bxne`) | 2,066, 24,792 |
| checks, nothing sampled | 35-51 | 6, 238 |
| sampling pass (checks, IRQ-masked reads and stores, CRC setup) | 172 | 1, 172 |
| CRC word (IRQ masked for all but the entry compare) | 251-275 | 27, 6,801 |

- Body time [INFERENCE]: at E-BODY-B-TIMER-CPU-RATE-150's 152-330 million instructions per second for the tight, dependent and warm-load classes, the pass is about 0.5-1.1 µs and a CRC word about 0.8-1.8 µs. Coprocessor reads and ISBs are not in those classes.
- Journal PLAY route: passed. Both slots hold settled sample 2 (`C1R3`, tick 387, CRC `0x24db4419`, matching its prediction, CRC computed one word per call). The no-sample control passed with the field 0. Sample 3 (due at tick 1,151 or later) is reached in no route; the PLAY route ends at tick 926.
- Watched scanout PLAY run: page shows settled sample 1 (`C1R2`, tick 127, CRC `0xfa6c641c`), LOG row 0 = (127, `0xfa6c641c`), DUE 383, CRC_POS idle. No task-context core-1 call reached tick 383 in that route. The run closed `result-too-large` (store hits over the 16 MiB result cap); the emulation completed and its hits are in `inputs/c1rs3-watch-owned`.
- CPSR by run: 2,100 core-1 passes, 0 core-0 hits, every entry paired with its exit, 0 mismatches, the sampling pass and all 27 CRC-word calls included.
- Depth: `+0x1618` walks at 0 bytes with the passenger, the same as K7a; every other own-first and lock entry is unchanged and the IRQ preemption peak stays 88 bytes. The passenger adds 0 bytes on core 1.
- Core 1's `0xd0258` entries from lr `0xd0294` over the whole PLAY scanout route, grouped into bursts (gaps over 20,000 board ticks):

  | Image | Entries | Bursts | Bursts by size |
  | --- | --- | --- | --- |
  | passenger | 19,256 | 241 | 41 ×54, 83 ×155, 124 ×30, 166 ×1, 291 ×1 |
  | no-sample control | 10,567 | 183 | 41 ×113, 83 ×68, 124 ×1, 166 ×1 |

  The only settled pass in that run (board tick 34,816,395) is followed 312,023 ticks later by a 124-entry burst. Burst sizes are multiples of about 41 in both images, so bursts of two to four times 41 also occur without the passenger. The passenger shifts the whole route toward larger bursts, long after its passes, where its only work is the 12-instruction not-due path. Not every burst is 41, so the open entry does not close as time away from schedule.

Earlier builds, kept for the comparison: the first build sampled a first record at core 1's first call with the whole CRC in one 6,400-instruction pass; KD1 measured it at 26-33 instructions per call and 32,453 instructions before the first commit. The DUE build cut the not-due path to 12 instructions (18,515 in KD1's window); its lr `0xd0294` count in KD1's window was 290 against the control's 165, all of the excess in one 208-entry burst about 2,500 board ticks after the first-record pass at 19,578,738.

- Native own-first oracle on the passenger's loader A: the 178 core-0 `+0x1618` rows match stock. The core-1 rows stop as `unknown_call`, because the oracle admits only the K6 extents in `regions.json`, not the passenger run.
- The file service with the journal field ends at `0xae9f80`, below the display unit's `0xaea000`. Fitting it needed `encode_state`'s duplicate `put` closure removed; the witness byte is taken from the word the loop samples, with the same value.

## 5. Open

- Silicon: core 1's registers have never been read. The settled CRC on a card is the test.
- The passenger is new mechanism bytes and needs independent review before its first live run.
- Whether core 1 executes the boot ROM reset is not settled. It does not change the values, because record 2 rewrites regions 0-4.
- IRQ re-entry bursts: a 6,400-instruction first-record pass at core 1's first call was followed about 2,500 board ticks later by a 208-entry `0xd0294` re-entry burst whose mechanism is not traced. With that pass gone and the CRC spread over 27 calls, the whole PLAY route still shows 19,256 re-entries in 241 bursts against the control's 10,567 in 183, with more bursts of 83 and 124; the one settled pass in that run was followed by a 124-entry burst. Mechanism not traced.
