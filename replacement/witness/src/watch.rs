//! Core 0's watch on core 1 (KD3a), in core 1's bank: every core-0 tick compares the tick cell with the one core 1's leaf
//! last read. Once core 1's is `page::WATCH_TICKS` behind, core 0's ticks send a frame that names core 1 in place of core
//! 0's own leaf. The watch never owns the lamp: like the leaf it stores only while the owner word is `LEAF`, so core 0's
//! W2, a bounded wait and core 1 each take the lamp from it. A core-1 fault, an alarm of the runtime-helper check and core
//! 0's own fault keep the leaf's frames.

use crate::bus::{Bus, GLOBAL_LOCK, TICK_CELL};
use crate::channel;
use crate::check;
use crate::core1::STANDBY_TASK;
use crate::fault;
use crate::form::Form;
use crate::leaf;
use crate::page::{self, code, core0, core1, owner, phase, watch};

pub const FRAME_WORDS: u32 = 5;

/// The frame's unit, a site of a bounded wait's class between `core1::Site`'s.
pub const UNIT: u32 = 0x18;
const _: () = assert!(UNIT <= code::UNIT_MASK);

/// The words of the frame: the code word, with the global lock's tag and core 1's running task, the pc core 1's last tick
/// interrupted, the lock and waiter of an expired acquire on core 1, and the tick core 1 last read.
fn snapshot<B: Bus>(bus: &mut B, form: &Form) {
    let task = fault::task_id(bus.load32(form.running[1]), form.tasks[1]);
    let tag = bus.load32(GLOBAL_LOCK) & code::TASK_MASK;
    let words = [
        code::MARKER | code::CORE1 | code::BOUNDED_WAIT << code::CLASS_SHIFT | UNIT << code::UNIT_SHIFT | task << code::LINE_SHIFT | tag,
        bus.load32(form.core1 + core1::INTERRUPTED_PC),
        bus.load32(form.core1 + core1::WAIT_LOCK),
        bus.load32(form.core1 + core1::WAIT_CALLER),
        bus.load32(form.core1 + core1::SEEN_TICK),
    ];
    for (index, word) in words.iter().enumerate() {
        bus.store32(form.core1 + watch::FRAME + 4 * index as u32, *word);
    }
}

/// One tick of the frame, `page::watch::SLOT`'s half-bit for the configured number of ticks.
fn send<B: Bus>(bus: &mut B, form: &Form) {
    let base = form.core1;
    let left = bus.load32(base + watch::COUNTDOWN);
    if left > 1 {
        bus.store32(base + watch::COUNTDOWN, left - 1);
        return;
    }
    let mut slot = bus.load32(base + watch::SLOT);
    if slot >= channel::slots(FRAME_WORDS) {
        slot = 0;
    }
    if slot == 0 {
        snapshot(bus, form);
    }
    let word = match channel::position(slot) {
        Some((index, _, _)) => bus.load32(base + watch::FRAME + 4 * index),
        None => 0,
    };
    bus.store32(base + watch::SLOT, slot + 1);
    let half = leaf::half_bit(bus, form);
    bus.store32(base + watch::COUNTDOWN, half);
    leaf::drive(bus, form, channel::lit(word, slot));
}

/// Core 0's leaf starts its frame again, or finds the lamp dark after the latch.
fn give_back<B: Bus>(bus: &mut B, form: &Form) {
    let longest = bus.load32(form.core1 + watch::LONGEST);
    bus.store32(form.core1 + watch::LIMIT, longest);
    bus.store32(form.core1 + watch::SLOT, 0);
    bus.store32(form.core1 + watch::COUNTDOWN, 0);
    leaf::release(bus, form);
}

/// The ticks the tick cell is ahead of the one core 1 last read exceed `watch::LIMIT`. Returns whether the watch took this
/// tick; core 0's leaf runs otherwise.
#[inline(never)]
pub fn behind<B: Bus>(bus: &mut B, form: &Form) -> bool {
    let base = form.core1;
    let seen = bus.load32(base + core1::SEEN_TICK);
    // Core 1 has not ticked yet.
    if seen == 0 || bus.load32(form.core0 + core0::MAGIC) != page::MAGIC_VALUE {
        return false;
    }
    let tick = bus.load32(TICK_CELL);
    if bus.load32(form.running[1]) == STANDBY_TASK {
        bus.store32(base + watch::EXCUSED, tick);
    }
    // Core 1 answers for the time since its standby ended, not for the standby.
    let age = tick.wrapping_sub(seen);
    let answered = tick.wrapping_sub(bus.load32(base + watch::EXCUSED));
    let sending = bus.load32(base + watch::LIMIT) == watch::SENDING;
    if age.min(answered) < page::WATCH_TICKS {
        if age <= answered && age > bus.load32(base + watch::LONGEST) {
            bus.store32(base + watch::LONGEST, age);
            if !sending {
                bus.store32(base + watch::LIMIT, age);
            }
        }
        if sending {
            give_back(bus, form);
        }
        return false;
    }
    let alarm = leaf::core1_faulted(bus, form) || check::raised(bus, form) || bus.load32(form.core0 + core0::PHASE) == phase::FAULT;
    if alarm || bus.load32(form.core0 + core0::OWNER) != owner::LEAF {
        return false;
    }
    if !sending {
        bus.store32(base + watch::LIMIT, watch::SENDING);
        let reports = bus.load32(base + watch::REPORTS);
        bus.store32(base + watch::REPORTS, reports.wrapping_add(1));
    }
    send(bus, form);
    true
}
