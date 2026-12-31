//! The tick leaves. Core 0's runs every tick from the first; it streams the form's frame, each word read as its
//! first bit starts, until the healthy latch, then sends W0's calibration, and streams core 1's fault frame once
//! core 1's W2 counted an entry. Core 1's (the failover) claims the lamp once the tick cell has not moved for
//! `STALL_TICKS` of its own ticks, and core 0's leaf stops storing from then on.

use crate::bus::{
    drive_lamp, Bus, ACTIVE_LINES, ACTIVE_SLOT_BYTES, GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ, IRQ_NESTING, NO_LINE, PRIORITIES, REPLY_ADDRESS, REPLY_FUNCTION, TICK_CELL, TICK_LINE, TICK_PRIORITY,
};
use crate::channel;
use crate::check;
use crate::fault;
use crate::form::{read_word, Form, Load, Trigger};
use crate::page::{self, core0, core1, flag, frame, owner, phase, status, trigger};

/// Where a stream's state lives: core 0's or core 1's block.
#[derive(Clone, Copy)]
pub struct Stream {
    pub slot: u32,
    pub countdown: u32,
    pub cycle: u32,
    pub word: u32,
    pub frame: u32,
}

impl Stream {
    pub const fn core0(form: &Form) -> Self {
        let base = form.core0;
        Self { slot: base + core0::SLOT, countdown: base + core0::COUNTDOWN, cycle: base + core0::CYCLE, word: base + core0::WORD, frame: base + core0::FRAME }
    }

    pub const fn core1(form: &Form) -> Self {
        let base = form.core1;
        Self { slot: base + core1::SLOT, countdown: base + core1::COUNTDOWN, cycle: base + core1::CYCLE, word: base + core1::WORD, frame: base + core1::FRAME }
    }
}

/// S2c's lamp code: 0 healthy (mask 0x3f and Task 1 started), 1 machine 5 at 1, 2..5 machine 2 at 1..4, 6 gate
/// passed with Task 1 not started, 7 other.
pub fn stall_code(machine2: u16, machine5: u16, gate_passed: bool, task1_started: bool) -> u32 {
    if gate_passed && task1_started {
        0
    } else if machine5 == 1 {
        1
    } else if (1..=4).contains(&machine2) {
        machine2 as u32 + 1
    } else if gate_passed {
        6
    } else {
        7
    }
}

/// The gate mask's bits in the status word. Core 1's frames use the top one for `status::CORE1_REGIONS`.
const MASK_BITS: u32 = if cfg!(xm1_witness_core1) { 0xff & !status::CORE1_REGIONS } else { 0xff };

/// The status word without its cycle and sender bits, and the lamp code.
#[inline(never)]
pub fn status<B: Bus>(bus: &mut B, form: &Form) -> (u32, u32) {
    let base = form.core0;
    let mask = bus.load32(form.gate.mask);
    let machine2 = bus.load16(form.gate.machine2);
    let machine5 = bus.load16(form.gate.machine5);
    let task1_started = bus.load8(form.gate.task1_state) != 0;
    let code = stall_code(machine2, machine5, mask == 0x3f, task1_started);
    let mut word = (mask & MASK_BITS) << status::MASK_SHIFT | code << status::CODE_SHIFT;
    if code != 0 {
        word |= status::PENDING;
    }
    if machine5 == 1 {
        word |= status::MACHINE5_PENDING;
    }
    if (1..=4).contains(&machine2) {
        word |= status::MACHINE2_PENDING;
    }
    if !task1_started {
        word |= status::TASK1_PENDING;
    }
    if core1_faulted(bus, form) {
        word |= status::CORE1_FAULT;
    }
    if bus.load32(base + core0::FAULT_A) != 0 {
        word |= status::CORE0_FAULT;
    }
    if let Some(guard) = form.guard {
        if bus.load32(guard.last) != 0 {
            word |= status::GUARD_REFUSED;
        }
    }
    if form.core0_bytes > core0::FOREIGN_TAG && bus.load32(base + core0::FOREIGN_TAG) != 0 {
        word |= status::FOREIGN_TAG;
    }
    if bus.load32(base + core0::INTERRUPTED_NESTED) != 0 {
        word |= status::INTERRUPTED_NESTED;
    }
    if bus.load32(base + core0::PHASE) != phase::STREAM {
        word |= status::LATCHED;
    }
    let armed = bus.load32(base + core0::TRIGGER);
    if armed & trigger::PLAYED != 0 {
        word |= status::PLAYED;
    }
    if armed & trigger::ARMED != 0 {
        word |= status::ARMED;
    }
    if armed & trigger::DUE != 0 {
        word |= status::DUE;
    }
    (word, code)
}

/// Whether domain B's stock dispatcher recorded an exception: its class word is nonzero. A RAM read from core 0, so it
/// needs no code on core 1.
#[inline(never)]
pub fn core1_faulted<B: Bus>(bus: &mut B, form: &Form) -> bool {
    bus.load32(form.record_b) != 0
}

/// `xm1_witness_panic::witness_line::TEST_TERMINAL`, whose next line is `CORE1_PROVEN`, checked in `target`.
pub const TERMINAL_LINE: u32 = 1;

/// Checks what the IRQ entry left for this tick: the global lock holds core 0's tag, and the tick priority's active slot
/// names the tick's line. A nested tick also records which priorities were active and how deep.
#[inline(always)]
fn check_entry<B: Bus>(bus: &mut B, form: &Form) {
    if form.core0_bytes <= core0::NESTING {
        return;
    }
    let lock = bus.load32(GLOBAL_LOCK);
    if lock != GLOBAL_LOCK_CORE0_IRQ {
        let at = form.core0 + core0::FOREIGN_TAG;
        let seen = bus.load32(at) >> 24;
        bus.store32(at, (seen + (seen != 0xff) as u32) << 24 | lock & 0xff_ffff);
    }
    if bus.load32(ACTIVE_LINES + TICK_PRIORITY * ACTIVE_SLOT_BYTES) != TICK_LINE {
        let at = form.core0 + core0::SLOT_MISSES;
        let misses = bus.load32(at);
        bus.store32(at, misses.wrapping_add(1));
    }
    let depth = bus.load32(IRQ_NESTING);
    if depth > 1 {
        let at = form.core0 + core0::NESTING;
        let seen = bus.load32(at);
        let mut occupied = seen & 0xffff;
        for priority in 0..PRIORITIES {
            if bus.load32(ACTIVE_LINES + priority * ACTIVE_SLOT_BYTES) != NO_LINE {
                occupied |= 1 << priority;
            }
        }
        bus.store32(at, occupied | (seen >> 16).max(depth.min(0xff)) << 16);
    }
}

/// Counts a change of the gate states or mask at `tick`.
#[inline(never)]
fn track_gate<B: Bus>(bus: &mut B, form: &Form, tick: u32) {
    let base = form.core0;
    let signature = read_word(bus, form.gate_states, 0, 0) ^ bus.load32(form.gate.mask).rotate_left(13);
    if signature != bus.load32(base + core0::SIGNATURE) {
        bus.store32(base + core0::SIGNATURE, signature);
        let changes = bus.load32(base + core0::CHANGES);
        bus.store32(base + core0::CHANGES, changes.saturating_add(1));
        bus.store32(base + core0::CHANGE_TICK, tick);
    }
}

/// The progress word: the syslog ring's write index in bits 0..16, gate changes in bits 16..24, and ticks since the
/// last change in units of `page::PROGRESS_TICKS` in bits 24..32, both saturating.
#[inline(never)]
pub fn progress<B: Bus>(bus: &mut B, form: &Form) -> u32 {
    let base = form.core0;
    let index = form.syslog_index.map_or(0, |address| bus.load16(address) as u32);
    let since = bus.load32(TICK_CELL).wrapping_sub(bus.load32(base + core0::CHANGE_TICK)) / page::PROGRESS_TICKS;
    index | bus.load32(base + core0::CHANGES).min(0xff) << 16 | since.min(0xff) << 24
}

#[inline(never)]
pub fn drive<B: Bus>(bus: &mut B, form: &Form, lit: bool) {
    drive_inline(bus, form, lit)
}

/// Stores the lamp when `lit` differs from its level or nothing stored yet.
#[inline(always)]
pub fn drive_inline<B: Bus>(bus: &mut B, form: &Form, lit: bool) {
    let level = form.core0 + core0::LEVEL;
    let stores = form.core0 + core0::STORES;
    let count = bus.load32(stores);
    if count == 0 || (bus.load32(level) != 0) != lit {
        drive_lamp(bus, lit);
        bus.store32(level, lit as u32);
        bus.store32(stores, count.wrapping_add(1));
    }
}

/// Word `index` of core 1's fault frame. Domain B's record holds no interrupted lr. The bank has no room for the panic test
/// here, so a core-1 panic carries no unit or line and its saved pc names the panic site.
#[cfg_attr(not(xm1_witness_check), inline(always))]
#[cfg_attr(xm1_witness_check, inline(never), link_section = ".text.check")]
fn core1_fault_word<B: Bus>(bus: &mut B, form: &Form, index: u32) -> u32 {
    let class = bus.load32(form.record_b);
    let nested = bus.load32(form.core0 + core0::FAULT_B) & 0xffff > 1;
    let code = fault::code_word(bus, class, form.record_b + 4, true, nested, form.running[1], form.tasks[1], false);
    fault::fault_word(bus, index, code, form.record_b + 4, 0)
}

/// Word `index` of a frame of `kind`; `extra` is OR-ed into the status word.
#[inline(never)]
fn frame_word<B: Bus>(bus: &mut B, form: &Form, kind: u32, index: u32, extra: u32) -> u32 {
    if kind == frame::FAULT_B {
        return core1_fault_word(bus, form, index);
    }
    if form.check.is_some() && kind == frame::CHECK {
        return check::frame_word(bus, form, index);
    }
    let (status_word, _) = status(bus, form);
    let progress_word = progress(bus, form);
    match form.words.get(index as usize) {
        Some(&word) => read_word(bus, word, status_word | extra, progress_word),
        None => 0,
    }
}

/// One tick of `stream`: the next half-bit when the countdown ran out, the next frame after the last half-bit.
/// `extra` is OR-ed into the status word with the frame's cycle.
#[inline(never)]
pub fn stream_step<B: Bus>(bus: &mut B, form: &Form, stream: Stream, extra: u32) {
    let cycle = bus.load32(stream.cycle);
    let countdown = bus.load32(stream.countdown);
    if cycle != 0 && countdown != 0 {
        bus.store32(stream.countdown, countdown - 1);
        return;
    }
    let mut slot = bus.load32(stream.slot).wrapping_add(1);
    let mut shape = bus.load32(stream.frame);
    let mut cycle = cycle;
    if cycle == 0 || slot >= channel::slots(shape & 0xffff) {
        shape = if core1_faulted(bus, form) {
            frame::FAULT_B << 16 | fault::frame_words(bus.load32(form.record_b))
        } else if check::raised(bus, form) {
            frame::CHECK << 16 | fault::FRAME_WORDS
        } else {
            frame::STATUS << 16 | form.words.len() as u32
        };
        bus.store32(stream.frame, shape);
        cycle = cycle.wrapping_add(1);
        bus.store32(stream.cycle, cycle);
        slot = 0;
    }
    bus.store32(stream.slot, slot);
    let half = half_bit(bus, form);
    bus.store32(stream.countdown, half - 1);
    let lit = match channel::position(slot) {
        None => slot < channel::SYNC_LIT,
        Some((index, bit, second)) => {
            let word = if bit == 0 && !second {
                let word = frame_word(bus, form, shape >> 16, index, extra | (cycle & status::CYCLE_MASK) << status::CYCLE_SHIFT);
                bus.store32(stream.word, word);
                word
            } else {
                bus.load32(stream.word)
            };
            channel::lit(word, slot)
        }
    };
    drive(bus, form, lit);
}

#[inline(never)]
pub fn half_bit<B: Bus>(bus: &mut B, form: &Form) -> u32 {
    or_default(bus.load32(form.core0 + core0::HALF_BIT), page::DEFAULT_HALF_BIT)
}

#[inline(never)]
fn or_default(value: u32, default: u32) -> u32 {
    if value == 0 { default } else { value }
}

/// The test terminal (`page::trigger`). After the receipt shows play-complete, the first change of the service
/// reply's echoes arms it with the diagnostic stream word recorded, and `QUIET` ticks without a further change make it
/// due; with no change for `DEADLINE` ticks after play-complete it is due unarmed. Once due, the first outermost tick
/// that reads the global lock as `GLOBAL_LOCK_CORE0_IRQ` takes it. With `step`, falling due the first time instead arms
/// core 1's step and moves the due tick `page::STEP_TICKS` on, which later replies do not move, and the terminal's line
/// says whether core 1 ran it. Play-complete counts only while K5's helper page is present. Returns whether this tick
/// took it.
#[inline(never)]
fn trigger_step<B: Bus>(bus: &mut B, form: &Form, tick: u32, step: bool) -> bool {
    let Some(t) = form.trigger else { return false };
    let base = bus.anchor(form.core0 + core0::TRIGGER) - core0::TRIGGER;
    let core1 = base.wrapping_add(form.core1.wrapping_sub(form.core0));
    let mut state = bus.load32(base + core0::TRIGGER);
    if state & trigger::FIRED != 0 {
        return false;
    }
    if state & trigger::DUE == 0 {
        state = arm_step(bus, base, core1, t, tick, state, step);
        if state & trigger::DUE == 0 {
            return false;
        }
    }
    let lock = bus.load32(GLOBAL_LOCK);
    let outermost = bus.outermost_tick();
    // The `witness-k-debug` control: the lock word read and whether the tick is outermost (bit 31), each due tick.
    #[cfg(xm1_witness_debug)]
    bus.store32(form.core1 + 0xf0, lock | (outermost as u32) << 31);
    if lock == GLOBAL_LOCK_CORE0_IRQ && outermost {
        bus.store32(base + core0::TRIGGER, state | trigger::FIRED);
        let proven = state & trigger::STEPPED != 0 && bus.load32(core1 + core1::PROVEN) == core1::PROVEN_VALUE;
        bus.test_terminal(TERMINAL_LINE + proven as u32);
        return true;
    }
    false
}

/// The trigger state after this tick's play-complete, reply and `DUE_TICK` checks.
#[inline(always)]
fn arm_step<B: Bus>(bus: &mut B, base: u32, core1: u32, t: Trigger, tick: u32, state: u32, step: bool) -> u32 {
    let reply = bus.reply_function();
    if state & trigger::PLAYED == 0
        && (bus.load32(base - t.helper_magic_below) != t.helper_magic_value || bus.load32(t.phase) != t.played)
    {
        return state;
    }
    let stamp = bus.load32(reply).wrapping_add(bus.load32(reply + REPLY_ADDRESS - REPLY_FUNCTION));
    if state & trigger::PLAYED == 0 {
        bus.store32(base + core0::ACTIVITY_STAMP, stamp);
        let deadline = or_default(bus.load32(base + core0::DEADLINE), page::DEFAULT_DEADLINE);
        bus.store32(base + core0::DUE_TICK, tick.wrapping_add(deadline));
        bus.store32(base + core0::TRIGGER, trigger::PLAYED);
        return trigger::PLAYED;
    }
    if state & trigger::STEPPED == 0 && stamp != bus.load32(base + core0::ACTIVITY_STAMP) {
        bus.store32(base + core0::ACTIVITY_STAMP, stamp);
        let quiet = or_default(bus.load32(base + core0::QUIET), page::DEFAULT_QUIET);
        bus.store32(base + core0::DUE_TICK, tick.wrapping_add(quiet));
        if state & trigger::ARMED != 0 {
            return state;
        }
        let diagnostic = bus.load32(t.diagnostic_stream);
        bus.store32(base + core0::DIAGNOSTIC_STREAM, diagnostic);
        bus.store32(base + core0::TRIGGER, state | trigger::ARMED);
        return state | trigger::ARMED;
    }
    if (tick.wrapping_sub(bus.load32(base + core0::DUE_TICK)) as i32) < 0 {
        return state;
    }
    if step && state & trigger::STEPPED == 0 {
        bus.store32(base + core0::DUE_TICK, tick.wrapping_add(page::STEP_TICKS));
        bus.store32(base + core0::TRIGGER, state | trigger::STEPPED);
        bus.store32(core1 + core1::ENTER, 1);
        return state | trigger::STEPPED;
    }
    bus.store32(base + core0::TRIGGER, state | trigger::DUE);
    state | trigger::DUE
}

/// W0 after the latch: `CALIBRATION_WORD` framed once at each of `CALIBRATION_HALF_BITS`. `SLOT` holds the segment
/// in bits 16..32 and the half-bit in bits 0..16.
#[inline(never)]
fn calibration_step<B: Bus>(bus: &mut B, form: &Form, flags: u32) {
    let base = form.core0;
    let countdown = base + core0::COUNTDOWN;
    let left = bus.load32(countdown);
    if left > 1 {
        bus.store32(countdown, left - 1);
        return;
    }
    let (mut segment, mut slot) = if bus.load32(base + core0::PHASE) == phase::CALIBRATION {
        let at = bus.load32(base + core0::SLOT);
        (at >> 16, (at & 0xffff) + 1)
    } else {
        (0, 0)
    };
    if slot >= channel::slots(1) {
        segment += 1;
        slot = 0;
    }
    if segment as usize >= channel::CALIBRATION_HALF_BITS.len() {
        bus.store32(base + core0::PHASE, after_w0(flags));
        drive(bus, form, false);
        return;
    }
    bus.store32(base + core0::PHASE, phase::CALIBRATION);
    bus.store32(base + core0::SLOT, segment << 16 | slot);
    bus.store32(countdown, channel::CALIBRATION_HALF_BITS[segment as usize]);
    drive(bus, form, channel::lit(channel::CALIBRATION_WORD, slot));
}

/// Returns core 0's stream to its first frame, which is core 1's fault frame while domain B's class word is set, else the
/// runtime-helper check's.
#[inline(always)]
fn restream<B: Bus>(bus: &mut B, form: &Form) {
    bus.store32(form.core0 + core0::PHASE, phase::STREAM);
    bus.store32(form.core0 + core0::CYCLE, 0);
}

/// Core 0's leaf, called from `0x40b58` on core index 0. A core-1 fault or an alarm of the runtime-helper check stops the
/// test terminal's trigger step and returns every phase after the latch to the stream. After the latch a tick leaves the gate signature, the status
/// word and the journal cells as the latch tick left them.
#[inline(never)]
pub fn core0_tick<B: Bus>(bus: &mut B, form: &Form) {
    let base = form.core0;
    if bus.load32(base + core0::MAGIC) != page::MAGIC_VALUE {
        return;
    }
    let (pc, nested) = bus.interrupted_pc();
    bus.store32(base + core0::INTERRUPTED_PC, pc);
    bus.store32(base + core0::INTERRUPTED_NESTED, nested as u32);
    check_entry(bus, form);
    let phase_now = bus.load32(base + core0::PHASE);
    // First, because it also copies core 1's half of the check's journal word.
    let raised = check::raised(bus, form);
    let alarm = core1_faulted(bus, form) || raised;
    if phase_now == phase::STEADY && !alarm {
        return;
    }
    let tick = bus.load32(TICK_CELL);
    let flags = bus.load32(base + core0::FLAGS);
    if phase_now != phase::STREAM {
        if alarm {
            if phase_now != phase::FAULT && bus.load32(base + core0::OWNER) == owner::LEAF {
                restream(bus, form);
            }
            return;
        }
        if flags & flag::TRIGGER != 0 && trigger_step(bus, form, tick, flags & flag::CORE1_STEP != 0) && phase_now == phase::QUIET {
            bus.store32(base + core0::PHASE, phase::STEADY);
        }
        if matches!(phase_now, phase::CALIBRATION_WAIT | phase::CALIBRATION)
            && bus.load32(base + core0::OWNER) == owner::LEAF
        {
            calibration_step(bus, form, flags);
        }
        return;
    }
    // The `witness-k-stream` control: the stream never latches, as if a gate input were withheld.
    #[cfg(xm1_witness_stream)]
    let flags = flags & !flag::LATCH;
    if flags & flag::TRIGGER != 0 && !alarm {
        trigger_step(bus, form, tick, flags & flag::CORE1_STEP != 0);
    }
    if alarm && form.check.is_some() && bus.load32(Stream::core0(form).frame) >> 16 == frame::STATUS {
        restream(bus, form);
    }
    track_gate(bus, form, tick);
    let (mut status_word, code) = status(bus, form);
    let own = bus.load32(base + core0::OWNER) == owner::LEAF;
    let latch = own && flags & flag::LATCH != 0 && code == 0 && !alarm;
    if latch {
        status_word |= status::LATCHED;
    }
    if let Some(cells) = form.journal {
        bus.store32(cells[0], status_word);
        let stores = bus.load32(base + core0::STORES);
        bus.store32(cells[1], stores);
    }
    if !own {
        return;
    }
    if latch {
        bus.store32(base + core0::LATCH_TICK, tick);
        let next = if flags & flag::CALIBRATE != 0 { phase::CALIBRATION_WAIT } else { after_w0(flags) };
        bus.store32(base + core0::PHASE, next);
        let delay = or_default(bus.load32(base + core0::CALIBRATION_DELAY), page::DEFAULT_CALIBRATION_DELAY);
        bus.store32(base + core0::COUNTDOWN, delay);
        drive(bus, form, false);
        return;
    }
    stream_step(bus, form, Stream::core0(form), 0);
}

/// The phase after the latch and W0: `QUIET` while the test terminal is armed, else `STEADY`. A `QUIET` tick that
/// takes the terminal moves to `STEADY`.
#[inline(always)]
fn after_w0(flags: u32) -> u32 {
    if flags & flag::TRIGGER != 0 { phase::QUIET } else { phase::STEADY }
}

/// Core 1's failover: takes the lamp once core 0's tick cell stood still for `STALL_TICKS` of core 1's ticks, and gives it
/// back when the cell moves.
#[inline(never)]
pub fn core1_tick<B: Bus>(bus: &mut B, form: &Form) {
    core1_tick_with(bus, form, |bus| core1_step(bus, form, 0));
}

/// One tick of core 1's stream while core 0's tick stands still.
/// `extra` joins the status word.
pub fn core1_step<B: Bus>(bus: &mut B, form: &Form, extra: u32) {
    stream_step(bus, form, Stream::core1(form), extra | status::SENT_BY_CORE1 | status::CORE0_TICK_STOPPED);
}

/// `core1_tick` with `step` as what core 1 sends in a tick.
#[inline(always)]
pub fn core1_tick_with<B: Bus>(bus: &mut B, form: &Form, step: impl FnOnce(&mut B)) {
    let base = form.core0;
    if bus.load32(base + core0::MAGIC) != page::MAGIC_VALUE {
        return;
    }
    let seen_at = form.core1 + core1::SEEN_TICK;
    let stall_at = form.core1 + core1::STALL;
    let cell = bus.load32(TICK_CELL);
    let stopped = cell == bus.load32(seen_at);
    let stall = if stopped { bus.load32(stall_at).saturating_add(1) } else { 0 };
    bus.store32(seen_at, cell);
    bus.store32(stall_at, stall);
    if bus.load32(base + core0::OWNER) == owner::CORE1 {
        if !stopped {
            release(bus, form);
            bus.store32(base + core0::OWNER, owner::LEAF);
            bus.dsb();
            return;
        }
    } else {
        // After core 0's fault or test terminal too, once its W2 has given the owner word back.
        if stall < page::STALL_TICKS || !bus.claim(base + core0::OWNER, owner::CORE1) {
            return;
        }
    }
    step(bus);
}

/// Leaves the lamp to core 0's leaf after another sender used it: dark and recorded so, whatever `LEVEL` held, and a frame
/// of the stream starts again. The stores are ordered before the caller's store of the owner word.
#[inline(never)]
pub fn release<B: Bus>(bus: &mut B, form: &Form) {
    drive_lamp(bus, false);
    bus.store32(form.core0 + core0::LEVEL, 0);
    bus.store32(form.core0 + core0::CYCLE, 0);
    bus.store32(form.core1 + core1::CYCLE, 0);
    bus.store32(form.core1 + core1::FRAME, 0);
    bus.dsb();
}

/// The longest frame a form sends, in words.
pub fn longest_frame(form: &Form) -> u32 {
    (form.words.len() as u32).max(fault::FRAME_WORDS)
}

/// Whether the status word is word 0 and no other word carries it.
pub fn status_first(form: &Form) -> bool {
    form.words.iter().enumerate().all(|(index, word)| word.iter().any(|field| field.load == Load::Status) == (index == 0))
}
