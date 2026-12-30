//! What core 1 runs from its own bank (KD3a): the tick leaf, and the bounded waits' lamp code for domain B's vector and
//! lock acquire. Core 1 takes the lamp only once core 0's tick cell has stood still for the whole wait.

use crate::bus::{drive_lamp, Bus, CORE1_ACTIVE_LINES, CORE1_IRQ_NESTING, GLOBAL_LOCK, GLOBAL_LOCK_CORE1_IRQ, TICK_CELL};
use crate::channel;
use crate::fault;
use crate::form::Form;
use crate::leaf;
use crate::page::{self, code, core0, core1, owner, status, wait};
use crate::spin::released;

/// Tick-timer wraps before a wait looks at the tick cell, and between two looks.
pub const EXPIRY_WRAPS: u32 = 200;
pub const FRAME_WORDS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Site {
    /// Loader B's IRQ vector, on the global lock.
    IrqVector = 0,
    /// Loader B's lock acquire, on a scheduler or object lock.
    LockAcquire = 1,
}

impl Site {
    /// The code word's unit in a bounded wait's frame, whose class sets it apart from the panic units `0x16` and `0x17`.
    pub const fn unit(self) -> u32 {
        0x16 + self as u32
    }
}

// Bit 7, a panic's sixth unit bit, belongs to the lock tag here.
const _: () = assert!(Site::LockAcquire.unit() <= code::UNIT_MASK);

/// A wait on the lock word at `lock`. `caller` is the acquire's return address.
#[derive(Clone, Copy, Debug)]
pub struct Wait {
    pub site: Site,
    pub lock: u32,
    pub caller: u32,
}

/// Task 93, core 1's standby task: it waits in `wfi` with the tick line off, and core 0 stops its own tick then.
pub const STANDBY_TASK: u32 = 0x400f_12ec;

#[inline(always)]
fn standby<B: Bus>(bus: &mut B, form: &Form) -> bool {
    bus.load32(form.running[1]) == STANDBY_TASK
}

/// The frame of a wait on a word that reads `held`, and its length: the code word, the status word, the class word and
/// saved pc of domain A's exception record, and for the acquire the word and the waiter's return address.
#[inline(always)]
pub fn frame<B: Bus>(bus: &mut B, form: &Form, wait: Wait, held: u32) -> ([u32; FRAME_WORDS], u32) {
    let task = fault::task_id(bus.load32(form.running[1]), form.tasks[1]);
    let mut word = code::MARKER | code::BOUNDED_WAIT << code::CLASS_SHIFT | wait.site.unit() << code::UNIT_SHIFT | task << code::LINE_SHIFT;
    if wait.site == Site::IrqVector {
        word |= held & code::TASK_MASK;
    }
    let (state, _) = leaf::status(bus, form);
    let class = bus.load32(form.record_a);
    let pc = if class == 0 { 0 } else { fault::saved_pc(bus, form.record_a + 4) };
    let words = [word, state | status::SENT_BY_CORE1 | status::CORE0_TICK_STOPPED, class, pc, held, wait.caller];
    (words, if wait.site == Site::IrqVector { 4 } else { 6 })
}

/// After `EXPIRY_WRAPS` wraps of a wait that began with the tick cell's low half at `cell`: records it and, with the cell
/// unmoved, claims the lamp and sends the frame until the word reads 0 or the cell moves.
#[inline(never)]
pub fn expired<B: Bus>(bus: &mut B, form: &Form, wait: Wait, cell: u32, mut held: u32) {
    let block = form.core1;
    bus.store32(block + core1::LONGEST_WAITS + 4 * wait.site as u32, wait::EXPIRED << wait::WRAPS_SHIFT | held & wait::HOLDER_MASK);
    if wait.site == Site::LockAcquire {
        bus.store32(block + core1::WAIT_LOCK, wait.lock);
        bus.store32(block + core1::WAIT_CALLER, wait.caller);
    }
    let base = form.core0;
    if bus.load32(TICK_CELL) & 0xffff != cell || standby(bus, form) || bus.load32(base + core0::MAGIC) != page::MAGIC_VALUE {
        return;
    }
    if !bus.claim(base + core0::OWNER, owner::CORE1) {
        return;
    }
    let half = match bus.load32(base + core0::HALF_BIT) {
        0 => page::DEFAULT_HALF_BIT,
        value => value,
    };
    'sending: while bus.load32(TICK_CELL) & 0xffff == cell {
        let (words, count) = frame(bus, form, wait, held);
        for (index, word) in words.iter().enumerate() {
            bus.store32(block + core1::SPIN_FRAME + 4 * index as u32, *word);
        }
        for slot in 0..channel::slots(count) {
            let word = channel::position(slot).and_then(|(index, _, _)| words.get(index as usize)).copied().unwrap_or(0);
            drive_lamp(bus, channel::lit(word, slot));
            if released(bus, wait.lock, half, &mut held) {
                break 'sending;
            }
        }
    }
    let level = bus.load32(base + core0::LEVEL) != 0;
    drive_lamp(bus, level);
    bus.store32(base + core0::OWNER, owner::LEAF);
    bus.dsb();
}

/// Checks what the IRQ entry left for this tick, as core 0's leaf does: the global lock holds core 1's tag, and the tick
/// priority's active slot names the tick's line. A nested tick also records the largest nesting count.
#[inline(always)]
fn check_entry<B: Bus>(bus: &mut B, form: &Form, nested: bool) {
    let block = form.core1;
    let lock = bus.load32(GLOBAL_LOCK);
    if lock != GLOBAL_LOCK_CORE1_IRQ {
        let at = block + core1::FOREIGN_TAG;
        let seen = bus.load32(at) >> 24;
        bus.store32(at, (seen + (seen != 0xff) as u32) << 24 | lock & 0xff_ffff);
    }
    if bus.load32(CORE1_ACTIVE_LINES + crate::bus::TICK_PRIORITY * crate::bus::ACTIVE_SLOT_BYTES) != crate::bus::TICK_LINE {
        let at = block + core1::SLOT_MISSES;
        let misses = bus.load32(at);
        bus.store32(at, misses.wrapping_add(1));
    }
    if nested {
        let depth = bus.load32(CORE1_IRQ_NESTING).max(bus.load32(block + core1::NESTING));
        bus.store32(block + core1::NESTING, depth);
    }
}

/// Core 1's leaf, called from `0xd0b58` on core index 1: the liveness words, the entry checks and the failover.
#[inline(never)]
pub fn tick<B: Bus>(bus: &mut B, form: &Form) {
    if bus.load32(form.core0 + core0::MAGIC) != page::MAGIC_VALUE {
        return;
    }
    let block = form.core1;
    let (pc, nested) = bus.interrupted_pc();
    bus.store32(block + core1::INTERRUPTED_PC, pc);
    bus.store32(block + core1::PROVEN, core1::PROVEN_VALUE);
    check_entry(bus, form, nested);
    if standby(bus, form) {
        bus.store32(block + core1::STALL, 0);
        return;
    }
    leaf::core1_tick(bus, form);
}
