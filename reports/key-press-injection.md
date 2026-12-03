# X-M1 1.50 key-press injection over ff80

`//transport:camera -- press-key KEY` presses one stock control and releases it on a body that has stored `0xf7 != 0` and has finished startup, by publishing the scanner's own press and release events through the stock post-debounce entry. It writes no GPIO, ADC, regulator, lens or boot register and no driver table. This report owns the evidence for the injection point, the operation's bytes and the request for its one independent review (spec 07 section 3.2, class H2: new mechanism bytes). Decomp citations are x70view `55436fc85c0560dd252b0410af6f2427fe198cd3` under `decomp/firmwares/xm1-150/app/`, read through [the decomp guide](xm1-decomp.md); byte reads are of image 4 SHA-256 `f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16` and image 5 SHA-256 `3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a`.

## 1. The stock input path

**Byte-read:** the key scanner `FUN_006a33f0` (registered at 25 ms on the keytimer task, [emulation README](../emulation/README.md)) calls `key_update_repeat` `0x006a2fa8` or `key_record_debounce` `0x006a11f4` per input row (`0x006a3494`, `0x006a34a4`) and then `key_consume_pending` `0x006a1d7c` (`0x006a3564`). `key_update_repeat` appends a stable press as the row's code and a release as code plus `0x80` to the pending queue through `key_event_append_pending` `0x006a0ff4` (`0x006a301c`, `0x006a3058`, `0x006a30c0`), which stores the word at `0x0091a6bc + 4*[0x0089f7bc]` and increments that count. `key_consume_pending` hands every queued code to `key_release_event` `0x006a1c50` (`0x006a1df0`, `0x006a1e30`). The S1 interrupt handler `FUN_006a2e00` toggles the S1 row's stable bytes and calls `key_release_event` directly (`0x006a2e88`, `0x006a2f08`). Every scanned button and shutter-stage event therefore enters `key_release_event`.

**Byte-read, `key_release_event` `0x006a1c50..0x006a1d7c`:** it returns 0 for `code & 0xff3f == 0`; for code 8 with the S1 row's stable byte (`0x00828120 + 28*row + 0x15`) clear it publishes 7 and sets that byte (`0x006a1cc4`); for `0x11`, `0x210` and `0x91` it aborts the SD request; for `0xf` and `0x8f` and for `code & 0xff00 == 0x600` it updates the power-source state; it then calls `key_release_notification(code, 0)` `0x006a1b40` and returns that call's `r0` (`0x006a1d64..0x006a1d70`). `key_release_notification` emits trace operation `0x2f000000` for 7 and `0x2f010000` for 8, counts `0x2b..0x2d` through `0x00727498`, then calls the function in cell `0x0095b074` with `{code, value}` and returns its `r0` (`0x006a1c2c..0x006a1c4c`).

**Byte-read, the cell after startup:** `battery_create_wrapper` `0x006a282c` stores its argument at `0x0095b074` (`0x006a283c`). Each of the four syscont startup-completion arms, `0x00ec4278` among them, calls it with `0x0072b680` once all four startup bits are set (`0x00ec42c0..0x00ec42c8`); during boot the cell holds `0x0073ad44`, which buffers events for replay. `0x0072b680` (`dispatch_device_notification`) calls the function in cell `0x00829a0c`, and `register_device_notification_callback` `0x0072b6ec` stores `0x0072b210` there. `device_notification_router` `0x0072b210` builds a message `{type 0, task = current task, category 1, 76-byte packet}` and sends it with `dispatch_send_message` `0x0072503c` (`0x0072b2ec`). **Source-inspected** (exact C, `platform/osal/device_notification_router.c`, `platform/osal/dispatch/startup_requests.c`): the router returns the send status, and `dispatch_send_message` allocates its buffer without waiting and returns a nonzero status when the pool is empty.

**Hardware-observed** (E-PRESS-MAP-150, [input map](input-map-150.md#2-main-correction-the-ring-has-several-input-sources)): the channel-1 messages these calls produce reach the message trace from several sending tasks on this body, the keytimer, the S1 interrupt context, syscont, initcont and usbcont among them.

## 2. Injection point

The injection point is `key_release_event` `0x006a1c50` called with one closed-set code. It is the single entry both the scanner queue and the S1 interrupt publish through, it takes one argument, and for the codes below it does nothing but call `key_release_notification(code, 0)` (section 1), so the camera receives the same message a debounced physical press produces, with the sending task being the USB task `0x24` that runs the ff80 query callback.

| Control | Press | Release | Stock source of the code |
| --- | --- | --- | --- |
| MENU/OK (`menu-ok`) | `0x01` | `0x81` | scanner |
| UP / DOWN / LEFT / RIGHT | `0x02` / `0x03` / `0x04` / `0x05` | `0x82` / `0x83` / `0x84` / `0x85` | scanner |
| DISP/BACK (`disp-back`) | `0x09` | `0x89` | scanner |
| Half-press S1 (`half-press`) | `0x07` | `0x87` | S1 interrupt and scanner |

Codes and their physical bindings are byte-read from the named-key table at `0x007a018c` and hardware-observed in the [input map](input-map-150.md#4-code-to-control-map-and-firmware-comparison) (E-PRESS-MAP-150). Full press S2 (code 8) is excluded because `key_release_event(8)` sets the S1 row's stable byte when S1 is not held in the driver table, which leaves the S1 interrupt armed for the opposite edge until a physical S1 press realigns it.

**Static-inference, lower levels rejected:**

- ADC samples: the result registers at `0xfff8a030 + channel*4` are read-only to the CPU and copied into `0x0096b570` on every 25 ms scan, so an injected sample is overwritten and a row needs calibrated window values the operation would have to choose.
- GPIO port bits (`0xfff89014 + bank*0x40`) and the S1 interrupt level are hardware registers, which spec 07 section 3.3 rules out.
- The input table's stable bytes and the pending queue at `0x0091a6bc` belong to the keytimer task without a lock; writing them from the USB task races the scan and desynchronises debounce and S1 interrupt arming.
- Calling `dispatch_device_notification` or `dispatch_send_message` directly skips the S1 trace operation stock emits and needs a caller-built packet.

## 3. Operation

`press-key KEY [--hold-ms N]`, N 50..10000 ms, default 100, in `transport/FujiAF/KeyPress.hs`. The [transport README](../transport/README.md#operations-and-their-bytes) lists the session. The new bytes are one 32-byte request-buffer bootstrap, `32402de90150a0e1104e12ee010a14e346e0c80b110085e80200a0e33280bde8` (SHA-256 `9a4c006f3432efb03e4011f837c4d43320216265dd4f1a10d6a281c714e502e7`), which equals the reviewed `ram-alloc` allocator bootstrap (SHA-256 `498944ec99644bc698440940d4090df6ff6ca26061a3bf1c9d6100fd5b2ce9cf`) except word 4, `bleq 0x006a1c50` (`0x0bc8e046`) in place of `bleq 0x0089cda4` (`0x0bd0cc9b`). On CPU0 (CP14 identity bit 12 clear) it calls `key_release_event(tag)` with the query tag and stores `{status, identity}` at the descriptor `r1` names; elsewhere it stores `{tag, identity}` without the call. It runs through the existing `bootstrapCall` sequence of `FujiAF.RamPush`, unchanged: two cache-helper queries, the bootstrap query and the verified slot restore, with every frame 164 bytes.

Before its first write the session requires `X-M1`, `0xf7 != 0`, the callback table pointer `0x0146a0c4 -> 0x015c22a0`, the stock slot `0x015c22ac = 0x00dc7874`, `0x0095b074 = 0x0072b680` and `0x00829a0c = 0x0072b210`, and reads the 8-byte output descriptor at `0x01469878`. Each event requires the generic callback reply, identity `0x4003` and status 0. The release follows the press after N ms of the session clock; an unpublished press sends no release. The host then writes back the descriptor bytes it read, reads them back and requires the stock slot word. Outcomes are `KeyPressed`, `KeyPressRefused` (no camera write) and `KeyPressUncertain` (any stop after the first write, naming whether the press was published without its release). The whole session is 140 transfers.

## 4. Host and emulator evidence

**Host:** `//transport:key-press-tests`, `//transport:provider-parity`, `//transport:cli-rejections`, `//transport:ram-push-tests` and `//transport:af-ring-tests` pass. The key-press tests run the operation against `FujiAF.KeyPressCamera`, which executes the uploaded bootstrap only when it has the allocator shape, decodes its BLEQ target and models `key_release_event`'s branches; for every control it delivers exactly press then release to channel 1, at least the hold apart, takes no other branch, and leaves the slot and descriptor as read. A camera still in startup or with another router is refused before any write; a bootstrap off CPU0 enters no event; an unpublished press stops before its release; an unpublished release stops with the press published. Rehearsals of all seven controls are in `private-data/scratch/KeyPress/runs/20261203T045919Z-key-press-rehearsal/result/`.

**Emulated** (`devenv shell -- run-output exec --label key-press-e2e -- bazel-bin/emulation/xm1-key-press-e2e --installed-nand private-data/analysis/x-m1-1.50/stored-f7/emulation/inputs/f7-1.nand --receipt-output "$XM1_RUN_WORK/receipt"`, result `private-data/scratch/KeyPress/runs/20261203T051048Z-key-press-e2e/result/receipt/result.json`, SHA-256 `8b9dc3e1ffa9a32fd0851b9df5761bf0d0cb4a1971e38f9de0e02e4c9f0a6a99`, uncommitted tree on `c7e85434a`): `//emulation:xm1-key-press-e2e` restores the cardless ordinary-boot ff80 attach on the FujiMod RAM-push bridge, where both notification cells read their post-startup values, and for each control runs the bridge's stock stimulus (ADC key, or the S1 GPIO for `half-press`) and `press-key` from one guest snapshot. In the untraced pass all seven pairs leave the same menu reading and UI input-consumer word, each different from the snapshot's: MENU/OK opens the shooting menu (node 67/56 to 1/5 cursor 2), DOWN moves the cursor 2 to 3, UP 3 to 2, RIGHT enters page 1/321 cursor 17, LEFT returns to 1/5 cursor 2, DISP/BACK sets the consumer word 151 to 29 and the half-press sets it to 1. In the traced pass the stock stimulus enters `key_release_event` with exactly the press and release codes and `press-key` with the same pair on core 0; with a trace site armed the bridge's keepalive also presses the sub-command dial push every fixed number of ff80 transfers (FujiMod `Ff80::transfer`), which adds `0x2b`/`0xab` events and consumer word 87 to the `press-key` arm of that pass only. Every `press-key` session completed. Emulation does not establish the live USB-task sender's acceptance by the body's UI or the hardware cache behaviour of the bootstrap.

## 5. Risks

- The message's sending task is the USB task `0x24`; a consumer that keys behaviour on the sender would treat it differently from a keytimer event. Stock already sends these messages from several tasks (section 1), and the emulator run compares the UI result.
- The driver table does not see the press. Code that polls a row's stable byte instead of consuming the event, for example the S1 check in `key_release_event(8)` and the combination gate `0x006a2d7c`, reads the control as released. A half-press therefore drives whatever the S1 event starts, not S1 polling.
- No auto-repeat (`code + 0x40`) is generated during a hold; the scanner generates repeats only for held physical rows.
- A stop after the press and before the release leaves the UI with the control pressed until that control is pressed and released or the battery is removed.
- The callback-slot retarget is the reviewed `ram-alloc` mechanism; an uncertain slot restore requires immediate power-off, as there.
- A press acts as the physical control does: menu edits it makes are committed by an orderly switch-off (E-AREA2-WRITERS-150) and not by a battery removal.
- Hardware behaviour of the new BLEQ target, the message pool under load and the UI's handling of a USB-task sender are not observed on the body.

Undo: nothing persistent is written by the operation; the slot and descriptor are restored and verified in-session. End the session by removing the battery (spec 07 section 3.4).

## 6. Review request

One independent reviewer is asked to approve or reject, for a first live run on body B (stock 1.50, stored `0xf7 = 0x01`):

1. The injection point of section 2 and the byte reads of section 1, in particular that for the seven codes `key_release_event` reaches only `key_release_notification(code, 0)`.
2. The bootstrap bytes of section 3 and their equality to the allocator bootstrap outside word 4.
3. `transport/FujiAF/KeyPress.hs` and the `FujiAF.RamPush` exports it uses: the preflight pins, the refusal before any write, the stop rules and the descriptor restore.
4. The risks of section 5.

The first live run, after the review, the emulator evidence and the owner's go, with the camera at the shooting screen and the webcam on the display, is `devenv shell -- host-build run //transport:camera -- rehearse press-key menu-ok` followed by `devenv shell -- host-build run //transport:camera -- press-key menu-ok`, expecting the shooting menu to open as in the emulated `menu-ok` scenario.
