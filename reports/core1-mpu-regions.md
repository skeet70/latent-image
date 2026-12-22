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
- Page, `xm1_trace_wire::core1_regions`: domain B's timer arena tail `[0xa5afc0,0xa5b0c4)`, through alias `0x40a5afc0`. The arena is `[0x40a5aa00,0x40a5b200)`; K1's owned B timer uses only its 184 nodes `[0x40a5aa00,0x40a5afc0)`.

| Offset in record | Word |
| --- | --- |
| `+0x00` | done: `C1R1` (`0x31523143`) first, `C1R2` (`0x32523143`) settled; written last after a DMB |
| `+0x04` | tick cell `0x400c0800` |
| `+0x08` | CP14 c2 identity |
| `+0x0c` | CRC32 (zlib) of the done word followed by `[+0x10,+0x78)`, as little-endian bytes |
| `+0x10` | RGNR at the sample |
| `+0x14` | MPUIR word, written 0 |
| `+0x18 + 12n` | region n: DRBAR, DRSR, DRACR (n = 0..7) |
| `+0x78` | CPSR at entry |
| `+0x7c` | RGNR read back after its restore |

  The first record is at page `+0x00`, the settled record at `+0x80`, SEEN at `+0x100`, the first settled tick (ANCHOR) at `+0x104`, and a log of (tick, CRC) per settled sample at `+0x108`. The settled record is re-sampled on the first task-context call at least 256 and then 1,024 ticks after the first settled sample. Each repeat zeroes the done word, overwrites the record and writes its done word last; the done word counts samples: `C1R2`, `C1R3`, `C1R4`. After `C1R4` the passenger samples nothing more. The first record is taken on core 1's first `+0x1618` call. The settled record is taken on the first task-context call (domain B handler context `0x400e4564` = 0) at least 2 ticks after core 1 first read image 4's saved window `0x40a6c7e0` as nonzero base with length 0, meaning after the last extent load has cleared R5-R7. Each record is sampled with IRQ masked, and RGNR is restored.
- Journal: `state::CORE1_REGIONS` (16 B, currently `0x5d4`) copies the settled record's `[+0x00,+0x10)`. `recovery/StartupJournal.hs` decodes it as `core1_regions` with `matches_body_prediction`.
- USB: compact PLAY windows 8 and 9 read the first and the settled record, `0x80` bytes each.

Expected settled CRCs on the body: `0xfa6c641c` (`C1R2`), `0x24db4419` (`C1R3`), `0x504daec1` (`C1R4`). That is the CRC of `C1R2`, RGNR 7 (image 4's last select, region 7), MPUIR word 0, regions 0-4 as in §2, and regions 5-7 all zero. The prediction is `core1PredictedWords` in StartupJournal.hs; the test literal was computed independently with zlib.

## 4. Emulated results

All runs are FujiMod emulation, and the register values in them are FujiMod's stored values. FujiMod treats MPU writes as no-ops for protection but returns what stock wrote; this is not a silicon reading.

- PLAY journal route (`run-s2t-play.sh`, the K7a chain restaged from S1T on this branch, passenger FFBOOT `23ae7ad1…`, build 3491154718). It passed, with generation 5 over 4. Both journal slots read `core1_regions` settled at tick 97, identity `0x8003`, CRC `0xfa6c641c`, `matches_body_prediction` true. The no-sample control (build 3432716193) also passed, and its journal field reads done 0, tick 0, identity 0 and CRC 0 in both slots.
- Stock pair (`scanout-pair` PLAY): the stock role is K7a's stock-role twin, and the owned role is the passenger image replaying it. Both roles reached play-complete and the owned role's run passed. The stage's changed spans are the record header, the hook word and the passenger run only. The page dump at the end of the run shows:
  - First record: tick 0, RGNR 4 (record 2's last select), regions 0-4 as §2, regions 5-7 zero, entry CPSR `0x200000d3`.
  - Settled record: tick 97, RGNR 7, regions 0-4 as §2, regions 5-7 zero, entry CPSR `0x20000153`, restored RGNR 7, CRC `0xfa6c641c`.
  - SEEN `0x58`: core 1 first read the saved window as settled at tick 87.
- Repeat build (FFBOOT `e827fa5a…`, build 1080360369):
  - The PLAY journal route passed. Both slots (ticks 926 and 918) hold settled sample 2: done `C1R3`, tick 357, identity `0x8003`, CRC `0x24db4419`, equal to its prediction. The `recovery.json` in that run reads `settled: false` because it was decoded by the reader built before the `C1R3`/`C1R4` change; the words are as stated.
  - The watched `scanout-pair` PLAY run passed. Its page shows settled sample 1 only (`C1R2`, tick 97, CRC `0xfa6c641c`, log row 0 = (97, `0xfa6c641c`)): that route makes no task-context core-1 call at or after tick 353.
  - Sample 3 (due at tick 1121 or later) is reached in neither route; both end before it. Showing it needs a route that runs past tick 1121.
  - CPSR by run (`check-cpsr.sh` over `XM1_SCANOUT_WATCH_STORE=0x48ffc,0x491f8`, the passenger entry before its `mrs` and its `bx lr` after `msr cpsr_fc`): 2102 core-1 passes, 0 core-0 hits, every entry paired with its exit, 0 CPSR mismatches. The two sampling passes (6,348 and 6,383 core instructions) entered and left with `0x200000d3` and `0x20000153`. The entry is reached only through the hook's `bne` at `0x411d0`, which changes no CPSR bit.
- Slim build (FFBOOT `8ac40205…`, build 4122464654). A call before the page's DUE tick (`+0x120`) only reads the tick cell and DUE, compares and returns. Calls that run the checks set DUE: 16 ticks ahead when nothing was sampled, the next repeat's tick after a settled sample, and 2^30 ticks ahead after the last. Region registers are read with IRQ masked; the CRC runs with IRQ at its entry state.

  | Path | Instructions per call, entry `mrs` to exit `bx` | PLAY scanout run, whole run |
  | --- | --- | --- |
  | not due | 12 (the hook's `bne` adds 1; K6 runs `movne`, `bxne`) | 1,995 calls, 23,940 |
  | checks, nothing sampled | 36-52 | 5 calls, 205 |
  | sampling | 6,371 (first record), 6,406 (settled sample 1) | 2 calls, 12,777 |
  | done | 12 | 100 calls, 1,200 |

  - From the vector to board tick 20,830,000 (KD1's window): 1,013 calls, 18,515 instructions, against 32,453 for the earlier passenger in KD1's run.
  - Core 1's `kernel_irq_vector_body` 0xd0258 entries from lr `0xd0294` in the same window, same schedule: passenger 290, K7a 206, the no-sample control 165. All of the passenger's excess is one burst of 208 at board ticks 19,581,247-19,581,662, about 2,500 ticks after the first-record sample at the first core-1 call (19,578,738). The other bursts in all three runs are 41 entries each. Moving the CRC out of the IRQ-masked span did not change the burst. Its mechanism is not traced.
  - The journal PLAY route passed: settled sample 2 (`C1R3`) at tick 387 with CRC `0x24db4419`, matching its prediction. The no-sample control passed with the field 0.
  - CPSR by run: 2,102 core-1 passes, 0 core-0 hits, every entry paired with its exit, 0 mismatches, both sampling passes included. The depth walk still gives `+0x1618` 0 bytes. The watched role run closed `result-too-large` because the store hits exceed the 16 MiB result cap; the emulation completed and the hits are in `inputs/c1rs2-watch-owned`.
- Native own-first oracle on the passenger's loader A: the 178 core-0 `+0x1618` rows match stock. The 318 core-1 rows stop as `unknown_call`, because the oracle admits only the K6 extents in `regions.json`, not the passenger run. The flag claim therefore rests on the code shape and the walker, not on that oracle.
- Depth (`OwnFirstStack.hs` on K7a's twin, K7a and the passenger image): `+0x1618` walks at 0 bytes with the passenger, the same as K7a. Every other own-first and lock entry is unchanged, and the IRQ preemption peak stays at 88 bytes. The passenger adds 0 bytes on core 1, so the deepest core-1 caller of `+0x1618` keeps its depth. An earlier build that reloaded CPSR from memory was refused by the walker with `ModeChange` at the passenger's `msr`, which shows the walk enters the passenger.
- The file service with the new field ends at `0xae9f80`, below the display unit's `0xaea000`. Fitting it needed `encode_state`'s duplicate `put` closure removed. The witness byte is now taken from the word the loop samples, with the same value.

## 5. Open

- Silicon: core 1's registers have never been read. The settled CRC on a card is the test.
- The passenger is new mechanism bytes and needs independent review before its first live run.
- Whether core 1 executes the boot ROM reset is not settled. It does not change the values, because record 2 rewrites regions 0-4.
- If the settled record's 2-tick margin elapses before core 1's worker has run the restore completion, the record would show R5-R7 as last programmed. The CRC would then differ from the prediction, and the first record and the USB windows give the words.
