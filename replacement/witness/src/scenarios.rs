//! Routes run on the host model: each yields the lamp's store log and the frames the encoder sent (each word as read
//! when its first bit started), so a decoder can be checked against the encoder's own output. Every route but
//! `c1_cut` streams at a given half-bit length in ticks.

use crate::bus::{
    ACTIVE_LINES, ACTIVE_SLOT_BYTES, GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ, LAMP_DARK, LAMP_LIT, TICK_CELL, TICK_LINE, TICK_PRIORITY, TIMER_RELOAD,
};
use crate::channel;
use crate::core1;
use crate::fault;
use crate::form::{Form, TASK_RECORD_BYTES};
use crate::forms::{self, task};
use crate::leaf::{self, Stream};
use crate::model::{Machine, COUNTS_PER_SECOND};
use crate::page::{self, check, code, core0, flag};
use crate::spin::{self, Site, Wait};
use crate::watch;
use xm1_trace_wire::vector_progress::{self, Stage};
use xm1_trace_wire::{dispatch_progress, guard_progress, guard_refusal, scheduler_progress};

pub struct Scenario {
    pub name: &'static str,
    /// The lamp stores: seconds and the word stored.
    pub stores: Vec<(f64, u32)>,
    /// Frames in send order, each the words sent whole; the last may be cut short.
    pub frames: Vec<Vec<u32>>,
    /// Half-bit lengths in ticks at which W0 sent `CALIBRATION_WORD`.
    pub calibration: Vec<u32>,
}

/// Appends to `frames` the word `stream` started this tick, if any.
fn note_word(machine: &mut Machine, stream: Stream, half: u32, frames: &mut Vec<Vec<u32>>) {
    let slot = machine.get(stream.slot);
    if machine.get(stream.countdown) != half - 1 {
        return;
    }
    if slot == 0 {
        frames.push(Vec::new());
    }
    if let (Some((_, 0, false)), Some(frame)) = (channel::position(slot), frames.last_mut()) {
        frame.push(machine.get(stream.word));
    }
}

/// Runs `ticks` ticks of core 0's leaf.
fn run_core0(machine: &mut Machine, form: &Form, ticks: u32, frames: &mut Vec<Vec<u32>>) {
    let stream = Stream::core0(form);
    let half = machine.get(form.core0 + core0::HALF_BIT);
    for _ in 0..ticks {
        machine.advance_tick(false);
        let phase = machine.get(form.core0 + core0::PHASE);
        leaf::core0_tick(machine, form);
        if phase == page::phase::STREAM && machine.get(form.core0 + core0::PHASE) == page::phase::STREAM {
            note_word(machine, stream, half, frames);
        }
    }
}

fn pending_gate(machine: &mut Machine, form: &Form) {
    machine.put(GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ);
    machine.put(ACTIVE_LINES + TICK_PRIORITY * ACTIVE_SLOT_BYTES, TICK_LINE);
    machine.put(form.gate.mask, 0x07);
    machine.put_half(form.gate.machine2, 3);
    machine.put_half(form.gate.machine5, 0);
    machine.put(task(59), task(73));
    machine.put(task(73), 0x4005_5000);
}

fn healthy_gate(machine: &mut Machine, form: &Form) {
    machine.put(form.gate.mask, 0x3f);
    machine.put_half(form.gate.machine2, 5);
    machine.put_byte(form.gate.task1_state, 1);
}

fn finish(name: &'static str, machine: &Machine, frames: Vec<Vec<u32>>, calibration: Vec<u32>) -> Scenario {
    let stores = machine
        .lamp
        .iter()
        .map(|&(counts, lit)| (counts as f64 / COUNTS_PER_SECOND, if lit { LAMP_LIT } else { LAMP_DARK }))
        .collect();
    let frames = frames.into_iter().filter(|frame| !frame.is_empty()).collect();
    Scenario { name, stores, frames, calibration }
}

fn frame_ticks(form: &Form, half: u32) -> u32 {
    half * channel::slots(leaf::longest_frame(form))
}

/// K form: the gate pending at machine 2 step 2c for one frame and part of the next, then healthy: the latch and
/// W0's calibration.
pub fn healthy(half: u32) -> Scenario {
    latched("healthy", half, &forms::k::FORM, |_| {})
}

fn latched(name: &'static str, half: u32, form: &Form, blocks: impl Fn(&mut Machine)) -> Scenario {
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH | flag::CALIBRATE, 300, 0);
    pending_gate(&mut machine, form);
    blocks(&mut machine);
    let mut frames = Vec::new();
    run_core0(&mut machine, form, frame_ticks(form, half) + 300 * half, &mut frames);
    healthy_gate(&mut machine, form);
    let segments: u32 = channel::CALIBRATION_HALF_BITS.iter().map(|half| half * channel::slots(1)).sum();
    run_core0(&mut machine, form, 300 + segments + 100, &mut frames);
    assert_eq!(machine.get(form.core0 + core0::PHASE), page::phase::STEADY);
    finish(name, &machine, frames, channel::CALIBRATION_HALF_BITS.to_vec())
}

/// The K form with the runtime-helper check, its blocks as `blocks` leaves them, through the latch; then as `later` leaves
/// them for two of the check's frames.
fn checked(name: &'static str, half: u32, blocks: impl Fn(&mut Machine), later: impl Fn(&mut Machine)) -> Scenario {
    let form = &forms::k::CHECKED;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    machine.put(GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ);
    machine.put(ACTIVE_LINES + TICK_PRIORITY * ACTIVE_SLOT_BYTES, TICK_LINE);
    healthy_gate(&mut machine, form);
    blocks(&mut machine);
    let mut frames = Vec::new();
    run_core0(&mut machine, form, 50, &mut frames);
    later(&mut machine);
    run_core0(&mut machine, form, page::check::DEADLINE + 2 * half * channel::slots(fault::FRAME_WORDS) + half, &mut frames);
    finish(name, &machine, frames, Vec::new())
}

pub const CHECK: [u32; 2] = forms::k::CHECK_BLOCKS;
const ENDED: u32 = check::STARTED | check::DONE;
const STATE_ENDED: u32 = 0xc000_0000;

/// `healthy` with both cores' checks ended, no failure and the probe passed.
pub fn check_passed(half: u32) -> Scenario {
    latched("check-passed", half, &forms::k::CHECKED, |machine| {
        machine.put(CHECK[0] + check::JOURNAL, ENDED | check::THUMB_RAN | check::THUMB_PASSED);
        machine.put(CHECK[1] + check::JOURNAL, ENDED);
    })
}

/// Core 0's loader A compare (helper 34) returned 32 for -32; the check ended after the latch.
pub fn check_failed(half: u32) -> Scenario {
    checked("check-failed", half, |_| {}, |machine| {
        machine.put(CHECK[0] + check::STATE, STATE_ENDED | 1 << 16 | 1 << 8 | 34);
        machine.put(CHECK[0] + check::OBSERVED, 32);
        machine.put(CHECK[0] + check::JOURNAL, ENDED | check::THUMB_RAN | check::THUMB_PASSED | 1 << check::COUNT_SHIFT | 34);
    })
}

/// Core 1 never left loader B's divide (helper 40).
pub fn check_hung_core1(half: u32) -> Scenario {
    checked("check-hung-core1", half, |machine| {
        machine.put(CHECK[0] + check::JOURNAL, ENDED | check::THUMB_RAN | check::THUMB_PASSED);
        machine.put(CHECK[1] + check::STATE, 1 << 30 | 40);
        machine.put(CHECK[1] + check::JOURNAL, check::STARTED | 40);
    }, |_| {})
}

/// The Thumb probe ran both halves of its IT block.
pub fn check_thumb(half: u32) -> Scenario {
    checked("check-thumb", half, |_| {}, |machine| {
        for (index, word) in [2, 0x008e_0330, 0x008e_0330].into_iter().enumerate() {
            machine.put(CHECK[0] + check::THUMB + 4 * index as u32, word);
        }
        machine.put(CHECK[0] + check::JOURNAL, ENDED | check::THUMB_RAN);
    })
}

/// Idle, slot 27 of domain A's table.
const IDLE: u32 = task(27);

fn low_half(address: u32) -> u16 {
    address as u16
}

/// K form, Task 59 waiting on Task 73, and `lost` applied to the kernel words and the K9 and K10 pages; two frames.
fn lost(name: &'static str, half: u32, lost: impl Fn(&mut Machine)) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    lost(&mut machine);
    let mut frames = Vec::new();
    run_core0(&mut machine, form, 2 * frame_ticks(form, half), &mut frames);
    finish(name, &machine, frames, Vec::new())
}

/// The backup guard refuses key 0x2c of a fourth write, from `0x69d048`, before the gate.
pub fn guard_refusal(half: u32) -> Scenario {
    let guard = forms::k::FORM.guard.unwrap();
    lost("guard-refusal", half, |machine| {
        machine.put(guard.last, guard_progress::last(0, 0, 0x0069_d048));
        machine.put(guard.entry, guard_progress::entry(guard_refusal::BACKUP_WRITE, 0x2c));
        machine.put(guard.backup_requests, 4);
        machine.put(guard.start_status, 0x40);
        machine.put(forms::k::CARD_READS, 0xa300_0000);
    })
}

const LIST_CHANGE: u32 = scheduler_progress::ALIAS | (scheduler_progress::BASE + scheduler_progress::LAST);
const LAST_SWITCH: u32 = dispatch_progress::ALIAS | (dispatch_progress::BASE + dispatch_progress::LAST);

fn list_change(outcome: &str, id: u32, priority: u32) -> u32 {
    let index = scheduler_progress::COUNTERS.iter().position(|name| *name == outcome).unwrap() as u32;
    index | (task(id) - forms::TASK_TABLE_A) << scheduler_progress::LAST_TASK_SHIFT | priority << scheduler_progress::LAST_VALUE_SHIFT
}

fn switched(reason: u32, id: u32) -> u32 {
    task(id) & 0xff_ffff | reason << dispatch_progress::LAST_REASON_SHIFT
}

/// K9's lost-insert control: Task 73 reads ready, its insert is dropped, and idle stays running and selected.
pub fn lost_insert(half: u32) -> Scenario {
    lost("lost-insert", half, |machine| {
        machine.put_byte(task(73) + 0x0c, 1);
        machine.put_half(0x4005_4760, low_half(IDLE));
        machine.put_half(0x4005_4768, low_half(IDLE));
        machine.put(LIST_CHANGE, list_change("insert-lost", 73, 4));
        machine.put(LAST_SWITCH, switched(dispatch_progress::LAST_SAVE, 73));
    })
}

/// K10's lost-switch control: Task 73 is inserted and selected, and the skipped dispatch request leaves idle running
/// with the reschedule word set.
pub fn lost_switch(half: u32) -> Scenario {
    lost("lost-switch", half, |machine| {
        machine.put_byte(task(73) + 0x0c, 1);
        machine.put_half(0x4005_4760, low_half(IDLE));
        machine.put_half(0x4005_4768, low_half(task(73)));
        machine.put_byte(0x4005_46d8, 1);
        machine.put(LIST_CHANGE, list_change("insert-selected", 73, 4));
        machine.put(LAST_SWITCH, switched(dispatch_progress::LAST_SAVE, 73));
    })
}

/// A bounded wait at `site` on core 0 with Task 28 running, the lock word holding `held` until `cycles` whole frames
/// were sent. `prepare` sets the words the frame reads.
fn bounded_wait(name: &'static str, half: u32, site: Site, lock: u32, held: u32, prepare: impl Fn(&mut Machine)) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.read_step = 300;
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    machine.put(form.running[0], task(28));
    prepare(&mut machine);
    let (words, count) = spin::frame(&mut machine, form, Wait { site, lock, caller: WAITER }, held);
    let words = words[..count as usize].to_vec();
    machine.put(lock, held);
    let cycles = 3;
    let release = machine.counts + (cycles * channel::slots(count) * half + half / 2) as u64 * TIMER_RELOAD as u64;
    machine.release = Some((release, lock));
    assert_eq!(spin::blink(&mut machine, form, Wait { site, lock, caller: WAITER }, held), held);
    assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(machine.get(form.core0 + core0::LEVEL) != 0), "the lamp was not restored");
    finish(name, &machine, vec![words; cycles as usize], Vec::new())
}

/// Return addresses of two acquire calls, as a held lock word and as the waiter's.
pub const HOLDER: u32 = 0x00b2_10d0;
pub const WAITER: u32 = 0x00b1_9224;

/// The vector waits on the lock core 1 holds, core 1 having taken a prefetch abort in Thumb state, which loader A's dispatcher records.
pub fn wait_core1_abort(half: u32) -> Scenario {
    bounded_wait("wait-core1-abort", half, Site::IrqVector, GLOBAL_LOCK, 0x12, |machine| {
        machine.put(0x4004_f118, 3);
        machine.put(0x4004_f118 + 4 + 0x34, 0x3f);
        machine.put(0x4004_f118 + 4 + 0x3c, 0x00b2_8100);
    })
}

/// The vector waits on the lock core 1 holds while core 1 waits at stock `0xd39b0` on its own scheduler lock.
pub fn wait_core1_lock(half: u32) -> Scenario {
    bounded_wait("wait-core1-lock", half, Site::IrqVector, GLOBAL_LOCK, 0x12, |machine| machine.put(0x400e_4580, 1))
}

/// The vector waits on the lock core 1 holds inside a nested handler of its owned vector.
pub fn wait_core1_vector(half: u32) -> Scenario {
    bounded_wait("wait-core1-vector", half, Site::IrqVector, GLOBAL_LOCK, 0x12, |machine| {
        machine.put(vector_progress::ALIAS | vector_progress::STAGES[1], Stage::Claimed as u32 | 2 << vector_progress::DEPTH_SHIFT)
    })
}

/// Core 1 waits with core 0's tick stopped: at the vector on the lock core 0 holds after an owned panic, or at its
/// acquire on a lock core 0's owned acquire took.
fn core1_wait(name: &'static str, half: u32, site: core1::Site, lock: u32, held: u32, prepare: impl Fn(&mut Machine)) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.read_step = 300;
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    machine.put(form.running[1], forms::TASK_TABLE_B + 87 * TASK_RECORD_BYTES);
    machine.put(TICK_CELL, 0x1_2345);
    prepare(&mut machine);
    let wait = core1::Wait { site, lock, caller: WAITER };
    let (words, count) = core1::frame(&mut machine, form, wait, held);
    let words = words[..count as usize].to_vec();
    machine.put(lock, held);
    let cycles = 3;
    let release = machine.counts + (cycles * channel::slots(count) * half + half / 2) as u64 * TIMER_RELOAD as u64;
    machine.release = Some((release, lock));
    core1::expired(&mut machine, form, wait, 0x2345, held);
    assert_eq!(machine.get(form.core0 + core0::OWNER), page::owner::LEAF);
    finish(name, &machine, vec![words; cycles as usize], Vec::new())
}

pub fn wait_core0_in_b(half: u32) -> Scenario {
    core1_wait("core0-waits-in-b", half, core1::Site::LockAcquireCore0, 0x400e_4580, 1, |machine| {
        machine.put(forms::k::FORM.running[0], task(28));
        machine.put(0x400d_f0d8, 4);
        machine.put(0x400d_f0d8 + 4 + 0x3c, 0x00b2_c100);
    })
}

/// Core 0 faults in a task and its tick stops: after its own frames core 1 sends core 0's class and pc, then its stream.
pub fn core0_fault_then_core1(half: u32) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    machine.put(form.running[1], forms::TASK_TABLE_B + 87 * TASK_RECORD_BYTES);
    machine.put(form.core0 + core0::PHASE, page::phase::FAULT);
    machine.put(form.record_a, 4);
    machine.put(form.record_a + 4 + 0x3c, 0x0072_1b10);
    machine.put(TICK_CELL, 700);
    let words = [
        code::MARKER | code::BOUNDED_WAIT << code::CLASS_SHIFT | core1::Site::Core0Fault.unit() << code::UNIT_SHIFT | 88 << code::LINE_SHIFT,
        leaf::status(&mut machine, form).0 | page::status::SENT_BY_CORE1 | page::status::CORE0_TICK_STOPPED,
        4,
        0x0072_1b10,
    ];
    for _ in 0..page::STALL_TICKS + channel::slots(words.len() as u32) * half {
        machine.advance_tick(true);
        core1::tick(&mut machine, form);
    }
    let stream = Stream::core1(form);
    let mut frames = vec![words.to_vec()];
    for _ in 0..frame_ticks(form, half) {
        machine.advance_tick(true);
        core1::tick(&mut machine, form);
        note_word(&mut machine, stream, half, &mut frames);
    }
    finish("core0-fault-then-core1", &machine, frames, Vec::new())
}

/// Core 0's ticks go on after core 1's stopped inside a wait at its acquire.
pub fn core1_stopped(half: u32) -> Scenario {
    let form = &forms::k::CHECKED;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    machine.put(form.running[1], forms::TASK_TABLE_B + 87 * TASK_RECORD_BYTES);
    machine.put(crate::bus::GLOBAL_LOCK, 0x11);
    machine.put(form.core1 + page::core1::INTERRUPTED_PC, 0x0069_cbf4);
    machine.put(form.core1 + page::core1::WAIT_LOCK, 0x400e_4580);
    machine.put(form.core1 + page::core1::WAIT_CALLER, WAITER);
    machine.put(form.core1 + page::core1::SEEN_TICK, 5000);
    machine.put(TICK_CELL, 5000 + page::WATCH_TICKS - 1);
    let frame: Vec<u32> = vec![
        code::MARKER | code::CORE1 | code::BOUNDED_WAIT << code::CLASS_SHIFT | watch::UNIT << code::UNIT_SHIFT | 88 << code::LINE_SHIFT | 0x11,
        0x0069_cbf4,
        0x400e_4580,
        WAITER,
        5000,
    ];
    let cycles = 3;
    for _ in 0..cycles * channel::slots(watch::FRAME_WORDS) * half {
        machine.advance_tick(false);
        assert!(watch::behind(&mut machine, form));
    }
    finish("core1-stopped", &machine, vec![frame; cycles as usize], Vec::new())
}

pub fn wait_core1_waits_vector(half: u32) -> Scenario {
    core1_wait("core1-waits-vector", half, core1::Site::IrqVector, GLOBAL_LOCK, 0x11, |machine| {
        machine.put(0x4004_f118, 2);
        machine.put(0x4004_f118 + 4 + 0x3c, 0x00b2_0a10);
    })
}

pub fn wait_core1_waits_acquire(half: u32) -> Scenario {
    core1_wait("core1-waits-acquire", half, core1::Site::LockAcquire, 0x400e_4580, HOLDER, |_| {})
}

/// The critical pair waits on a lock core 0 itself holds.
pub fn wait_self(half: u32) -> Scenario {
    bounded_wait("wait-self", half, Site::CriticalPair, GLOBAL_LOCK, 0x21, |_| {})
}

/// The acquire at `WAITER` waits on the lock the acquire at `HOLDER` took.
pub fn wait_scheduler(half: u32) -> Scenario {
    bounded_wait("wait-scheduler", half, Site::SchedulerAcquire, 0x4005_45c0, HOLDER, |_| {})
}

/// The pc a task's park loop holds, as an outermost tick sees it, and the pc of a handler that ticks nest above.
pub const PARK_LOOP: u32 = 0x006d_3118;
pub const STOPPED_HANDLER: u32 = 0x0073_c484;

/// K form, the gate pending: two frames of outermost ticks over a park loop at `PARK_LOOP`, then two of ticks nested
/// above a handler stopped at `STOPPED_HANDLER`.
pub fn park_loop(half: u32) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    machine.interrupted_pc = (PARK_LOOP, false);
    let mut frames = Vec::new();
    run_core0(&mut machine, form, 2 * frame_ticks(form, half), &mut frames);
    machine.interrupted_pc = (STOPPED_HANDLER, true);
    run_core0(&mut machine, form, 2 * frame_ticks(form, half), &mut frames);
    finish("park-loop", &machine, frames, Vec::new())
}

/// The fault frame W2 left in core 0's block for exception `class`.
fn sent_frame(machine: &Machine, form: &Form, class: u32) -> Vec<u32> {
    (0..fault::frame_words(class)).map(|index| machine.get(form.core0 + core0::FAULT_FRAME + 4 * index)).collect()
}

/// K form, core 0: W2 for `class` with a frame holding `r0`, `r1` and saved pc `pc`, the interrupted mode's lr `lr`
/// and Task 28 running, while the stream runs and the global lock word holds `lock`.
fn core0_fault(name: &'static str, half: u32, class: u32, r0: u32, r1: u32, pc: u32, lr: u32, lock: u32, instruction: u32) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.read_step = 300;
    machine.interrupted_lr = lr;
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    machine.put(0x400c_0804, lock);
    let mut ignored = Vec::new();
    run_core0(&mut machine, form, 50, &mut ignored);
    let record = 0x4004_f118;
    machine.put(record, class);
    let frame_at = record + 4;
    machine.put(frame_at, r0);
    machine.put(frame_at + 4, r1);
    machine.put(frame_at + 0x3c, pc);
    machine.put(pc - 4, instruction);
    machine.put(form.running[0], task(28));
    let lit_before = machine.get(form.core0 + core0::LEVEL) != 0;
    assert_eq!(fault::fault(&mut machine, form, class, frame_at, false, false), fault::Outcome::Continue);
    let words = sent_frame(&machine, form, class);
    assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(!lit_before), "W2 did not leave the lamp inverted");
    let stores = machine.lamp.len();
    run_core0(&mut machine, form, 500, &mut ignored);
    assert_eq!(machine.lamp.len(), stores, "the leaf stored to the lamp after W2");
    finish(name, &machine, vec![words.clone(), words.clone(), words], Vec::new())
}

/// An owned panic (`xm1_witness_panic::halt`, class 2) of unit 0x0f line 1 taken with the global lock held.
pub fn panic_held_lock(half: u32) -> Scenario {
    core0_fault("panic-held-lock", half, 2, 0x0f, 1, 0x00b2_0a10, 0, 0x11, fault::PANIC_SVC)
}

/// An owned panic of a unit past five bits.
pub fn panic_wide_unit(half: u32) -> Scenario {
    core0_fault("panic-wide-unit", half, 2, 0x2b, 5, 0x00b2_0a10, 0, 0, fault::PANIC_SVC)
}

/// Stock `kernel_supervisor_trap`'s `svc #0x1010` at `0x4360c` (class 2, saved pc `0x43610`) with a small r0.
pub fn fatal_svc(half: u32) -> Scenario {
    core0_fault("fatal-svc", half, 2, 6, 7, 0x0004_3610, 0, 0, 0xef00_1010)
}

/// The retired fill's trap word run in Task 28.
pub fn undefined(half: u32) -> Scenario {
    core0_fault("undefined", half, 1, 0, 0x330, 0x0004_8ee0, 0x006d_3118, 0, 0)
}

/// A data abort (class 4) from a mode whose lr the abort mode leaves intact.
pub fn data_abort(half: u32) -> Scenario {
    core0_fault("data-abort", half, 4, 0x1234_5678, 0x9abc_def0, 0x0072_1b10, 0x0072_1a5c, 0, 0)
}

/// A data abort, then a second fault before core 0 parks: the nested frame once, then park.
pub fn nested_fault(half: u32) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.read_step = 300;
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    let frame_at = 0x4004_f118 + 4;
    machine.put(frame_at + 0x3c, 0x0072_1b10);
    assert_eq!(fault::fault(&mut machine, form, 4, frame_at, false, false), fault::Outcome::Continue);
    let first = sent_frame(&machine, form, 4);
    machine.put(frame_at + 0x3c, 0x0004_cbe0);
    assert_eq!(fault::fault(&mut machine, form, 4, frame_at, false, false), fault::Outcome::Park);
    let nested = sent_frame(&machine, form, 4);
    finish("nested-fault", &machine, vec![first.clone(), first.clone(), first, nested], Vec::new())
}

/// Core 1's W2 in a build without the core-1 lamp: core 1 counts the entry, and core 0's leaf streams core 1's
/// fault frame from domain B's stock record once its status frame in flight ends.
pub fn core1_fault(half: u32) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    let mut frames = Vec::new();
    run_core0(&mut machine, form, 20, &mut frames);
    let record = form.record_b;
    machine.put(record, 3);
    machine.put(record + 4, 0x0d);
    machine.put(record + 8, 77);
    machine.put(record + 4 + 0x3c, 0x000d_a600);
    machine.put(form.running[1], forms::TASK_TABLE_B + 6 * crate::form::TASK_RECORD_BYTES);
    let stores = machine.lamp.len();
    assert_eq!(fault::fault(&mut machine, form, 3, record + 4, true, false), fault::Outcome::Continue);
    assert_eq!(machine.lamp.len(), stores, "core 1 stored to the lamp without the core-1 lamp option");
    run_core0(&mut machine, form, frame_ticks(form, half) + 2 * half * channel::slots(fault::FRAME_WORDS) + half, &mut frames);
    finish("core1-fault", &machine, frames, Vec::new())
}

/// KD1's form: `0xd0cf4` stays stock, so only domain B's dispatcher writes its record; core 0's leaf sees the class
/// word and streams the fault frame with count 0.
pub fn core1_record_only(half: u32) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    let mut frames = Vec::new();
    run_core0(&mut machine, form, 20, &mut frames);
    let record = form.record_b;
    machine.put(record, 4);
    machine.put(record + 4, 0x11);
    machine.put(record + 8, 0x22);
    machine.put(record + 4 + 0x3c, 0x000d_b000);
    run_core0(&mut machine, form, frame_ticks(form, half) + 2 * half * channel::slots(fault::FRAME_WORDS) + half, &mut frames);
    assert_eq!(machine.get(form.core0 + core0::FAULT_B), 0);
    finish("core1-record-only", &machine, frames, Vec::new())
}

/// The tick cell stops; core 1's failover leaf (core-1 lamp build) claims the lamp after `STALL_TICKS` of its
/// ticks and sends the frame, and core 0's leaf stores nothing after the claim.
pub fn tick_stopped(half: u32) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    let mut ignored = Vec::new();
    run_core0(&mut machine, form, 20, &mut ignored);
    let stream = Stream::core1(form);
    let mut frames = Vec::new();
    for _ in 0..page::STALL_TICKS + frame_ticks(form, half) + half {
        machine.advance_tick(true);
        leaf::core1_tick(&mut machine, form);
        if machine.get(form.core0 + core0::OWNER) != 0 {
            note_word(&mut machine, stream, half, &mut frames);
        }
        let stores = machine.lamp.len();
        leaf::core0_tick(&mut machine, form);
        assert!(machine.get(form.core0 + core0::OWNER) == 0 || machine.lamp.len() == stores, "core 0 stored after the claim");
    }
    assert_eq!(machine.get(TICK_CELL), 20);
    finish("tick-stopped", &machine, frames, Vec::new())
}

/// The C1T form at 5 ticks a half-bit, the gate pending, cut 30 s after the frame starts.
pub fn c1_cut() -> Scenario {
    let form = &forms::c1::FORM;
    let mut machine = Machine::new();
    machine.stage(form, 5, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    machine.put(task(28), task(1));
    let mut frames = Vec::new();
    run_core0(&mut machine, form, 3000, &mut frames);
    finish("c1-cut", &machine, frames, Vec::new())
}

/// The routes that stream at `half` ticks a half-bit.
pub fn at(half: u32) -> Vec<Scenario> {
    vec![
        healthy(half),
        panic_held_lock(half),
        panic_wide_unit(half),
        fatal_svc(half),
        data_abort(half),
        undefined(half),
        nested_fault(half),
        core1_fault(half),
        core1_record_only(half),
        tick_stopped(half),
        park_loop(half),
        lost_insert(half),
        lost_switch(half),
        guard_refusal(half),
        check_passed(half),
        check_failed(half),
        check_hung_core1(half),
        check_thumb(half),
        wait_core1_abort(half),
        wait_core1_lock(half),
        wait_core1_vector(half),
        wait_core1_waits_vector(half),
        wait_core1_waits_acquire(half),
        wait_core0_in_b(half),
        core1_stopped(half),
        core0_fault_then_core1(half),
        wait_self(half),
        wait_scheduler(half),
    ]
}
