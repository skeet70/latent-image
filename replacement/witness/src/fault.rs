//! W2, entered at the dispatcher's `bl 0x41668` (A `0x40cf4`, B `0xd0cf4`) once the exception record is complete:
//! counts the entry, sends the fault frame `CYCLES` times by busy-waiting on the tick timer, and leaves the lamp at
//! the inverse of its level on entry. An entry that finds its core's count already set is nested (a fault in stock's
//! log, report or companion poll): it sends the nested frame once and parks. Core 1 drives the lamp only in a
//! core-1-lamp build; otherwise its count alone tells core 0's leaf to stream core 1's fault frame.

use crate::bus::{Bus, TIMER_COUNT, TIMER_RELOAD};
use crate::channel;
use crate::form::Form;
use crate::leaf::{drive, half_bit};
use crate::page::{self, core0, owner, phase};

pub const CYCLES: u32 = 3;
pub const FRAME_WORDS: u32 = 5;
/// Polls that read an unchanged count before one reload's worth of counts is taken as elapsed.
pub const STALL_POLLS: u32 = 1 << 16;
/// The reload word stock's `0x41668` / `0xd1668` reads beside the count (`0x416d0`, `0xd16d0`).
pub const TIMER_RELOAD_WORD: u32 = 0xfff9_1004;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Restore r0 and r1 and run stock's `0x41668`.
    Continue,
    /// Stop here.
    Park,
}

/// Waits `counts` counts of the tick timer. Each poll's step is the shorter way round the reload between the two
/// reads, so either counting direction measures.
#[inline(never)]
pub fn wait<B: Bus>(bus: &mut B, counts: u32) {
    let reload = match bus.load32(TIMER_RELOAD_WORD) {
        0 => TIMER_RELOAD,
        value => value,
    };
    let mut previous = bus.load32(TIMER_COUNT);
    let mut elapsed = 0u32;
    let mut polls = 0u32;
    while elapsed < counts {
        let now = bus.load32(TIMER_COUNT);
        if now == previous {
            polls += 1;
            if polls >= STALL_POLLS {
                elapsed = elapsed.saturating_add(reload);
                polls = 0;
            }
            continue;
        }
        let up = now.wrapping_sub(previous).wrapping_add(reload) % reload;
        let down = previous.wrapping_sub(now).wrapping_add(reload) % reload;
        elapsed = elapsed.saturating_add(up.min(down));
        previous = now;
        polls = 0;
    }
}

/// Word `index` of a fault frame: `tag << 24 | core << 16 | count << 8 | class`, saved pc, r0, r1, and the running
/// task word.
#[inline(never)]
pub fn fault_word<B: Bus>(bus: &mut B, index: u32, tag: u32, class: u32, frame: u32, core: u32, count: u32, running: u32) -> u32 {
    match index {
        0 => tag << 24 | core << 16 | (count & 0xff) << 8 | class & 0xff,
        1 => bus.load32(frame + 0x3c),
        2 => bus.load32(frame),
        3 => bus.load32(frame + 4),
        _ => bus.load32(running),
    }
}

/// W2 for exception `class` with the vector's frame at `frame`.
#[inline(never)]
pub fn fault<B: Bus>(bus: &mut B, form: &Form, class: u32, frame: u32, core1: bool, core1_lamp: bool) -> Outcome {
    let base = form.core0;
    let at = base + if core1 { core0::FAULT_B } else { core0::FAULT_A };
    let entered = bus.load32(at) & 0xffff;
    let count = entered.saturating_add(1).min(0xffff);
    bus.store32(at, count | (class & 0xff) << 16);
    let nested = entered != 0;
    let outcome = if nested { Outcome::Park } else { Outcome::Continue };
    if bus.load32(base + core0::MAGIC) != page::MAGIC_VALUE || (core1 && !core1_lamp) {
        return outcome;
    }
    if core1 {
        bus.store32(base + core0::OWNER, owner::CORE1);
    } else {
        if bus.load32(base + core0::OWNER) != owner::CORE0 {
            return outcome;
        }
        bus.store32(base + core0::PHASE, phase::FAULT);
    }
    let tag = if nested { page::NESTED_TAG } else { page::FAULT_TAG };
    let running = form.running[core1 as usize];
    let entry_lit = bus.load32(base + core0::LEVEL) != 0;
    let half = half_bit(bus, form).saturating_mul(TIMER_RELOAD);
    let mut word = 0;
    for _ in 0..if nested { 1 } else { CYCLES } {
        for slot in 0..channel::slots(FRAME_WORDS) {
            if let Some((index, 0, false)) = channel::position(slot) {
                word = fault_word(bus, index, tag, class, frame, core1 as u32, count, running);
            }
            drive(bus, form, channel::lit(word, slot));
            wait(bus, half);
        }
    }
    if !nested {
        drive(bus, form, !entry_lit);
    }
    outcome
}
