//! Offsets in the two state blocks. Core 0's block holds the configuration, the lamp's level and owner, and the
//! words both cores share; core 1's block holds only its own stream.

use xm1_trace_wire::witness_progress;

const _: () = assert!(witness_progress::LAMP_LEVEL == witness_progress::BASE + core0::LEVEL);
const _: () = assert!(witness_progress::LAMP_STORES == witness_progress::BASE + core0::STORES);
const _: () = assert!(witness_progress::HALF_BIT == witness_progress::BASE + core0::HALF_BIT);
const _: () = assert!(witness_progress::CORE1_FAULT_STEP == witness_progress::CORE1 + core1::FAULT_STEP);
const _: () = assert!(witness_progress::FAULTS_B == witness_progress::BASE + core0::FAULT_B);
const _: () = assert!(witness_progress::LAMP_OWNER == witness_progress::BASE + core0::OWNER && owner::LEAF == 0 && owner::CORE0 == witness_progress::LAMP_OWNER_CORE0);
const _: () = assert!(witness_progress::LAMP_PHASE == witness_progress::BASE + core0::PHASE);
const _: () = assert!(matches!(witness_progress::LAMP_IDLE_PHASES, [phase::CALIBRATION_WAIT, phase::QUIET, phase::STEADY]));

pub const MAGIC_VALUE: u32 = u32::from_le_bytes(*b"WTN1");

pub mod core0 {
    pub const MAGIC: u32 = 0x00;
    pub const BUILD: u32 = 0x04;
    /// Configuration, written by the stager: ticks per half-bit, `super::flag` bits, ticks from the latch to the
    /// calibration, and ticks without a USB-task release after the arm before the test terminal is due.
    pub const HALF_BIT: u32 = 0x08;
    pub const FLAGS: u32 = 0x0c;
    pub const CALIBRATION_DELAY: u32 = 0x10;
    pub const QUIET: u32 = 0x14;
    /// 1 lit, 0 dark; shared by every writer of the lamp.
    pub const LEVEL: u32 = 0x18;
    pub const STORES: u32 = 0x1c;
    /// `super::phase`.
    pub const PHASE: u32 = 0x20;
    pub const SLOT: u32 = 0x24;
    pub const COUNTDOWN: u32 = 0x28;
    pub const CYCLE: u32 = 0x2c;
    pub const LATCH_TICK: u32 = 0x30;
    /// `super::owner`.
    pub const OWNER: u32 = 0x34;
    /// `super::trigger` bits.
    pub const TRIGGER: u32 = 0x38;
    /// The tick the test terminal falls due at (play-complete plus `DEADLINE`, or the last reply change after it
    /// plus `QUIET`), and the reply words summed.
    pub const DUE_TICK: u32 = 0x3c;
    pub const ACTIVITY_STAMP: u32 = 0x40;
    /// The form's diagnostic stream word at the arm.
    pub const DIAGNOSTIC_STREAM: u32 = 0x44;
    /// W2 entries per core: count in bits 0..16, the last class in bits 16..24.
    pub const FAULT_A: u32 = 0x48;
    pub const FAULT_B: u32 = 0x4c;
    /// The word being sent, read when its first bit starts.
    pub const WORD: u32 = 0x50;
    /// `super::frame` kind in bits 16..24, word count in bits 0..16.
    pub const FRAME: u32 = 0x54;
    /// The gate states and mask as last read, their changes since the leaf's first tick, and the tick of the last.
    pub const SIGNATURE: u32 = 0x58;
    pub const CHANGES: u32 = 0x5c;
    pub const CHANGE_TICK: u32 = 0x60;
    /// Core 0's W2 frame (`fault::FRAME_WORDS` words), written on entry and sent from here, then
    /// `INTERRUPTED_NESTED`, `INTERRUPTED_PC` and its `super::step` word.
    pub const FAULT_FRAME: u32 = 0x64;
    /// The pc the last tick interrupted, and 1 when that tick was nested.
    pub const INTERRUPTED_NESTED: u32 = 0x70;
    pub const INTERRUPTED_PC: u32 = 0x74;
    pub const FAULT_STEP: u32 = 0x78;
    /// Configuration: ticks after play-complete without a USB-task release before the test terminal is due.
    pub const DEADLINE: u32 = 0x7c;
    /// The longest wait each `spin::Site` has seen, a `super::wait` word per site in discriminant order.
    pub const LONGEST_WAITS: u32 = 0x80;
    /// Core-0 ticks that read the global lock as another tag than core 0's IRQ entry's: their count, saturating, in bits
    /// 24..32 and the last such word's low bits below it.
    pub const FOREIGN_TAG: u32 = 0x8c;
    /// Core-0 ticks whose priority's active slot does not name line 32.
    pub const SLOT_MISSES: u32 = 0x90;
    /// On nested ticks: the active slots' occupied priorities, OR-ed, in bits 0..16, and the largest nesting count,
    /// saturating, in bits 16..24.
    pub const NESTING: u32 = 0x94;
    /// The bounded wait's frame, `spin::FRAME_WORDS` words, written when each cycle of it starts.
    pub const SPIN_FRAME: u32 = 0x98;
    /// Core 0's `super::check` block.
    pub const CHECK: u32 = 0xb0;
    pub const BYTES: u32 = CHECK + super::check::BYTES;
}

/// A core's runtime-helper check block (`check_stubs.rs`), zero until its check starts.
pub mod check {
    /// The word the journal copies: core 0's half in bits 0..16 and core 1's above it, as below. Core 1 writes its half to
    /// bits 0..16 of its own block and core 0's leaf copies it here.
    pub const JOURNAL: u32 = 0x00;
    /// Two words, a bit per helper whose calls all matched, written when the check ends.
    pub const PASS: u32 = 0x04;
    /// While the check runs, the helper last entered in bits 0..6. Then the first that failed (0 for none), what differed
    /// from bit 8, and the failed helpers' count from bit 16. Bit 30 is set from the start and bit 31 at the end.
    pub const STATE: u32 = 0x0c;
    pub const START: u32 = 0x10;
    /// r0 as the first failing call returned it.
    pub const OBSERVED: u32 = 0x14;
    /// Core 0's Thumb probe: 1 entered or 2 returned, then its two results.
    pub const THUMB: u32 = 0x18;
    pub const BYTES: u32 = 0x24;

    /// A half of `JOURNAL`: bits 0..6 as in `STATE`, the failed helpers' count, and these bits.
    pub const COUNT_SHIFT: u32 = 6;
    pub const COUNT_MASK: u32 = 0x3f;
    pub const STARTED: u32 = 1 << 12;
    pub const DONE: u32 = 1 << 13;
    pub const THUMB_RAN: u32 = 1 << 14;
    pub const THUMB_PASSED: u32 = 1 << 15;
    /// Both checks ended with no failure and the probe passed.
    pub const HEALTHY: u32 = (STARTED | DONE) << 16 | STARTED | DONE | THUMB_RAN | THUMB_PASSED;

    /// The `STATE` bits a fault frame's line carries, and the line bit of a check that did not end.
    pub const STATE_LINE: u32 = 0x1f3f;
    pub const LINE_HUNG: u32 = 1 << 7;
    /// Ticks after its start at which a check that has not ended is reported.
    pub const DEADLINE: u32 = 1000;
}

pub mod core1 {
    pub const SLOT: u32 = 0x00;
    pub const COUNTDOWN: u32 = 0x04;
    pub const CYCLE: u32 = 0x08;
    pub const WORD: u32 = 0x0c;
    pub const FRAME: u32 = 0x10;
    /// The tick cell as core 1 last read it, and core 1's ticks since it last moved.
    pub const SEEN_TICK: u32 = 0x14;
    pub const STALL: u32 = 0x18;
    /// Core 1's W2 frame and step word, as core 0's `FAULT_FRAME` and `FAULT_STEP`.
    pub const FAULT_FRAME: u32 = 0x1c;
    pub const FAULT_STEP: u32 = 0x30;
    /// The armed core-1 step: 1 lets core 1's ticks into the bank. Core 0's trigger step sets it.
    pub const ENTER: u32 = 0x34;
    /// `PROVEN_VALUE` once core 1 fetched and read the bank's step (`spin_stubs.rs`).
    pub const PROVEN: u32 = 0x38;
    pub const PROVEN_VALUE: u32 = 1;
    /// The lock of an acquire on core 1 that expired, 0 again at core 1's next tick, and its waiter's return address.
    pub const WAIT_LOCK: u32 = 0x3c;
    pub const WAIT_CALLER: u32 = 0x40;
    /// A `super::wait` word per `crate::core1::Site`.
    pub const LONGEST_WAITS: u32 = 0x44;
    /// As core 0's `FOREIGN_TAG` and `SLOT_MISSES`, for core 1's ticks, and the largest nesting count of a nested one.
    pub const FOREIGN_TAG: u32 = 0x4c;
    pub const SLOT_MISSES: u32 = 0x50;
    pub const NESTING: u32 = 0x54;
    /// The pc core 1's last tick interrupted.
    pub const INTERRUPTED_PC: u32 = 0x58;
    /// The frame of core 1's bounded wait, `crate::core1::FRAME_WORDS` words.
    pub const SPIN_FRAME: u32 = 0x5c;
    /// The first of core 1's MPU registers found changed (`super::region_change`), its value and the tick (`crate::regions`).
    pub const REGION_CHANGE: u32 = 0x74;
    pub const REGION_VALUE: u32 = 0x78;
    pub const REGION_TICK: u32 = 0x7c;
    pub const BYTES: u32 = 0x80;
}

/// `core1::REGION_CHANGE`: 0 for DRBAR or 1 for DRSR with DRACR from bit 16, and the region from bit 4.
pub mod region_change {
    pub const REGION_SHIFT: u32 = 4;
    pub const SEEN: u32 = 1 << 16;
}

/// Core 0's watch on core 1 (`crate::watch`), offsets from core 1's block, above the words core 1 writes. Core 0 alone writes
/// these.
pub mod watch {
    /// The ticks core 1 may be behind before the watch looks closer: the most seen, or `SENDING`, which every count exceeds.
    pub const LIMIT: u32 = 0x80;
    pub const SENDING: u32 = u32::MAX;
    /// The most ticks core 1 was behind and came back from, below `super::WATCH_TICKS`.
    pub const LONGEST: u32 = 0x84;
    /// The last tick on which core 1's standby task ran, or before core 1's first tick the one of the watch's first look.
    pub const EXCUSED: u32 = 0x88;
    /// Times the watch began to send.
    pub const REPORTS: u32 = 0x8c;
    pub const SLOT: u32 = 0x90;
    pub const COUNTDOWN: u32 = 0x94;
    /// `crate::watch::FRAME_WORDS` words.
    pub const FRAME: u32 = 0x98;
    /// The ticks from the watch's first look to its last one before core 1's first tick.
    pub const START_GAP: u32 = 0xac;
    pub const BYTES: u32 = 0xb0;
    const _: () = assert!(LIMIT >= super::core1::BYTES);
}

/// A `core0::LONGEST_WAITS` word: the lock word's low bits as last seen held, and the tick timer's wraps the wait lasted.
/// Core 0 and core 1 share the `CriticalPair` word, so two waits that end together can leave the shorter one.
pub mod wait {
    pub const HOLDER_MASK: u32 = 0xff_ffff;
    pub const WRAPS_SHIFT: u32 = 24;
    /// The wait reached the lamp code, or this many wraps on core 1.
    pub const EXPIRED: u32 = 0xff;
}

pub mod frame {
    /// The form's table.
    pub const STATUS: u32 = 0;
    /// Core 1's fault frame from domain B's stock record.
    pub const FAULT_B: u32 = 1;
    /// The fault frame W2 sends.
    pub const FAULT: u32 = 2;
    /// The runtime-helper check's frame.
    pub const CHECK: u32 = 3;
    /// Core 1's frame of core 0's fault (`core1::Site::Core0Fault`).
    pub const CORE0_FAULT: u32 = 4;
}

/// W2's step word: the half-bit slot within the frame, the cycle, the cycles to send and the lamp's level on entry.
pub mod step {
    /// The frame's word count, `fault::frame_words`.
    pub const WORDS_SHIFT: u32 = 28;
    pub const WORDS_MASK: u32 = 0x3;
    pub const SLOT_MASK: u32 = 0xffff;
    pub const CYCLE_SHIFT: u32 = 16;
    pub const CYCLES_SHIFT: u32 = 24;
    pub const ENTRY_LIT_SHIFT: u32 = 31;
}

pub mod flag {
    /// Stop the stream at the healthy latch.
    pub const LATCH: u32 = 1;
    /// Send W0's calibration after the latch.
    pub const CALIBRATE: u32 = 2;
    /// Arm the test terminal after play-complete.
    pub const TRIGGER: u32 = 4;
    /// Before the test terminal, let core 1's ticks into the bank for `STEP_TICKS`.
    pub const CORE1_STEP: u32 = 8;
}

pub mod phase {
    pub const STREAM: u32 = 0;
    pub const CALIBRATION_WAIT: u32 = 1;
    pub const CALIBRATION: u32 = 2;
    /// After W0 with `flag::TRIGGER` set: each tick samples word 4, checks domain B's class word and runs the trigger
    /// step.
    pub const QUIET: u32 = 3;
    /// W2 on core 0 owns the lamp.
    pub const FAULT: u32 = 4;
    /// After W0 with `flag::TRIGGER` clear, or after the test terminal is taken: each tick samples word 4 and checks
    /// domain B's class word, and nothing else.
    pub const STEADY: u32 = 5;
}

/// Who stores to the lamp. A writer other than core 0's leaf claims the word from `LEAF` (`bus::Bus::claim`) and
/// stores `LEAF` when it stops; one that finds it claimed records and leaves the lamp alone.
pub mod owner {
    /// Core 0's leaf, by default.
    pub const LEAF: u32 = 0;
    /// Core 1's failover leaf or W2.
    pub const CORE1: u32 = 1;
    /// Core 0's W2 or bounded wait.
    pub const CORE0: u32 = 2;
}

pub mod trigger {
    pub const PLAYED: u32 = 1;
    pub const ARMED: u32 = 2;
    /// The test terminal is due; the leaf takes it on an outermost tick with the global lock held by core 0's IRQ entry.
    pub const DUE: u32 = 4;
    /// Set just before the leaf takes the test terminal.
    pub const FIRED: u32 = 8;
    /// Core 1's step is armed; only `DUE_TICK` ends the wait for the terminal now.
    pub const STEPPED: u32 = 16;
}

/// Defaults for configuration words left 0.
pub const DEFAULT_HALF_BIT: u32 = 10;
pub const DEFAULT_CALIBRATION_DELAY: u32 = 300;
pub const DEFAULT_QUIET: u32 = 1000;
pub const DEFAULT_DEADLINE: u32 = 18_000;
/// Ticks between arming core 1's step and the test terminal.
pub const STEP_TICKS: u32 = 3000;
/// Core-1 ticks with the tick cell unmoved before core 1 claims the lamp.
pub const STALL_TICKS: u32 = 200;
/// Core 0's ticks after core 1's last before the watch reports it: a bounded wait that began up to a tick later has
/// expired and is recorded.
pub const WATCH_TICKS: u32 = 250;
/// Ticks per unit of the progress word's time since the last gate change.
pub const PROGRESS_TICKS: u32 = 64;

/// Status word bits (word 0 of every stream frame).
pub mod status {
    pub const MASK_SHIFT: u32 = 0;
    /// In a frame core 1 sends: one of its MPU registers changed (`core1::REGION_CHANGE`).
    pub const CORE1_REGIONS: u32 = 1 << 7;
    pub const CODE_SHIFT: u32 = 8;
    pub const PENDING: u32 = 1 << 12;
    pub const CORE1_FAULT: u32 = 1 << 13;
    pub const CORE0_FAULT: u32 = 1 << 14;
    pub const LATCHED: u32 = 1 << 15;
    /// The frame's cycle, modulo 32.
    pub const CYCLE_SHIFT: u32 = 16;
    pub const CYCLE_MASK: u32 = 0x1f;
    /// The persistence guard refused a call (`guard_progress::LAST` is nonzero). The status frame ends at the healthy
    /// latch, so a frame with this bit was refused before the gate passed.
    pub const GUARD_REFUSED: u32 = 1 << 21;
    /// `core0::FOREIGN_TAG` is nonzero.
    pub const FOREIGN_TAG: u32 = 1 << 22;
    /// Word 4 (`core0::INTERRUPTED_PC`) as last sampled came from a nested tick.
    pub const INTERRUPTED_NESTED: u32 = 1 << 23;
    pub const PLAYED: u32 = 1 << 24;
    pub const ARMED: u32 = 1 << 25;
    pub const DUE: u32 = 1 << 26;
    pub const SENT_BY_CORE1: u32 = 1 << 27;
    pub const CORE0_TICK_STOPPED: u32 = 1 << 28;
    /// The gate inputs still pending besides the mask: machine 5 at 1, machine 2 at 1..4, Task 1 not started.
    pub const MACHINE5_PENDING: u32 = 1 << 29;
    pub const MACHINE2_PENDING: u32 = 1 << 30;
    pub const TASK1_PENDING: u32 = 1 << 31;
}

/// Word 0 of a fault frame. `MARKER` is set in every code word and clear in every status word, whose lamp code is
/// at most 7.
pub mod code {
    /// The running task's id in its domain's table, at most 120, or 0 when the running word names no task. A bounded
    /// wait's tag takes all eight bits.
    pub const TASK_MASK: u32 = 0xff;
    pub const CLASS_SHIFT: u32 = 8;
    pub const CLASS_MASK: u32 = 0x7;
    pub const MARKER: u32 = 1 << 11;
    pub const CORE1: u32 = 1 << 12;
    /// An entry that found its core's W2 count already set.
    pub const NESTED: u32 = 1 << 13;
    /// For an owned panic (`fault::code_word`): the unit (r0) and the line (r1, saturated).
    pub const UNIT_SHIFT: u32 = 14;
    /// The unit's low bits, at `UNIT_SHIFT`; its sixth bit is sent as `UNIT_HIGH`.
    pub const UNIT_MASK: u32 = 0x1f;
    pub const UNIT_HIGH: u32 = 1 << 7;
    /// How many unit bits the code word carries, the word at `0xb25ffc`. Banks before it hold 0 there and send five.
    pub const UNIT_BITS: u32 = 6;
    pub const LINE_SHIFT: u32 = 19;
    pub const LINE_MAX: u32 = 0x1fff;
    /// The bounded wait's frame: `TASK_MASK`'s bits hold the global lock's tag (0 for a scheduler lock), `CORE1` says the
    /// holder is core 1, the unit names the site and the line holds the waiting core's running task id.
    pub const BOUNDED_WAIT: u32 = 6;
    /// In a bounded wait's frame that names core 1, above the task id: core 1's last `vector_progress` stage and its
    /// nesting count, saturating. 0 before core 1's first owned interrupt.
    pub const STAGE_SHIFT: u32 = 26;
    pub const STAGE_MASK: u32 = 0x7;
    pub const STAGE_DEPTH_SHIFT: u32 = 3;
    pub const STAGE_DEPTH_MAX: u32 = 0x7;
    /// `xm1_witness_panic::Unit`'s ids of the runtime-helper check's frame, whose class is 0. The Thumb probe's line is its
    /// state.
    pub const HELPER_CHECK: u32 = 0x1b;
    pub const THUMB_PROBE: u32 = 0x1c;
    /// Stock's exception types: 1 undefined, 2 SWI, 3 prefetch abort, 4 data abort, 5 reserved vector, 7 FIQ.
    pub const SVC: u32 = 2;
    /// `xm1_witness_panic::SVC_IMMEDIATE`, checked equal in `target`.
    pub const PANIC_SVC_IMMEDIATE: u32 = 0x57_544e;
}
