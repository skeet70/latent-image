# SD-boot RAM image builder and emulator stage 3a

Host and emulator work, 2026-12-04/05, branch `agent/SdBootBuilder`. No camera, card or USB device was used. Labels: **byte-read**, **emulated** (FujiMod run, run id given), **[INFERENCE]**. Run ids are under `private-data/scratch/SdBootBuilder/runs/`.

This implements stages 1, 2 and 3a of the SD-boot feasibility study (`private-data/scratch/SdBootOwned/feasibility.md`), route (a0): FujiMod's reviewed record patches applied to the stock first boot record, with an admitted DAT's loaders, decoded images 4 and 5 and fixed bank record dropped in unchanged. Body B entered SD boot with FujiMod's card (E-BODY-B-FUJIMOD-SD-ENTRY-150). The independent review of `b2ffe2693` is `private-data/scratch/SdBootBuilder/review-b2ffe2693.md`; its findings F1-F4 are applied at `ed01a077d`.

## 1. The builder

`//recovery:build-sd-ram-image` (`recovery/SdRamImage.hs`, CLI `recovery/BuildSdRamImage.hs`; media, table and strict-decode access shared with `//recovery:build-image` through `recovery/FirmwareComponents.hs`):

```sh
devenv shell -- host-build build //recovery:build-sd-ram-image //lz:fflzd
bazel-bin/recovery/build-sd-ram-image bazel-bin/lz/fflzd build OFFICIAL_DAT [--candidate DAT] PRIVATE_DATA_SUBDIRECTORY
bazel-bin/recovery/build-sd-ram-image bazel-bin/lz/fflzd compare-fujimod OFFICIAL_DAT FUJIMOD_FFBOOT FUJIMOD_FFSYS PRIVATE_DATA_SUBDIRECTORY
bazel-bin/recovery/build-sd-ram-image bazel-bin/lz/fflzd compare-ram FFBOOT RAM_DUMP FUNCTION_RANGES_TSV OUTPUT_JSON
```

`build` writes `ffboot.bin` (RAM `[0,0x171be40)`, the end of image-5 BSS), `ffsys.bin` and `manifest.json` (input digests, changed components, every patch word with its before/after value, every placed region with address, length, source and SHA-256, and the bank record header). The official DAT is pinned (`43d67afa…1490`).

Composition, RAM order:

| RAM | Bytes | Source |
| --- | --- | --- |
| `[0,0x40000)` | first boot record, flash `[0x40000,0x80000)`, region digest pinned `c1c0255e…`, with the patches below | official DAT |
| `[0x40000,0x60000)`, `[0xd0000,0xf0000)` | loaders A and B, whole 128 KiB flash windows as the record's `0x231c` copy loads them | input |
| `[0x130000,…)`, `[0x3bc000,…)` | resources 2 and 3, declared sizes | input (= official) |
| `[0x61c000,0x61c400)` | section table with `0x61c008` = 1, validated by the shared table binder | input (= official) |
| `0x61c400`, `0xbf1a00` | images 4 and 5, strict `fflzd` decodes; image 4 with the one word below | input |
| `[0x1100000,0x1460000)` | plain image | input |
| `imageBase` of `replacement/fixed_image/layout.json` (`0x00aca400` since `21c0fb398`; `0xa9b880` when SD2 ran) | fixed bank record, header and body, when the input carries one | input |
| elsewhere | zero, including both BSS ranges and the bank BSS | |

Production mechanism bytes (byte-read against the review's `ffboot-vs-stock-cmp.txt`): FujiMod's reviewed set minus its marker stub and reset literal.

| Address | Before | After | Purpose |
| --- | --- | --- | --- |
| `0x1d4c` | `0xeb000172` `bl 0x231c` | `0xe320f000` nop | skip loader A copy |
| `0x1d58` | `0xeb00016f` `bl 0x231c` | `0xe320f000` nop | skip loader B copy |
| `0x1d5c` | `0xeb00013b` `bl 0x2250` | `0xe3a00000` `mov r0,#0` | skip image-4 decode and BSS fill |
| `0x1f5c` | `0xebffff98` `bl 0x1dc4` | `0xe320f000` nop | skip section-table read |
| `0x1cb8` | `0xffff000f` | `0xffff000b` | green lamp: port 15 output-data row word, stored to `0xfff893c0` by the record's GPIO init `0x25d4`; pin 2 (green, active low) is lit from record start |
| `0x61c008` | 0 | 1 | preloaded flag |
| `0x6a97e8` | `0xebfffdcb` `bl 0x6a8f1c` | `0xe3a00000` `mov r0,#0` | skip the preloaded branch's image-5 NAND read (section 4.1) |

`0x1cb8` alone lights the green lamp that F3's DISP/BACK timing uses: the stub's port-15 writes are overwritten by the record's GPIO init microseconds later (review section 2). The reset literal stays `0x1800` and no stub is placed; the stub adds nothing visible. Its bytes are read from FujiMod's file (pinned `0d501a1b…`) only inside `compare-fujimod`; no FujiMod byte is in the repository or in a production image.

`ffsys.bin` is the official 1024-byte configuration with `+0x10` bit 0 set (`BootCard.powerHoldConfig`), so `0xfff88084` stays 1 through the ROM's read.

Refusals. The input is admitted only when it differs from the official DAT in nothing but the main checksum word and the media windows of: boot records `[0x40000,0x80000)`, loader A and B windows, image 4 and 5 windows and the plain-image window (from the official table) and the bank record window `[0x900000,0xa60000)` (`replacement/fixed_image/layout.json`). Header, restore lists and length must be equal. The candidate's own boot records are admitted but not used: (a0) runs the stock record. The plain image runs from the RAM image's placement: image 4's plain-image loader `0x6a9844` reads segment 6 from NAND only when the preloaded-flag getter `0x657184` returns 0, and with the flag set (`0x6a98b8`) only advances its load cursor through `0x73b924` (byte-read, `lz/id4.dis`). The composed bank's staging changes plain-image bytes (4 in logical block 47, the first at media `0x5f815c`, and 12 in block 48). A non-erased bank window must hold a fixed-image record passing the checks of `replacement/first_stage/fixed_image.rs` (magic, load at the layout's `imageBase`, length, BSS bounds up to `imageLimit`, CRC-32 over the body, erased tail), must lie inside image-4 BSS, and image 4 must carry every `reservationPublications` word (`Record.hs`), including the clamp at `0x69ce18`/`0x69ce1c` without which image 4's mode-1 BSS clear zeroes the bank. `//recovery:sd-ram-image-tests` checks those record bounds at the current layout. The build id is recorded, not checked: (a0) has no owned first stage to compare it with. Every patch checks its preimage.

### 1.1 Failure codes for the first boot record

```sh
bazel-bin/recovery/build-sd-ram-image bazel-bin/lz/fflzd add-failure-codes PARENT_FFBOOT bazel-bin/replacement/record_failure/record-failure.bin [--force 1..5] PRIVATE_DATA_SUBDIRECTORY
```

The option adds `//replacement/record_failure` to a staged `ffboot.bin`, at `0x6000`, and points the record's five failure branches at it. It refuses a parent whose `[0,0x40000)` is not the stock records with the SD patches above, and any routine whose SHA-256 is not the one pinned in `recovery/SdRamImage.hs`. `ffsys.bin` stays the parent's. `--force` also makes the record take one branch, for tests.

| Blinks | Address | Before | After | Fires when |
| ---: | --- | --- | --- | --- |
| 1 | `0x1f14` | `0xebffffb3` `bl 0x1de8` | `0xea001039` `b 0x6000` | the NAND set-up fails |
| 2 | `0x1f54` | `0xebffffa3` `bl 0x1de8` | `0xea00102a` `b 0x6004` | the bad-block scan fails |
| 3 | `0x1f8c` | `0xebffff95` `bl 0x1de8` | `0xea00101d` `b 0x6008` | the trailer read or its `0xaaaa` check fails |
| 4 | `0x1fd4` | `0xebffff83` `bl 0x1de8` | `0xea00100c` `b 0x600c` | never on SD: its status is 0 with the image-4 decode skipped at `0x1d5c` |
| 5 | `0x2028` | `0x0afffff8` `beq 0x2010` | `0x0a000ff8` `beq 0x6010` | core 1 has not finished its record 2 s after core 0 starts waiting |

- Stock's `0x1de8` drives all pads low, drops the power hold and leaves the core in a loop. The routine keeps the hold and blinks the green lamp: 0.25 s on, 0.25 s off, 1.75 s between groups.
- It reads clock-chip register `0x60` every 100 ms with record 2's own register sequence. Bit 0 set is the POWER switch's off level (byte-read, image 4's callback `0x6a00a8`; not observed on a body at this stage of the boot). After 2 s off it turns the lamp off and calls stock's `0x1de8`, which drives the pads low and then drops the hold. A read that times out or returns `0xff` counts as no reading.
- Core 1 uses the same serial link in record 2, so the routine leaves it alone until `0x40020004` clears. If core 1 never finishes, the POWER switch has no effect and the battery has to come out.
- An endless wait inside the stock NAND, serial or converter code still has no code: the lamp stays lit.

**Emulated on KD1's image** (`acfd51da…`, routine 1,700 B, `ef9e25f4…`; verdicts in `private-data/scratch/BootRecords/results/lamp-codes/`). It has not run on a body.

| Boot | Result |
| --- | --- |
| Forced codes 1 to 5, about 9.7 s each | every complete group has the right count; the hold stays set; the routine writes only the lamp pad, the serial link and its select pad |
| Code 5 | the routine starts blinking 2.0 s after the wait begins and never uses the serial link |
| Code 3 with the POWER switch off | lamp off, pads released and hold dropped at 2.1 s; the emulator's supply then cuts |
| Code 5 with the POWER switch off | still blinking when the run ends at 4.2 s; hold kept |
| With and without the codes, to the shooting menu | same transcript, ticks, frames and device-store census |
| With the codes, but `[0x6000,0x7000)` filled with undefined instructions | the same again, so these boots never enter the routine |
| Core 1 delayed by 300 ms before it clears `0x40020004` | core 0 takes the branch at `0x2028`, waits in the routine and returns; the boot reaches the shooting menu with the same frame |

In the other three menu boots core 1 was done before core 0 looked, so **the boot with undefined instructions does not cover the branch at `0x2028`**. Only the delayed boot does. It replaces one of core 1's log events with a 300 ms delay (`[0x11f2c,0x11f3c)`).

## 2. Self-check (byte-read, run `20261205T164710Z-sd-ram-image-self-check` at `ed01a077d`)

`compare-fujimod` on the official DAT with FujiMod's files from `private-data/firmware/fujimod-recovery-x-m1-1.50-9d934523/`:

| File | Builder | FujiMod |
| --- | --- | --- |
| comparison-mode `ffboot.bin` (production + stub + reset literal) | `0d501a1bba7869b30214df71974f698bcdff0e93940ba8362e10bc42ccfa3ab1` | equal |
| `ffsys.bin` | `c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e` | equal |

The production image differs from FujiMod's `ffboot.bin` only in the stub's nonzero bytes in `[0x103000,0x1031d8)` (zero in production) and the reset literal: `0x21` `18`/`30`, `0x22` `00`/`10` (production/FujiMod).

Tests: `//recovery:sd-ram-image-tests` (synthetic containers: an identical input changes nothing; loader, boot-record, image, plain-image and bank differences are admitted and named; differences in resource 2, the section table, the configuration, after the bank window, or the container header are refused at the first differing offset; a bank record at the layout's `imageBase` with BSS to `imageLimit` is read, and one at the superseded `0xa9b880`, one with BSS past the limit, a CRC mismatch or a byte after the record are refused; the RAM-dump comparison reports a rewritten function or bank byte and ignores data and BSS writes) and `//recovery:sd-ram-image-self-check` (manual, local, `--test_env=XM1_PRIVATE_DATA=…`: the comparison mode reproduces both FujiMod files, and production differs from FujiMod only at `0x21`-`0x22` outside the stub, with no stub byte).

## 3. Digests (run `20261205T164708Z-sd-ram-images` at `ed01a077d`, kept in `private-data/scratch/SdBootBuilder/inputs/`)

| Image | Input DAT | Changed components | `ffboot.bin` SHA-256 |
| --- | --- | --- | --- |
| stock-only | official `43d67afa…1490` | none | `ebf77d9e0117237ff5406a26373103d0c41072c7a53816099e069b9b53de31f7` |
| fixed probe | `94808688…95d5` | BootRecords, Image4, BankRecordWindow | `fc28b2c24da80c9a4af43fa44835a39bf38cb8d1cf3833f43f998f0b25ff2980` |
| Root candidate (emulator-only, not run) | `ee1c12ff…a9752` | BootRecords, LoaderA, LoaderB, Image4, Image5, BankRecordWindow | `bdf9b24363b01c27ff6eb11ae12f38e8b9a53fb5de334557f309e6fa17331cc5` |

All three share `ffsys.bin` `c393cd3c…c19e`. The stock-only image equals FujiMod's `0d501a1b…` with the stub zeroed and `0x20` = `0x1800`, the review's independent rebuild. The probe image is the stock-only image plus the probe's image-4 words (hook `0x69cdf8` → `b 0xa9b8a0`, clamp `0x69ce18`/`0x69ce1c`, heap ceiling `0x72b12c`/`0x72b130`) and its 136-byte record at `0xa9b880`, BSS `[0xa9b908,0xa9b910)`.

## 4. Emulator stage 3a

Mechanism (`emulation/fujimod-xm1/src/sd_ram_image.rs`, driver `--sd-ram-image`, launcher `//emulation:fujimod-flash-boot-check --sd-ram-image FFBOOT`, documented in `emulation/README.md`): the captured ROM boots mode 4 on the official DAT's NAND to its handoff `mov pc, r0` at `0x800022c0`; the driver writes the image at DRAM 0, stores 1 to `0xfff88084` through the clock model, and the ordinary first-start route continues to SHOOTING MENU. A bus watch classifies every write to the NAND command register `0xfff52008` by the command the controller model starts (program `0x882062/0x882004/0x802064/0x802362/0x802342`, erase `0x800006/0x800046/0x802046`), and the NAND medium fingerprint is compared before the swap and at the end. `--nand-command-watch` runs the same watch on the plain NAND boot as a control. At the end the driver writes RAM over the image extent to `ram-at-finish.bin`, and the run script `private-data/scratch/SdBootBuilder/sd-3a.sh` runs `compare-ram` on it and records the probe's bank BSS words. The script records the launcher's verdict in `result/check.json` and closes `passed` once the receipts exist.

Results (emulated, FujiMod pin `3d90035d`, run document `xm1-150.json`, captured ROM, all at `ed01a077d`):

| Run | Handoff | Route | `0x61c008` at end | Commands after swap (other, control) | Program commands | Code ranges at the menu |
| --- | --- | --- | --- | --- | --- | --- |
| `20261205T164805Z-sd-3a-stock` | 59,995 instr. | SHOOTING MENU (1,5,2) at 382,559,995 | 1 | 1,176, 60 | 64 × `0x802362`, PC `0x006ddd38` | intact, 41,910 ranges |
| `20261205T164812Z-sd-3a-probe` | 59,995 | SHOOTING MENU at 383,809,995 | 1 | 1,176, 60 | 64 × `0x802362`, PC `0x006ddd38` | intact, 41,910 ranges + bank record |
| `20261205T164727Z-sd-3a-control` (NAND boot, no swap) | none | SHOOTING MENU at 383,750,000 | 0 | 1,402, 224 | 64 × `0x802362`, PC `0x006ddd38` | not applicable |

No erase command and no dropped transaction in any run. The launcher reports all three as failed because its zero-program criterion is not met. The control's counts run from reset and include the ROM's mode-4 record load; the SD runs' run from the handoff.

What this shows:

- Both SD images boot from the swapped RAM through the stock record's skipped loads to the shooting menu with no model stop, and `0x61c008` reads 1 at the menu, so the study's [INFERENCE] that the flag stays 1 at runtime holds in emulation. That image 4 took its preloaded-flag branches is [INFERENCE]; the branch sites were not instrumented.
- The 64 page programs (one 128 KiB block) are not caused by the SD image: the NAND-boot control makes the same 64 programs from the same image-4 flash-driver site `0x006ddd38`, early in boot. They are the stock application's write on this route's erased-settings first start [INFERENCE: settings-area initialization; the programmed row was not recorded]. So "no NAND write" is not established on this route for any boot. A route over a NAND that already holds programmed settings (for example the `--installed-nand` committed images the updater route uses) is needed to test zero writes; body B's NAND holds programmed settings, so the erased-settings write is not the camera case [INFERENCE].
- The probe's bank entry ran: at the menu its call counter `0xa9b908` reads 6 and its integrity flag `0xa9b90c` reads 0 (`result/check.json`). This is indirect evidence, from the bank's own stores: by its disassembly only the bank writes `[0xa9b908,0xa9b910)`, incrementing the counter on each entry and storing 1 to the flag when its record word `0xa9b904` is not `0x13579bdf` (review section 1). E-FIXED-IMAGE-PLACEMENT-150 reports the same 6 calls for its NAND-boot staging of the same 104-byte body.

Harness tests: the in-crate classification tests and `emulation/fujimod-xm1/tests/sd_ram_image.rs` (a synthetic ROM selects DRAM at 0; the swap at that handoff runs the image with the power hold set and an unchanged medium, and the RAM dump equals the image plus the one word the image wrote; an image that issues a NAND program command is counted and fails the receipt). All four pass in run `20261205T172356Z-swap-tests` at `3a45ae5e0`.

### 4.1 Preloaded bytes at the shooting menu

`compare-ram` compares the dump with `ffboot.bin` over every function-range row of the x70view decomp index at `55436fc85c` (41,910 rows, 8,672,100 bytes: loaders A and B, images 4 and 5, the plain-image overlays) and over the bank record when the image carries one. In both final-image runs no byte of any range differs (`code_intact: true`), so nothing reloaded code from NAND over the preloaded image; the 2,701,782 (stock) and 2,701,399 (probe) differing bytes lie outside those ranges.

Where those bytes are, from the dumps of runs `20261205T064255Z-sd-3a-ramcheck-stock` and `20261205T064420Z-sd-3a-ramcheck-probe` (the images before `0x1cb8` and `0x6a97e8` were taken, closed failed on the launcher verdict; differing runs merged across gaps of 16 bytes or less):

| Region | Differing runs, bytes (stock) | Where |
| --- | --- | --- |
| record `[0,0x40000)` | 7, 4,019 | exception target words `0x24-0x3f` (the seven rewrites of `reports/bootrom-window.md` section 2), handoff and record data `0x42e4-0x5280`, `0x14c60-0x14ca0`, `0x20000` |
| loader A | 122, 18,508 | from `0x4dad4`: the last three data words of the 0xdae0-byte image, then its BSS/stack above `0x4dae0` |
| loader B | 95, 16,887 | all at or above `0xddaa0`, the image's end |
| section table | 4, 5 | `0x61c188-0x61c1f1`, the plain-image extent publication fields |
| image 4 | 55, 519 | `0x820f24-0x89ebed`, data |
| image 5 | 6, 57 | `0xd0cd9c`, `0xd3d53c`, `0xdca960` on data words between functions, and `0x1065a04-0x1065bb8`, `0x10e3850` in data |
| plain image | 1, 2 | `0x11098e0` |
| bank (probe) | 1 byte | `0xa9b908`, the bank's call counter; header and body unchanged |
| BSS and gaps | rest | image-4 BSS 786,805, image-5 BSS 24,096, `[0x60024,0x61c000)` 1,850,813 |

The writers of the data ranges were not instrumented, which a write watch over the listed ranges would add.

`0x6a97e8` (byte-read, `lz/id4.dis`): image 4's image-5 loader calls the preloaded-flag getter at `0x6a9750`. With the flag 0 it reads the compressed image-5 blocks into staging `0x43e40000` with the decode drain callback `0x6ae500` (`0x6a9798`). With the flag 1 a different branch (`0x6a97cc`) calls the same reader `0x6a8f1c` with the same blocks and staging destination and no callback (`r3 = 0`), and its status gates image-5 entry: it is the return value of `0x6a96c0`, and a nonzero status means `0x73c56c` never posts `0x4b04`, so image 5 is not entered (review section 2). That branch has never run on silicon. `0x6a97e8` = `mov r0,#0` removes the read, its ~2.9 MB of NAND traffic and the dependency, as in F3's silicon-tested image. The probe's and the candidate's image 4 carry the same `0xebfffdcb` there, so the patch applies to them unchanged.

### 4.2 Which image puts the most owned code on silicon without Root

Staged fixed-image DATs under the current rules (`private-data/scratch/*/inputs`, `*.DAT.json`):

| DAT | Owned bytes an (a0) image runs | Gate |
| --- | --- | --- |
| fixed probe `94808688…` | 136-byte bank at `0xa9b880` (test entry `xm1_fixed_test_entry`), 5 image-4 publication words (the hook `0x69cdf8`, the `0x69ce18`/`0x69ce1c` clamp and the `0x72b12c`/`0x72b130` heap ceiling); stock loaders | `emulator_only: false`, no lens contract; #180 not engaged (no Root task) [INFERENCE] |
| Root candidate `ee1c12ff…` and its controls (`stock.DAT`, `fs-stock.DAT`, `final-control-*`) | pooled-kernel loaders A and B, 4,519 image-4 words, 581 image-5 words, 1.34 MB Root bank | `emulator_only: true`, lens safety contract, #180 |

The older non-Root banks (`DisplayRender`, `FileServiceRead`, `DisplayScanout` inputs, `emulator_only: false`) predate the fixed-image record: the builder refuses them (a section-table change at `0x1400d4`, or a bank window that is neither erased nor a fixed-image record). No staged DAT carries the pooled-kernel loaders without the Root bank: every DAT with loader entry words (38) is a Root staging, and those words bind the loaders to bank entries [INFERENCE from `loader_entry_words`; not traced]. So the fixed probe is the most owned code that can go on silicon without Root lens activity. A pooled-loader image with a non-Root bank needs a new staging: the pooled loaders linked against a bank that provides their 38 entries without Root's lens path, with the lens-contract marker absent from the linked bank. That is new mechanism, not a re-staging of existing artifacts.

### 4.3 MPU coverage of the probe's bank

The bank's code at `0xa9b8a0` executes from image 4's hook. Its execute permission comes from boot-record region 0 (`[0,0x40000000)`, XN clear, E-XM1-MPU-BOOT-RECORD-150) unless a higher-numbered region overrides it there.

From the bytes (`lz/id4.dis`): image 4 programs regions 5-7 only through `0x61c700` (RGNR, DRACR = 3, DRBAR, DRSR) and clears them through `0x61c724`. DRACR 3 is AP `000` with XN clear: no access at all, so a guard blocks instruction fetch as well as loads and stores wherever it is enabled. What protects the bank is that no guard covers it. The worker `0x73ba50` enables only the subregions that lie wholly inside the requested `[start, start+length)`, so a guard never extends past its request. The requests come from `0x73badc` at four sites:
- `0x73bcdc`: the plain-image window from the table descriptor at `0x61c1a4` (`0x1100000`, `0x360000`, E-SEGTABLE-RUNTIME-150);
- `0x73bdd8`: a sub-range of the same window, from the lowest extent row above a cursor to the window's end, which is saved at `0x40a6c7e0`;
- `0x73bc14` and `0x73bc34`: callbacks registered through `0x6b0aa8`/`0x6b0e1c`, which re-apply the saved window or the saved sub-range.

Every guard therefore lies inside `[0x1100000,0x1460000)` and none covers `0xa9b880`-`0xa9b910` [static-inference over byte-read; the extent rows and cursor values are runtime table data]. Writes by code outside these setters are not excluded (E-XM1-MPU-BOOT-RECORD-150's limit).

On body B, E-BODY-B-CPU-IDENTITY-150 read MPUIR (8 regions) and SCTLR (MPU on), not the region registers. TS1's code executed at `0x00a858a8` in image-4 BSS on body B (its `ts1-decode.json` placement), 88 KiB below the bank. That shows no region forbade execution at that address, and says nothing about region 5-7 placement at `0xa9b8a0`. The point stays open as a silicon measurement. A prefetch abort there enters the record's stub hang or, after the vector rewrite, loader A's crash path `0x40cac`, whose registered hook is not traced; battery removal ends it.

## 5. Read plans for the camera session

Plans, mode 0600, rehearsed in run `20261205T164828Z-read-plan-rehearse` (`rehearse read-ram`, no write sent):

| Plan | SHA-256 | Windows |
| --- | --- | --- |
| `private-data/read-plans/body-b-sd-boot-stock-flag.json` | `ef5eded4…15d4` | `0x0061c008` 4 B (1 request) |
| `private-data/read-plans/body-b-sd-boot-probe.json` | `230d56f1…c815` | `0x0061c008` 4 B, `0x00a9b880` 136 B, `0x00a9b908` 8 B (3 requests) |

Decode:
- `0x61c008` = 1: the running image is the SD RAM image; 0: a NAND boot (`0x1f5c` unpatched rewrites the table from NAND).
- `0xa9b880`: equal to the image's 136 record bytes means the record is intact.
- `0xa9b908` ≥ 1: the bank entry ran on silicon; `0xa9b90c` = 0: its integrity check passed.

The successful Body B SD1 run held Fn and the sub-command dial push before switching ON and released them afterward. The [ROM entry mapping](sd-boot-forcing-sheet.md) binds those active-low inputs to mode selection. A no-key startup test excludes input after the ROM gesture, not the gesture itself. Record both controls and ON separately. The normal shooting screen alone does not identify the boot medium.

Attach USB only after the shooting screen, without using DISP/BACK. The update screen's USB behaviour is unobserved. With `0x1cb8` the green lamp is a stage indicator and the read confirms the image identity.

## 6. Limits and risks

- Stage 3a does not run ROM mode 1. Its controller and SRAM state at handoff come from mode 4. The stock record re-initializes storage at `0x2034`. The separate stage 3b experiment below runs the actual ROM card path.
- The probe's mode-1 code paths are exercised only to the shooting menu on the first-start route. No capture, playback, settings retention, power-off or USB route was driven.
- Regions 5-7 at `0xa9b8a0` on silicon are unmeasured (section 4.3).
- The lens safety contract applies unchanged to Root-based images, and this work does not evaluate them against #180's landed fix; the Root candidate image was built, not run.
- `//recovery:prepare-sd-boot-card` builds the card: an MBR (disk identifier `0x1234abcd`, one type-`0x0c` partition from sector 2048 to the card's end) and the FAT32 layout `mkfs.fat 4.2 -F 32 -S 512 -h 2048 --invariant` makes there (for the 15,126,528-sector reader card: 8-sector clusters, 32 reserved sectors, 14,744-sector FATs, 255 heads, 63 sectors per track), with `ffsys.bin` and `ffboot.bin` contiguous from cluster 3. `//recovery:sd-boot-card-tests` pins that layout and the empty filesystem's digest to mkfs.fat's; `fsck.fat -n` and mtools read a card image of the composed bank back clean. The SD1/SD2 card was formatted by `mkfs.fat` on the device and its boot sector was not read back, so its volume ID and the geometry fields mkfs.fat took from the reader [INFERENCE: 255/63] may differ from this card's. The ROM-model check of the card (`BootCard.mountRom`, generalized to a 23 MiB file) remains.
- Silicon timing, card compatibility and cache behaviour are not modelled.

## 7. Stage 3b: native ROM ingestion to the vector

E-XM1-NATIVE-ROM-SD-INGESTION-150 qualifies two exact synthetic FAT32 regular files on FujiMod `3d90035d7d8d651e126f89f94f30765506e6f53f`: stock SD1 (`ebf77d9e…31f7` FFBOOT) and frozen SDInstall (`71b8aee8…54be`). With the same captured ROM, programmed NAND, and modeled GPIO port-0 bits 11:10 clear, the guest selects mode 1 at `0x158`, reads the table through the low alias at `0x22e0`, mounts FAT32, and loads the same 1,024-byte FFSYS into SRAM. The guest stores 1 to the hold word first at `0xec` and again when applying FFSYS at `0x330`. No host hold, FFBOOT injection, checkpoint restore, or USB attachment participates.

Both runs complete 53,256 sector reads, 47,380 distinct LBAs: `[0,1)`, `[2048,2049)`, `[2080,2127)`, `[31568,31569)`, `[31576,31578)`, and `[31584,78912)`. Those are the MBR, FAT32 boot sector, first FAT sectors, root, FFSYS, and FFBOOT. The ROM reads neither the partition gap, the second FAT, unallocated filesystem sectors, nor the partition tail through vector entry. Independent FAT32 file and allocation reads bind those ranges to both regular files; this does not characterize physical cards or another filesystem layout.

All 47,328 FFBOOT sectors complete as SDMA writes and the ROM consumes the 24,231,488 logical bytes in 740 file reads. Both DRAM views match the corresponding file digest after the guest changes the low decode and takes the jump from `0x800022c0` to vector 0. The final 512-byte DMA write at bus address `0x4171be00` includes the separately verified 448-byte source-sector suffix at DRAM offsets `[0x171be40,0x171c000)`, beyond image-5 BSS. Those bytes are a write, not inferred spare memory or part of the file's digest. The capture stops before execution of the vector instruction at 19,408,157 board ticks in both runs.

The pre-correction control reaches the same FFSYS and guest hold then fails on the first FFBOOT DMA: LBA 31584 requested bus address `0x40000000`, but the SD host sent address zero. The pinned bus declares the high DRAM aperture writable while reset still maps its low aperture to read-only ROM. The correction retains the programmed bus address and leaves the bus permission check in force. Low ROM bytes match before the guest remap and high ROM bytes remain intact.

### 7.1 Native continuation through one ordinary idle read

The stock SD1 control passed before SDInstall was run. Each fresh emulator continued from the observed vector on the same board and medium. At 31,200,000 ticks after the vector (absolute tick 50,608,157), both had the byte-identical stock shooting-icons frame, no open menu, and USB disconnected. The bridge then enumerated once without a lost stage and sent the same reviewed 11-window vendor read once. The replies match the respective stock and installer-only carrier expectations, including the preloaded flag and installer completion word. The final observation was at tick 82,032,557; no software shutdown was driven.

From the vector through the read, each application issued 500 SD commands, including 238 sector requests that read 14,748 distinct sectors: `[0,1)`, `[2048,2050)`, `[2080,16824)`, and `[31568,31569)`. This includes the entire first FAT and the root's first sector. Neither phase reads the partition gap, second FAT, unallocated interior or partition tail. The application does not reread FFSYS or FFBOOT. No SD writes were accepted, the backing files retain their input digests, and the modeled NAND fingerprint stays unchanged from the vector through the read with no program or erase command. The 448-byte DMA suffix retains its digest with no classified access by either processor or the model bus in that interval.

The same 46,464 selected SPI and companion-select stores occur in both roles. All 1,346 FIFO stores match their observed local and retained-register values in order, with zero upper halves (29 SPI0, 1,317 SPI1). The backup requests and returns, two charger starts and stop, and lens-detect exit match; the modeled charger latch is low before attach, and no lens open or transfer was observed. The read runner keeps FIFO sites armed through the final USB transfer. Compared with the first endpoint-only pair, each role preserves the frame, ticks, readback, application receipt and all 48,904 selected device-store records apart from the observer's sampling-window bounds.

The strict packaged mode-4 archive comparison fails: both the recorded checkpoint-model identity and the serialized snapshot digest differ. The separate mode-4 endpoint control passes with one enumeration, the same descriptors and guest instruction boundaries, and the same modeled card state. The native pair's matching board ticks do not establish equal instruction counts. This qualifies only the exact synthetic media and configured emulator path, not silicon timing or cache behavior, physical card geometry, linked composed-bank readiness or either Body B C1 stop.

A separate exact Root-only pair (`E-XM1-ROOT-ONLY-PRELOADED-150`) preserves the stock boot records, kernel and later-loader actor. The native mode-1 guest loads the candidate and Task104 executes the emitted Root carrier. The observed stock Task60, image5 preloaded producer and plain producer remain on the route to the matching detached shooting frame. The model observes no SD or NAND mutation before or through one USB enumeration and Root-carrier readback. The J5 artifact cannot be substituted for this pair: the SD builder takes both boot records from official firmware, while J5's loader-B publications and critical calls depend on its owned record-2 targets. This does not qualify the Root-only image for Body B.

The emulator-only Root104 telemetry variant (`E-XM1-ROOT-ONLY-TRACE-NATIVE-150`) places the same Rust task behind a single image-4 entry branch, plus the four fixed-bank reservation words. It reuses the XMTR writer with a single Root104 producer and no SD writer. Native mode 1 reaches the same detached shooting frame. After one emulated enumeration, bridge memory readback yields 120 entries and 119 returns, including 97 resource calls, with no loss or wrapping. Every returned register word matches the pre-instruction sample at its exact retained continuation. Cleanup's last entry has no return, and the next independently sampled core-0 scheduler task is 95. A missing cleanup return alone does not establish termination.

The owned linked path bounds 376 bytes of stack before retained callee demand. The first writer's masked span is 5,772 core instructions and 241 model ticks; the restored control bits are observed at retained cleanup. SD and NAND remain unchanged through the run. The bridge read is not a vendor USB read and does not qualify Body B, the retained error paths or silicon interrupt timing.

The smaller Root104 registration probe (`E-XM1-ROOT-REGISTRATION-SD-150`) redirects only the stock caller at `0x69d298`, in addition to the four fixed-bank reservation words. It returns the retained status unchanged and records the immediate token and two samples of the existing core-0 tick. The unmodified stock and diagnostic images each record status 0 and token 30001. Both tick samples are zero on the diagnostic route. A separate FujiMod bridge run attributes all six record stores to core 0: Intent precedes retained entry, Returned follows the retained result and precedes the first modeled charger entry, and the header is not written by the application. The image reaches unchanged detached shooting and a single vendor pass. Eleven windows include the exact 32-byte bank header and 32-byte receipt; the two-window plan also passes offline transport rehearsal.

In isolated linked controls a create refusal carries status −41 and token −1. A start refusal carries status −5 with the same token 30001 as success. A stop at retained entry leaves Intent, with no return result or retry. The probe needs 24 bytes of owned stack before the retained call; the retained paths and physical device effects are outside that bound. No SD writer and no change to the approved phase-zero image.

The app callback successor (`E-XM1-ROOT-OWNED-REGISTRATION-SD-150`) replaces registration, unregistration and registry dispatch in the existing image-4 carriers, leaving both kernel loaders stock. From the SD ROM the owned registration submits the same cyclic ID, returns 0 and publishes token 30001. The readback binds the emitted registration and dispatcher bytes, and 173 observed slot-64 dispatches tail-transfer to the retained guard callback in the same IRQ frame. Detached shooting and media are unchanged. This route did not watch unregister; the linked app oracle covers it separately. The charger behavior and physical approval do not transfer from the retained-service probe.

The guarded app successor (`E-XM1-ROOT-GUARDED-REGISTRATION-SD-150`) uses the existing two-word charger refusal in the loaded image, not an installer or a callback. The rest of the owned app successor differs only in its bank build ID. Both charger requests return zero through the leaf; the independent CPU store census records only deasserting latch writes to the charger pin and no slot-3 program or enable attempt. Readback includes the unchanged leaf and the same successful registration. Neither the leaf nor the census establishes the electrical reset pad state. Reuse of the software result is conditional on unchanged charger paths, stock kernel and startup dependencies; a child changing those inputs needs renewed coverage. The [Body B charger gate](https://github.com/skeet70/latent-image/issues/190) remains separate.

The Root104-only replacement (`E-XM1-ROOT-ONLY-OWNED-REGISTRATION-SD-150`) links the same Rust registration into the fixed bank behind the already measured call at `0x69d298`. It leaves the stock registration, unregister and dispatcher extents unchanged, so the broader overlay's unobserved display callback removal path is not a new dependency. The owned call publishes an ordinary stock registry row and returns status 0 and token 30001. The model sees five subsequent stock registration entries and 173 paired deliveries through the unchanged dispatcher, with the original callback SP and LR. The guarded image reaches the same detached shooting frame and complete readback without modeled SD or NAND mutation. This is a candidate for independent review, not approval for the body.

The whole-Root successor (`E-XM1-WHOLE-ROOT-MILESTONES-NATIVE-SD-150`) runs the entire Rust Root104 task over stock kernel loaders and retains stock cyclic registration and dispatch. It has the stock 16-byte frame at retained calls. All 28 observed task submissions retain their tags, descriptor addresses, methods and effective auxiliary flags. Six inherited descriptor words differ without changing the stock classification. The guarded image reaches ordinary shooting and one vendor pass with unchanged modeled media.

The one 64-byte receipt records 97 returned resource calls, zero resource failures, both checked initializer results, registration status 0 and token 30001, cleanup request and callback entry at core-0 tick 3. The callback witness tail-transfers without allocating an IRQ frame. FujiMod independently observes 173 complete callback returns through stock dispatch and Task60's later plain producer. The receipt does not establish cleanup retirement or physical callback completion. The rehearsed live plan reads the header and both receipt aliases in one 160-byte pass; reset pad state, electrical exclusion and physical authorization remain separate.

The native SD application successor (`E-XM1-WHOLE-ROOT-TASK1-NATIVE-SD-150`) adds the full Rust Task1, its once-duty and its pump to the guarded whole-Root image. `stage-root-telemetry root-task1` admits their three image5 carriers with the composed startup adapters and packages them into the same SD route. The stock constructor, executable producers, queue services and renderer stay in place. The original whole-Root image restages byte for byte.

The configured cold pair matches 407 Task1 edges by semantic label. Both observe the normal queue1 wait over a stable million-instruction interval before MENU/OK. The press and release packet each reach the pump and return to the loop; both roles observe 18 new render acknowledgments and the same shooting-menu PNG. Both aliases agree with the staged carriers at attach and Finish and the watch sees no intervening writes. This qualifies one native SD route in the emulator, not production readiness or a new physical handoff.

`stage-root-telemetry root-startup` adds the owned image5 initialization, reverse hook walk and 13 constructors (`E-XM1-WHOLE-ROOT-APP-INIT-NATIVE-SD-150`). The paired Task1-only control sees the same ordered constructor submissions: consumed descriptor words, auxiliary flags, method targets, creation payloads and results. USB task 36's inherited auxiliary word differs without changing its classification. Task80's separate inherited argument remains zero in the create payload. The observer binds the linked hook entry and rejects both its absence and a changed Task80 argument.

The resulting cold image reaches the same shooting frame, settled queue wait and acknowledged menu. The software charger refusal and stock kernel, media loaders and renderer remain in place. This exposes the retained service boundaries of a larger owned startup on a native SD boot without replacing the reviewed whole-Root Body B handoff.

`stage-root-telemetry root-startup-receipt` extends the bank with two single-writer lanes (`E-XM1-OWNED-STARTUP-RECEIPT-NATIVE-SD-150`). Task59 records eleven successful initializer checks and the final raw marker. Task1 records AV submission, its first normal queue receive and pump handback, and a bounded issue/return sequence. The first receive returns command `0x0810`; the later no-key USB sample reads an outstanding receive at sequence 41. Both receipt aliases match in the 11-window vendor pass.

The instrumented cold MENU comparison still matches 13 constructor submissions, 407 Task1 edges, 18 render acknowledgments and the visible output. All 72 no-key and 84 MENU stores to the two lanes are attributed to owned code. Linked refusal and saturation controls cover the failed paths without substituting a successful return. The receipt shows the status of an owned caller's attempt; the scheduler's wait and the renderer's acknowledged output remain independently sampled.

A separate cold native run completed the exact reviewed 288-byte plan, with the build header and two aliases of each receipt in five requests. A same-size plan mutation is refused before boot.

The `root-startup-heap` variant adds the Rust general heap without changing the startup receipt or stock inputs (`E-XM1-OWNED-HEAP-NATIVE-SD-150`). Both roles use the same cold SD route. The heap arena ends at the telemetry bank, with a 32-byte guard cleared before the first allocation and undisturbed thereafter. All 1,318 allocations and 867 frees match by caller task, request size and live allocation identity. MENU open, exit and reentry preserve matching frames and render acknowledgments. The stock lock stays in place; this route does not exercise resize, calloc, trim, exhaustion or a core-1 heap caller.

`root-startup-resident` replaces the image5 and plain producers on the exact previously qualified native SD heap image (`E-XM1-OWNED-RESIDENT-PRODUCERS-NATIVE-SD-150`). The image5 producer admits only mode 1, asks the retained service to clear BSS, and returns through the same ready flag and callback without reloading image5. On the plain route, Task95 enters the first observed hook between progress offers six and seven of 27, and the last observed hook after Task60's return. The separate final offer is not another extent.

Both calls return zero to the retained Task60. Four frames and the MENU/BACK/MENU acknowledgments match the retained producers, with no modeled SD or NAND change. Linked controls independently exercise dirty BSS, exact fill boundaries and mode refusals. The natural run observes the ready flag and first consumers but does not hash whole extents at first use. Task60, storage, decoder, worker hooks and kernel remain stock.

The exact producer image completes the same five-window vendor plan from reset: a matching header and both aliased startup receipts, with Task1's first pump handback. Independent exact-delta review passes the normal cold mode-1 returning paths. The image5 frame matches stock and the plain frame adds 8 bytes at its retained calls; the reviewed paths use 712 and 600 bytes respectively of the 3,072-byte Task60 stack, including a low guard and the interrupted-task allowance. This assumes fixed dispatch and trace bindings, returning stock services, confined heap stores and sufficient separate IRQ stack. The candidate needs its own risk decision and go; neither the model nor the review establishes physical charger state.

`root-startup-task60` adds the typed Rust Task60 actor over the qualified resident publishers (`E-XM1-OWNED-RESIDENT-TASK60-NATIVE-SD-150`). The cold pair matches eight asynchronous requests and the `0,8,7,2,4,5,6,3` latch order. The command-7 synchronous call sees an already completed latch. The old actor entry is not observed in the owned role. Shooting and three MENU transitions match the retained actor, with unchanged modeled media.

A pending synchronous caller joins the existing command without holding the sender borrow. The linked controls admit unrelated posts before and after commitment, refuse duplicate waits and posts, and keep a refused signal separate from a committed result. The stock actor may latch a producer failure; the owned actor does not. The cold run does not exercise the pending barrier. Its Task60 stack samples do not establish interrupt margin or physical admission.

The exact no-key vendor replay reads 872 bytes in 13 requests. Both views of the command envelopes, publication IDs, latches and deadline-call count support eight positive publications; the unused slot remains zero. The same pass carries the original Root and application receipts and the matching image header. A same-size plan change is refused before the bridge starts. Mixed aliases, stale IDs, an extra deadline call, a missing latch and malformed envelopes are refused. Positive publication does not prove the waiter was signaled.

Independent exact-delta review fits the configured cold returning path: Root104 constructor 992 of 1,024 bytes, Task59 async and barrier 872 and 896 of 3,072, Task60 receiver 1,424 of 3,072, and Task100 release 536 of 3,072. These include a 16-byte low guard and the matched loaders' 88-byte interrupted-task peak. The stock expiry path added by a pending timed wait stays within the inherited periodic handler demand below the same tick dispatch under the admitted nesting and binding premises. The selected read, stack and frame evidence support a separate Body B go request. They do not measure the IRQ stack, NAND quiescence, or charger state.

The next resident link moves Task60's resource sections 2 and 3, optional font and selected region, overlay, and auxiliary profile policy to Rust (`E-XM1-OWNED-RESIDENT-TASK60-SELECTION-150`). The matched cold pair reaches the same five retained reads with equal logical blocks, counts, destinations, null progress callbacks and reader selectors. The stock policy helpers are not entered by the owned task; other tasks still use them. The linked held-descriptor control observes one lookup, no read, busy set and all nine success latches clear. The enabled-font and failure paths use synthetic retained reads. The pending Body B image is unchanged.

### 7.2 Frozen C1 native startup and limited read

E-XM1-C1-NATIVE-STARTUP-150 observes the unchanged C1 image (`4c327e30…bd0b` FFBOOT) on the same host regular-file card, programmed NAND, and no-lens fixture as the prior substituted no-lens control, with a rebuilt SDK. GPIO port 0 bits 11:10 change from `11` to `00` for native SD boot; lens-detect bit 4 stays high. The separate substitution calibration stops at the pre-instruction vector at tick 2,499. The native run uses the previous programmed attach bound less that tick: 31,197,501 ticks after vector entry. The older 22-window endpoint rehearsal used asserted detect and no completed planes; it is not the no-lens display control.

Native ROM reaches vector 0 at tick 19,408,157 with both DRAM views matching frozen FFBOOT. Core 0 enters the linked cold initialization, writes fresh `XMTR` from zero at tick 19,577,530, enters the linked task-43 body at tick 23,056,307 with the magic readable, then reaches the Root-cycle callback at tick 28,796,428. The active-low green-latch assert and release store sites run at ticks 19,408,330 and 23,083,863; a separate GPIO observation brackets the corresponding latch changes. Neither measurement is optical. The first modeled ISP output completion is bracketed by ticks 29,968,157 and 30,088,157; the first available scanout plane is bracketed by 30,208,157 and 30,328,157.

At tick 50,605,658 the USB-detached frame matches C1's independently frozen no-lens shooting-icons frame, byte for byte, with no menu open. One enumeration and one reviewed 22-window vendor read follow, with no key or retry. The read confirms preload flag 1, the expected fixed bank header, startup modes `3, 1, 0, 0` with no update mode, and a local lens-communication state with an empty transfer queue. The final observation is at tick 82,082,858. The ROM reads the same 53,256 sectors as in §7. The C1 application reads 14,764 distinct sectors, including 16 sectors at `[78912,78928)` absent from the stock SD1 control. These are allocated DCIM directory metadata, not JPEG data or free space. The card source remains identical; no SD write or application NAND program or erase is observed, and the 448-byte ROM DMA suffix is unchanged with no classified access through read end.

The 22 windows contain the header, core status, panic/exception and stack samples, terminal records, refusal area and selected startup state. They omit both cores' keep-first and wrapping ring payloads, counter tables, dispatch census and dispatch-table words. The decoder returns zero ordinary events and checks zero table words, while core 0's status records 15,228 overwritten wrapping records. Its seven separate refusal-area records are three backup `RetainedEnter` rows (site `0x0395`), without paired refusal rows in this area, and two charger `RetainedEnter`/`PersistRefused` pairs (site `0x0396`). The charger site reaches its four-record budget. The independent emulator trace sees three backup guard entries, two charger guard entries, and 1,346 FIFO guard entries, not 1,346 corrections. This read establishes neither every guard invocation nor a whole-image or normal interface-history capture for #117.

This result narrows the emulator gap on #186. No silicon fetch, lamp behavior, cause for either Body B stop, further detect state, or physical session is established.

## 8. Review status

The review of `b2ffe2693` found the builder correct and recommended the first card be F3's image minus the stub and reset literal. That is the stock-only image `ebf77d9e…31f7` with `ffsys.bin` `c393cd3c…c19e`. A narrow re-review of the `ed01a077d` diff (the two production words, the self-check expectation) follows.

## 9. On body B

Body B booted both images from the reader card through the ROM's SD route on 2026-12-06 and reached the shooting screen, without the update screen and with DISP/BACK untouched (E-BODY-B-SD-BOOT-RAM-IMAGE-150). SD1 (stock-only, `ebf77d9e…31f7`) read `0x61c008` = 1. SD2 (probe, `fc28b2c2…2980`) read `0x61c008` = 1, its bank record at `0xa9b880` intact, the call counter at `0xa9b908` = 2 at the idle shooting screen and the integrity word at `0xa9b90c` = 0: the bank's code ran on silicon. Execution at `0xa9b8a0` shows no MPU region forbade instruction fetch there while it ran; the region registers were not read, so section 4.3's placement of regions 5-7 is still from the bytes. The card read back unchanged and the G1 read's config window 0 was byte-identical before and after. One boot per card; lamp and screen times were not read from the webcam clips.

### 9.1 Stock-first phase-zero getter on body B

On 2026-12-18, body B cold-booted the reviewed stock-first SD image (`ffboot.bin` `060ab91c…d7190`, `ffsys.bin` `c393cd3c…c19e`) to the ordinary shooting screen with DISP/BACK untouched (E-BODY-B-PRELOADED-QUERY-SD-150). The 8 GB expendable card's 40,402,944-byte written prefix matched `eb348ca2…56fe` after physical reinsertion; both boot files verified and the last 1 MiB was zero. The unused middle and the card's post-boot contents were not read.

One USB `read-ram` pass returned two 32-byte windows with no transport write. The bank header at `0x40aca400` matched the staged FFBOOT bytes, and the record at `0x40aca460` decoded as `returned`, raw stock getter flag `1`, `clock=unclocked`. Both window digests match the same transport journal. The wrapper's stock-getter return reached its owned record on this body; the result does not measure the flash charger or establish every boot path. The owner reported a normal screen and USB attachment 15 seconds after switch-on and removed dummy power at about 58 seconds. Host-monotonic attachment and read times place the single read at about 49–50 seconds after switch-on.

A separate ordinary cardless stock boot before the candidate yielded a 20-window plus config baseline. After removing power and Card A, another ordinary cardless boot yielded a separate 20-window read; the pinned checker matched the post-read to the accepted pre-read and stock manifest. This checks only those stock windows, not every modified candidate site or persistent storage. The final USB and dummy power were disconnected. The exact owner-approved USB-only attempt is consumed; this result does not admit the separate SD-writing image or C1.

### 9.2 One Root104 retained registration on body B

On 2026-12-18, a separate reviewed stock-first SD image (`ffboot.bin` `816a737d…3693`, `ffsys.bin` `c393cd3c…c19e`) cold-booted body B to a normal shooting screen (E-BODY-B-ROOT-REGISTRATION-SD-150). After physical reinsertion, the expendable Card A's written 40,402,944-byte prefix matched `0a87043b…4e2d`, both boot files verified and its last 1 MiB was zero. No post-boot card read or SD log was used.

The single USB pass made two 32-byte RAM reads without a write. The high-alias bank header at `0x40aca400` matched the staged FFBOOT bytes; the record at `0x40aca480` passed the same-pass journal identity and digest checks. Its decoded Root104 registration call at `0x69d298` returned signed raw status `0` and cyclic token `30001`, within the paired stock token range `30001..39999`. This establishes one successful retained callback registration by the owned probe, not callback delivery or ownership of the registration service. The two sampled core-0 kernel ticks were both `8` and do not measure elapsed time.

The owner reported normal screen and USB attachment 18 seconds after ON; the host attached/read monotonic delta places the read at about 36–37 seconds after ON. Power and USB were disconnected after the read. A separate cardless stock read before the candidate and another after power removal and Card A removal each made 20 requests without transport writes; the pinned checker matched the post-read to the accepted pre-receipt, selected stock manifest and config window 0. These windows do not establish full-memory or persistent-state identity. No charger state was measured; the exact one-run risk exception in #190 is consumed, and neither C1 nor a changed image is admitted.

### 9.3 Whole owned Root104 task on body B

The reviewed whole-Root stock-loader image (`ffboot.bin` `cd48708b…51a0a`, `ffsys.bin` `c393cd3c…c19e`) reached the ordinary shooting screen on body B on 2026-12-18 (E-BODY-B-WHOLE-ROOT-MILESTONES-SD-150). The physical reinsertion readback matched the expendable Card A's 40,402,944-byte written prefix `7fd4b7de…73e5d`, both boot files and a zero final 1 MiB. The unused card middle and post-boot contents were not read.

One USB pass returned a 32-byte bank header at `0x40aca400` and the same 64-byte progress record through `0x40aca760` and `0x00aca760`, with no transport write. The header matched the staged FFBOOT, the aliases matched byte-for-byte, and all three windows matched their pass-0 journal digests. The frozen decoder reported 97 resource returns with zero failures, initializer statuses `0/0`, retained registration status `0` with cyclic token `30001`, phase `cleanup-requested`, and callback-entry tick `11`. The owned Root104 task reached the periodic callback entry on silicon. There is no callback-return or cleanup-completion witness: `cleanup_status` was null. Core-0 kernel ticks `2`, `8` and `11` are samples, not elapsed seconds.

The owner reported normal screen and USB attachment 18 seconds after ON; host attachment/read monotonic times place the read at about 27–28 seconds. The owner disconnected dummy power and USB, removed Card A unpowered, then made an ordinary cardless stock restart. Separate pre- and post-candidate stock reads each returned 20 RAM windows without a write, and the pinned checker matched the post-read to the accepted pre-receipt and stock manifest, including config window 0. The final USB and dummy power were disconnected. This compares only selected RAM and config, not all state. The stock kernels and retained cyclic services remain; neither physical charger state nor callback return was measured. The #190 one-run risk decision is consumed, with no changed image or C1 admitted.

### 9.4 Application startup and first Task1 receive on body B

On 2026-12-18, body B booted the reviewed application-startup SD image (`ffboot.bin` `5b5a03cf…7e58`, `ffsys.bin` `c393cd3c…c19e`) with Fn and the sub-command dial push held at ON, then no subsequent keys (E-BODY-B-APPLICATION-STARTUP-TASK1-SD-150). Card A's 40,402,944-byte prefix matched `b9bf8e29…e1b0` at independent reinsertion and again before this boot; both boot files verified and the final 1 MiB was zero. The card was not rewritten between attempts. An earlier boot without the ROM gesture returned five zero RAM windows: it cannot be attributed to the SD image or classified as an owned-code failure. Its separate cardless stock-restoration check passed.

The corrected single 288-byte USB pass read an FFBOOT-matching 32-byte bank header, two 64-byte Root aliases and two 64-byte application aliases. Each pair matched byte-for-byte, the config matched the accepted cardless baseline, and all five RAM digests matched their ordered pass-0 journal rows. The frozen decoder reported Root104's 97 resource returns with zero failures, initializer statuses `0/0`, retained registration status `0` with cyclic token `30001`, cleanup requested and callback entry tick `11`. The application initializer reported stage `16`, eleven successful checks and zero raw task-43, command-7 and AV submission statuses. Task1's first normal receive returned raw status `0` and pump handback `0`; at the sample, its current normal receive was in flight. This establishes the owned application-startup path and first Task1 receive/pump on silicon, not the next receive's return, cleanup completion or Root callback return. Core-0 ticks are samples, not elapsed time.

The owner cut dummy power and USB after the read, removed Card A unpowered, and made an ordinary cardless stock restart. The pinned checker matched selected 20 RAM windows and config 0 to the accepted pre-run cardless receipt; final USB and dummy power were disconnected. This checks neither full RAM nor persistence. Stock kernels and retained cyclic services remain, physical charger state was not measured, and no C1 or broader execution claim follows. Both image-specific named goes are consumed.

### 9.5 Resident heap, publishers and Task60 on body B

The reviewed combined image (`ffboot.bin` `fc675426…9da8`, `ffsys.bin` `c393cd3c…c19e`) cold-booted body B on 2026-12-18 with Fn and the sub-command dial push held at ON and no later keys (E-BODY-B-RESIDENT-TASK60-SD-150). The expendable Card A's independently reinserted 40,402,944-byte prefix matched `14e7410c…2218`; both boot files verified and the final 1 MiB was zero. A normal shooting screen appeared and one 872-byte USB pass returned 13 ordered windows without transport write.

The bank header matched exact FFBOOT bytes, selected config matched the accepted cardless pre-read, all 13 window digests matched their same-pass journal rows and six alias pairs agreed. Frozen decoders reported Root104's 97 resource returns, zero failures and callback entry; application initializer stage `16` with eleven successful checks; Task1's first normal receive and pump handback; and eight positive Task60 publication records with eight deadline calls, request IDs `1..8` and kinds `0,8,7,2,4,5,6,3`. This witnesses coherent publication, not each callee's physical execution, callback return, signal delivery, first-use buffer integrity, stock-service retirement or deadline margin.

The owner disconnected dummy power and USB, removed Card A unpowered, then made a separate ordinary cardless stock restart. The pinned checker matched the selected 20 RAM windows and config to the accepted pre-run receipt; final USB and dummy power were disconnected. These windows do not establish full memory or persistence. Independent incremental stack review is conditional, not absolute IRQ headroom; physical NAND quiescence and charger state were not measured. The exact #190 risk decision and named go are consumed; this does not qualify C1 or another camera action.
