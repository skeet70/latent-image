# Owned render adapter, R1

`rb_render_owned` composes the picker, flat tree and node-1 pane widgets with the modal-75 and menu-engine bank. It requires `rb_menu_engine_owned` and the composed `RB_MENU_ENGINE_TREE` / `RB_MENU_ENGINE_RECORDS` inputs.

## Entries and ownership

`entry.S` saves r0-r12 and LR in a 56-byte frame, passes the entry registers, original stack arguments and LR to Rust, then restores the registers. Tree/picker entries also pass the caller's report pointer; the pane has no output argument. An owned draw returns to the original LR; an unhandled class halts (see [Unit takeover without stock fallback](#unit-takeover-without-stock-fallback)).

`class.rs` owns the call-site, snapshot-source and effective-list-kind decision. Picker LRs `0x01168ce4` (`ValuePicker`) and `0x0116c588` (`FnPicker`) with a live snapshot, and tree LR `0x01167a60` with a live, effective-flat snapshot are owned. The menu engine checks the current record pointer against the composed record table as well as r0's record id. Package rows are identified by `RowChild::Package`; an unrecognized record is also refused. Record ids alone are insufficient: package row tokens `0x7d` and `0x7e` overlap stock record ids.

Tree classification calls the retained read-only kind getter `0x0061ca2c`. Its only store in `id4.dis[0x61ca2c,0x61cd10)` is the saved r11 stack word. The C reading aid is `app/ui/menus/native_menu_report_destination.c`. The node-0x25 override requires parent `0x27`, selection zero; node 0x38 requires parent `0x228`, selection 11 decimal. The widget still makes its qualified live-snapshot service call at its original point.

`//emulation:render-adapter-class-tests` generates schema-2 JSON with separate `native_model_inputs`, `installation_entries` and `pane_entries` arrays. The 522 native inputs (141 tree and 381 picker) preserve their actual caller return addresses and carry no installation expectation. Explicit installation vectors cover the admitted stock/live caller classes, saved/skipped and high-mode boundaries, effective-flat overrides and refused callers/origins. Native algorithm coverage does not admit installation; secondary-tree and additional picker callers remain uninstalled. Pane contract vectors are unchanged.

The class-test build links the host `menu_engine_adapter` classification interface, using the same `NodeOrigin` definition as the guest adapter.

`picker.rs` and `tree.rs` implement the widget service traits through A32 `blx` trampolines. The trampolines preserve stacked arguments for the six- and seven-argument stock services. The remainder service adapts the loader's r1 remainder result into an ordinary r0 result. The widgets write the caller's 0x44-byte report, preserve their contract's panel-font save/restore sequence and, for the tree, publish side-state words at `0x015e64d8` and `0x015e64e0`. Picker labels use the installed `0x849` bound.

The production tree caller forwards original stack words 1..4 into the nested grid's coordinates and steps. `rb_render_call_11730dc` forwards the resolver's fifth argument with the same stacked-argument trampoline. The retained ABI is `FUN_011730dc(event, phase, setting_out, code_out, value_out)` in `decomp/firmwares/xm1-150/app/ui/menus/ov44_menu_leftovers.c` at x70view commit `55436fc85c0560dd252b0410af6f2427fe198cd3`. Its 124-byte plain-image span hashes to `ae88c4d11e931196aee85dc87cbc4398b82ba367fd92c1041d5b3d50f501ec00`, matching that pin's function index.

`FnPicker` passes x=14, y=3 and its report through r6 from caller `fp-0x58`, picker-entry SP+76. The native picker matrix exercises this in-frame report with node `0x63`; `render-picker-fn-return` reads 68 bytes at SP+76. The independent pair classifier admits the same live stock-node class and refuses saved/skipped modes and package/unknown records.

The pane owns node 1 from LR `0x01158184` with modes `{0,1,3,4,6,8,9,10,12,14,255}`, live snapshot depths `{0,1,2}` and node types `{0,1,2,3,9}`. Other modes, types, callers, nodes and package/unknown records fall back before preparation or drawing. `pane.rs` retains `0x01165aa0(node,mode)` and reads its published D/N/R state. Its root-value service returns resource zero for navigation children `0x281` and `0x285`; nested lookups remain unchanged. The independent Haskell classifier reads mode from r1 and derives live depth from the composed tables. Its return capture reads the global report at `0x015e650c` and all seven D words plus three summary words at `0x015e64d8`.

## Reproducing the package

Run from the repository root. Use a fresh output directory under a named `private-data/scratch/` subdirectory. The existing host-only RAM-push output root remains accepted; output admission checks the canonical path. Generated package artifacts are owner-only.

```sh
devenv shell -- replacement/render_adapter/build.sh \
  0x00c40000 private-data/scratch/RenderAdapter/FRESH \
  private-data/scratch/ControllerStrategy/menu-tables.json \
  private-data/scratch/ControllerStrategy/menu-engine/bank-plan.json \
  private-data/scratch/ControllerStrategy/picker-fold/modal75-table-picker.rs
```

The script builds the host tools through `host-build` and the pinned toolchain, generates the composed tree, builds one bank staticlib with `--cfg rb_render_owned`, relinks the explicit `modal75,menu-engine,render` variant and checks its composed allowlist. It then runs `//transport:render-manifest-admission-tests` on that manifest through the same `readRamPushManifest`/`parseRamPushManifest` admission used before installation. `RB_BAZEL_OUTPUT_BASE` selects the Bazel output base; its default is `$HOME/.cache/bazel/latent-image-RenderAdapter`. Stock input paths and hashes are enforced by the existing RAM-push builder. Nothing is installed or run in a guest.

The render dependency uses unmodified MIT-licensed `libm` 0.2.16 from `@lab_libm_source`, including its `LICENSE.txt` notices. `//replacement/render_commands:libm-host` and `:libm-arm` compile its `#![no_std]` crate root directly with the pinned host and ARM Rust compilers. Neither runs Cargo or the package build script; architecture-specific and intrinsic cfgs remain unset, selecting portable generic implementations. Host widget tests use the host rlib; native widget cases and the composed render bank use the ARM rlib.

Production bank and native widget roots import the canonical `//replacement/render_commands:runtime-arm` rlib. Host widget tests embed the render source under `cfg(test)`.

The render-bank Rust compilation enables `-C target-feature=+strict-align`. Draw reports contain byte fields at unaligned offsets, including `report+0x15`.

`xm1-viewer` accepts opt-in GHC RTS heap limits. `RENDER_VIEWER_GHCRTS` applies them only to the viewer launched by `run-render-pairs.sh`, leaving admission and comparison tools unchanged. These bound the host viewer, not the native emulator or their combined memory scope.

Render-pair preparation derives `render-run-document.json` under `RENDER_OUTPUT` from the tracked FujiMod run document, with the `serial_spi1` register endpoints' RTC clock progression disabled. Initial register values and timer models are unchanged. Both roles bind the derived document through input admission. `RENDER_RUN_DOCUMENT` selects an explicit document instead. This keeps DATE/TIME pixels independent of the roles' execution duration; existing pixel exclusions are unchanged.

Both roles boot the RC0 container `update/prefix/FWUP0002-prefix.DAT` with `stored-f7/emulation/inputs/f7-1.nand`. `RENDER_FIRMWARE` and `RENDER_NAND` select other inputs, for example a container that also carries the fixed-bank scanout record; admission binds whichever files are selected.

`RENDER_FRAME_STEP=1` makes the owned role pass `--render-frame-owned`, installing the `modal75,menu-engine,render,render-frame` package (240 publications) that `RENDER_BUILD` and `RENDER_PRELINKED` name. `RENDER_FRAME_OBJECTS=O00,O01` adds the frame publication sites of `engine.jq` to both roles' trajectories: the stage-0 objects `O(0,0)`/`O(0,1)` (the words at `0x8e2158`/`0x8e215c`) fix which `+0x1c` image words each step reads. Every frame step at `0x6d7920` and its dispatcher return `0x6d6f08` read the front byte `0x8e21f8`, both object words, both images and the engine-1 shadow `0x96bc10`; the owned frame package adds `rb_render_frame_record` from the prelinked `render-frame-record.json`. The item configuration `0x6c9cf4`, registration `0x6d80f0`, `0xfefe` post `0x6d7f30` and the stock wait's return `0x6d7da4` are traced, and each capture reads the display-record cells from `0x95a69c` (and the record, owned). `//replacement/modal_runtime:frame-presentation-check --stock RECEIPT --owned RECEIPT` derives each role's presented frames and checks the publication laws in `Replacement/ModalRuntime/FramePresentation.hs`.

The producer keeps strict render/menu effect summaries while streaming trace pages. It preserves the recorded rows without retaining discarded hit payloads in the summary.

The frozen recipe admits `candidate-qualified` for the stock role and `qualified-scoped-lifetime-diagnostic` for the owned role. Both require a completed trajectory and installed-lifetime coverage; the owned role also requires verified task identity and its complete publication vector. This is renderer-subsystem evidence, not whole-route stack freedom or hardware qualification.

The render region begins at allocation base + `0x1dd00` and has extent `0xffc0`. `BuildRecipeBank` checks both task-1 engine and task-33 render stack bounds while packaging. Task 33's descriptor declares a `0x1000`-byte stack. The held FujiMod calibration dump has node `0x4006060c`, creation record `0x4005c3ac`, base `0x00a4ce00`, size `0x1000` and top `0x00a4de00`. A cutover observer must follow the descriptor rather than fixing this base.

The manifest keeps the transport parser's 68-entry source-identity bound. The fourteen render-specific source hashes live in canonical `render-source-identity.json`; its SHA-256 is the manifest's `render_sources_sha256` entry. Shared source, archive, toolchain and allowlist identities remain explicit. The builder recomputes those hashes and refuses an existing side file that differs. The admission regression checks the side file's canonical bytes, digest and all fourteen source files, as well as admitting the actual 228-publication manifest. Empty and over-bound identities have distinct parser errors.

The 68-entry emission guard is render-only. Legacy lifecycle 226 and modal-lifecycle 227 manifests retain their complete ungrouped source identities; `//host/firmware:legacy-bank-manifest-tests` checks both emitted files, including every lifecycle source key. This restores the legacy emission that the unconditional guard in `33ffe81d` had refused.

The viewer's `recipe-bank-modal75-menu-engine` payload name is shared with render. The relinker script, allocation, publication count and `BankVariant` are separate payload fields; guard counts and runtime regions derive from the manifest's variant, not that display name.

The pane increment expands only the render variant to 228 publications and 97 activations. Its final logical and activation hooks are modal `0x00bfb028`, engine `0x00bf95c8`, tree `0x01164e1c`, picker `0x01163f2c`, pane `0x011662a0`. Rollback reverses that order. The bank's existing value-call publications `0x0116657c` and `0x011675c4` remain inside the pane body `[0x011662a0,0x011675ec)`: they precede the entry hook on installation and follow its removal on rollback. The owned pane applies their node-1 navigation-child zero-resource rule in its value service.

## Presenter `0x816` arm

`present.rs` owns the `0x816` arm of the presenter `0x00d3d894` (`I5:d3e2e0-d40094`, NONMATCHING C, confirmed from the bytes): `0x635944(0)`, then the stock jump table's 134 nodes from `0x61d154()`, 100 case bodies, then `*(0x01467a08) = 0`. `rb_render_present(event)` runs it; `rb_render_present_d40094(event)` owns the `0x816` path of `0x00d40094` (`I5:d40094-d401c4`) and enters the owned arm where stock calls the presenter. Any other event halts `Presenter`/`PresenterEvent`, a node past 133 `Presenter`/`PresenterNode`. The callees go through `rb_render_call_*` trampolines and the bank's `rb_call_redraw`, `rb_call_preview_clear` and `rb_lifecycle_*` trampolines. The sixteen `0x816` presenter call sites branch with link to these entries: ten to `rb_render_present`, six to `rb_render_present_d40094` (`Replacement.Saclac.RenderUnit.unitRows`).

`//emulation:presenter-arm-cases` runs stock `0xd3d894` with `r0 = 0x816` and `0xd40094`, and `//replacement/render_adapter:present-case-image`, with every callee a scripted stub and every cell the arm touches its own region. Per node it explores stock path by path, varying each cell the path read and each callee answer it consumed over the values the arm's comparisons separate, and requires the owned image to reproduce every path's events, preserved registers and memory. It fails unless every case body's words execute and every conditional word both passes and fails.

```sh
devenv shell -- host-build build //emulation:presenter-arm-cases //emulation:native-runner //replacement/render_adapter:present-case-image
devenv shell -- run-output exec --label presenter-arm-cases -- bash -c 'bazel-bin/emulation/presenter-arm-cases --image5 private-data/analysis/x-m1-1.50/lz/id5-00bf1a00.bin --candidate bazel-bin/replacement/render_adapter/present-case-image.bin --symbols bazel-bin/replacement/render_adapter/present-case-image.symbols --output "$XM1_RUN_WORK/out" --runner bazel-bin/emulation/native-runner --jobs 14'
```

`//replacement/render_adapter:present-host-tests` checks the halt classes.

## Owned VGLIB frame step (`render-frame` variant)

`--cfg rb_render_frame_owned` (`//replacement/render_adapter:arm-frame`, `//replacement/bank:bank-modal75-engine-render-frame`) adds `frame.rs` and `frame.S` to the render unit. Variant `modal75,menu-engine,render,render-frame` (`RB_RENDER_FRAME=1` for `build.sh` and `relink.sh`, wrapper `host/firmware/build-recipe-bank-modal-render-frame-ram.sh`) has 240 publications (129 setup, 111 activations); its last activation is `0x006d7920`, old word `0xe92d49f0` (`push {r4-r8,r11,lr}`), after the tree, picker and pane hooks. It drops the presenter entry branch `0x00d3d894`, the pane value calls `0x0116657c`/`0x011675c4` and the label-id gates `0x011640f0` (bank) and `0x01164308` (Classic Chrome) inside the retired picker body, and publishes the 16 presenter call sites to `rb_render_present`/`rb_render_present_d40094`. Its allocation is `0x6ddc0`: the render engine region starts at base + `0x1ddc0`. The larger allocation moves each role's heap break, which the opcode-0xc geometry-request normalization covers. The 228-publication render variant and the property layout are unchanged.

`rb_render_frame_entry` builds the stock 48-byte frame (`I4:6d7920-6d7928`), takes the VGLIB lock `0x6d9478` (semaphore 53) and zeroes the wait's output word at `r11-0x20` (`I4:6d7930-6d7934`), then calls `rb_render_frame_commit`. That runs the owned stage-0 publisher when the checks below pass, and otherwise `stock_sequence`, the owned translation of the stock body from the lock to the wait (`I4:6d7938-6d7d90`), counting the reason in the record's fallbacks. A nonzero result unlocks and is the step's return; otherwise the step waits `0x7243a8(0xfefe,&local,100)` from the entry frame, calls `rb_render_frame_complete` with the wait's result and returns 0 through the stock epilogue. No path resumes the stock body. The FujiMod presented-frame tracker observes the labels `rb_render_frame_after_wait` (`mov r4, r0`, r0 = wait result) and `rb_render_frame_finish` (`mov r0, r4`, after unlock) with r11 as the frame identity, as at stock `0x6d7da4` and `0x6d7df4`. The FujiMod bridge takes `rb_render_frame_hand_off_return` (`pop {r4, pc}`, the return of the hand-off call) and `rb_render_frame_front_store` (`strb r2, [r3, #0x160]`, r2 = the incremented front byte) as the owned stage-0 publication pair, as the stock hand-off callers and the store at `0x6d7d44`; `menu-engine-pair-check --render-frame-record` accepts the same pair for the owned role's OSD front inputs and requires the receipt to declare the front store as `frame-owned-osd-increment`. The builder checks all four words and writes their addresses to `render-frame-record.json`. The owned publisher requires, in order: requested mode `R+0x7c` equal to current `R+0x80`; current mode not 8 or 10; `render_stage_index(current) == 0`; nonzero `S(0,0..1)` and `O(0,0..1)`; stage-0 geometry 720 x 480 with `O(0,b)+0x1c` equal to `G+4+4b` and the two buffers disjoint; the same addresses as the publisher's tokens; a scene in which every listed object decodes to an owned visit; and `begin_into(render_next_buffer)`. Every check precedes the first stock call after the lock.

The owned sequence is option `0x6499d0(0x30d,0x16,9)`; `vglib_scene::render_stage`, which submits stock's surface selection `0x6d788c` and render `0x6d724c` to the retained OpenVG and EGL client through the `frame.S` call trampolines (both draw methods, the zero-tick delay after every second object, `R+0x158` = visited objects, `R+0x15c` = render result, and the EGL error store at `R+0x50`); hand-off `0x6d76ec(G, buffer, 0, result)` as the publisher's submit transport; the front-byte advance `rb_render_frame_advance_front` (`I4:6d7d30-6d7d58`); option restore with `*(0x8e2094)`; `R+0x130 = rb_render_frame_scanout_bridge` and, under the stock interrupt lock `0x7235d8`/`0x7236b0`, the scanout latch's arm and `0x6cfc68(R+0x130)`; then the wait, the six frame callbacks `0x8e21b0..0x8e21c4` cleared before each call, `R+0x4c = 0`, unlock `0x6d9494`. A refused surface selection cancels the frame and returns -255 without the wait, as stock does (`I4:6d7ac0-6d7ac8`, `6d7ddc-6d7dfc`). Other tasks change lists and objects while the render delays or blocks in the OpenVG client, so the walk copies each group's object words when it reaches the group (up to 128) and decodes each object when it visits it, as `0x6d909c` and `0x6d7324` do. An object that no longer decodes to an owned visit (a rotation or colour transform set mid-frame, another class) is drawn by stock's visitor `0x6d7324` through `rb_render_call_6d7324`, and a list longer than 128 objects, an unreadable node or a pool with fewer free nodes than the list goes to stock's group walk `0x6d909c` through `rb_render_call_6d909c`; the walk then continues from stock's `R+0x158`/`R+0x15c`, so the frame is never abandoned after its first call. Pixels are the stock vector engine's: the owned step decodes the scene and submits the same OpenVG and EGL calls stock makes, and `frame-submission-check` compares those calls and the resulting vector-engine jobs between roles.

The publisher holds the two stage-0 buffers as tokens over the addresses at `O(0,b)+0x1c`. A fallback, or a front byte that differs from the owned frame's, closes and detaches the context and starts the next `ContextId` before `begin_into`. Frames are acknowledged by the scanout latch (`render_commands::scanout_latch`, which states its L4 and L1 assumptions): the engine-1 commit pass drains `rb_render_frame_scanout_bridge`, which reads `0xfff6e0b4` and registers the one-shot `rb_render_frame_scanout_delivery` with `0x6d80f0`'s request shape `{callback,0,2,0}` through `0x6c7318`; the frame is associated only when that pass changed the register to the frame's buffer and no other bridge one-shot was outstanding. The delivery records the latch and posts `0xfefe` through `0x6d7f30`, so the latch is never earlier than stock's scheduler delivery. Task 73 applies the latch after the wait and before the next `begin_into`; the publisher frees older submitted or scanning storage and ignores stale, duplicate and other-context frames. The wait's result only counts failures. A frame without a latch stays submitted, and the next owned frame that needs that buffer falls back as `PublisherBusy`. Model-only acknowledgments are not exposed to the guest.

`rb_render_frame_record` (layout 1, 0x78 bytes, little-endian) lies in the engine data region. The builder writes its address, the two presentation sites and the bridge and delivery addresses to the package's `render-frame-record.json`.

| Offset | Type | Field |
| --- | --- | --- |
| `0x00` | u32 | magic `RBFR` |
| `0x04` | u32 | layout, 1 |
| `0x08` | u64 | current context id, 0 before the first owned frame |
| `0x10` | u64 | sequence of the last owned frame |
| `0x18` | u64 | last acknowledged sequence |
| `0x20` | u64[2] | frame sequence per buffer, 0 when free |
| `0x30` | u32[2] | buffer state per buffer: 0 free, 1 drawing, 2 queued, 3 scanning |
| `0x38` | u32 | drain: 0 drained, 1 pending |
| `0x3c` | u32 | owned frames |
| `0x40` | u32 | failed `0xfefe` waits |
| `0x44` | u32[12] | fallbacks by reason: mode transition, dual output, stage, missing surface, geometry, buffer moved, unused, scene, unused, publisher busy, surface refused, publisher |

Task 73's headroom at `0x6d7920` is 4,032 bytes (0x1000 less the 24-byte task and 40-byte dispatcher frames, `I4:6d7540`, `6d6ea8`). `frame.S` calls `rb_render_frame_commit` (the checks, then the stock services up to the wait), the wait and `rb_render_frame_complete` (the stock services after it), all from the 48-byte entry frame. `checkRenderFrameStack` requires the whole entry within 4,032 bytes and the entry frame plus `rb_render_frame_commit` or `rb_render_frame_complete` plus the 1,024-byte retained-stock margin within 4,032 bytes; the margin covers the stock visitor and group walk with the draw methods they reach. `rb_render_frame_scanout_bridge` and `rb_render_frame_scanout_delivery` run on interrupt stacks in place of `0x6d80f0` and `0x6d7f30`; each is bounded by `0x6d80f0`'s 32-byte frame. The delivery (`frame.S`) updates the latch through `rb_render_frame_scanout_delivered`, pops its frame and branches to `0x6d7f30`, so `0x6d7f30` runs at the scheduler's depth. The bound walks VFP code: VPUSH/VPOP adjust SP and other VFP words that write SP refuse. Frame statics (the 128-object group copy, state, record) are compile-time bounded to `0x10000` bytes. The builder's stale fixed-reference scan reads word-aligned literals only; a libm `k_sin` coefficient produced an unaligned false match.

## Unit takeover without stock fallback

Each taken-over entry branches to owned code for every class; nothing resumes a stock body. An unhandled class calls `rb_unit_halt(entry, class, argument)` (`menu_engine/adapter/entry.S`), which enters the unit's terminal path, keeps the first halt in `rb_unit_halt_record`, passes `rb_unit_halt_site` and stops in `rb_unit_park` (`menu_engine/adapter/mod.rs`); the menu engine pair check fails on that site. The record is six little-endian u32 words: magic `RBHL` (`0x4c484252`), then the first halt's entry (`menu_engine::halt::UnitEntry`, written last, never 0), class (`HaltClass`), argument and caller's return address into `rb_unit_halt`, then the count of halts after the first (saturating).

A panic in the fixed bank is a terminal entry too: the bank links `record-store-guest-rlib-fixed-bank`, whose panic handler calls `rb_unit_panic_enter` and then `rb_unit_panic(location, line, column)`, which keeps the first panic in `rb_unit_panic_record` and stops in `rb_unit_park`. That record is six words: magic `RBPN` (`0x4e504252`), then the address of the first panic's `core::panic::Location` (written last; `0xffffffff` without a location; the image's bytes there hold the file name's pointer and length), line, column and the handler's return address into `rb_unit_panic`, then the count of panics after the first (saturating).

The terminal path's state is three words. `rb_unit_terminal` holds one byte per core (byte 0 core 0, byte 1 core 1, from the debug identity `0x4003`), set first by every halt and panic and never cleared. `rb_unit_terminal_mark` holds per core the kernel's running-task record (A `0x40054760`, B `0x400e4720`) of the last task that entered, bit 0 set when that entry was a panic. The same task entering again (a halt or panic from the park's kernel calls, the sleep included) adds one to the count of the record of its first entry and masks IRQ and FIQ and spins, calling nothing. The fixed bank's modal dispatch entry (`modal_runtime/src/takeover_terminal.S`) parks its caller in `rb_unit_park` when `rb_unit_terminal` is nonzero; its no-halt path costs five instructions (`movw`, `movt`, `ldr`, `cmp`, untaken `bne`).

`rb_unit_park` parks a halting task and keeps every lock it holds, the general heap's allocator lock included, so lower-priority tasks keep running and the records can be read. It parks when the CPU is in SVC with CPSR.I clear on a stack outside the IRQ ATCM `[0x70000000, 0x70002000)` (tasks run in SVC with IRQ enabled; handler bodies run in SVC on that ATCM stack; other modes are exception contexts), the kernel reports a running task (slot `0x16c`), and its dispatch-prohibited sense (slot `0x154`: handler word, CPSR.I, dispatch-enabled word) is clear; it then sleeps (slot `0x24`, the owned `s3c_sleep`) and sleeps again after every wakeup. Any other state, a panic in a handler included, and a sleep that returns an error, masks IRQ and FIQ and spins. The park adds `rb_unit_park`'s 24-byte frame, the kernel crate's calls and the sleep's 60 bytes (its frame and the dispatch save) to the halting stack.
The shared terminal entry (`rb_unit_halt`, `rb_unit_panic_enter`) masks IRQ and FIQ as its first instructions and restores the entry state only when the CPU test above holds (SVC, CPSR.I clear, outside the ATCM), so a task's terminal path stays as open as the task was and parks as before, while a halt or panic in an interrupt handler (entered with CPSR.I clear) writes its records and reaches its spin with no handler nested on it: a panic in the scanout commit leaves 1,664 bytes of the handler stack open (the panic frames up to `rust_begin_unwind`), where 1,688 were open up to the park before.

| Entry | Owned classes | Halting classes |
| --- | --- | --- |
| modal `0x00bfb028` | machine ids 0..173 (4-byte `rb_modal_entry` to `rb_modal_dispatch`) | id 174 and above |
| tree `0x01164e1c` | callers `0x01167a60`, `0x0116c058`; every snapshot source and list kind | any other return address |
| picker `0x01163f2c` | its 8 stock callers; live, saved and skipped modes | any other return address |
| pane `0x011662a0` | its 6 stock callers and the bank's verb-page draw; every mode, depth and type | any other return address |
| draw root `0x0115815c` | every page (`rb_render_draw_root`) | a pane draw that fails (`ReportRange`, argument the root; recorded with entry `Pane`) |
| frame step `0x006d7920` | every frame: owned stage-0 publisher, and an owned translation of the stock sequence for transitions, dual outputs 8/10, other stages and select failure | none |
| presenter call sites (16) | event `0x816` over the 134 screen nodes (`present.rs`) | event other than `0x816` (`Presenter`/`PresenterEvent`), node above 133 (`PresenterNode`) |
| heap break `0x0072b110` (`xm1_saclac_heap_extend`, saclac `heap_break.rs`) | extensions ending at least 0x20 below `imageBase`; trims; requests past image 5, refused with `errno` 12 as stock | an extension stock's ceiling `0x00bf1a00` admits and `imageBase` does not (`HeapBreak`/`HeapCeiling`, argument the increment; `rb_heap_halt_record` = `RBHP`, break, increment) |

The menu engine at `0x00bf95c8` is the menu engine unit's; its halting classes are listed in its own documentation.

Package `modal75,menu-engine,render,render-frame` at base `0x00a81be0`: 240 publications, allocation `0x6ddc0`, 0 allowlist violations over 718 functions, linked ELF sections 154,172 bytes (`.text` 36,872, `.data` 2,868, `.ram_push.*` 6,788, `.menu_engine` 105,652, `.menu_engine_data` 1,992). Transport admission (`//transport:render-manifest-admission-tests`) admits it with 21 render sources.

The lifetime guard refuses any fetch from the six retired bodies (frame step, menu dispatch, draw root, picker, tree, pane, each without its entry word). The modal dispatcher body is not a retired extent: the modal trace's global-owned policy fails a stock-body fetch inside an owned frame (`WrongRoute`) and one with no entry (`MissingPermit`).

`//emulation:frame-step-cases` runs the frame step built with the package's cortex-r4f flags. Its owned cases execute only VFP data movement (`vpush`/`vpop`). The publisher's scene path (`render_commands::vglib_scene::visit`, the only VFP arithmetic in the link) has no native coverage; the R1 cohort on the emulator covers it.

`//emulation:draw-root-cases` runs the owned draw root (`pane::draw_root`, image `:draw-root-case-image`) against stock `0x0115815c` with the stock preparation `0x01166200` executing in both roles, from both callers (return `0x011240f8` with root 1, `0x01124ad0` with root 63) over every preparation kind and page state, and the roots no caller passes (42, 43, 96, 7, 67) through the pane entry against `//replacement/menu_widgets:pane-drawer-case-image`. It fails unless every instruction of the draw root, the preparation and the pane's title and tab rail (`0x01166bac..0x0116705c`) executes with each condition both ways. Run `draw-root-cases --image IMAGE6 --output OUTPUT --candidate IMAGE.bin --symbols IMAGE.symbols --pane-candidate PANE.bin --pane-symbols PANE.symbols --frame-bytes 304 --runner NATIVE-RUNNER`.

## Historical two-hook host qualification

The package in `private-data/analysis/x-m1-1.50/ram-push/RenderAdapter/r6/` passed `check-bank-allowlist`: zero violations, 363 declared sites, 1,084 proven stores, 1,491 proven branches and 13,420 instructions in 384 functions. Its static owned stack depths are tree 540 and picker 620 bytes, including their entry frames and owned service trampolines. With the retained-stock margin of 1,024 bytes, these fit task-33 headrooms of 3,416 and 3,720 bytes respectively. The task-1 engine remains 904 + 164 bytes against limit 1,656.

| Artifact | SHA-256 |
| --- | --- |
| `runtime.bin` | `ca967bfcfea3b2b3a1903956a83cddfdec2c8aff14066b1d83f25d966f719d0e` |
| `kernel.elf` | `8bd101040a5c1c4c606d4086472bfc3c0a24bc9cc94d5261242c4abd8ec348fa` |
| `ram-push-manifest.json` | `27e68e9139c3acc85db18b9a6f98327181d272c39bd157ed9e593aef67c52bbf` |

The manifest has 227 publications. Render activation 225 at `0x01164e1c` changes `0xe92d4ff0` to `0xeaebe4ac`; activation 226 at `0x01163f2c` changes the same old word to `0xeaebe7a9`.

These host tests passed on the composed sources:

```sh
devenv shell -- bazel --output_base=$HOME/.cache/bazel/latent-image-RenderAdapter test --jobs=2 \
  //emulation:render-adapter-class-tests \
  //emulation:tree-list-cases-tests //emulation:value-picker-cases-tests \
  //replacement/menu_widgets:tree-list-tests //replacement/menu_widgets:value-picker-tests \
  //host/firmware:render-stack-tests //host/firmware:engine-stack-tests \
  //host/firmware:bank-allowlist-composition-tests //host/firmware:build-recipe-bank-ram-tests
```

With the Fn extension, the class test checks 164 recorded native model entries and 50 refusal/boundary inputs against the production decision. Stock and owned picker native runs each pass 101 cases, including 46 Fn cases; all five mutations reject Fn cases. The independent Haskell render-pair classifier tests pass. The widget native qualifications are recorded in `reports/display-render-contracts/tree-list.md` and `value-picker.md`. The held calibration descriptor is a source-inspected stack extent, not a measured render high-water mark. The R1 cutover pair, residency and guest high-water checks remain outside this host-only composition.

## Three-hook package qualification

`private-data/analysis/x-m1-1.50/ram-push/PaneSeam/r4/` contains the pane plus Fn-picker archive. The real 228-publication manifest passes transport admission with 67 top-level identities and fourteen canonical render-source hashes. The composed allowlist passes with zero violations and zero unused declarations, 364 declared sites, 1,257 proven stores, 1,626 proven branches and 14,582 instructions in 402 functions.

| Artifact | SHA-256 |
| --- | --- |
| `bank-modal75-engine-render.a` | `30c7f3723c7b5018dc0d9a9b72d05864fbe12fe63a495cb76d447e29cffa6dd5` |
| `runtime.bin` | `a0f46667bc07dc55f3f357d72d0d1f85c4908960a157c4e355ff395f9ed55547` |
| `kernel.elf` | `2c046cffa47d74cf715afcac979e37e0384647b4dad99e4868d510aeaa6b334c` |
| `ram-push-manifest.json` | `aa6fdea81fb84578930b0df91e433dc682f722d183bace32577f257632368e1f` |
| `render-source-identity.json` | `f8a3019e0789b2b7f634c8591b2fadc1d5975aafb5ae8246903da6e2cf58fa6f` |

Owned stack depths are tree 556, picker 636 and pane 452 bytes. Static admission retains the 1,024-byte stock estimate and headrooms of 3,416, 3,720 and 3,904 bytes respectively. The pane headroom subtracts 96 stock caller bytes and the ELF-derived 96-byte bank-root prefix from task 33's 4,096 bytes. `EngineStack` traverses the bank root's bounded, data-mapped seven-entry branch table; unmapped, unbounded and out-of-function table fixtures refuse. The imported estimate is not a bound on retained draw-service demand.

The render pair suite (`emulation/menu-engine-pair-trajectories/run-render-pairs.sh`) takes task 33's stack budget from these static bounds, checked by `check-bank-allowlist` on the linked archive, and compares the render traffic of the stock and owned roles. It runs neither the [revised R1 per-invocation criterion](../../reports/display-render-increment-r1.md#prerequisite-2-uilib-stack-admission) nor the task 33 bottom-guard write watch; its lifetime check keeps the write watches on task 33's descriptor and creation-record backlink. The viewer still accepts an `XM1_RENDER_STACK_DIAGNOSTIC` configuration, and no tool in the tree generates one. Changed-word marks remain lower bounds. Neither establishes unobserved native paths or whole-task overflow freedom.

`//replacement/bank:bank-modal75-engine-render-control-tree-selected-unstyled` links the same unit with the tree's selected row drawn unstyled (`--cfg tree_selected_unstyled` in `menu_widgets`). It is the suite's wrong owned variant on `oracle-fn-auto-open`, whose route draws a selected tree row: relinked in place of the production archive, that pair must fail the pair check with `render draw order/state differs` while engine reads and `0x1d` posts stay equal, and render-compare must report the images unequal. A route that draws no selected tree row passes with it.

The class agreement tests pass the 164 tree/picker model inputs, 50 tree/picker boundaries and 185 pane inputs (165 covered mode/depth/type combinations and 20 refusal boundaries). The independent Haskell pane classifier, entry/stock/return declarations, adapter residency, global D/N/R capture and stack checks pass `//replacement/modal_runtime:render-pair-tests`. The publication-order, stack, manifest transport, Haskell lifetime and opt-in trajectory tests pass. Both in-body bank value sites precede pane activation and follow its reverse removal. No guest run was performed.

`//emulation:fujimod-xm1-tests` and `//emulation:xm1-viewer-tests` also pass on the combined sources. The Rust bridge suite exercises all three render hook words, forward/reverse writes and rollback readback, including corruption at both in-body pane value sites.

The emitted-manifest regression oracle also passes on the rebuilt lifecycle 226 and modal-lifecycle 227 packages, retaining 70 and 74 ungrouped source identities respectively.

## Pane integration legacy proof

The five legacy variants were rebuilt at `0x00c40000` against pre-regression baseline `920b9b52` (`33ffe81d^`), using the same retained archives from `private-data/scratch/ControllerStrategy/menu-engine/i8-types/after/` in each role. All 20 `cmp` comparisons passed: `runtime.bin`, `kernel.elf`, canonical `.publications`, and canonical manifest fields after deleting only `.source_identity`, for standard 223, modal 224, engine 225, lifecycle 226 and modal-lifecycle 227. The before/after outputs are in `private-data/analysis/x-m1-1.50/ram-push/PaneSeam/legacy/`.

| Variant | Identical runtime SHA-256 |
| --- | --- |
| standard 223 | `fc86437e819ae1d0061f904e91234c0e0b5b1ccc94b35d847b4f486c86fd379d` |
| modal 224 | `4fa42b765f2f9375b51b36f0f227e19ad2371e9f6d3b6df359a1f6d8974d21d9` |
| engine 225 | `a2ef17e99f041ed82edb4edbb1657e6c085f0f67a03aeb472f7824357c6cef5a` |
| lifecycle 226 | `5bf54e1e31319573df6c4bfbcbf79b41c96119465dc56f63fe8a83ce9c988033` |
| modal-lifecycle 227 | `af3c76566f06434f4ce1a6d23deee24fcec956d636015860ed6709ed695e3a45` |
