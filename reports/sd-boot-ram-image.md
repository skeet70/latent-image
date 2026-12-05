# SD-boot RAM image builder and emulator stage 3a

Host and emulator work, 2026-12-04/05, branch `agent/SdBootBuilder` from main `3712638c83`. No camera, card or USB device was used. Labels: **byte-read**, **emulated** (FujiMod run, run id given), **[INFERENCE]**.

This implements stages 1, 2 and 3a of the SD-boot feasibility study (`private-data/scratch/SdBootOwned/feasibility.md`), route (a0): FujiMod's reviewed record patches applied to the stock first boot record, with an admitted DAT's loaders, decoded images 4 and 5 and fixed bank record dropped in unchanged. Body B entered SD boot with FujiMod's card (E-BODY-B-FUJIMOD-SD-ENTRY-150).

## 1. The builder

`//recovery:build-sd-ram-image` (`recovery/SdRamImage.hs`, CLI `recovery/BuildSdRamImage.hs`; media, table and strict-decode access shared with `//recovery:build-image` through `recovery/FirmwareComponents.hs`):

```sh
devenv shell -- host-build build //recovery:build-sd-ram-image //lz:fflzd
bazel-bin/recovery/build-sd-ram-image bazel-bin/lz/fflzd build OFFICIAL_DAT [--candidate DAT] PRIVATE_DATA_SUBDIRECTORY
bazel-bin/recovery/build-sd-ram-image bazel-bin/lz/fflzd compare-fujimod OFFICIAL_DAT FUJIMOD_FFBOOT FUJIMOD_FFSYS PRIVATE_DATA_SUBDIRECTORY
```

`build` writes `ffboot.bin` (RAM `[0,0x171be40)`, the end of image-5 BSS), `ffsys.bin` and `manifest.json` (input digests, changed components, every patch word with its before/after value, every placed region with address, length, source and SHA-256, and the bank record header). The official DAT is pinned (`43d67afa…1490`).

Composition, RAM order:

| RAM | Bytes | Source |
| --- | --- | --- |
| `[0,0x40000)` | first boot record, flash `[0x40000,0x80000)`, region digest pinned `c1c0255e…`, with the patches below | official DAT |
| `[0x40000,0x60000)`, `[0xd0000,0xf0000)` | loaders A and B, whole 128 KiB flash windows as the record's `0x231c` copy loads them | input |
| `[0x130000,…)`, `[0x3bc000,…)` | resources 2 and 3, declared sizes | input (= official) |
| `[0x61c000,0x61c400)` | section table with `0x61c008` = 1, validated by the shared table binder | input (= official) |
| `0x61c400`, `0xbf1a00` | images 4 and 5, strict `fflzd` decodes, unchanged | input |
| `[0x1100000,0x1460000)` | plain image | input (= official) |
| `0xa9b880` | fixed bank record, header and body, when the input carries one | input |
| elsewhere | zero, including both BSS ranges and the bank BSS | |

Production mechanism bytes, all in the stock record except the table word (byte-read against the review's `ffboot-vs-stock-cmp.txt`):

| Address | Before | After | Purpose |
| --- | --- | --- | --- |
| `0x1d4c` | `0xeb000172` `bl 0x231c` | `0xe320f000` nop | skip loader A copy |
| `0x1d58` | `0xeb00016f` `bl 0x231c` | `0xe320f000` nop | skip loader B copy |
| `0x1d5c` | `0xeb00013b` `bl 0x2250` | `0xe3a00000` `mov r0,#0` | skip image-4 decode and BSS fill |
| `0x1f5c` | `0xebffff98` `bl 0x1dc4` | `0xe320f000` nop | skip section-table read |
| `0x61c008` | 0 | 1 | preloaded flag |

Left out of production, present only in the comparison mode: the reset literal `0x20` (`0x1800` → `0x103000`), FujiMod's 472-byte marker stub at `0x103000`, the GPIO table word `0x1cb8` (`0xffff000f` → `0xffff000b`, which only keeps the stub's pin 2 low) and the image-4 word `0x6a97e8` (`bl 0x6a8f1c` → `mov r0,#0`). The reset vector stays `0x1800`: the vector only enters the stub, which ends `ldr pc → 0x1800`. `0x6a97e8` is left so image 4 stays byte-identical to its input; in mode 1 it is a NAND read of compressed image 5 into staging `0x43e40000` that is never copied into the image-5 window (study section 2.3), the same read a NAND boot makes. The marker stub is read from FujiMod's file (pinned `0d501a1b…`) only inside `compare-fujimod`; no FujiMod byte is in the repository or in a production image.

`ffsys.bin` is the official 1024-byte configuration with `+0x10` bit 0 set (`BootCard.powerHoldConfig`), so `0xfff88084` stays 1 through the ROM's read.

Refusals. The input is admitted only when it differs from the official DAT in nothing but the main checksum word and the media windows of: boot records `[0x40000,0x80000)`, loader A and B windows, image 4 and 5 windows (from the official table) and the bank record window `[0x900000,0xa60000)` (`replacement/fixed_image/layout.json`). Header, restore lists and length must be equal. The candidate's own boot records are admitted but not used: (a0) runs the stock record. A non-erased bank window must hold a fixed-image record passing the checks of `replacement/first_stage/fixed_image.rs` (magic, load `0xa9b880`, length, BSS bounds, CRC-32 over the body, erased tail), must lie inside image-4 BSS, and image 4 must carry every `reservationPublications` word (`Record.hs`), including the clamp at `0x69ce18`/`0x69ce1c` without which image 4's mode-1 BSS clear zeroes the bank. The build id is recorded, not checked: (a0) has no owned first stage to compare it with.

## 2. Self-check (byte-read, run `20261205T050407Z-sd-ram-images`)

`compare-fujimod` on the official DAT with FujiMod's files from `private-data/firmware/fujimod-recovery-x-m1-1.50-9d934523/`:

| File | Builder | FujiMod |
| --- | --- | --- |
| comparison-mode `ffboot.bin` | `0d501a1bba7869b30214df71974f698bcdff0e93940ba8362e10bc42ccfa3ab1` | equal |
| `ffsys.bin` | `c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e` | equal |

Production (stock-only) image against FujiMod's `ffboot.bin`: 186 differing bytes, 179 of them the nonzero stub bytes in `[0x103000,0x1031d8)` (zero in production), and these seven:

| Offset | Production | FujiMod |
| --- | --- | --- |
| `0x21` | `18` | `30` |
| `0x22` | `00` | `10` |
| `0x1cb8` | `0f` | `0b` |
| `0x6a97e8` | `cb` | `00` |
| `0x6a97e9` | `fd` | `00` |
| `0x6a97ea` | `ff` | `a0` |
| `0x6a97eb` | `eb` | `e3` |

The candidate image, with FujiMod's record region and stub substituted, gives `8499cfec…00b5` and with `0x6a97e8` as well `5ec766a6…f9c2`, the study's two independent compositions.

Tests: `//recovery:sd-ram-image-tests` (synthetic containers: an identical input changes nothing; loader, boot-record, image and bank differences are admitted and named; differences in resource 2, the plain image, the section table, the configuration, after the bank window, or the container header are refused at the first differing offset) and `//recovery:sd-ram-image-self-check` (manual, local, `--test_env=XM1_PRIVATE_DATA=…`: the comparison mode reproduces both FujiMod files, and production differs from FujiMod only at the seven offsets above and the stub, with no stub byte). Both pass.

## 3. Digests (run `20261205T050407Z-sd-ram-images`, kept in `private-data/scratch/SdBootBuilder/inputs/`)

| Image | Input DAT | Changed components | `ffboot.bin` SHA-256 |
| --- | --- | --- | --- |
| stock-only | official `43d67afa…1490` | none | `adc5894859444420a89bd0bdcb59ca7e6c1e25a2ca2035d6b9077deb78ab3f91` |
| fixed probe | `94808688…95d5` | BootRecords, Image4, BankRecordWindow | `2d1de1d8ed753a9d51fc281bd6d764ee86da49486414c9aac1a598013b5851f6` |
| Root candidate (emulator-only, not run) | `ee1c12ff…a9752` | BootRecords, LoaderA, LoaderB, Image4, Image5, BankRecordWindow | `2414ed337bfb05360b6d837e4fcfd4d8bb228bb2584e5201b11306ff1d678c5a` |

All three share `ffsys.bin` `c393cd3c…c19e`. The probe's bank record is 136 bytes at `0xa9b880`, BSS `[0xa9b908,0xa9b910)`.

## 4. Emulator stage 3a

Mechanism (`emulation/fujimod-xm1/src/sd_ram_image.rs`, driver `--sd-ram-image`, launcher `//emulation:fujimod-flash-boot-check --sd-ram-image FFBOOT`, documented in `emulation/README.md`): the captured ROM boots mode 4 on the official DAT's NAND to its handoff `mov pc, r0` at `0x800022c0`; the driver writes the image at DRAM 0, stores 1 to `0xfff88084` through the clock model, and the ordinary first-start route continues to SHOOTING MENU. A bus watch classifies every write to the NAND command register `0xfff52008` by the command the controller model starts (program `0x882062/0x882004/0x802064/0x802362/0x802342`, erase `0x800006/0x800046/0x802046`), and the NAND medium fingerprint is compared before the swap and at the end. `--nand-command-watch` runs the same watch on the plain NAND boot as a control.

Results (emulated, FujiMod pin `3d90035d`, run document `xm1-150.json`, captured ROM; run ids under `private-data/scratch/SdBootBuilder/runs/`):

| Run | Handoff | Route | `0x61c008` at end | NAND commands after swap | Program commands |
| --- | --- | --- | --- | --- | --- |
| `20261205T061735Z-sd-3a-stock` (also `20261205T060201Z`) | 59,995 instr. | SHOOTING MENU (1,5,2) at 383,059,995 | 1 | 1,199 read/other, 61 control | 64 × `0x802362`, PC `0x006ddd38`, ticks 1,371,724-1,375,746 |
| `20261205T061629Z-sd-3a-probe` | 59,995 | SHOOTING MENU at 383,809,995 | 1 | 1,199, 61 | 64 × `0x802362`, PC `0x006ddd38`, ticks 1,284,163-1,288,187 |
| `20261205T061553Z-sd-3a-nand-control` (NAND boot, no swap) | none | SHOOTING MENU at 383,750,000 | 0 | 1,402, 224 | 64 × `0x802362`, PC `0x006ddd38`, ticks 1,153,874-1,157,898 |

No erase command and no dropped transaction in any run. The launcher reports all three as failed because its zero-program criterion is not met.

What this shows:

- Both SD images boot from the swapped RAM through the stock record's skipped loads to the shooting menu with no model stop, and `0x61c008` reads 1 at the menu (emulated), so image 4 took its preloaded-flag branches [INFERENCE: the branch sites were not instrumented]. The study's [INFERENCE] that the flag stays 1 at runtime holds in emulation.
- The command counts are not comparable across the columns: the control's are counted from reset and include the ROM's mode-4 record load, the SD runs' from the handoff.
- The 64 page programs (one 128 KiB block) are not caused by the SD image: the NAND-boot control makes the same 64 programs from the same image-4 flash-driver site `0x006ddd38`, early in boot. They are the stock application's write on this route's erased-settings first start [INFERENCE: settings-area initialization; the programmed row was not recorded]. So "no NAND write" is not established on this route for any boot, and the stage-3a criterion is unmet as stated. A route over a NAND that already holds programmed settings (for example the `--installed-nand` committed images the updater route uses) is needed to test zero writes; body B's NAND holds programmed settings, so the erased-settings write is not the camera case [INFERENCE].
- The fixed probe reaches the stage its flash-boot qualification reaches (SHOOTING MENU). Its bank entry call was not observed here: the `heap-observe --fixed-image-check` lane binds to the owned first stage, which (a0) does not run.

Harness tests: the in-crate classification tests and `emulation/fujimod-xm1/tests/sd_ram_image.rs` (a synthetic ROM selects DRAM at 0; the swap at that handoff runs the image with the power hold set and an unchanged medium, and an image that issues a NAND program command is counted and fails the receipt).

## 5. Limits

- The ROM's mode-1 path is not run: no SD controller grammar, FAT parse or 23 MiB card transfer, and the controller and SRAM state the ROM leaves are mode 4's (NAND controller initialized, `0xfff98000` mode bits for mode 4). The stock record re-initializes storage at `0x2034`.
- The candidate's and probe's mode-1 code paths are exercised only to the shooting menu on the first-start route. No capture, playback, settings retention, power-off or USB route was driven.
- The heap overrun of #180 and the lens safety contract apply unchanged to Root-based images; the Root candidate image was built, not run.
- No card image is built; the FAT32 card and its ROM-model check (`BootCard.mountRom`, generalized to a 23 MiB file) remain.
- Silicon timing, card compatibility and cache behaviour are not modelled.

## 6. What stage 3b (full ROM SD boot in the emulator) still needs

Study section 3, unchanged by this work: a run-document overlay with GPIO port-0 bits 11:10 clear (mode 1); ROM grammar in `sd_host.rs` beside the application grammar (CMD17 PIO and SDMA, byte accesses to `+0x28`, `+0x29`, `+0x2f`, ACMD41 `0x40100000`, the `+0x2c` clock helper), with tests per command; a whole-card backing for a FAT32 card of `ffsys.bin` and `ffboot.bin`; a runner that records the ROM's selected mode, staged byte count and handoff and then reuses this report's command watch and `0x61c008` read; and a check of the ROM's low-alias table read at `0x22e0`. It also needs a non-erased-settings NAND so a zero-program criterion can hold.

## 7. Review request

New mechanism bytes for an H2 camera run: the four record words and the table word in section 1 (stock-only image `adc58948…3f91`), and `ffsys.bin` `c393cd3c…c19e`, which equals FujiMod's reviewed file. Please review that the production patch set equals FujiMod's reviewed set minus the stub, reset literal, GPIO word and `0x6a97e8`, and whether leaving `0x6a97e8` unpatched (a stock NAND read in mode 1) is acceptable for silicon, given that FujiMod's silicon-observed image patches it. Without the stub there is no visible marker: the study's RAM witness (`read-ram 0x61c008` after USB attach) is the stage indicator.
