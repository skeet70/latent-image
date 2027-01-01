# Root104 retained boundary receipt

`//replacement/root_task:root-boundary` selects `xm1_root_boundary`, a host-only successor to the reviewed X-M1 1.50 whole-Root104 SD pair with FFBOOT `cd48708b439a8eb9f00cf3587e4cbc6b430d7198ad920b59404d781042151a0a`. The `root-boundary` stager accepts that exact pair and replaces only the fixed bank at `0x00aca400`. It keeps the Root branch at `0x0069d160`, existing reservations, no-charge leaf, stock loaders, both stock kernels and the stock application. The `root-milestones` variant and its decoder are unchanged.

| Retained interface | A32 contract and evidence |
| --- | --- |
| Checked initializers `0x006a9354` and `0x006ac2b4` | No arguments; a nonzero `r0` selects the existing Root halt. The receipt records pending or a refusal with the raw status. It does not record a successful result word. |
| Mode query `0x0069cfa4` | No arguments; record the actual `r0`. Zero selects the alternate startup path, with no later submission, registration or cleanup. Nonzero selects the later path. An unreturned call has no result word. |
| Later submission `0x0069ca44` | `void(void)`. Record the pending boundary and actual control handback. `r0` is not a result. A handback says nothing about any task's execution or readiness. |
| Registration `0x00725424` | `r0=30`, `r1=0`, `r2=0x0069cc18`, `r3=0x0096ca4c`. Record signed `r0` and the raw output word on any return. A nonzero return is refusal even if the stock function already wrote a token. An in-flight receipt does not sample the token. |
| Cleanup `0x0072612c` | `r0=0` requests termination of the current task. Record the request; add signed `r0` only on actual return. A request without return proves neither termination nor a stall. |
| Periodic callback `0x0069cc18` | Registered directly with the stock cyclic service. No owned handler, IRQ marker, callback observation or mask change. |

The X-M1 decomp pin is [x70view `55436fc85c0560dd252b0410af6f2427fe198cd3`](https://github.com/justjake/x70view/tree/55436fc85c0560dd252b0410af6f2427fe198cd3), with exact later-submit and callback definitions in `cpu_startup_phases.c`. The mode, registration and cleanup C definitions are NONMATCHING; the boundary uses the existing A32 link interfaces in `root-services.ld` and the [reviewed whole-Root104 route](../../reports/sd-boot-ram-image.md#93-whole-owned-root104-task-on-body-b). The only retained data reads are the registration token RAM word and the established loader A clock word at `0x400c0800`. The candidate adds no retained calls or device reads.

The receipt does not observe the other direct calls in `root-services.ld`: platform/runtime init, phase markers, table/descriptor installation, 97 resource creations, worker creation, the remaining early initialization calls, config queries/writes or alternate-route initialization. A pre-call publication can precede the first instruction of the retained callee. A committed pending state does not distinguish a preempted caller, a blocked callee or a non-returning service. No transitive calls, scheduler/interrupt actions, or device traffic are recorded, including mode power-pin and delay/timer paths, the later service's storage, lens, HDMI, sound and display initialization, callback dispatch and stack checking, and stock SD/NAND, charger, lens, sensor and power accesses. The unchanged no-charge leaf is not a measurement of the electrical state.

## Wire contract

The file-backed, 32-byte-aligned receipt is 128 bytes, little-endian. Its words are `RTB2`, intended sequence, five `(raw, ~raw)` pairs (init refusal, mode, registration status, registration token, cleanup return), eight tick pairs, three reserved zeros and the committed sequence. The tick pairs are mode entry and return, later submission entry and handback, registration entry and return, and cleanup request and return, in that order. Each is an unextended `u32` clock sample; wrap and zero are valid. An absent pair is `(0, 0)`, not `(0, ~0)`. The decoder reports absent ticks as null and refuses empty records, unequal aliases, sequence mismatches, torn pairs, payload or ticks inconsistent with the phase, and unknown phases. A fully coherent sample from an earlier boot cannot be detected by this record alone. Associate both aliases with the same boot, exact bank identity and ordered read journal before attributing them to a run.

Only the one-shot Root104 task publishes. It writes intent before the tick and payload and writes the commit sequence last with release ordering. The sequence does not wrap. There is no retry, interrupt mask, additional writer or polling. Sequences `1` to `13` are entered, checking A, A refusal, checking B, B refusal, mode pending, mode returned, submission pending, submission handback, registration pending, registration returned, cleanup requested and cleanup returned. Only sequences `6` through `13` sample the clock. A checked-initializer refusal or alternate mode ends at its respective sequence. Intermediate phases can be skipped between captures.

## Host commands and gates

Build `:root-boundary`, `:stage-root-telemetry`, `:root-telemetry-check` and `:root-boundary-cases` in this package with `host-build`. The host selectors are:

```text
stage-root-telemetry root-boundary BODY SYMBOLS PARENT_FFBOOT PARENT_FFSYS
root-telemetry-check boundary RECORD_LO RECORD_HI
root-boundary-cases NATIVE_RUNNER BODY SYMBOLS SCRATCH_DIR
```

Use the linked `root-boundary.bin` and `root-boundary.symbols`. The stager writes `ffboot.bin` and `ffsys.bin` under `$XM1_RUN_WORK`; `root-boundary-sd.json` under `$XM1_RUN_RESULT` gives both receipt addresses, the bank identity and the image digests. The `:boundary-receipt-tests` fixtures exercise the decoder using synthetic words. `:root-boundary-cases` exercises the linked ARM through bounded synthetic retained endpoints, independently of the retained implementation. Neither runs a full boot.

The cold native SD replay uses `--native-root-boundary-gate` and admits only the exact 11-window plan SHA-256 `5cd71946d6d45a9dfa72c79e98fa868eea5c6a7de54c121ec66c8aab646da012`; the legacy installer gate is unchanged.

Before accepting the candidate, independently review the exact linked bytes and stock AAPCS, stack and concurrent receipt lifetime, then qualify the exact staged pair on the configured stock-first cold-boot route against its reviewed parent. Compare retained task submissions, settled behavior, cleanup continuation, ordered receipt writes, retained callback/IRQ behavior, both aliases and same-journal identity, and modeled device/persistence deltas. The receipt does not meet full [#186 telemetry](https://github.com/skeet70/latent-image/issues/186) or qualify Body B. C1, BIG3 and BIG45 stay held. No camera or card operation is authorized here.
