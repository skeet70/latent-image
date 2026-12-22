//! Routes run on the host model: each yields the lamp's store log and the frames the encoder sent (each word as read
//! when its first bit started), so a decoder can be checked against the encoder's own output. Every route but
//! `c1_cut` streams at a given half-bit length in ticks.

use crate::bus::{LAMP_DARK, LAMP_LIT, TICK_CELL};
use crate::channel;
use crate::fault;
use crate::form::Form;
use crate::forms::{self, task};
use crate::leaf::{self, Stream};
use crate::model::{Machine, COUNTS_PER_SECOND};
use crate::page::{self, core0, flag};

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
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH | flag::CALIBRATE, 300, 0);
    pending_gate(&mut machine, form);
    let mut frames = Vec::new();
    run_core0(&mut machine, form, frame_ticks(form, half) + 300 * half, &mut frames);
    healthy_gate(&mut machine, form);
    let segments: u32 = channel::CALIBRATION_HALF_BITS.iter().map(|half| half * channel::slots(1)).sum();
    run_core0(&mut machine, form, 300 + segments + 100, &mut frames);
    assert_eq!(machine.get(form.core0 + core0::PHASE), page::phase::QUIET);
    finish("healthy", &machine, frames, channel::CALIBRATION_HALF_BITS.to_vec())
}

/// The pc a task's park loop holds, as the outermost tick sees it.
pub const PARK_LOOP: u32 = 0x006d_3118;

/// K form, the gate pending: every outermost tick interrupts a park loop at `PARK_LOOP`; from the second frame on
/// every other tick is nested and interrupts elsewhere.
pub fn park_loop(half: u32) -> Scenario {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, half, flag::LATCH, 0, 0);
    pending_gate(&mut machine, form);
    machine.interrupted_pc = PARK_LOOP;
    let mut frames = Vec::new();
    run_core0(&mut machine, form, frame_ticks(form, half), &mut frames);
    let stream = Stream::core0(form);
    for tick in 0..frame_ticks(form, half) {
        let outermost = tick % 2 == 0;
        machine.outermost = outermost;
        machine.interrupted_pc = if outermost { PARK_LOOP } else { 0x0004_0300 };
        machine.advance_tick(false);
        leaf::core0_tick(&mut machine, form);
        note_word(&mut machine, stream, half, &mut frames);
    }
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

/// An owned panic (`xm1_witness_panic::halt`, class 2) of unit 0x0f line 1 taken with the global lock held; stock's
/// report hook would then wait on the lock after W2.
pub fn panic_held_lock(half: u32) -> Scenario {
    core0_fault("panic-held-lock", half, 2, 0x0f, 1, 0x00b2_0a10, 0, 0x11, fault::PANIC_SVC)
}

/// Stock `kernel_supervisor_trap`'s `svc #0x1010` at `0x4360c` (class 2, saved pc `0x43610`) with a small r0.
pub fn fatal_svc(half: u32) -> Scenario {
    core0_fault("fatal-svc", half, 2, 6, 7, 0x0004_3610, 0, 0, 0xef00_1010)
}

/// A data abort (class 4) from a mode whose lr the abort mode leaves intact.
pub fn data_abort(half: u32) -> Scenario {
    core0_fault("data-abort", half, 4, 0x1234_5678, 0x9abc_def0, 0x0072_1b10, 0x0072_1a5c, 0, 0)
}

/// A data abort, then a second fault inside stock's sequence after W2: the nested frame once, then park.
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
        fatal_svc(half),
        data_abort(half),
        nested_fault(half),
        core1_fault(half),
        core1_record_only(half),
        tick_stopped(half),
        park_loop(half),
    ]
}
