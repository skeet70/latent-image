//! W2, entered at the dispatcher's `bl 0x41668` (A `0x40cf4`, B `0xd0cf4`) once the exception record is complete:
//! counts the entry, sends the fault frame `CYCLES` times by busy-waiting on the tick timer, and leaves the lamp at
//! the inverse of its level on entry. The frame is the code word (`page::code`), the saved pc and the interrupted
//! mode's lr. An entry that finds its core's count already set is nested (a fault in W2): it sends the nested frame
//! once. Core 1 drives the lamp only in a core-1-lamp build;
//! otherwise its count alone tells core 0's leaf to stream core 1's fault frame.
//!
//! W2's frame stays under 64 B of the dispatcher's 512 B stack, after the vector's 64 B and the dispatch's 16 B:
//! `fault` and everything it uses inline into `xm1_witness_fault` with no calls, and the blink loop sends the frame's
//! words from the state block.

use crate::bus::{Bus, TIMER_COUNT, TIMER_RELOAD};
use crate::channel;
use crate::form::{Form, TASK_RECORDS, TASK_RECORD_BYTES};
use crate::leaf::drive_inline;
use crate::page::{self, code, core0, core1, owner, phase};

pub const CYCLES: u32 = 3;
pub const FRAME_WORDS: u32 = 3;
/// Bytes from a block's W2 frame to its step word, the same in both blocks.
const FRAME_TO_STEP: u32 = core0::FAULT_STEP - core0::FAULT_FRAME;
const _: () = assert!(core1::FAULT_STEP - core1::FAULT_FRAME == FRAME_TO_STEP && 4 * FRAME_WORDS <= FRAME_TO_STEP);
/// Offsets in the vector's frame (`r0..r12`, SPSR, r12, pc).
const FRAME_R0: u32 = 0x00;
const FRAME_R1: u32 = 0x04;
const FRAME_SPSR: u32 = 0x34;
pub(crate) const FRAME_PC: u32 = 0x3c;
const SPSR_THUMB: u32 = 1 << 5;
/// The shared panic's `svc`, condition always.
pub const PANIC_SVC: u32 = 0xef00_0000 | code::PANIC_SVC_IMMEDIATE;
/// Polls that read an unchanged count before one reload's worth of counts is taken as elapsed. A stalled poll is one
/// count read and 11 instructions; on body B a read takes about 150 ns at about 300 MHz
/// (E-BODY-B-TIMER-CPU-RATE-150), so a poll takes 150 to 220 ns and these polls 20 to 29 ms, two to three 10 ms
/// ticks: a 10-tick half-bit lasts about 200 to 290 ms with the timer stopped.
pub const STALL_POLLS: u32 = 1 << 17;
/// The reload word stock's `0x41668` / `0xd1668` reads beside the count (`0x416d0`, `0xd16d0`).
pub const TIMER_RELOAD_WORD: u32 = 0xfff9_1004;
/// The timer's control word, its prescale in bits 4 to 6: 6 from the boot records, 2 from the tick start (`0x40c2c`).
pub const TIMER_CONTROL_WORD: u32 = 0xfff9_1008;
const PRESCALE_SHIFT: u32 = 4;
const PRESCALE_MASK: u32 = 7;
const BOOT_PRESCALE: u32 = 6;
/// At the boot records' prescale a tick is 1,875 counts (stock's division at `0x40bb4` and `0x40be8`), each worth
/// `1 << BOOT_COUNT_SHIFT` of `TIMER_RELOAD`'s.
const BOOT_COUNT_SHIFT: u32 = 4;
const _: () = assert!(TIMER_RELOAD >> BOOT_COUNT_SHIFT == 1875);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Return to the entry, which parks.
    Continue,
    /// Stop in W2.
    Park,
}

/// `value` modulo `reload` for `value` below twice `reload`; `reload` 0 stands for 2^32.
#[inline(always)]
fn reduce(value: u32, reload: u32) -> u32 {
    if value >= reload { value - reload } else { value }
}

/// Waits `counts` counts of the tick timer.
#[inline(always)]
pub fn wait<B: Bus>(bus: &mut B, counts: u32) {
    wait_unless(bus, counts, |_| false);
}

/// Waits `counts` counts of the tick timer or until `ended`, which each poll asks first; returns whether it ended the
/// wait. Each poll's step is the shorter way round the reload between the two reads, so either counting direction
/// measures.
#[inline(always)]
pub fn wait_unless<B: Bus>(bus: &mut B, counts: u32, mut ended: impl FnMut(&mut B) -> bool) -> bool {
    // The boot records write reload 0xffffffff. Twice a reload from 2^31 up does not fit `reduce`'s argument.
    let reload = match bus.load32(TIMER_RELOAD_WORD) {
        0 => TIMER_RELOAD,
        value if value >> 31 != 0 => 0,
        value => value,
    };
    let boot = bus.load32(TIMER_CONTROL_WORD) >> PRESCALE_SHIFT & PRESCALE_MASK == BOOT_PRESCALE;
    let shift = if boot { BOOT_COUNT_SHIFT } else { 0 };
    let mut previous = bus.load32(TIMER_COUNT);
    let mut elapsed = 0u32;
    let mut polls = 0u32;
    while elapsed < counts {
        if ended(bus) {
            return true;
        }
        let now = bus.load32(TIMER_COUNT);
        if now == previous {
            polls += 1;
            if polls >= STALL_POLLS {
                elapsed = elapsed.saturating_add(TIMER_RELOAD);
                polls = 0;
            }
            continue;
        }
        let up = reduce(now.wrapping_sub(previous).wrapping_add(reload), reload);
        let down = reduce(previous.wrapping_sub(now).wrapping_add(reload), reload);
        elapsed = elapsed.saturating_add(up.min(down) << shift);
        previous = now;
        polls = 0;
    }
    false
}

/// The id of the record `running` points into in the task table at `table`, 0 when it points outside the table.
#[inline(always)]
pub fn task_id(running: u32, table: u32) -> u32 {
    let offset = running.wrapping_sub(table);
    // `offset / 56` by multiplication, exact for offsets in the table.
    if offset >= TASK_RECORDS * TASK_RECORD_BYTES { 0 } else { ((offset >> 3) * 9363 >> 16) + 1 }
}

/// Words in the fault frame of exception `class`. An svc taken in SVC mode replaced lr_svc, so class 2 carries no
/// caller lr and sends the code word and the saved pc only.
#[inline(always)]
pub fn frame_words(class: u32) -> u32 {
    if class == code::SVC { 2 } else { FRAME_WORDS }
}

/// The code word of a fault of exception `class` with the vector's frame at `frame`, taken while the running word
/// at `running` points into the task table at `table`. The entry is an owned panic when it is an ARM svc whose word
/// before the saved pc is the shared panic's `svc` (`xm1_witness_panic::SVC_IMMEDIATE`); a Thumb svc's 8-bit
/// immediate cannot match.
#[inline(always)]
pub fn code_word<B: Bus>(bus: &mut B, class: u32, frame: u32, core1: bool, nested: bool, running: u32, table: u32, panics: bool) -> u32 {
    let mut word = task_id(bus.load32(running), table) | (class & code::CLASS_MASK) << code::CLASS_SHIFT | code::MARKER;
    if core1 {
        word |= code::CORE1;
    }
    if nested {
        word |= code::NESTED;
    }
    if panics && class == code::SVC && bus.load32(frame + FRAME_SPSR) & SPSR_THUMB == 0 {
        let pc = bus.load32(frame + FRAME_PC);
        if bus.load32(pc.wrapping_sub(4)) == PANIC_SVC {
            let unit = bus.load32(frame + FRAME_R0);
            let line = bus.load32(frame + FRAME_R1).min(code::LINE_MAX);
            word |= (unit & code::UNIT_MASK) << code::UNIT_SHIFT | unit << 2 & code::UNIT_HIGH | line << code::LINE_SHIFT;
        }
    }
    word
}

/// A saved pc with the interrupted instruction set in bit 0, set for Thumb.
#[inline(always)]
pub fn state_pc(pc: u32, spsr: u32) -> u32 {
    pc | (spsr & SPSR_THUMB) / SPSR_THUMB
}

/// `state_pc` of the vector's frame at `frame`.
#[inline(always)]
pub(crate) fn saved_pc<B: Bus>(bus: &mut B, frame: u32) -> u32 {
    state_pc(bus.load32(frame + FRAME_PC), bus.load32(frame + FRAME_SPSR))
}

/// Word `index` of a fault frame: `code`, the saved pc from the vector's frame at `frame`, and `lr`.
#[inline(always)]
pub fn fault_word<B: Bus>(bus: &mut B, index: u32, code: u32, frame: u32, lr: u32) -> u32 {
    match index {
        0 => code,
        1 => saved_pc(bus, frame),
        _ => lr,
    }
}

/// One half-bit of W2's frame: the lamp at `lit`, then the configured half-bit's timer counts.
#[inline(always)]
fn half_bit<B: Bus>(bus: &mut B, form: &Form, lit: bool) {
    drive_inline(bus, form, lit);
    let ticks = match bus.load32(form.core0 + core0::HALF_BIT) {
        0 => page::DEFAULT_HALF_BIT,
        value => value,
    };
    wait(bus, ticks.saturating_mul(TIMER_RELOAD));
}

/// W2 for exception `class` with the vector's frame at `frame`.
#[inline(always)]
pub fn fault<B: Bus>(bus: &mut B, form: &Form, class: u32, frame: u32, core1: bool, core1_lamp: bool) -> Outcome {
    let base = form.core0;
    let at = base + if core1 { core0::FAULT_B } else { core0::FAULT_A };
    let entered = bus.load32(at) & 0xffff;
    let count = entered + 1;
    bus.store32(at, count | (class & 0xff) << 16);
    let nested = entered != 0;
    let outcome = if nested { Outcome::Park } else { Outcome::Continue };
    if bus.load32(base + core0::MAGIC) != page::MAGIC_VALUE || (core1 && !core1_lamp) {
        return outcome;
    }
    if !bus.claim(base + core0::OWNER, if core1 { owner::CORE1 } else { owner::CORE0 }) {
        return outcome;
    }
    if !core1 {
        bus.store32(base + core0::PHASE, phase::FAULT);
    }
    let words = if core1 { form.core1 + core1::FAULT_FRAME } else { base + core0::FAULT_FRAME };
    let code = code_word(bus, class, frame, core1, nested, form.running[core1 as usize], form.tasks[core1 as usize], true);
    bus.store32(words, code);
    let pc = state_pc(bus.load32(frame + FRAME_PC), bus.load32(frame + FRAME_SPSR));
    bus.store32(words + 4, pc);
    let sent = frame_words(class);
    if sent == FRAME_WORDS {
        let spsr = bus.load32(frame + FRAME_SPSR);
        let lr = bus.interrupted_lr(spsr);
        bus.store32(words + 8, lr);
    }
    // The step word (`page::step`) carries the loop's state through memory.
    let step = words + FRAME_TO_STEP;
    let cycles = if nested { 1 } else { CYCLES };
    let entry_lit = (bus.load32(base + core0::LEVEL) != 0) as u32;
    bus.store32(step, cycles << page::step::CYCLES_SHIFT | sent << page::step::WORDS_SHIFT | entry_lit << page::step::ENTRY_LIT_SHIFT);
    loop {
        let at = bus.load32(step);
        let slot = at & page::step::SLOT_MASK;
        let cycle = at >> page::step::CYCLE_SHIFT & 0xff;
        if cycle >= at >> page::step::CYCLES_SHIFT & 0xf {
            break;
        }
        let lit = match slot.checked_sub(channel::SYNC) {
                None => slot < channel::SYNC_LIT,
                Some(data) => {
                    // `data / WORD_SLOTS` by multiplication, exact below 495 words.
                    let index = data * 993 >> 16;
                    let within = data - channel::WORD_SLOTS * index;
                    let (bit, second) = (within >> 1, within & 1 == 1);
                    let word = bus.load32(step - FRAME_TO_STEP + 4 * index);
                    let one = if bit < 32 { word >> (31 - bit) & 1 == 1 } else { word.count_ones() & 1 == 1 };
                    one != second
                }
            };
        half_bit(bus, form, lit);
        let last = channel::slots(at >> page::step::WORDS_SHIFT & page::step::WORDS_MASK) - 1;
        let next = if slot == last { (at & !page::step::SLOT_MASK) + (1 << page::step::CYCLE_SHIFT) } else { at + 1 };
        bus.store32(step, next);
    }
    let at = bus.load32(step);
    let nested = at >> page::step::CYCLES_SHIFT & 0xf == 1;
    if !nested {
        drive_inline(bus, form, at >> page::step::ENTRY_LIT_SHIFT & 1 == 0);
    }
    bus.store32(form.core0 + core0::OWNER, owner::LEAF);
    bus.dsb();
    if nested { Outcome::Park } else { Outcome::Continue }
}
