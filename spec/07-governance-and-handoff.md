# Governance, camera runs, and handoff

## 3. Camera runs

### 3.1 Procedure

This is the whole process for any camera operation.

1. **Model:** implement or adjust the operation in `//transport:camera` with its bytes built internally, pass the host tests and the offline rehearsal, and commit. Clear the gate its class sets in section 3.2.
2. **Owner:** confirms in chat, with a go for this run or a standing confirmation in section 3.4 that covers it. For H3 the go names the operation and the image or payload digest; it is per run unless a standing confirmation names that operation and digest.
3. **Owner:** puts the camera in the mode the operation needs, for example jig mode, and leaves it attached. **Model:** runs the single command, e.g. `devenv shell -- bazel run //transport:camera -- end-setting`. The command picks the one connected `04cb:ff80` device, journals every outgoing byte before sending it, writes its output under `private-data/sessions/` and prints the result, which the model reports in chat.
4. **Owner:** exits jig mode, power-cycles, takes a shot and plays it back, and tells the model the result in chat, with photos or logs only if something looked wrong. For a payload in owned RAM the power cycle is a battery removal, which also ends the payload (section 3.4).
5. **Model:** keeps the session record under `private-data/sessions/`. At a milestone or decision it records the result in the relevant report, posts it to the GitHub issue under [issues and comments](../docs/principles.md#issues-and-comments), records a durable research claim in [the evidence ledger](../docs/principles.md#evidence-ledger), and commits.

A failed or stopped run needs no cleanup record. Fix the code, rehearse, commit, and go back to step 2.

### 3.2 Operation classes

| Class | Examples | Before the run |
| --- | --- | --- |
| H0 host only | Firmware parsing, emulation, synthetic tests, source inspection | Nothing. Work on an emulated camera is H0. |
| H1 read or query | USB enumeration, identity query, bounded config reads | Owner's go or a standing confirmation. |
| H2 temporary state change | Debug flag, RAM payload, a read whose request is staged by writing camera RAM, ordinary focus/capture control over USB | Owner's go or a standing confirmation naming the operation. New mechanism bytes: one independent review. A content-only revision of a reviewed RAM payload: the mechanical payload check, the emulator run and the owner's visual check instead. |
| H3 persistent state | End Setting, firmware update, configuration, calibration or boot writes | Owner's per-run go naming the operation and digest, or a standing confirmation that names both; one independent review of new bytes; a flash image boots to the stock menus under `//emulation:flash-boot-check`; no boot-path prerequisite is open. |
| Invasive | Physical debug pins, opening the body, intentional recovery testing | Discuss a plan with the owner first. |

Classify by camera effect, not USB direction. A routine named `read` can modify a debug flag; an observation query still sends requests.

Mechanism is the installer, rendezvous, hooks, host operations and any code that runs outside the payload's allocation or redirects stock control flow. Content is payload code and data that the mechanical payload check confines to the allocation and allowlisted calls; a revision that changes anything else is a mechanism revision. Independent review runs alongside the emulator run and the owner's visual check, and the live run waits for all of them. Host-only, read-only and research work gets no independent review unless it becomes the basis of an H2 or H3 decision; firmware replacement's merge review is in [its review and rerun rules](11-incremental-firmware-replacement.md#review-and-reruns).

For the RAM push the mechanical payload check is the bank ELF allowlist check `//host/firmware:check-bank-allowlist`, which every relink runs against `menu/recipe_bank_allowlist.json`; the review record is `transport/ram-push-review.json`, and its pre-go gate tests are `//transport:ram-push-review-verdicts` and `//transport:ram-push-review-bytes` with `//transport:ram-push-reviewed-build-check`; the emulator run is `//emulation:xm1-viewer -- --ram-push-e2e` ([transport README](../transport/README.md#ram-push-review-record)).

### 3.3 Standing rules

- Camera code exposes only closed operations with internally built bytes. It has no raw command path, never retries, and stops on any unexpected reply, status or disconnect.
- Do not write guessed values into configuration offsets, GPIOs, regulator registers, lens command mailboxes or boot controls.
- Never restore another camera's dump onto this body. Keep this body's calibration backup in two verified locations; it exists for the 1.00 adjustment area (E-S03-DURABLE-PRESERVATION) and the 1.50 adjustment area (E-ADJ-BACKUP-GAP-READ-150).
- Do not deliberately corrupt the owner's only camera to prove recovery.
- After unexpected camera behavior, stop camera runs and describe it to the owner. Host work continues. A freeze may allow the diagnostic below.

**Freeze read.** The owner set this rule on 2026-12-06, after B3R, where a freeze left no state to read.

- The run's emergency stops and hard cut deadline take precedence. Cut when either requires it, even if a read, verdict, cleanup or host confirmation is pending. The owner does not wait for the model or the terminal to acknowledge the cut.
- A diagnostic is allowed only on the existing authorized USB attachment while the run's read grant is open and the transport is known idle. Skip it after detach, a failed read, a pending transfer or loss of authority. Never reconnect or wait for pending work to clear for a diagnostic.
- Make at most one read-only attempt using the freeze plan declared in the run's stop rules. Use the operation's own record, state or pre-read plan, rehearsed offline. The attempt ends by the transport timeout or the cut, whichever comes first. No retry or other command follows.
- BIG45 and RTB4 use their reviewed attachment-bound reader for the diagnostic. Stop revokes further USB work. A diagnostic, failed read, or uncertain stop cannot admit another stage or authorize a restore read; require the run's independent attachment closure evidence and its authorization before any further attachment.
- Record the capture, failure or skip reason after the cut if needed. A diagnostic capture is not a normal receipt. This standing rule covers an H1 diagnostic inside an existing grant, not a new attachment or a new operation.

### 3.4 Standing confirmations

The owner may grant in chat a standing confirmation for a named H1 operation, a reviewed H2 operation or an H3 operation. Since 2026-12-07 a confirmation covers an H3 operation only if it names the operation and the image or payload digest it covers, and H3's other conditions in section 3.2 still apply. It is recorded here with its date, scope, conditions and lapse, and while it holds the model runs the covered operation without a per-run go. No confirmation below names an H3 operation.

**Read grant.** Granted on 2026-10-16 (E-CAMERA-READ-GRANT-150). While the owner leaves the camera attached over USB, the model and its subagents may run the read-only H1 operations `read-ram` and `read-config`. Every other operation, including `commit-f7-*` and `ram-alloc`, `ram-push`, `ram-unload` and `ram-free`, needs a go under section 3.1 or a standing confirmation below that covers it.

- `read-ram` refuses windows outside DRAM `[0x00000000,0x20000000)` and its alias `[0x40000000,0x60000000)`; peripheral, ROM and unmapped reads are not covered by the grant.
- Each run keeps its journal under `private-data/sessions/`. A refused, uncertain or unexpected result, a disconnect or any reported change in camera behaviour stops further reads until the owner is told, apart from the freeze read of section 3.3.
- The grant lapses when the owner unplugs the camera or withdraws it in chat.

**`press-key` on body B.** Granted on 2026-12-06 and widened by the owner the same day to any reviewed binary. While body B is attached over USB, the model may run, without a per-press go, any `press-key` binary that an independent review approves, with every key that binary offers and any hold it accepts, on any screen, including confirming setting values. The review chain so far:

| Reviewed head | Binary | Keys offered |
| --- | --- | --- |
| `470bc2fbc` (`agent/KeyPress`) | `4d96ba119d1b80d32acff7324c211b782286c6685f214cfa58447a654d56ea22` | `menu-ok`, `up`, `down`, `left`, `right`, `disp-back`, `half-press` |
| `887a4a61d` (`agent/KeyPressInstalled`) | `584b38ce032757de37efd7e500ad150956a9179c354dddd3f27f37d203f0a4bb` | the same seven, also with a RAM push installed |
| `c8f043bf9` (`agent/KeyPressKeys`) | `0ce407609326fa0a275c77c8f2f746f2e61ea10e85def643c1f91aeed96a12f6` | the seven, `shutter`, `play`, `q`, `fn`, `movie`, `subdial-push`, `dial-up`, `dial-down`, `subdial-left`, `subdial-right` |

- Excluded: selecting or confirming the firmware update.
- The owner chose to cover menu items the camera writes to area 3 or the card at once, which a battery removal does not undo: CUSTOM SET, CUSTOM RESET, FORMAT, image delete or protect, and reset items. This covers pressing keys only; the H3 operations in section 3.2 still need a per-run go.
- Conditions: a webcam frame before and after each press, and no press while the current screen cannot be read from the frame.
- A nonzero exit, any press or release status other than 0, a missing "callback slot and output descriptor restored", a disconnect or a freeze stops presses until the owner is told.
- Ending: battery removal, then the 12-of-12 pre-read.
- Lapse: when the owner unplugs the camera or withdraws it in chat. A binary without an approving independent review is not covered.

**Reviewed H2 operations on body B.** Granted on 2026-12-06 as an extension of the `press-key` confirmation, with the same lapse. While body B is attached, the model may run any H2 operation, such as a RAM push or `ram-session experiment`, without a per-run go when all of these hold:

- An independent review record approves the exact head, and in the same session a payload gate or equivalent binds the bytes to it, with every digest the go text names matching.
- The operation's emulator e2e receipt passed. The model checks it; the owner waived his own receipt inspection.
- The operation's go text is followed in full: its gates, including the G1 pre-read in that boot, its live-manifest comparison, its stop rules and its ending with battery removal and the closing pre-read. The owner accepts the residual risks it states.
- The number of RAM-push sessions per boot follows the operation's test design; the owner removed the one-per-boot limit.

Still per run, because no standing confirmation names them: H3 operations (firmware, configuration or calibration writes, End Setting), any H2 operation without an approving independent review, and new mechanism bytes until that review approves them. The owner does the steps that need hands, such as the battery removal. The trigger is `press-key`, with a reviewed binary that runs with a RAM push installed (`887a4a61d` and later in the chain above), for the experiments review `887a4a61d` admits: those that hook the dispatcher `0x00bfb028` and whose publications and runtime leave the publication and transport paths intact. For any other experiment the owner presses the key physically.

**Session ending.** The owner decided on 2026-10-25 that a session ends by removing the battery and confirming the original bytes with a read after reboot. Software unload and switch-off are optional and no run requires either. An orderly switch-off commits the ordinary settings in area 2 (E-AREA2-WRITERS-150) and a battery pull does not, so a setting a payload changed persists only after a switch-off. The owner reports that battery removal has always restored the pre-RAM-push state fully, and that manual unloads and warm switch-off power cycles work but cost extra work for no value.

## 4. Collaboration

Agents may be spawned with the models listed in [AGENTS.md](../AGENTS.md). Split work by workstream (transport, firmware analysis, boot/recovery, emulation, AF experiments) when that helps; one agent can hold several. Independent review follows section 3.2, and an agent must not review its own change.

Gate acceptance is a recorded decision linked to evidence and its limitations; it is distinct from task completion. Use [GitHub Issues](https://github.com/skeet70/latent-image/issues) for open gate tracking. Completed decisions remain in Git history; retain their technical findings and limitations in the relevant reports and evidence ledger.

A task that establishes a research result states what was established and on which firmware/input, how to reproduce it, its evidence label, and what remains open. Avoid arguments from sibling-camera similarity alone; caller tracing, address mapping and behavior establish the X-M1 contract.

## 14. Development loop after G5

1. Propose one change and its experiment.
2. Run the relevant stock and candidate fixtures in emulation; clear the section 3.2 gate for the candidate's bytes.
3. Load the reviewed artifact, run the bounded experiment and collect evidence through the [procedure](#31-procedure).
4. Remove the temporary change through the known path and confirm normal operation.
5. Analyze speed and accuracy; record accept/reject and why.

Keep a known-good runtime build alongside every candidate. A known-good payload is a rollback artifact, not a guarantee it can execute after arbitrary corruption.

## 15. Stopping rules and alternative paths

| Finding | Next action |
| --- | --- |
| Public tool is incomplete | Inventory missing pieces; implement the smallest needed component or continue from accessible firmware/RAM evidence. Do not wait indefinitely for private code. |
| Service mode lacks usable preview/AF | Map the mode transition and possible transient instrumentation route. Continue host work; do not claim a working AF loop. |
| No owned RAM or justified entry mechanism | Stop live injection. Continue static analysis and emulation. |
| Recovery requires unknown persistent settings | Keep recovery at its current evidence level; do not set guessed flags. |
| AF is executed mainly in an inaccessible DSP or fixed-function block | Determine whether host CPU controls tunable parameters or scheduling. If not, report the specific limitation. |
| The lens or sensor dominates latency | Reassess achievable gains from reduced travel/samples; stop pursuing arithmetic-only optimizations that cannot matter. |
| A learned predictor cannot meet target latency | Reduce inputs/model, distill into a small calibrated predictor, or retain a conventional controller. |
| Performance improves only by losing accuracy | Reject or explicitly scope an optional trade-off; do not call the original goal met. |
| Emulator passes but hardware diverges | Capture and model the earliest divergent input/state. Avoid adding unconditional-success stubs. |
| Unexpected persistent or hardware effect | Stop camera runs and tell the owner. Host work continues. |
| Persistent installation is too risky | Deliver the proven temporary implementation and its operational limits. |

## 16. Final handoff requirements

The project is ready to hand off when a fresh agent can answer these questions from the repository:

1. Which exact body, firmware, lens, and tool versions are supported?
2. What actually improved, under which measured conditions, and with what uncertainty?
3. Which functions, callers, memory regions, and device operations were verified?
4. Which pieces were simulated or stubbed, and what has never been observed on the camera?
5. How does the camera return to stock behavior after a normal session, a host failure, or a payload crash?
6. What recovery failure classes are demonstrated, and what data is missing from backups?
7. What commands reproduce the offline tests and the accepted on-camera experiment?
8. Which persistent changes, if any, were authorized and performed?
9. Can the resulting feature be used for ordinary untethered photography, and how is it activated?

Deliver source, lockfiles, manifests, tests, private-data access instructions, benchmark results, known limitations, and a concise operator guide. Do not rely on an earlier chat turn to communicate a critical address assumption, activation procedure, or recovery limitation.
