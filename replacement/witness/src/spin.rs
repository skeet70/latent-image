//! The bounded wait's lamp code. A site that spins on a held lock word waits in `target`'s stub, which counts the tick
//! timer's wraps and, on core 0 after `EXPIRY_WRAPS` of them, calls `blink` on a stack of its own. The blink polls the
//! lock word: once it reads 0 the lamp returns to the level the leaf's state holds and the site takes the lock as stock
//! does.

use crate::bus::{drive_lamp, Bus, TIMER_RELOAD};
use crate::channel;
use crate::fault;
use crate::form::Form;
use crate::page::{self, code, core0, owner};
#[cfg(any(xm1_witness_vectors, test, xm1_witness_host))]
use xm1_trace_wire::vector_progress;

/// Tick-timer wraps, one per 10 ms tick, before a wait on core 0 shows its code.
pub const EXPIRY_WRAPS: u32 = 200;
/// Wraps between a refused wait's claims of the lamp.
const CLAIM_WRAPS: u32 = 200;
/// The longest frame, a wait on a word core 1 holds.
pub const FRAME_WORDS: usize = 6;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Site {
    /// Loader A's IRQ vector, on the global lock.
    IrqVector = 0,
    /// Image 4's critical pair, on the global lock.
    CriticalPair = 1,
    /// Loader A's scheduler and object lock acquire.
    SchedulerAcquire = 2,
}

impl Site {
    /// `xm1_witness_panic::Unit`'s ids, checked equal in `target`.
    pub const fn unit(self) -> u32 {
        0x13 + self as u32
    }
}

/// A wait on the lock word at `lock`. `caller` is the acquire's return address.
#[derive(Clone, Copy, Debug)]
pub struct Wait {
    pub site: Site,
    pub lock: u32,
    pub caller: u32,
}

/// Domain B's stock acquire stores 1; the owned acquire on core 0 stores its return address.
const SCHEDULER_HELD_BY_CORE1: u32 = 1;
/// The low bits of the global lock's tags `0x12` and `0x22`.
const GLOBAL_TAG_CORE: u32 = 0xf;
const GLOBAL_TAG_CORE1: u32 = 2;

fn held_by_core1(site: Site, held: u32) -> bool {
    match site {
        Site::SchedulerAcquire => held == SCHEDULER_HELD_BY_CORE1,
        Site::IrqVector | Site::CriticalPair => held & GLOBAL_TAG_CORE == GLOBAL_TAG_CORE1,
    }
}

/// Domain B's scheduler and object lock words, which core 1 waits on unbounded (`0xd39b0`).
const B_LOCKS: [u32; 2] = [0x400e_4580, 0x400e_4584];

/// `code::STAGE_SHIFT`'s bits: core 1's `vector_progress` word.
#[cfg(any(xm1_witness_vectors, test, xm1_witness_host))]
#[inline(always)]
fn core1_stage<B: Bus>(bus: &mut B) -> u32 {
    let word = bus.load32(vector_progress::ALIAS | vector_progress::STAGES[1]);
    let depth = (word >> vector_progress::DEPTH_SHIFT & vector_progress::DEPTH_MAX).min(code::STAGE_DEPTH_MAX);
    (word & code::STAGE_MASK | depth << code::STAGE_DEPTH_SHIFT) << code::STAGE_SHIFT
}

/// The frame for a lock word that reads `held`, and its length. Word 0 is the code word. With core 1 the holder, core
/// 1's W2 word, the class word and saved pc of the exception record core 1 filled, and domain B's lock words follow;
/// with core 0 the holder of a scheduler lock, the holder's and the waiter's return addresses and domain B's lock words
/// follow; core 0 holding the global lock sends the code word alone.
pub fn frame<B: Bus>(bus: &mut B, form: &Form, wait: Wait, held: u32) -> ([u32; FRAME_WORDS], u32) {
    let task = fault::task_id(bus.load32(form.running[0]), form.tasks[0]);
    let mut word = code::MARKER | code::BOUNDED_WAIT << code::CLASS_SHIFT | wait.site.unit() << code::UNIT_SHIFT | task << code::LINE_SHIFT;
    if wait.site != Site::SchedulerAcquire {
        word |= held & code::TASK_MASK;
    }
    if held_by_core1(wait.site, held) {
        // Core 1's undefined and svc entries fill domain B's record; its aborts leave image 4's handlers through loader
        // A's dispatcher and fill domain A's.
        let record = if bus.load32(form.record_b) != 0 { form.record_b } else { form.record_a };
        #[cfg(any(xm1_witness_vectors, test, xm1_witness_host))]
        let stage = core1_stage(bus);
        #[cfg(not(any(xm1_witness_vectors, test, xm1_witness_host)))]
        let stage = 0;
        let words = [
            word | code::CORE1 | stage,
            bus.load32(form.core0 + core0::FAULT_B),
            bus.load32(record),
            fault::saved_pc(bus, record + 4),
            bus.load32(B_LOCKS[0]),
            bus.load32(B_LOCKS[1]),
        ];
        (words, 6)
    } else if wait.site == Site::SchedulerAcquire {
        ([word, held, wait.caller, bus.load32(B_LOCKS[0]), bus.load32(B_LOCKS[1]), 0], 5)
    } else {
        ([word, 0, 0, 0, 0, 0], 1)
    }
}

/// Waits `counts` timer reloads or until `lock` reads 0, and returns whether it does. `held` keeps its last other value.
#[inline(always)]
pub(crate) fn released<B: Bus>(bus: &mut B, lock: u32, counts: u32, held: &mut u32) -> bool {
    fault::wait_unless(bus, counts.saturating_mul(TIMER_RELOAD), |bus| match bus.load32(lock) {
        0 => true,
        value => {
            *held = value;
            false
        }
    })
}

/// Sends `wait`'s frame until its lock word reads 0, and returns the word as last seen held. The lamp is left alone
/// without the witness block and while another writer owns it, which is asked again every
/// `CLAIM_WRAPS`.
#[inline(never)]
pub fn blink<B: Bus>(bus: &mut B, form: &Form, wait: Wait, mut held: u32) -> u32 {
    let base = form.core0;
    let present = bus.load32(base + core0::MAGIC) == page::MAGIC_VALUE;
    // A wait inside core 0's W2 finds the word already `CORE0` and leaves the claim to W2.
    let inherited = bus.load32(base + core0::OWNER) == owner::CORE0;
    let mut shown = false;
    let half = match bus.load32(base + core0::HALF_BIT) {
        0 => page::DEFAULT_HALF_BIT,
        value => value,
    };
    'released: loop {
        shown = shown || present && !inherited && bus.claim(base + core0::OWNER, owner::CORE0);
        let (words, count) = frame(bus, form, wait, held);
        for (index, word) in words.iter().enumerate() {
            bus.store32(base + core0::SPIN_FRAME + 4 * index as u32, *word);
        }
        let (slots, counts) = if shown { (channel::slots(count), half) } else { (1, CLAIM_WRAPS) };
        for slot in 0..slots {
            if shown {
                let word = channel::position(slot).and_then(|(index, _, _)| words.get(index as usize)).copied().unwrap_or(0);
                drive_lamp(bus, channel::lit(word, slot));
            }
            if released(bus, wait.lock, counts, &mut held) {
                break 'released;
            }
        }
    }
    if shown {
        let level = bus.load32(base + core0::LEVEL) != 0;
        drive_lamp(bus, level);
        bus.store32(base + core0::OWNER, owner::LEAF);
        bus.dsb();
    }
    held
}
