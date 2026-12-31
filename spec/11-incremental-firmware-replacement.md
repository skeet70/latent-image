# Incremental X-M1 firmware replacement

## Status and authority

Design accepted by the maintainer after review. Implementation may be scheduled according to the issue dependencies. Design acceptance does not accept a research gate or authorize a camera operation. The [current principles](../docs/principles.md), [camera-run procedure](07-governance-and-handoff.md#3-camera-runs), [runtime contracts](08-artifact-and-runtime-contracts.md) and [publication boundaries](../docs/principles.md#publication-and-asset-boundaries) remain authoritative. GitHub Issues owns task status and dependencies; this document owns the replacement process.

[Epic #117](https://github.com/skeet70/latent-image/issues/117) tracks review and milestones. The first wave comprises [existing-state inventory and baseline #118](https://github.com/skeet70/latent-image/issues/118), [Rust build/ABI #119](https://github.com/skeet70/latent-image/issues/119), [bounded computation and executable contract #120](https://github.com/skeet70/latent-image/issues/120), [integrated retained-service qualification #123](https://github.com/skeet70/latent-image/issues/123), and [user-visible ownership increment #121](https://github.com/skeet70/latent-image/issues/121). The computation depends on the build/ABI contract, not installer qualification. Inventory work does not gate compiler or computation work.

The first wave is complete; its checkpoint decision is recorded in [the inventory](../reports/replacement-inventory-baseline.md#7-first-wave-checkpoint). The next wave comprises [pinned-FujiMod native-case backend #125](https://github.com/skeet70/latent-image/issues/125), [device-driven PLAY, full-press and JPEG/media effects #124](https://github.com/skeet70/latent-image/issues/124), [modal dispatcher and editor cancellation #128](https://github.com/skeet70/latent-image/issues/128), [development, save and media-permission lifecycle #129](https://github.com/skeet70/latent-image/issues/129) and [owned first-stage startup #126](https://github.com/skeet70/latent-image/issues/126). [Capability ownership and runtime retirement #127](https://github.com/skeet70/latent-image/issues/127) maintains the capability/dependency inventory and owns the continuing backlog.

## Goal and completion boundary

Establish an owned firmware platform on which features can be implemented, tested and deployed through normal source-level development, progressively removing dependencies on proprietary application and runtime code. The objective is less reverse engineering and binary-patch integration per feature, not only enabling features stock makes impossible. Byte matching remains evidence rather than a prerequisite for replacement code. Function boundaries may change inside an owned subsystem; contracts at retained boundaries remain explicit.

Shared behavior and removal of retired code should leave flash headroom for other features. Reclaimed flash is a goal, not a requirement for a successful full rewrite. Report emitted code size, packaged image size and usable flash separately; source-line reduction alone does not establish reclaimed space.

Full replacement means the accepted capability inventory no longer depends on executing proprietary application or runtime code. Inventory retained boot ROM, peripheral microcode, calibration, fonts and other resource data separately. Such retained dependencies must be named in the final claim. Internal-flash deployment and permission to distribute a combined artifact are separate milestones, not prerequisites for demonstrating replacement execution from an admitted alternate boot route.

Start with X-M1 firmware 1.50. Target-specific evidence requirements follow the [scope and evidence principles](../docs/principles.md#scope-and-evidence). Evidence scope follows the body and matched bytes, not the repository containing it.

Start the capability inventory as a coarse outline: startup/shutdown, controls and menus, live view, autofocus/manual focus, exposure and capture, image development, save/playback, persistent settings, calibration consumption, external interfaces and failure recovery. Mark unknowns explicitly and populate details from existing evidence only. Recover modes, lenses, conditions and dependency closure only for the selected pilot and its dependencies; a whole-camera recovery exercise is not a first-wave prerequisite. Preserve stock behavior unless an intended difference is accepted explicitly. An untested capability is not implicitly preserved; exclusions require an explicit scope decision. The [accepted inventory of version 0.1](#accepted-inventory-of-version-01) records the first such decision.

### Accepted inventory of version 0.1

The maintainer decided this scope on 2026-12-30. Version 0.1 is the first complete version: it provides the capabilities he uses and leaves the rest to later versions.

**Completion.** 0.1 is reached when no stock application or runtime code executes for any capability listed as In. The retained dependencies named above (boot ROM, peripheral microcode, calibration and resource data) stay and are named in the claim. Until then, every image names the stock code it still executes, and that list only gets shorter.

**Installation is the last step.** All images before it run from the SD card. The image is installed in internal flash only when no stock code is left for the In capabilities. Taking photos with an image that still executes named stock code is a milestone on the way, not 0.1.

**User interface.** The owned interface of the [UI proposal](../reports/modern-ui-proposal.md) replaces stock's controllers and screens. Stock's menu layout and appearance are not preserved.

**Experimental** marks a capability that is built from stock's bytes without an observation on the camera. The only lens at hand has a fixed aperture and no focus ring. The release documentation repeats the mark, and it goes when a suitable lens has shown the behavior.

| Area | In | Out |
| --- | --- | --- |
| Lenses | X-mount lenses with lens communication; **electronic aperture control (experimental)**; lenses without electronics (SHOOT WITHOUT LENS, mount adaptor profiles) | stabilizer mode setting |
| Focus | autofocus, single and continuous, with a movable point; manual focus with magnification and peaking, **focus-ring input experimental**; face detection | macro; AE/AF lock; AF illuminator; face recognition by name |
| Exposure modes | P, S, A, M; SR+; Auto; C as a bank of named settings in place of stock's single custom set | SP, Adv., Portrait, Landscape and Sport dial positions; multiple exposure |
| Exposure | exposure compensation; choice of metering mode; ISO, with auto ISO and its limits; shutter speeds up to 30 s | bulb; long-exposure noise reduction |
| Drive | single frames; bracketing of exposure, ISO, film simulation and dynamic range; self-timer | continuous shooting |
| Flash | built-in flash with flash compensation; red-eye removal when shooting with flash; saving the original image beside the corrected one | hot-shoe flash |
| Image | JPEG with film simulation, dynamic range, white balance, tone, color, sharpness and noise reduction; RAW; image size and quality; date stamp | |
| Movie | recording with sound; playing clips without sound | |
| Playback | view, zoom, browse, erase; RAW conversion | the picture shown after each shot; crop, resize, rotate, protect; red-eye removal of a saved picture; slide show, search, favorites, photobook; panorama playback; voice memo; copying between folders |
| Card | SD, SDHC and SDXC with FAT and exFAT; format | |
| Connections | copying to a computer over USB; HDMI | Wi-Fi, PC auto save, geotagging; printing; shooting from a computer |
| Display | display options, sunlight mode | brightness setting |
| System | date and time; automatic power-off; orderly switch-off with sensor cleaning; settings kept across a switch-off; English; the project's own memory readback over USB and lamp witness | other languages; sounds and the silent mode; the sensor-cleaning menu row; control lock; settings for frame numbering, time difference and the Fn key; reset to defaults; stock's service commands and script task |

These rules go with the table:

- **Excluded means closed, not destroyed.** Every way to reach an excluded capability gets a defined refusal: a dial position, a key, a drive or shutter value, a stored setting, an accessory or a USB host. Its stored settings stay as they are, so stock finds them unchanged.
- **Stock's service entries are closed too.** They are the stored USB flag `0xf7`, the maintenance boot selection and the configuration opcode handlers. 0.1 presents its own USB personality, whatever the stored flag holds. The project's own readback and lamp witness are the release's only service surface, and the release documentation declares them.
- **An excluded setting has no place in the interface, and the behavior follows stock's stored value.** This holds for brightness, frame numbering and the Fn key's function. For two exclusions the feature itself is out: no picture is shown after a shot, and the AF illuminator stays off.
- **Brackets switch the flash off,** as in stock.
- **A capability in neither column is not implicitly in.** It needs a decision before code for it is written or its stock code is retired.
- **Stored data is read, not converted.** 0.1 keeps its own settings in a file on the card. Stock's stored settings and calibration stay as they are until a separately reviewed step changes that for the installed version.

## Current implementation and reuse

Stage one is already underway. [The recipe-bank build](../emulation/build-recipe-bank-cases.sh) compiles C using Clang `--target=armv7r-none-eabi -march=armv7-r -marm -Oz` and links through LLD. Existing recipe-bank UI/edit code, RAM-push installation and payload checks are infrastructure to reuse, not tasks to recreate. The [transport documentation](../transport/README.md#ram-push-review-record) owns the review records and the [payload allowlist](../transport/README.md#bank-elf-allowlist) contract. The [RAM execution gate #71](https://github.com/skeet70/latent-image/issues/71) distinguishes demonstrated recipe-bank execution from remaining AF-specific acceptance.

The baseline task inventories concrete build, installation and emulator routes, including existing recipe-bank UI cases and `extensions/BuildExtension.hs`, and records their evidence scope. Existing working C remains reference and integration infrastructure; this epic does not require a blanket rewrite. New owned camera-side logic defaults to Rust, with necessary C/assembly stock-ABI adapters, under the existing [implementation policy](../docs/principles.md#implementation-and-build). Existing C does not decide the language of new implementations.

The [firmware extraction report](../reports/firmware-extraction.md) records X-M1 checkpoints in x70view with stock bytes equal to ours; those two checkpoint functions were NONMATCHING C at that revision. Separately, ten X-M1 functions were rebuilt exactly in the [matching pilot](../matching/README.md) (E-XM1-MATCHING-C-PILOT-150), using GCC 4.4.7/4.6.4 pinned in [exr2-gcc.nix](../build-support/exr2-gcc.nix). Use that work for interface recovery, byte/extent checks and original-binary references. Matching establishes only its stated function extents, not new-code behavior or a firmware-wide ABI. Matching compilers are reference tooling, not a requirement for Rust replacements; reusable findings may be contributed upstream under the existing publication policy.

## Publication

Apply the existing [publication and asset boundaries](../docs/principles.md#publication-and-asset-boundaries). Original implementations from recovered contracts and mechanically translated/decompiled implementations are eligible for publication under the existing provenance and redistribution review; derivation alone imposes no private-by-default rule. Copied proprietary code, instruction sequences, tables, resources and firmware artifacts remain subject to that policy's restrictions. Mechanical translation does not clear embedded proprietary material, and writing from a contract is not a claim of a clean-room process.

## Ownership stages

The default replacement unit is a whole subsystem behind its interface: one artifact, one interface contract and one scenario matrix. Existing leaf proofs become internal regression evidence. Keep exact data layout only where a retained consumer reads it. Use function-level units only where a subsystem has no usable boundary yet or as internal milestones of a subsystem project. The [X-M1 1.50 subsystem unit plan](../reports/subsystem-replacement-map.md) maps the recovered interfaces, existing proofs and qualification gaps to those projects.

Each subsystem project names its target design: the structure we would build from scratch, free of stock structure. Implement intended behavior in clean Rust, sharing primitives where their semantics match. Every compatibility layer with retained code, including ABI bridges, delegations and adapters, is a named shim with a stated removal condition. Keep legacy conventions at those interfaces. Each subsystem records its shims in its owning-unit `shims.json`; the [shim register](../replacement/shims.md) is generated from those declarations and the current composition identities. The linked-image checker binds declarations to actual exported/undefined symbols or retained-entry, layout and publication contracts. Removal conditions distinguish true, false and unestablished; ownership is not evidence of caller closure or comparison in the same image. A cutover is not complete while the register shows a shim whose removal condition is met and that is still present. Remove a shim only after both sides of it have been compared with stock and linked into the same image. When Rust owns both sides, remove the shim and obsolete production paths. Increments build toward the target, not a mechanical translation of stock internals.

| Stage | Outcome | Incremental unit | Exit evidence |
| --- | --- | --- | --- |
| Extend stock | Normally compiled features operate through bounded stock interfaces | Feature or adapter | Qualified entry, behavior, effects and lifecycle |
| Own the application | Our state machines own user-facing behavior over retained services | Application subsystem, including cancellation and handback | Capability scenarios pass without relying on the replaced stock behavior |
| Replace the platform | Our implementations replace stock services, runtime and drivers | Whole platform subsystem behind its service interfaces | Callers, callbacks, shared data, startup and hardware contracts are accounted for; the retired implementation is no longer required |

Stages overlap across subsystems. Do not wait for application-wide replacement before replacing an isolated service. Do not count bypassed entry points or unobserved execution as proof that a dependency is retired. Preserve the original firmware as a private verification reference, not an indefinite second production implementation.

For each retirement, distinguish executable code, data, initialization duties and intentionally retained resources. Scan for remaining references, including pointer tables and instruction-built addresses; retain unresolved computed references as obligations. Trap fetches from retired code and prohibited accesses to retired data during capability scenarios. Where feasible, build and boot an artifact with the retired implementation absent. If removal is not yet possible, record the remaining dependency rather than declaring full retirement. These checks establish independence within the declared scenario and artifact scope, not all possible executions.

### Composition placement and heap pressure

Use a simple contiguous composition layout during implementation. Do not fit subsystems into scattered retired-code holes or optimize early reservations from pre-link size estimates. Keep explicit address, overlap and admission checks; a contiguous layout does not waive correctness or permit overwriting live stock state.

**Reusing retired ranges.** When linked code no longer fits the contiguous reservation, owned code may take the range of retired stock code or of an excluded capability, on these conditions:

- Every entry into the range is refused at the entry, or its caller is changed. A refusal that stays inside the range keeps its bytes. The layout lists each of these islands, and the build refuses an overlap.
- A reference scan finds no other way in, and no retained code reads the range as data.
- No on-demand loader extent covers the range.
- An earlier image has passed on the camera with stop words in the range. Reuse starts with the image after it.

Defer space optimization until actual on-camera operation demonstrates a problem, not emulator measurements or projected image sizes. Record linked code, data and reservation sizes as facts without turning estimates into a packing prerequisite. This policy authorizes no camera operation; the camera-run procedure still governs each live run.

Measure demand and pressure in the particular heap affected by capture, playback or another exercised operation. Unused RAM elsewhere does not establish that heap's headroom. Distinguish transition-time stock-plus-Rust dual residency from the final composition after stock code is reclaimed, and report both scopes explicitly.


## Replacement contract

Each selected target has a versioned, machine-readable contract and a short human explanation. Develop its typed representation with the bounded computation pilot in #120, extending existing artifact/native-case contracts only where the running consumer needs it. #118 supplies an inventory and baseline, not a prerequisite schema or a second pilot-selection process.

Required information:

- Target identity: body, firmware, source/input provenance, replacement identity and compatibility or redesign mode.
- Owned capability: behavior moved into our code, explicit non-goals and accepted differences.
- Boundary: arguments/results, ABI, retained stock symbols, shared structures, device protocols and all known callers, callbacks and indirect references. Unresolved references remain explicit obligations. Code that switches a cache or invalidates the data cache keeps nothing on the stack and calls nothing.
- Lifetime: admitted initial states, task/interrupt context, synchronization, ownership, asynchronous completion, cancellation, repeated entry, teardown and host-loss behavior where applicable.
- Effects: permitted memory changes, device operations, persistent changes and resource budgets. Bounds cover the operation lifetime, not only an entry snapshot.
- Verification: independently grounded expectations, reproducible input generators and seeds, scenario selection, observation projections, timing bounds and negative controls.
- Evidence limits: unsupported engine/device paths, unmeasured hardware behavior, provenance class and the exact scope established by each check.
- Promotion: unresolved question, least-risk qualifying experiment, prerequisites and decision authority under existing governance.

Qualification maps existing execution diagnostics onto pass within scope, behavioral failure, blocked prerequisite and unknown/unsupported execution. A native `returned` outcome passes only if its observations satisfy the contract; `unknown_call` or `unsupported_instruction` prevents qualification when required execution remains unsupported. A known forbidden effect is a behavioral failure, not a missing-model excuse. Preserve the underlying runner status and diagnostics. Required blocked or unknown cases prevent qualification. Matching expected refusals can validate a negative case, but two matching failures do not establish successful capability execution.

### Power Services callback refusals

The Power Services leaf (`replacement/power_lifecycle`) admits a callback word before the entry that consumes it, and refuses an unadmitted word with -255. Stock does not check the word at two of those entries: `xm1_power_software_timer_start` (0x69b328) stores it unchecked and the tick enters it when it is nonzero at 0x69bf34, though the entry itself returns -255 when the timer service is uninitialized (0x69b358..0x69b35c) and -20 when no slot is free (0x69b400..0x69b404); `xm1_power_settings_set_text_producer` (0x6b00cc) is one unconditional store. `xm1_power_timer_irq_attach` (0x64e918) does refuse: it returns -30 for a source above 0x7a or a zero handler (0x64e954..0x64e978). The leaf admits a word where its entry resolves it; a word stored unresolved and entered later, as `xm1_power_software_timer_service_start`, the audio release message and the settings transfer callback do, is admitted only when the consumer resolves it. A stock word in image 4, 5 or 6 text, or an owned word registered through `xm1_power_owned_callback_register`, is admitted. Kernel interface slots are not callbacks: they are read from the kernel root and entered wi…

## Repeatable replacement loop

1. Select a whole subsystem behind a usable interface from the capability/dependency inventory. Prefer high feature leverage, observable behavior and bounded effects over raw function count. Use function-level units only where no usable subsystem boundary exists yet or as internal subsystem milestones. Name the target design and record each shim with its removal condition.
2. Establish original behavior, one interface contract and one scenario matrix, reading the [X-M1 decomp](../reports/xm1-decomp.md) first under its evidence rules, then original-binary execution and available hardware observations. Derive the contracts of every increment the subsystem needs at the start, in parallel; composition order constrains integration, not contract or implementation work. Record unsupported paths before implementing the replacement.
3. Implement the candidate's intended behavior in clean Rust as one subsystem artifact using the normal build, structured as a step toward the target design. Generated code is a candidate, not evidence of correctness. Keep shims separate from owned internals, with recovered addresses and layouts confined to retained interfaces. Preserve exact layout only where a retained consumer reads it.
4. Reuse existing leaf proofs as internal regressions, then run bounded component checks, effect guards and negative controls. An increment is a behaviour at the subsystem's boundary, not a stock function. It qualifies on the host: the stock bytes and the candidate run the same contract cases in the native-case runner or a host oracle, with expectations from the decomp and stock bytes. A per-function comparison is acceptance only for a function a retained caller enters; internals are accepted through the boundary scenarios of step 5. Reduce failures to reproducible counterexamples.
5. Qualify the actual integrated subsystem at its interface and through device-driven system scenarios, including entry, repeated use, cancellation and handback. The full-system stock-versus-owned comparison runs once per subsystem cutover, on the packaged artifact with every increment, not once per increment; a difference is localized by staging subsets of increments. An increment gets its own full-system comparison only when its contract cannot be checked on the host. Keep injected-state probes separate from reachable-state acceptance.
6. Maintain one subsystem acceptance matrix. Run affected scenarios during iteration and the existing complete candidate matrix before qualification or live promotion. Compare timing changes by semantic ordering, required synchronization edges and grounded deadlines, not instruction-count equality. Review intentional differences rather than weakening comparisons or re-recording baselines to manufacture agreement.
7. Request the least-risk human or hardware check that answers a named remaining question. Apply the existing camera-run procedure independently of task completion.
8. Record the scoped decision, integrate the candidate and update the capability/dependency inventory and the shim register. Remove obsolete production paths and each shim whose removal condition is met, and select the next subsystem from exposed dependencies.

Reuse [Emulation.CheckpointKey](../emulation/Emulation/CheckpointKey.hs) for retained-engine guest-state, procedure and route identities (E-XM1-EMU-CHECKPOINT-KEYS-150), and FujiMod's shared [BootIdentity](../emulation/fujimod-xm1/src/checkpoint.rs) for its [boot checkpoints](../emulation/README.md#ram-push-bridge-on-fujimod). Invalidate checkpoints when initialization, executable memory or dependency assumptions change; startup changes require cold-boot scenarios. From-reset observations may restore only a zero-instruction initialized-reset checkpoint before attaching their observers. Qualification must exercise the packaged artifact and installation/boot path being claimed, not only a separately linked component.

### Landing

Firmware code lands on `main` only when it is linked into an image that runs in the emulator and a scenario at its subsystem boundary exercises it. Until then it stays on its topic branch. Host tooling, reports, the shim register and tests land as before. Code that landed before this rule stays.

### Review and reruns

Replacement work that runs only on the host or emulator gets no independent review before its runs or before a ledger record cites it. One technical review covers each subsystem cutover at merge, by a reviewer who is not its author: the reviewer reads the diff, contract and qualification result together, fixes small findings in place and lists them, and returns to the author only findings that change behavior or evidence scope. `//tests:research-contracts` carries the mechanical checks on citations and records. Emulator runs are host work: rerun, extend or replace a run as needed and record the run a claim rests on. Bytes bound for the camera keep the [camera-run procedure](07-governance-and-handoff.md#3-camera-runs).

## Automatic verification

### Compatibility and redesign

Compatibility targets compare original and replacement results at the consumer boundary: outputs, errors, externally visible state, artifacts, effects and required ordering. Ignore internal function layout and scratch registers except where they are part of the actual ABI. Define observation normalization explicitly and reject unexplained differences.

Redesign targets define intended behavior independently of the candidate and preserve compatibility checks for unaffected behavior. Correct known stock defects rather than copying them to satisfy a stock comparison. The remaining reproduction edge determines which interfaces and dependencies still constrain the replacement.

Record each deliberate correction with the firmware-bound trigger, original behavior, intended behavior, remaining retained boundary and signs that a consumer depends on the defect. If such a dependence appears, fix the consumer or recreate the old behavior at a named compatibility shim with a removal condition.

[Intended differences from stock](../docs/differences-from-stock.md) lists every one in a line, across the units.

The [general-heap correction table](../reports/general-heap-cutover.md#declared-corrections-and-caller-evidence) applies this form to checked calloc multiplication, oversized resize locking, capacity rejection before locking, invalid-pointer refusal and fixed-pool trim. Zero-size resize preserves the pointer with the selected backend. Caller evidence is bounded to the X-M1 1.50 image-4/5/6 direct-call census and named graphics/Wi-Fi clients; unresolved computed callers remain final-pass obligations.

When an original or emulated path hangs but its intended functionality is known, qualify that functionality against the intended contract. An equivalent test may cover shared behavior while the original failure remains tracked; it does not establish that the original screen or path works.

Timing, image-quality and numerical tolerances require their own evidence; instruction counts are not physical latency.

Exercise boundary values, invalid inputs, repeated operations, resource exhaustion, cancellation and relevant completion orderings. Scheduling exploration is bounded and reports the explored domain; it is not a proof over every interleaving. A plausible deliberately incorrect implementation must fail the pilot's oracle. Expectations must not be derived solely from the candidate implementation.

#### Task-43 intake corrections, X-M1 1.50

The owned saclac driver corrects two accepted defects at the retained queue-43 boundary. A command payload longer than its parameter block reaches an unbounded copy in stock at `0xf01c14..0xf01c28`. The owned driver releases the received block, calls stock's fault reaction `0xf46c20`, and neither copies nor dispatches that message. A failed receive calls the fault reaction in stock at `0xf01bf8..0xf01c04`, then dispatches the stale receive scratch. The owned driver calls the same fault reaction and receives again without copying or dispatching stale data. The command producers, shared block layouts, engine A and stock machines remain retained boundaries. No consumer dependence on either defect has been observed; that is not a claim that malformed messages cannot reach the queue.

#### Lens child corrections, X-M1 1.50

The owned live lens child corrects the refused Command2c reply at the retained queue-50 boundary. When the `0x4211` send is refused, stock's handler `0xf033b4..0xf033f4` calls `0xf15000(-98)`, whose reply entry `0xefb654` takes its third argument from the word at `0x169d388` (`0xf15034..0xf15048`); Command2c's payload is 8 bytes, so that word is left by an earlier message. The owned child replies -98 with a zero third word and prepares no record. The reply entry `0xefb654`, the lensdc sender `0x76ffec` and Command2c's client callback remain retained boundaries, and that callback is the only reader of the third word. A client that reads the third reply word as a value of this command would observe the difference; none has been observed.

#### Saclac shared-layer corrections, X-M1 1.50

The owned saclac shared layer corrects two accepted defects. The lens synchronization (`0xf472bc`) posts lensdc operation 0x4217 through `0x76f660`; stock discards the post's result at `0xf472e4` and waits at `0xf472f4`, so a refused post blocks the calling task forever. The owned synchronization returns the refusal without waiting, and the owned caller returns it to its task boundary, whose fault reaction is the intake corrections' `0xf46c20`. The capture window (`0xdca798`) returns no variant where stock loops at `0xdca8a4` after the compare at `0xdca87c`: the conversion selection `0x73958c` returns 255 for a scaled mode and aspect with no variant, so the stock loop cannot make progress. With the 1.50 tables the case cannot arise, because `0x73946c` maps modes 1..7 to rows 0, 1, 2, 4, 5, 3 and 6 of the table at `0x817478` and every pair the `SCALED` table admits has a value there. The retained lensdc post and the conversion and capture-window tables remain retained boundaries. The stock callers of the synchronization, `0xf170a0` (ShotSequence) and `0xf30ed4` (Controllers), have no error path and ignore its outcome. No consumer dependence on either defect has been observed.
#### Measurement-round corrections, X-M1 1.50

These are source-inspected contracts, not stock-execution or camera evidence. The
decomp reference is x70view commit `55436fc85c0560dd252b0410af6f2427fe198cd3`;
the address-level claims below were checked against the X-M1 1.50 image bytes.

| Trigger | Original behavior | Intended behavior | Retained boundary and dependency evidence |
| --- | --- | --- | --- |
| A timing class other than 2, 3 or 5 cannot supply a frame interval. | `0xfa95a8` enters `0x1005f60`; `0x1005f90..0x1005fa8` and `0x1005ff4` return 133 without writing the output. In `0xf32bc4`, the output at `[r11-0x38]` is unwritten: `0xfea7bc`/`0xff5690`/`0xff6fc0` write only the timing at `[r11-0x3c]`, and the history load starts at `[r11-0x34]`. Stock appends that undefined stack word at `0xf32c00..0xf32c28`, or shifts then appends at `0xf32c2c..0xf32c54`, and stores 48 bytes through `0x758028` at `0xf32c68`. | Do not append or write the history when the interval is unavailable. Preserve its count and previous values. | Shared interval history `0x9198b0`, count halfword at +40. The rate layer reads it through `0xfa964c` (`0xfa95b8`) and clears it at `0xfa89cc`. Those readers can observe one fewer entry; none supplies meaning for the undefined word. Runtime dependence on the discarded residue remains unmeasured. |
| An auxiliary channel's accumulated count is zero. | The unsigned division at `0x4d978` enters `0x43614` and the supervisor trap at `0x43604` for divisor zero. | Use mean zero for the empty channel, allowing the remaining channels to be processed. | Auxiliary publication and subsequent ratio bands remain the consumer boundary. A zero ratio divisor is **not** corrected: `0x89bed0` returns all ones for nonzero dividend and zero divisor, and zero for zero dividend and divisor. The owned ratio preserves its low word `0xffffffff` or zero, including unsigned wrapping band arithmetic (`0xf382f4..0xf3832c`, `0xf38340..0xf38390`, `0xf383e0` onward). No consumer dependence on the empty-channel trap has been demonstrated. |
| A source collection averages all four segments after the publication was withdrawn. | `0xf396f0..0xf39718` writes the summary and means pointers and strength but leaves the publication's first word unwritten. | Publish flag 1 for fresh, kept and averaged publications; flag 0 when withdrawn. Continue updating the stable summary and means buffers even when one empty, unweighted segment withholds a new publication. | The 16-byte publication names summary `0x16c05a4` and means `0x16c0622`; a fresh publication aliases both pointers to the summary (`0xf38cb8..0xf38cd4`), a kept one names both buffers (`0xf38d0c..0xf38d38`). Readers `0xf22b08`, `0xf2cf44`, `0xf3b13c`, `0xf3b8f0`, `0xfa3bac` retain the published summary pointer, so partial updates remain visible without changing the old strength. No dependence on an invalid flag accompanying new pointers is established. |
| The source's capture-window helper declines scaling. | `0xdca798` returns without writing its two-word output when the mode/aspect is unscaled or unrecognized. The unchecked source calls at `0xf388b0` and `0xf38e80` pass stack output words that were not initialized. | Initialize both words to zero before using an unscaled processing request; preserve the owned scaled-window result. A missing configured variant stops processing rather than fabricating a scaled window. | The exported 63-halfword processing summary and its retained publication readers remain the boundary. This is a defined-output correction, not equality to meaningful stock stack residue. |
| Program adjustment declines to choose a program. | Selection can return without storing its output. Initializations (`0xf33b08`, `0xf3415c`, `0xf3486c`), the live preliminary selection (`0xf373f4`), table publication (`0xf35f40`) and S1 focus (`0xf24900`) pass stack output slots with no defined prior value. Final request selections (`0xf3754c`, `0xf25024`) instead write a persistent request's +0xb0 word. | Represent no choice explicitly. Keep the record's stored program for the undefined stack-output cases; preserve the previous request program for the persistent-output cases. | Program adjustment and the calc1 request program remain retained boundaries. The no-choice result is distinct from choosing program zero. No retained caller supplies or depends on a defined previous value for those stack slots; runtime dependence remains unmeasured. |

Invalidation is not a blanket first-word clear. `0xf32a48` clears acquisition
block +4 (`collected`, `0xf32a98..0xf32ab0`), search +0
(`0xf32ac8..0xf32ae0`), auxiliary publication +12 (`published`,
`0xf32b00..0xf32b28`), source publication +0 (`0xf32b4c..0xf32b68`) and
focus result +0 (`0xf32b88..0xf32ba8`). Other fields remain intact.

The release always names its copy buffer in acquisition block +0x48
(`0xf3510c..0xf35114`). Only configuration `0x4a07` enables the preceding
`0x1150`-byte copy from `0x5ffec1b4` to `0x5ffb6120`
(`0xf35090..0xf3509c`, `0xf350f4..0xf35108`).

### Mechanical work

Follow the existing [implementation and build policy](../docs/principles.md#implementation-and-build). The new work is a pinned Rust native build interoperating with the established C/Clang infrastructure, not a replacement build system. Qualify `no_std`, `core` and compiler-builtins provenance, panic behavior, linking and the float ABI at each retained boundary; a target name alone does not establish stock ABI compatibility.

Automate artifact extraction and identity checks, reviewed binding generation, linker assertions, candidate translation, compiler configuration runs, bounded input/sequence generation, original-versus-candidate execution, effect checking, counterexample minimization, regression selection and readiness reporting. Cache only with keys covering source, contract, toolchain, engine, fixtures, checkpoint and comparison policy. Preserve diagnostics for failed or incomplete runs under ignored private storage.

Dependency discovery combines static references and runtime observation. Direct-call graphs alone miss indirect calls, aliases, DMA and initialization dependencies. Tools report unresolved edges instead of recursively guessing or declaring a closed graph. Bound work queues and execution attempts; do not introduce camera retries.

Use existing native-case and verify-candidate infrastructure. New full-system work targets pinned FujiMod under [the migration direction](../emulation/README.md); retained gates remain in force until their separately reviewed cutover. Missing coverage creates a named prerequisite, not permissive stubs or a new competing runtime.

### Independent evidence

A candidate and its emulator model cannot be each other's only oracle. Ground model extensions separately in X-M1 source or hardware evidence and retain comparison with the unmodified firmware. Pin engine changes separately from candidate changes, and rerun qualification after either changes. Differential agreement in one model does not establish silicon fidelity.

Respect the [native runner's admitted execution subset](../emulation/README.md#outputs-and-limitations) and [target CPU evidence](../docs/principles.md#scope-and-evidence). Missing support for an evidenced instruction creates an engine qualification task. Isolated native-case success does not establish scheduler, DMA, cache or peripheral correctness.

## Human verification and promotion

Prefer automated checks, then a human emulator check, then a bounded RAM trial, then SD boot, then internal-flash deployment. These are evidence methods, not an automatic progression or a single confidence score.

| Method | Question it can answer | Limitation |
| --- | --- | --- |
| Automated host/emulator checks | Reproducible bounded behavior, effects, lifecycle and regressions | Limited by cases, contracts and model fidelity |
| Human emulator check | Visible behavior, interaction and usability | Adds no physical timing or unmodeled hardware evidence |
| RAM trial | Behavior on the body after stock initialization | Volatile placement does not prevent persistent or harmful hardware effects |
| SD boot | Candidate startup and operation through the admitted card route | Does not establish internal-flash startup or general recovery |
| Internal flash | Persistent deployment and its boot path | Not inherently better algorithm evidence; requires separate update/recovery prerequisites |

A target's promotion request names the question, exact candidate, existing evidence, missing prerequisites and expected observations. Reuse applicable evidence only while its inputs and assumptions remain valid. Do not require hardware on every source revision or flash merely to close a software milestone.

The [camera-run procedure](07-governance-and-handoff.md#3-camera-runs) owns operation classes, authorization and review. The future orchestrator stops at those boundaries rather than authorizing its own promotion.

Power, lens-motor, shutter, flash-charge and other potentially damaging driver replacements require a subsystem-specific safety contract before a first-run plan is discussed. Cover sequencing, timing, feedback, limits, interlocks and failure handling. A register/value allowlist grounded in stock traces can support that contract, but observed writes are not safe independently of state and ordering. Review the first-run plan separately without relabeling all driver work as Invasive. Emulator-only pending suitable instrumentation or hardware evidence is an admissible outcome.

Track three distinct startup milestones: replacement startup in emulation; replacement startup on hardware through a qualified route; and persistent internal-flash deployment. A RAM payload inheriting stock startup establishes none of these by itself. Hardware startup needs an available route; [SD repair #85](https://github.com/skeet70/latent-image/issues/85) blocks treating the card route as available. Governance approval does not create a boot route, and flash is not a substitute for a missing lower-risk experiment.

### Composed images and camera sessions

Host qualification is per subsystem; a camera session is not. A session starts with the largest composition that is worth trying and falls back on failure, instead of confirming small, isolated steps one by one.

- **Largest first.** The session carries the largest frozen composition whose emulator gates pass.
- **Frozen prefixes are the way back.** Every composition is built as a chain of frozen images, each containing the one before.
- **The readings choose the next image.** After a failure, the image that runs next is the one below the stage the readings name. If no reading names a stage, the middle of the remaining chain runs next. The fault lies between the largest image that passed and the smallest that failed.
- **Diagnostics stay in.** A composed image keeps the observations of all images it contains, so that a failure names its stage.
- **Stock entries are declared.** Owned code in an image that still holds stock code calls stock only through entries that the image declares. The link checks this.
- **Stock's share is recorded.** Each session's record states stock's share of the executed instructions of its images, from full counts.

**First use of a mechanical or high-energy output.** An image that drives such an output for the first time contains nothing else that has not passed on the camera. This covers the shutter, a lens motor, the flash charger, sensor cleaning and the release of the power hold. A first use is the first time owned code chooses an output's action or its parameters, or stores to the output itself. A fixed request in answer to which stock's own task decides the move is not one. The image gets a start of its own. Several such starts may follow each other in one session, each only after the one before has passed. The subsystem's safety contract, the independent review and the maintainer's go stay as the [camera-run procedure](07-governance-and-handoff.md#3-camera-runs) requires them.

Persistent deployment retains the existing flash-boot gate and boot-path prerequisites. A replacement may preserve stock menus; if its accepted behavior eventually requires a different gate, propose a separate reviewed governance change. Host/emulator development can continue while physical startup or deployment is blocked.

## First implementation wave

### Qualification contract and capability inventory

In #118, inventory existing mechanisms and evidence, create the coarse capability outline, and capture the iteration baseline described below. Use existing records; unknowns are valid inventory entries. Pilot issues own their exact target selection. No new runner, schema or whole-camera recovery is required to complete #118. [The replacement inventory and iteration baseline](../reports/replacement-inventory-baseline.md) owns the recorded outline, entry points, fixed workload and comparison protocol.

### Native build and retained-service boundary

#119 qualifies the Rust build/ABI contract using the current C/Clang path as a reference. Cover pinned cross-toolchain integration, `core`/builtins, panic behavior, emitted ISA, actual calling convention, stack alignment, preserved state, linking and runtime dependencies. Bounded execution and negative controls establish this contract without waiting for installer publication or a stock service scenario. The qualified interface and facts are in [`replacement/toolchain`](../replacement/toolchain/README.md) and [`replacement/abi`](../replacement/abi/README.md).

#123 separately qualifies Rust execution through the existing installer and a grounded retained-service call, including publication, task context, effects and lifecycle. Reuse current probes/features where possible. Extend [#71](https://github.com/skeet70/latent-image/issues/71) infrastructure without claiming its AF-specific gate. #120 depends on #119 only; #123 can proceed alongside #120 after #119, reusing contract conventions as they emerge.

### Bounded computation replacement

Use the area-3 record validator at `0x006a84d4` as the proposed bounded target, subject to confirming its existing documented input/closure contract in #120. Its [hardware-grounded native cases](../emulation/README.md#stock-native-case-150-area-3-record-validation) anchor accept/correct/reject behavior and correction effects. Keep this pilot host/emulator-only: integration into the custom-setting save path would require separate persistent-storage acceptance.

Implement the Rust candidate and the minimal executable contract/runner integration together. Exercise existing cases and deterministic mutations: all 352 protected-data single-bit flips and 61,776 distinct two-bit flips for a selected valid record. This exhausts those mutations for that record, not all record values or parity-field corruption. Add separately specified record and parity-field cases with independent expectations. If using stock writer `0x006a8484` to generate valid records, ground its own contract first; it supplements rather than replaces the hardware-derived cases.

Acceptance includes observable effects, ABI preservation, reproducible inputs, refusal of unsupported execution, rejection of a plausible faulty candidate and a reduced counterexample that retains its preconditions. Translation tools can assist recovery or candidate production; their output is not an oracle. Apply the publication policy above.

### User-visible ownership pilot

#121 inspects the existing recipe-bank UI and selects the smallest missing ownership or development-workflow increment. Reuse existing rendering, input and lifecycle evidence; do not build a duplicate browser or force a rewrite of existing C. The increment should demonstrate new Rust-owned behavior or an exercised behavior-preserving refactor without rediscovering stock hooks. Selection names the concrete gap and expected iteration benefit.

Bound the selected interaction to read-only effects over its complete entry/navigation/exit call chain. Exclude new setting application, persistent writes, capture and a complete UI redesign. Use [#80](https://github.com/skeet70/latent-image/issues/80) as a design reference, not an implicit expansion of that issue.

Final qualification depends on #120's demonstrated runner and #123's integrated boundary, plus the baseline in #118 for the comparison. Boundary research can proceed after design acceptance. Acceptance exercises the packaged candidate with device-driven emulator input, repeated entry/exit, cancellation, resource/effect checks and a human emulator assessment; hardware qualification remains separately scoped.

## Iteration baseline and first-wave decision

#118 establishes a baseline before pilot implementation changes the measured workflow. Recipe-bank and Classic Chrome records supply historical build/verification paths, retained interfaces and examples of firmware-specific investigation. Record effort or timing only where measurements exist; missing history remains unknown.

Choose one bounded existing feature change or behavior-preserving refactor as the comparison workload, with expected behavior and reproduction steps fixed before measurement. Measure source-change-to-emulator-result time, manual steps, firmware-specific edits and interfaces/artifacts that must be understood. Separate build time, execution time and investigation effort, and record cache state, toolchain, machine and engine identity. The baseline run is host/emulator work and does not require repeating historical camera experiments. The [recorded baseline](../reports/replacement-inventory-baseline.md#5-baseline-measurement) and [repeat protocol](../reports/replacement-inventory-baseline.md#6-comparison-protocol-for-121-and-the-first-wave-checkpoint) own the selected workload, measured numbers and comparison rules.

Repeat a comparable workload after the first wave. Report confounding differences instead of presenting cold-versus-warm caches or changed hardware as development gains. Assess whether the refactor required rediscovering hooks or changing integration contracts, not merely whether it passed.

After the pilots, record one decision in #117: continue, change approach, defer a subsystem, or pause. Use measured iteration cost, qualified capabilities and exposed dependencies to select the next work. The checkpoint evaluates the approach; it does not require re-justifying the platform objective or immediate feature payoff from the validator pilot.


## Existing work and subsequent targets

The epic coordinates rather than duplicates [FujiMod migration #97](https://github.com/skeet70/latent-image/issues/97), [emulator boundaries #51](https://github.com/skeet70/latent-image/issues/51), [timing calibration #53](https://github.com/skeet70/latent-image/issues/53), [AF candidates #109](https://github.com/skeet70/latent-image/issues/109), and [cardless AF/capture #113](https://github.com/skeet70/latent-image/issues/113). Their existing acceptance remains independent. In particular, a generic replacement framework cannot waive post-admission storage and ownership obligations.

After each pilot, rank newly exposed targets by capability leverage, dependency retirement, verification cost and risk. Keep a small ready queue with explicit prerequisites; do not pre-create an issue per recovered function. #127 owns that ranking and queue from the [current ownership and retirement view](../reports/replacement-inventory-baseline.md#8-current-ownership-and-retirement-view). Later milestones cover application-wide ownership, service/runtime retirement and alternate-boot full replacement, followed by separately qualified persistent deployment if desired.

## Review and handoff

The maintainer accepted the reviewed design; record that decision in the epic and schedule child issues according to their dependencies. Subsequent changes to completion scope, effect boundaries or promotion rules require explicit review. Keep this document and the linked issue bodies consistent.

Measure progress by qualified capabilities owned, retained dependencies retired or still unresolved, reproducible counterexamples, and time from source change to scoped verification. Track emulator, human and hardware qualification separately. Function counts and generated source volume do not establish replacement progress.

A handoff names the selected target, current contract and candidate, executable reproduction commands, scoped outcomes, unresolved dependencies, next permitted host action and any separate promotion decision. Durable research claims use the existing evidence ledger; design acceptance adds no new research evidence.
