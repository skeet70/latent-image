use crate::bus::{
    ACTIVE_LINES, ACTIVE_SLOT_BYTES, GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ, IRQ_NESTING, NO_LINE, PRIORITIES, REPLY_ADDRESS, REPLY_FUNCTION, SERVICE_REPLY, TICK_CELL, TICK_LINE, TICK_PRIORITY, TIMER_RELOAD,
};
use crate::channel;
use crate::check::{self, Alarm};
use crate::fault::{self, Outcome};
use crate::form::Form;
use crate::forms;
use crate::leaf::{self, Stream};
use crate::model::Machine;
use crate::page::{self, core0, core1, flag, frame, owner, phase, status, trigger};
use crate::scenarios;
use crate::spin::{self, Site, Wait};

#[test]
fn position_divides_every_slot_below_its_limit() {
    for slot in channel::SYNC..channel::POSITION_LIMIT {
        let bit = (slot - channel::SYNC) / 2;
        let (word, at, second) = channel::position(slot).unwrap();
        assert_eq!((word, at, second), (bit / channel::WORD_BITS, bit % channel::WORD_BITS, (slot - channel::SYNC) % 2 == 1), "{slot}");
    }
}

#[test]
fn a_word_is_33_manchester_bits_with_even_parity() {
    let word = 0x8000_0001u32;
    let levels: Vec<bool> = (channel::SYNC..channel::slots(1)).map(|slot| channel::lit(word, slot)).collect();
    assert_eq!(levels.len(), 66);
    assert_eq!(&levels[..4], &[true, false, false, true]);
    assert_eq!(&levels[62..], &[true, false, false, true], "bit 0 then parity 0");
    let odd = 0x0000_0007u32;
    assert_eq!((channel::lit(odd, channel::slots(1) - 2), channel::lit(odd, channel::slots(1) - 1)), (true, false), "parity 1");
}

#[test]
fn only_the_sync_holds_a_level_for_three_half_bits() {
    let words = [0xffff_0000u32, 0x0000_ffff, 0xaaaa_5555];
    let total = channel::slots(3);
    let level = |slot: u32| channel::position(slot).map_or(slot < channel::SYNC_LIT, |(index, _, _)| channel::lit(words[index as usize], slot));
    let levels: Vec<bool> = (0..2 * total).map(|slot| level(slot % total)).collect();
    let mut start = 0;
    for index in 1..=levels.len() {
        if index == levels.len() || levels[index] != levels[start] {
            let at = start as u32 % total;
            assert!(index - start < 3 || at <= channel::SYNC || at >= total - 1, "a long run at {at}");
            start = index;
        }
    }
}

#[test]
fn the_latch_ends_the_stream_and_w0_sends_the_word_at_four_half_bits() {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::LATCH | flag::CALIBRATE, 30, 0);
    machine.put(form.gate.mask, 0x3f);
    for _ in 0..200 {
        machine.advance_tick(false);
        leaf::core0_tick(&mut machine, form);
    }
    let latch = machine.lamp.len();
    machine.put_byte(form.gate.task1_state, 4);
    let segments: u32 = channel::CALIBRATION_HALF_BITS.iter().map(|half| half * channel::slots(1)).sum();
    for _ in 0..30 + segments + 20 {
        machine.advance_tick(false);
        leaf::core0_tick(&mut machine, form);
    }
    let stores = &machine.lamp[latch..];
    let first_lit = stores.iter().position(|&(_, lit)| lit).unwrap();
    let span = (stores.last().unwrap().0 - stores[first_lit].0) / TIMER_RELOAD as u64;
    assert_eq!(span as u32, segments, "W0 lasts the four segments");
    assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(false));
    assert_eq!(machine.get(form.core0 + core0::PHASE), page::phase::STEADY);
    let cells = form.journal.expect("K form journal cells");
    assert_eq!(machine.get(cells[1]), latch as u32, "the journal keeps the latch tick's store count");
    assert_ne!(machine.get(cells[0]) & page::status::LATCHED, 0);
}

#[test]
fn the_status_word_carries_the_mask_and_the_pending_gate_input() {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, 10, 0, 0, 0);
    machine.put(form.gate.mask, 0x2b);
    machine.put_half(form.gate.machine5, 1);
    let (word, code) = leaf::status(&mut machine, form);
    assert_eq!(code, 1);
    assert_eq!(word & 0xff, 0x2b);
    assert_eq!(word >> page::status::CODE_SHIFT & 0xf, 1);
    assert_ne!(word & page::status::PENDING, 0);
    assert_eq!(word >> 29, 0b101, "machine 5 and Task 1 pending, machine 2 not");
    machine.put_half(form.gate.machine5, 0);
    machine.put_half(form.gate.machine2, 3);
    machine.put_byte(form.gate.task1_state, 4);
    let (word, code) = leaf::status(&mut machine, form);
    assert_eq!(code, 4);
    assert_eq!(word >> 29, 0b010, "machine 2 pending alone");
    assert_eq!(word & 0xff, 0x2b);
    assert_eq!(leaf::stall_code(3, 0, false, false), 4);
    assert_eq!(leaf::stall_code(7, 0, true, false), 6);
    assert_eq!(leaf::stall_code(7, 0, true, true), 0);
}

#[test]
fn the_progress_word_packs_the_syslog_index_gate_changes_and_the_time_since_the_last() {
    let form = &forms::c1::FORM;
    let mut machine = Machine::new();
    machine.stage(form, 5, 0, 0, 0);
    machine.put_half(form.syslog_index.unwrap(), 424);
    for step in 0..3u16 {
        machine.put_half(form.gate.machine2, step + 1);
        for _ in 0..10 {
            machine.advance_tick(false);
            leaf::core0_tick(&mut machine, form);
        }
    }
    machine.put(form.gate.mask, 0x07);
    for _ in 0..25 + 3 * page::PROGRESS_TICKS {
        machine.advance_tick(false);
        leaf::core0_tick(&mut machine, form);
    }
    assert_eq!(leaf::progress(&mut machine, form), 424 | 4 << 16 | 3 << 24);
    for _ in 0..300 * page::PROGRESS_TICKS {
        machine.advance_tick(false);
    }
    assert_eq!(leaf::progress(&mut machine, form) >> 24, 0xff, "the time since the last change saturates");
}

const REPLY: [u32; 2] = [SERVICE_REPLY + REPLY_FUNCTION, SERVICE_REPLY + REPLY_ADDRESS];

/// Stock's reply to one read of `address`.
fn answer(machine: &mut Machine, address: u32) {
    machine.put(REPLY[0], 2);
    machine.put(REPLY[1], address);
}

fn trigger_run(machine: &mut Machine, form: &Form, ticks: u32) -> u32 {
    for _ in 0..ticks {
        machine.advance_tick(false);
        leaf::core0_tick(machine, form);
    }
    machine.get(form.core0 + core0::TRIGGER)
}

#[test]
fn the_test_terminal_is_due_only_after_play_complete_a_service_reply_and_the_quiet_time() {
    let form = &forms::k::FORM;
    let t = form.trigger.unwrap();
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::TRIGGER, 0, 100);
    machine.put(GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ);
    machine.put(form.core0 - t.helper_magic_below, t.helper_magic_value);
    machine.put(t.diagnostic_stream, 0x00a0_1234);
    machine.put(REPLY[0], 7);
    assert_eq!(trigger_run(&mut machine, form, 50), 0);
    machine.put(REPLY[0], 8);
    assert_eq!(trigger_run(&mut machine, form, 50), 0, "a reply before play-complete armed it");
    machine.put(t.phase, t.played);
    assert_eq!(trigger_run(&mut machine, form, 500), trigger::PLAYED, "it armed without a reply");
    machine.put(REPLY[1], 1);
    assert_eq!(trigger_run(&mut machine, form, 2), trigger::PLAYED | trigger::ARMED);
    assert_eq!(machine.get(form.core0 + core0::DIAGNOSTIC_STREAM), 0x00a0_1234);
    machine.put(REPLY[1], 2);
    assert_eq!(trigger_run(&mut machine, form, 99), trigger::PLAYED | trigger::ARMED, "due before the quiet time");
    assert!(machine.terminals.is_empty());
    let due = machine.get(TICK_CELL) + 2;
    assert_eq!(trigger_run(&mut machine, form, 50), trigger::PLAYED | trigger::ARMED | trigger::DUE | trigger::FIRED);
    assert_eq!(machine.terminals, vec![(due, leaf::TERMINAL_LINE)], "the terminal is taken once, on the tick it fell due");
}

/// A staged K form with the helper page present, run to play-complete.
fn played(quiet: u32, deadline: u32) -> Machine {
    let form = &forms::k::FORM;
    let t = form.trigger.unwrap();
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::TRIGGER, 0, quiet);
    machine.put(form.core0 + core0::DEADLINE, deadline);
    machine.put(GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ);
    machine.put(form.core0 - t.helper_magic_below, t.helper_magic_value);
    machine.put(t.phase, t.played);
    assert_eq!(trigger_run(&mut machine, form, 1), trigger::PLAYED);
    machine
}

#[test]
fn the_due_test_terminal_waits_for_the_global_lock_held_by_core0s_irq_entry() {
    let form = &forms::k::FORM;
    let mut machine = played(100, 0);
    machine.put(REPLY[0], 1);
    for other in [0, 0x12] {
        machine.put(GLOBAL_LOCK, other);
        assert_eq!(trigger_run(&mut machine, form, 300), trigger::PLAYED | trigger::ARMED | trigger::DUE);
        assert!(machine.terminals.is_empty(), "taken with the lock word {other:#x}");
    }
    machine.put(GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ);
    let free = machine.get(TICK_CELL) + 1;
    trigger_run(&mut machine, form, 10);
    assert_eq!(machine.terminals, vec![(free, leaf::TERMINAL_LINE)]);
}

#[test]
fn the_due_test_terminal_waits_for_an_outermost_tick() {
    let form = &forms::k::FORM;
    let mut machine = played(100, 0);
    machine.put(REPLY[0], 1);
    machine.outermost = false;
    assert_eq!(trigger_run(&mut machine, form, 300), trigger::PLAYED | trigger::ARMED | trigger::DUE);
    assert!(machine.terminals.is_empty(), "taken on a nested tick");
    machine.outermost = true;
    let outermost = machine.get(TICK_CELL) + 1;
    trigger_run(&mut machine, form, 10);
    assert_eq!(machine.terminals, vec![(outermost, leaf::TERMINAL_LINE)]);
}

#[test]
fn without_a_service_reply_the_test_terminal_falls_due_at_the_deadline() {
    let form = &forms::k::FORM;
    let mut machine = played(100, 2000);
    let played_at = machine.get(TICK_CELL);
    trigger_run(&mut machine, form, 1999);
    assert!(machine.terminals.is_empty());
    trigger_run(&mut machine, form, 10);
    assert_eq!(machine.terminals, vec![(played_at + 2000, leaf::TERMINAL_LINE)]);
    assert_eq!(machine.get(form.core0 + core0::TRIGGER) & trigger::ARMED, 0);
}

#[test]
fn requests_that_never_pause_for_the_quiet_time_never_takes_the_test_terminal() {
    let form = &forms::k::FORM;
    let mut machine = played(100, 500);
    for window in 1..100 {
        answer(&mut machine, 0x40b2_0000 + 0x100 * window);
        trigger_run(&mut machine, form, 90);
    }
    assert_eq!(machine.get(form.core0 + core0::TRIGGER), trigger::PLAYED | trigger::ARMED);
    assert!(machine.terminals.is_empty());
}

#[test]
fn a_helper_row_change_neither_arms_nor_delays_the_test_terminal() {
    use xm1_trace_wire::helper_progress as rows;
    let form = &forms::k::FORM;
    let mut machine = played(100, 2000);
    let played_at = machine.get(TICK_CELL);
    for tick in 1..20 {
        for task in 0..rows::USB_TASKS.len() as u32 {
            machine.put(rows::ALIAS | (rows::BASE + rows::USB_GATE + task * rows::GATE_ROW_BYTES + 4), tick);
        }
        assert_eq!(trigger_run(&mut machine, form, 90), trigger::PLAYED);
    }
    trigger_run(&mut machine, form, 1000);
    assert_eq!(machine.terminals, vec![(played_at + 2000, leaf::TERMINAL_LINE)]);
}

#[test]
fn a_read_that_starts_just_before_the_deadline_moves_the_test_terminal() {
    let form = &forms::k::FORM;
    let mut machine = played(100, 2000);
    trigger_run(&mut machine, form, 1999);
    let mut last = 0;
    for window in 0..3 {
        answer(&mut machine, 0x40b2_0000 + 0x100 * window);
        last = machine.get(TICK_CELL) + 1;
        trigger_run(&mut machine, form, 60);
    }
    trigger_run(&mut machine, form, 200);
    assert_eq!(machine.terminals, vec![(last + 100, leaf::TERMINAL_LINE)]);
}

/// The quiet time runs from the first of two replies that read alike, unless a tick sees the zeroed buffer between them.
#[test]
fn a_repeated_window_restarts_the_quiet_time_only_through_the_zeroed_reply() {
    let form = &forms::k::FORM;
    for zero_seen in [false, true] {
        let mut machine = played(100, 0);
        answer(&mut machine, 0x40b2_0000);
        let first = machine.get(TICK_CELL) + 1;
        trigger_run(&mut machine, form, 50);
        if zero_seen {
            machine.put(REPLY[0], 0);
            machine.put(REPLY[1], 0);
            trigger_run(&mut machine, form, 1);
        }
        answer(&mut machine, 0x40b2_0000);
        let second = machine.get(TICK_CELL) + 1;
        trigger_run(&mut machine, form, 200);
        assert_eq!(machine.terminals, vec![(if zero_seen { second } else { first } + 100, leaf::TERMINAL_LINE)]);
    }
}

#[test]
fn windows_that_end_at_one_address_each_restart_the_quiet_time() {
    let form = &forms::k::FORM;
    let mut machine = played(100, 0);
    let mut last = 0;
    for address in [0x40ad_ff2c, 0x40ad_ff20, 0x40ad_ff28] {
        answer(&mut machine, address);
        last = machine.get(TICK_CELL) + 1;
        trigger_run(&mut machine, form, 90);
    }
    trigger_run(&mut machine, form, 100);
    assert_eq!(machine.terminals, vec![(last + 100, leaf::TERMINAL_LINE)]);
}

#[test]
fn the_test_terminal_never_arms_without_the_helper_page() {
    let form = &forms::k::FORM;
    let t = form.trigger.unwrap();
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::TRIGGER, 0, 100);
    machine.put(t.phase, t.played);
    for row in 0..20 {
        machine.put(REPLY[0], row);
        trigger_run(&mut machine, form, 10);
    }
    assert_eq!(trigger_run(&mut machine, form, 20_000), 0);
    assert!(machine.terminals.is_empty());
}

fn run(machine: &mut Machine, form: &Form, ticks: u32) {
    for _ in 0..ticks {
        machine.advance_tick(false);
        leaf::core0_tick(machine, form);
    }
}

#[test]
fn a_core1_fault_after_the_latch_returns_every_phase_to_the_fault_frame() {
    let form = &forms::k::FORM;
    let half_bit = 10;
    // Ticks after the latch at which core 1 faults: in the calibration wait, in W0's first and last segments, and
    // in the steady phase after W0.
    let segments: u32 = channel::CALIBRATION_HALF_BITS.iter().map(|half| half * channel::slots(1)).sum();
    for (after, expected) in [(10, phase::CALIBRATION_WAIT), (40, phase::CALIBRATION), (30 + segments - 5, phase::CALIBRATION),
                              (30 + segments + 20, phase::STEADY)] {
        let mut machine = Machine::new();
        machine.stage(form, half_bit, flag::LATCH | flag::CALIBRATE, 30, 0);
        machine.put(form.gate.mask, 0x3f);
        machine.put_byte(form.gate.task1_state, 4);
        run(&mut machine, form, 1);
        assert_eq!(machine.get(form.core0 + core0::PHASE), phase::CALIBRATION_WAIT);
        run(&mut machine, form, after);
        assert_eq!(machine.get(form.core0 + core0::PHASE), expected, "{after} ticks after the latch");
        machine.put(form.record_b, 2);
        let stores = machine.lamp.len();
        run(&mut machine, form, (channel::SYNC + 2) * half_bit);
        assert_eq!(machine.get(form.core0 + core0::PHASE), phase::STREAM, "{after} ticks after the latch");
        assert_eq!(machine.get(Stream::core0(form).frame) >> 16, frame::FAULT_B);
        assert_ne!(machine.get(Stream::core0(form).word) & page::code::MARKER, 0);
        assert!(machine.lamp.len() > stores + 1);
    }
}

#[test]
fn the_steady_phase_leaves_the_journal_gate_and_lamp_alone_and_follows_word_4() {
    let form = &forms::k::FORM;
    let cells = form.journal.unwrap();
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::LATCH, 0, 0);
    machine.put(form.gate.mask, 0x3f);
    machine.put_byte(form.gate.task1_state, 4);
    run(&mut machine, form, 3);
    assert_eq!(machine.get(form.core0 + core0::PHASE), phase::STEADY);
    let journal = cells.map(|cell| machine.get(cell));
    let (stores, changes) = (machine.lamp.len(), machine.get(form.core0 + core0::CHANGES));
    machine.put(form.gate.mask, 0x07);
    machine.interrupted_pc = (0x0073_c484, true);
    run(&mut machine, form, 50);
    assert_eq!(cells.map(|cell| machine.get(cell)), journal);
    assert_eq!((machine.lamp.len(), machine.get(form.core0 + core0::CHANGES)), (stores, changes));
    assert_eq!(machine.get(form.core0 + core0::INTERRUPTED_PC), 0x0073_c484);
    assert_eq!(machine.get(form.core0 + core0::INTERRUPTED_NESTED), 1);
}

#[test]
fn the_armed_phase_leaves_the_journal_and_gate_alone_and_turns_steady_when_the_terminal_fires() {
    let form = &forms::k::FORM;
    let t = form.trigger.unwrap();
    let cells = form.journal.unwrap();
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::LATCH | flag::TRIGGER, 0, 100);
    machine.put(form.gate.mask, 0x3f);
    machine.put_byte(form.gate.task1_state, 4);
    machine.put(form.core0 - t.helper_magic_below, t.helper_magic_value);
    run(&mut machine, form, 200);
    assert_eq!(machine.get(form.core0 + core0::PHASE), phase::QUIET);
    let journal = cells.map(|cell| machine.get(cell));
    let changes = machine.get(form.core0 + core0::CHANGES);
    machine.put(form.gate.mask, 0x07);
    machine.put(t.phase, t.played);
    machine.put(GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ);
    run(&mut machine, form, 20_000);
    assert_eq!(machine.terminals.len(), 1);
    assert_eq!(machine.get(form.core0 + core0::PHASE), phase::STEADY);
    assert_eq!(cells.map(|cell| machine.get(cell)), journal);
    assert_eq!(machine.get(form.core0 + core0::CHANGES), changes);
}

#[test]
fn a_core1_fault_stops_the_test_terminal_arming() {
    let form = &forms::k::FORM;
    let t = form.trigger.unwrap();
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::TRIGGER, 0, 100);
    machine.put(form.core0 - t.helper_magic_below, t.helper_magic_value);
    machine.put(t.phase, t.played);
    assert_eq!(trigger_run(&mut machine, form, 5), trigger::PLAYED);
    machine.put(form.record_b, 2);
    machine.put(REPLY[0], 1);
    assert_eq!(trigger_run(&mut machine, form, 500), trigger::PLAYED, "it armed after a core-1 fault");
}

#[test]
fn a_wait_before_the_tick_starts_lasts_as_long_as_one_after_it() {
    for (counts_down, read_step) in [(false, 1), (false, 16), (false, 700), (true, 1), (true, 16), (true, 700)] {
        let mut machine = Machine::new();
        machine.boot_timer();
        (machine.counts_down, machine.read_step) = (counts_down, read_step);
        let wanted = 10 * TIMER_RELOAD as u64;
        let gave_up = fault::wait_unless(&mut machine, wanted as u32, |machine| machine.counts > 2 * wanted);
        assert!(!gave_up, "down {counts_down}, {read_step} a read: still waiting at {} counts", machine.counts);
        assert!((wanted..wanted + 1500).contains(&machine.counts), "down {counts_down}, {read_step} a read: {} counts", machine.counts);
    }
    // Stopped, a wait of ten ticks takes ten stalls.
    let mut machine = Machine::new();
    machine.boot_timer();
    machine.timer_stopped = true;
    let mut polls = 0;
    fault::wait_unless(&mut machine, 10 * TIMER_RELOAD, |_| { polls += 1; false });
    assert_eq!(polls, 10 * fault::STALL_POLLS);
}

#[test]
fn w2_blinks_with_the_tick_timer_stopped() {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, 1, flag::LATCH, 0, 0);
    machine.timer_stopped = true;
    let record = 0x4004_f118;
    machine.put(record + 4 + 0x3c, 0x43610);
    assert_eq!(fault::fault(&mut machine, form, 2, record + 4, false, false), Outcome::Continue);
    assert!(machine.lamp.len() > 3 * 40, "{} stores", machine.lamp.len());
    assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(true));
}

#[test]
fn an_abort_in_thumb_state_sends_the_saved_pc_with_bit_0_set() {
    let form = &forms::k::FORM;
    let record = 0x4004_f118;
    for (class, spsr, pc) in [(3, 0x13f, 0x00b4_a015), (4, 0x13f, 0x00b4_a015), (4, 0x11f, 0x00b4_a014)] {
        let mut machine = Machine::new();
        machine.stage(form, 1, flag::LATCH, 0, 0);
        machine.put(record + 4 + 0x34, spsr);
        machine.put(record + 4 + 0x3c, 0x00b4_a014);
        assert_eq!(fault::fault(&mut machine, form, class, record + 4, false, false), Outcome::Continue);
        assert_eq!(machine.get(form.core0 + core0::FAULT_FRAME + 4), pc, "class {class} spsr {spsr:#x}");
    }
}

#[test]
fn the_fault_frame_leads_with_the_task_class_unit_and_line_then_pc_and_lr() {
    let form = &forms::k::FORM;
    let record = 0x4004_f118;
    let frame_of = |machine: &Machine| -> Vec<u32> { (0..3).map(|index| machine.get(form.core0 + core0::FAULT_FRAME + 4 * index)).collect() };
    let panic_svc = fault::PANIC_SVC;
    // An owned panic of unit 0x0f at line 300 on Task 28, then one at a line past the field, then a stock svc with
    // a small r0 and a Thumb svc: two words, no lr, and a unit and line only for the panic's svc.
    for (spsr, instruction, line, unit_line) in [
        (0x6000_0153, panic_svc, 300, 0x0f << 14 | 300 << 19),
        (0x6000_0153, panic_svc, 20_000, 0x0f << 14 | 0x1fff << 19),
        (0x6000_0153, 0xef00_1010, 300, 0),
        (0x6000_0173, panic_svc, 300, 0),
    ] {
        let mut machine = Machine::new();
        machine.stage(form, 1, flag::LATCH, 0, 0);
        machine.interrupted_lr = 0x0012_3456;
        machine.put(record + 4, 0x0f);
        machine.put(record + 8, line);
        machine.put(record + 4 + 0x34, spsr);
        machine.put(record + 4 + 0x3c, 0x00b2_5624);
        machine.put(0x00b2_5620, instruction);
        machine.put(form.running[0], forms::task(28));
        assert_eq!(fault::fault(&mut machine, form, 2, record + 4, false, false), Outcome::Continue);
        let thumb = (spsr == 0x6000_0173) as u32;
        assert_eq!(frame_of(&machine), vec![28 | 2 << 8 | 1 << 11 | unit_line, 0x00b2_5624 | thumb, 0]);
    }
    // A data abort carries no unit or line, whatever r0 holds; a running word past the table names no task; a second
    // entry is nested.
    let mut machine = Machine::new();
    machine.stage(form, 1, flag::LATCH, 0, 0);
    machine.put(record + 4, 0x0f);
    machine.put(record + 4 + 0x3c, 0x0072_1b10);
    machine.put(form.running[0], forms::task(120) + 0x38);
    machine.interrupted_lr = 0x0072_1a5c;
    assert_eq!(fault::fault(&mut machine, form, 4, record + 4, false, false), Outcome::Continue);
    assert_eq!(frame_of(&machine), vec![4 << 8 | 1 << 11, 0x0072_1b10, 0x0072_1a5c]);
    machine.put(form.running[0], forms::task(120));
    assert_eq!(fault::fault(&mut machine, form, 4, record + 4, false, false), Outcome::Park);
    assert_eq!(frame_of(&machine)[0], 120 | 4 << 8 | 1 << 11 | 1 << 13);
}

#[test]
fn task_ids_cover_the_table_and_nothing_else() {
    let table = forms::TASK_TABLE_B;
    assert_eq!(fault::task_id(table, table), 1);
    assert_eq!(fault::task_id(table + 119 * 0x38, table), 120);
    assert_eq!(fault::task_id(table + 120 * 0x38, table), 0);
    assert_eq!(fault::task_id(table - 0x38, table), 0);
    assert_eq!(fault::task_id(table + 0x1c, table), 1);
    assert_eq!(fault::task_id(0, table), 0);
}

#[test]
fn core1_w2_without_the_lamp_option_only_counts() {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::LATCH, 0, 0);
    assert_eq!(fault::fault(&mut machine, form, 3, form.record_b + 4, true, false), Outcome::Continue);
    assert!(machine.lamp.is_empty());
    assert_eq!(machine.get(form.core0 + core0::FAULT_B), 1 | 3 << 16);
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
    assert_eq!(fault::fault(&mut machine, form, 4, form.record_b + 4, true, false), Outcome::Park);
}

#[test]
fn core1_claims_only_after_the_tick_cell_stalls() {
    let form = &forms::k::FORM;
    let mut machine = Machine::new();
    machine.stage(form, 10, 0, 0, 0);
    for _ in 0..1000 {
        machine.advance_tick(false);
        leaf::core1_tick(&mut machine, form);
    }
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
    assert!(machine.lamp.is_empty());
    for _ in 0..page::STALL_TICKS + 3 * 2 * 10 {
        machine.advance_tick(true);
        leaf::core1_tick(&mut machine, form);
    }
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::CORE1);
    let status = machine.get(Stream::core1(form).word);
    assert_ne!(status & page::status::SENT_BY_CORE1, 0);
    assert_ne!(status & page::status::CORE0_TICK_STOPPED, 0);
    assert!(machine.get(form.core1 + core1::STALL) >= page::STALL_TICKS);
    assert_eq!(machine.get(TICK_CELL), 1000);
}

#[test]
fn every_form_fits_its_blocks_and_leads_with_the_status_word() {
    for form in [&forms::k::FORM, &forms::c1::FORM] {
        assert!(core0::LONGEST_WAITS <= form.core0_bytes);
        assert!(leaf::status_first(form));
    }
    assert!(core0::BYTES <= forms::k::FORM.core0_bytes && core1::BYTES <= forms::k::FORM.core1_bytes);
    assert_eq!(forms::c1::FORM.words.len(), 16);
}

#[test]
fn word_3_is_the_pc_the_tick_interrupted_and_the_status_word_marks_a_nested_tick() {
    let scenario = scenarios::park_loop(5);
    let whole: Vec<&Vec<u32>> = scenario.frames.iter().filter(|frame| frame.len() == forms::k::FORM.words.len()).collect();
    let outermost: Vec<_> = whole.iter().filter(|frame| frame[3] == scenarios::PARK_LOOP).collect();
    let nested: Vec<_> = whole.iter().filter(|frame| frame[3] == scenarios::STOPPED_HANDLER).collect();
    assert!(!outermost.is_empty() && !nested.is_empty());
    assert!(outermost.iter().all(|frame| frame[0] & page::status::INTERRUPTED_NESTED == 0));
    assert!(nested.iter().all(|frame| frame[0] & page::status::INTERRUPTED_NESTED != 0));
}

#[test]
fn every_scenario_sends_frames() {
    for half in [5, 10] {
        for scenario in scenarios::at(half) {
            assert!(!scenario.frames.is_empty(), "{} at {half}", scenario.name);
        }
    }
    assert!(!scenarios::c1_cut().frames.is_empty());
}

fn entered(form: &Form, priorities: &[(u32, u32)]) -> Machine {
    let mut machine = Machine::new();
    machine.stage(form, 10, flag::LATCH, 0, 0);
    machine.put(GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ);
    for priority in 0..PRIORITIES {
        machine.put(ACTIVE_LINES + priority * ACTIVE_SLOT_BYTES, NO_LINE);
    }
    for &(priority, line) in priorities {
        machine.put(ACTIVE_LINES + priority * ACTIVE_SLOT_BYTES, line);
    }
    machine.put(IRQ_NESTING, priorities.len() as u32);
    machine
}

fn entry_words(machine: &Machine, form: &Form) -> [u32; 3] {
    [core0::FOREIGN_TAG, core0::SLOT_MISSES, core0::NESTING].map(|at| machine.get(form.core0 + at))
}

#[test]
fn a_tick_records_a_foreign_lock_tag_a_misattributed_line_and_what_it_nested_in() {
    let form = &forms::k::FORM;
    let mut machine = entered(form, &[(TICK_PRIORITY, TICK_LINE)]);
    leaf::core0_tick(&mut machine, form);
    assert_eq!(entry_words(&machine, form), [0, 0, 0]);
    assert_eq!(leaf::status(&mut machine, form).0 & status::FOREIGN_TAG, 0);

    let mut nested = entered(form, &[(TICK_PRIORITY, TICK_LINE), (7, 98)]);
    leaf::core0_tick(&mut nested, form);
    nested.put(ACTIVE_LINES + 7 * ACTIVE_SLOT_BYTES, NO_LINE);
    nested.put(ACTIVE_LINES + 15 * ACTIVE_SLOT_BYTES, 0);
    nested.put(IRQ_NESTING, 3);
    leaf::core0_tick(&mut nested, form);
    nested.put(IRQ_NESTING, 1);
    leaf::core0_tick(&mut nested, form);
    assert_eq!(entry_words(&nested, form), [0, 0, 3 << 16 | 1 << 1 | 1 << 7 | 1 << 15]);

    let mut wrong = entered(form, &[(TICK_PRIORITY, 98)]);
    wrong.put(GLOBAL_LOCK, 0x22);
    for _ in 0..300 {
        leaf::core0_tick(&mut wrong, form);
    }
    assert_eq!(entry_words(&wrong, form), [0xff << 24 | 0x22, 300, 0]);
    assert_ne!(leaf::status(&mut wrong, form).0 & status::FOREIGN_TAG, 0);
}

/// Core 0's bounded wait on the global lock core 1 holds, released after 30 half-bits.
fn wait_out(machine: &mut Machine, form: &Form) {
    machine.read_step = 300;
    machine.put(GLOBAL_LOCK, 0x12);
    machine.release = Some((machine.counts + 30 * 10 * TIMER_RELOAD as u64, GLOBAL_LOCK));
    spin::blink(machine, form, Wait { site: Site::IrqVector, lock: GLOBAL_LOCK, caller: 0 }, 0x12);
}

#[test]
fn only_the_lamps_owner_stores_to_it_when_two_writers_are_due() {
    let form = &forms::k::FORM;
    // Core 1 claimed first: core 0's wait records its frame and stores nothing to the lamp.
    let mut machine = entered(form, &[]);
    machine.put(form.core0 + core0::OWNER, owner::CORE1);
    wait_out(&mut machine, form);
    assert!(machine.lamp.is_empty());
    assert_ne!(machine.get(form.core0 + core0::SPIN_FRAME), 0);
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::CORE1);
    // Core 0's wait claimed first: core 1's W2 and failover leaf record and store nothing.
    let mut machine = entered(form, &[]);
    machine.put(form.core0 + core0::OWNER, owner::CORE0);
    machine.put(form.record_b, 4);
    fault::fault(&mut machine, form, 4, form.record_b + 4, true, true);
    for _ in 0..2 * page::STALL_TICKS {
        machine.advance_tick(true);
        leaf::core1_tick(&mut machine, form);
    }
    assert!(machine.lamp.is_empty());
    assert_eq!(machine.get(form.core0 + core0::FAULT_B) & 0xffff, 1);
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::CORE0);
    // Core 1 gives the lamp up mid-wait: the wait's frame starts within 2 s.
    let mut machine = entered(form, &[]);
    machine.read_step = 300;
    machine.put(GLOBAL_LOCK, 0x12);
    machine.put(form.core0 + core0::OWNER, owner::CORE1);
    let freed = 500 * TIMER_RELOAD as u64;
    machine.release = Some((freed, form.core0 + core0::OWNER));
    machine.next_release = Some((freed + 400 * TIMER_RELOAD as u64, GLOBAL_LOCK));
    spin::blink(&mut machine, form, Wait { site: Site::IrqVector, lock: GLOBAL_LOCK, caller: 0 }, 0x12);
    let first = machine.lamp.first().unwrap().0;
    assert!(first >= freed && first <= freed + 201 * TIMER_RELOAD as u64);
    // Free: the wait takes it, sends, and gives it back at the level it found.
    let mut machine = entered(form, &[]);
    machine.put(form.core0 + core0::LEVEL, 1);
    wait_out(&mut machine, form);
    assert!(machine.lamp.iter().any(|&(_, lit)| !lit));
    assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(true));
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
}

/// The due test terminal with core 1's step configured, core 1 storing `proven`.
fn stepped(proven: Option<u32>) -> (Machine, u32) {
    let form = &forms::k::FORM;
    let mut machine = played(100, 2000);
    machine.put(form.core0 + core0::FLAGS, flag::TRIGGER | flag::CORE1_STEP);
    answer(&mut machine, 0x40b2_0000);
    trigger_run(&mut machine, form, 90);
    assert_eq!(machine.get(form.core1 + core1::ENTER), 0, "core 1 let in before the quiet time");
    while machine.get(form.core1 + core1::ENTER) == 0 {
        trigger_run(&mut machine, form, 1);
    }
    let armed = machine.get(TICK_CELL);
    if let Some(value) = proven {
        machine.put(form.core1 + core1::PROVEN, value);
    }
    for window in 1..29 {
        answer(&mut machine, 0x40b2_0000 + 0x100 * window);
        trigger_run(&mut machine, form, 100);
    }
    assert!(machine.terminals.is_empty());
    trigger_run(&mut machine, form, page::STEP_TICKS);
    (machine, armed)
}

#[test]
fn a_reply_after_the_step_is_armed_neither_moves_the_test_terminal_nor_arms_the_step_again() {
    let form = &forms::k::FORM;
    for asked in [false, true] {
        let mut machine = played(100, 2000);
        machine.put(form.core0 + core0::FLAGS, flag::TRIGGER | flag::CORE1_STEP);
        if asked {
            answer(&mut machine, 0x40b2_0000);
        }
        let due = machine.get(TICK_CELL) + if asked { 101 } else { 2000 };
        let before = due - 1 - machine.get(TICK_CELL);
        trigger_run(&mut machine, form, before);
        assert_eq!(machine.get(form.core1 + core1::ENTER), 0, "the step armed early");
        trigger_run(&mut machine, form, 1);
        assert_eq!(machine.get(form.core1 + core1::ENTER), 1);
        machine.put(form.core1 + core1::ENTER, 0);
        for window in 1..40 {
            answer(&mut machine, 0x40b2_0000 + 0x100 * window);
            trigger_run(&mut machine, form, 100);
        }
        assert_eq!(machine.get(form.core1 + core1::ENTER), 0, "the step armed twice");
        assert_eq!(machine.terminals, vec![(due + page::STEP_TICKS, leaf::TERMINAL_LINE)]);
    }
}

#[test]
fn the_terminals_line_says_whether_core_1_ran_its_armed_step() {
    for (proven, line) in [(None, 1), (Some(core1::PROVEN_VALUE), 2)] {
        let (machine, armed) = stepped(proven);
        assert_eq!(machine.terminals, vec![(armed + page::STEP_TICKS, line)]);
    }
}

#[test]
fn the_guard_bit_marks_a_refusal_and_no_count_of_admitted_backup_writes() {
    let form = &forms::k::FORM;
    let guard = form.guard.unwrap();
    for (last, requests, refused) in [(0, 3, false), (0, 9, false), (1 << 24, 3, true)] {
        let mut machine = Machine::new();
        machine.put(guard.last, last);
        machine.put(guard.backup_requests, requests);
        assert_eq!(leaf::status(&mut machine, form).0 & status::GUARD_REFUSED != 0, refused, "{last:#x} {requests}");
    }
}

/// Every form of the leaf's lamp stores over `ticks` ticks, the check's journal halves set before tick `at`.
fn check_run(form: &Form, halves: [u32; 2], at: u32, ticks: u32) -> Machine {
    let mut machine = entered(form, &[(TICK_PRIORITY, TICK_LINE)]);
    machine.put(form.core0 + core0::FLAGS, flag::LATCH | flag::CALIBRATE);
    machine.put(form.core0 + core0::CALIBRATION_DELAY, 30);
    machine.put(form.gate.mask, 0x07);
    for tick in 0..ticks {
        if tick == at {
            for (block, half) in scenarios::CHECK.into_iter().zip(halves) {
                machine.put(block + page::check::JOURNAL, half);
            }
        }
        if tick == 500 {
            machine.put(form.gate.mask, 0x3f);
            machine.put_byte(form.gate.task1_state, 4);
        }
        machine.advance_tick(false);
        leaf::core0_tick(&mut machine, form);
    }
    machine
}

const PASSED: [u32; 2] = [page::check::HEALTHY & 0xffff, page::check::HEALTHY >> 16];

#[test]
fn a_failed_check_half_stops_the_core1_step_and_the_test_terminal() {
    let form = &forms::k::CHECKED;
    let t = form.trigger.unwrap();
    let failed = page::check::STARTED | page::check::DONE | 1 << page::check::COUNT_SHIFT | 39;
    for (halves, runs) in [(PASSED, true), ([failed, PASSED[1]], false), ([PASSED[0], failed], false)] {
        let mut machine = Machine::new();
        machine.stage(form, 10, flag::TRIGGER | flag::CORE1_STEP, 0, 100);
        machine.put(GLOBAL_LOCK, GLOBAL_LOCK_CORE0_IRQ);
        machine.put(form.core0 - t.helper_magic_below, t.helper_magic_value);
        machine.put(t.phase, t.played);
        trigger_run(&mut machine, form, 1);
        for (block, half) in scenarios::CHECK.into_iter().zip(halves) {
            machine.put(block + page::check::JOURNAL, half);
        }
        answer(&mut machine, 0x40b2_0000);
        trigger_run(&mut machine, form, page::DEFAULT_DEADLINE + page::STEP_TICKS + 100);
        assert_eq!((machine.get(form.core1 + core1::ENTER) != 0, machine.terminals.len()), (runs, runs as usize), "{halves:x?}");
    }
}

#[test]
fn a_boot_whose_checks_pass_or_never_start_drives_the_lamp_as_a_form_without_the_check() {
    let plain = check_run(&forms::k::FORM, [0; 2], 0, 4000).lamp;
    let probe_running = [page::check::STARTED | page::check::DONE, PASSED[1]];
    for (halves, at) in [(PASSED, 3), (PASSED, 700), ([PASSED[0], 0], 3), ([0; 2], 0), (probe_running, 3), (probe_running, 700)] {
        assert_eq!(check_run(&forms::k::CHECKED, halves, at, 4000).lamp, plain, "{halves:x?} at {at}");
    }
}

#[test]
fn the_journal_word_carries_core_1s_half_beside_core_0s() {
    let form = &forms::k::CHECKED;
    let machine = check_run(form, [PASSED[0], page::check::STARTED | 1 << page::check::COUNT_SHIFT | page::check::DONE | 39], 3, 10);
    assert_eq!(machine.get(scenarios::CHECK[0] + page::check::JOURNAL), 0x3067_f000);
}

#[test]
fn a_core_1_fault_inside_its_check_leaves_the_helper_in_the_journal_word() {
    let form = &forms::k::CHECKED;
    let mut machine = entered(form, &[(TICK_PRIORITY, TICK_LINE)]);
    machine.put(form.record_b, 3);
    machine.put(scenarios::CHECK[1] + page::check::JOURNAL, page::check::STARTED | 38);
    machine.advance_tick(false);
    leaf::core0_tick(&mut machine, form);
    assert_eq!(machine.get(Stream::core0(form).frame) >> 16, frame::FAULT_B);
    assert_eq!(machine.get(scenarios::CHECK[0] + page::check::JOURNAL), 0x1026_0000);
}

#[test]
fn a_failure_is_reported_before_and_after_the_latch_and_a_core_1_fault_comes_first() {
    let form = &forms::k::CHECKED;
    let failed = [PASSED[0] | 1 << page::check::COUNT_SHIFT | 17, PASSED[1]];
    for at in [3, 300, 700, 3500] {
        let mut machine = check_run(form, failed, at, at + 2);
        assert_eq!(machine.get(form.core0 + core0::PHASE), phase::STREAM, "at {at}");
        assert_eq!(machine.get(Stream::core0(form).frame) >> 16, frame::CHECK, "at {at}");
        machine.put(form.record_b, 3);
        for _ in 0..2 * 10 * channel::slots(fault::FRAME_WORDS) {
            machine.advance_tick(false);
            leaf::core0_tick(&mut machine, form);
        }
        assert_eq!(machine.get(Stream::core0(form).frame) >> 16, frame::FAULT_B, "at {at}");
    }
}

#[test]
fn a_check_is_hung_only_past_its_deadline_and_the_thumb_probe_is_no_helper_failure() {
    let form = &forms::k::CHECKED;
    let mut machine = Machine::new();
    for (core, block) in scenarios::CHECK.into_iter().enumerate() {
        machine.put(scenarios::CHECK[1 - core] + page::check::JOURNAL, PASSED[1 - core]);
        machine.put(block + page::check::JOURNAL, page::check::STARTED | 5);
        machine.put(block + page::check::START, 100);
        machine.put(TICK_CELL, 100 + page::check::DEADLINE);
        assert_eq!(check::find(&mut machine, form), None);
        machine.put(TICK_CELL, 101 + page::check::DEADLINE);
        assert_eq!(check::find(&mut machine, form), Some(Alarm::Hung(core)));
    }
    machine.put(scenarios::CHECK[0] + page::check::JOURNAL, PASSED[0] & !page::check::THUMB_PASSED);
    machine.put(scenarios::CHECK[1] + page::check::JOURNAL, PASSED[1]);
    assert_eq!(check::find(&mut machine, form), Some(Alarm::ThumbProbe));
}

#[test]
fn each_core_calls_every_helper_it_can_reach() {
    assert_eq!(check::helpers(&check::CORE0_ROWS), [0xffff_fffe, 0x1f]);
    assert_eq!(check::helpers(&check::CORE1_ROWS), [0, 0x3ff]);
}

const B_TICK_SLOT: u32 = crate::bus::CORE1_ACTIVE_LINES + crate::bus::TICK_PRIORITY * crate::bus::ACTIVE_SLOT_BYTES;

fn core1_machine() -> Machine {
    let mut machine = Machine::new();
    machine.stage(&forms::k::FORM, 10, 0, 0, 0);
    machine.put(GLOBAL_LOCK, 0x12);
    machine.put(B_TICK_SLOT, crate::bus::TICK_LINE);
    machine
}

#[test]
fn core1s_tick_keeps_its_liveness_words_and_counts_a_foreign_tag_and_a_missed_slot() {
    let form = &forms::k::FORM;
    let mut machine = core1_machine();
    machine.interrupted_pc = (0x0069_cbf4, false);
    machine.advance_tick(false);
    crate::core1::tick(&mut machine, form);
    assert_eq!(machine.get(form.core1 + core1::SEEN_TICK), 1);
    assert_eq!(machine.get(form.core1 + core1::INTERRUPTED_PC), 0x0069_cbf4);
    assert_eq!(machine.get(form.core1 + core1::PROVEN), core1::PROVEN_VALUE);
    assert_eq!((machine.get(form.core1 + core1::FOREIGN_TAG), machine.get(form.core1 + core1::SLOT_MISSES)), (0, 0));
    machine.put(GLOBAL_LOCK, 0x11);
    machine.put(B_TICK_SLOT, u32::MAX);
    crate::core1::tick(&mut machine, form);
    assert_eq!(machine.get(form.core1 + core1::FOREIGN_TAG), 1 << 24 | 0x11);
    assert_eq!(machine.get(form.core1 + core1::SLOT_MISSES), 1);
    assert!(machine.lamp.is_empty());
}

#[test]
fn core1_takes_a_stopped_core_0_for_asleep_while_its_standby_task_runs() {
    let form = &forms::k::FORM;
    let mut machine = core1_machine();
    machine.put(form.running[1], crate::core1::STANDBY_TASK);
    for _ in 0..2 * page::STALL_TICKS {
        crate::core1::tick(&mut machine, form);
    }
    crate::core1::expired(&mut machine, form, CORE1_WAIT, 0, 0x11);
    assert!(machine.lamp.is_empty());
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
    machine.put(form.running[1], 0);
    for _ in 0..page::STALL_TICKS - 1 {
        crate::core1::tick(&mut machine, form);
    }
    assert!(machine.lamp.is_empty());
    crate::core1::tick(&mut machine, form);
    assert!(!machine.lamp.is_empty());
}

const CORE1_WAIT: crate::core1::Wait = crate::core1::Wait { site: crate::core1::Site::LockAcquire, lock: 0x400e_4580, caller: 0x00b2_c000 };

#[test]
fn core1s_expired_wait_is_recorded_but_leaves_the_lamp_to_a_live_core_0_or_another_owner() {
    let form = &forms::k::FORM;
    let mut machine = core1_machine();
    machine.put(TICK_CELL, 201);
    machine.put(CORE1_WAIT.lock, 0x00b2_10d0);
    crate::core1::expired(&mut machine, form, CORE1_WAIT, 1, 0x00b2_10d0);
    assert_eq!(machine.get(form.core1 + core1::WAIT_LOCK), CORE1_WAIT.lock);
    assert_eq!(machine.get(form.core1 + core1::WAIT_CALLER), CORE1_WAIT.caller);
    assert_eq!(machine.get(form.core1 + core1::LONGEST_WAITS + 4), 0xffb2_10d0);
    assert!(machine.lamp.is_empty());
    machine.put(form.core0 + core0::OWNER, owner::CORE0);
    crate::core1::expired(&mut machine, form, CORE1_WAIT, 201, 0x00b2_10d0);
    assert!(machine.lamp.is_empty());
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::CORE0);
}

/// Core 1's block as its leaf leaves it when core 1 last ticked at `seen`, with the tick cell at `now`.
fn watched(seen: u32, now: u32) -> Machine {
    let mut machine = core1_machine();
    machine.put(forms::k::FORM.core1 + core1::SEEN_TICK, seen);
    machine.put(TICK_CELL, now);
    machine
}

fn watch_ticks(machine: &mut Machine, count: u32) -> u32 {
    (0..count).map(|_| {
        machine.advance_tick(false);
        crate::watch::behind(machine, &forms::k::FORM) as u32
    }).sum()
}

#[test]
fn the_watch_reports_core_1_only_after_two_and_a_half_seconds_without_its_tick() {
    let form = &forms::k::FORM;
    let mut machine = watched(1000, 1000);
    assert_eq!(watch_ticks(&mut machine, page::WATCH_TICKS - 1), 0);
    assert!(machine.lamp.is_empty());
    assert_eq!(watch_ticks(&mut machine, 1), 1);
    assert_eq!(machine.lamp.len(), 1);
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
    assert_eq!(machine.get(form.core1 + page::watch::REPORTS), 1);
}

#[test]
fn the_watch_reports_a_core_1_that_never_ticks_two_and_a_half_seconds_after_its_first_look() {
    let form = &forms::k::FORM;
    let mut machine = watched(0, 5000);
    assert_eq!(watch_ticks(&mut machine, page::WATCH_TICKS), 0);
    assert!(machine.lamp.is_empty());
    assert_eq!(watch_ticks(&mut machine, 1), 1);
    assert_eq!(machine.lamp.len(), 1);
    assert_eq!(machine.get(form.core1 + page::watch::REPORTS), 1);
}

#[test]
fn a_late_first_tick_of_core_1_is_measured_and_not_reported() {
    let form = &forms::k::FORM;
    let mut machine = watched(0, 5000);
    assert_eq!(watch_ticks(&mut machine, 100), 0);
    let now = machine.get(TICK_CELL);
    machine.put(form.core1 + core1::SEEN_TICK, now);
    assert_eq!(watch_ticks(&mut machine, page::WATCH_TICKS - 1), 0);
    assert_eq!(machine.get(form.core1 + page::watch::START_GAP), 99);
    assert_eq!(machine.get(form.core1 + page::watch::REPORTS), 0);
    assert_eq!(watch_ticks(&mut machine, 1), 1);
}

#[test]
fn the_watch_is_silent_during_core_1s_standby() {
    let form = &forms::k::FORM;
    let mut machine = watched(1000, 1000);
    machine.put(form.running[1], crate::core1::STANDBY_TASK);
    assert_eq!(watch_ticks(&mut machine, 1000), 0);
    // Awake again, core 1 has its two seconds from there.
    machine.put(form.running[1], 0);
    assert_eq!(watch_ticks(&mut machine, page::WATCH_TICKS - 1), 0);
    assert_eq!(watch_ticks(&mut machine, 1), 1);
}

#[test]
fn the_watch_is_silent_while_core_1_ticks_through_its_armed_step_and_up_to_the_test_terminal() {
    let form = &forms::k::FORM;
    let mut machine = core1_machine();
    machine.put(form.core1 + core1::ENTER, 1);
    machine.put(form.core0 + core0::TRIGGER, trigger::PLAYED | trigger::ARMED | trigger::STEPPED);
    for _ in 0..page::STEP_TICKS {
        machine.advance_tick(false);
        crate::core1::tick(&mut machine, form);
        assert!(!crate::watch::behind(&mut machine, form));
    }
    assert!(machine.lamp.is_empty());
}

#[test]
fn a_fault_frame_or_another_owner_keeps_the_lamp_from_the_watch() {
    let form = &forms::k::FORM;
    for (at, value) in [(form.core0 + core0::PHASE, phase::FAULT), (form.record_b, 4), (form.core0 + core0::OWNER, owner::CORE0), (form.core0 + core0::OWNER, owner::CORE1)] {
        let mut machine = watched(1000, 1000);
        machine.put(at, value);
        assert_eq!(watch_ticks(&mut machine, 1000), 0, "{at:#x}");
        assert!(machine.lamp.is_empty());
    }
    // Core 0's own fault takes the lamp from a frame the watch is sending.
    let mut machine = watched(1000, 1000);
    assert!(watch_ticks(&mut machine, 500) != 0);
    fault::fault(&mut machine, form, 4, form.record_a + 4, false, false);
    assert_eq!(machine.get(form.core0 + core0::PHASE), phase::FAULT);
    let sent = machine.lamp.len();
    assert_eq!(watch_ticks(&mut machine, 500), 0);
    assert_eq!(machine.lamp.len(), sent);
}

#[test]
fn core_1s_return_ends_the_watchs_frame_and_leaves_the_lamp_dark_after_the_latch() {
    let form = &forms::k::FORM;
    let mut machine = watched(1000, 1000);
    machine.put(form.core0 + core0::PHASE, phase::STEADY);
    watch_ticks(&mut machine, page::WATCH_TICKS + 5);
    assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(true));
    let now = machine.get(TICK_CELL);
    machine.put(form.core1 + core1::SEEN_TICK, now);
    assert_eq!(watch_ticks(&mut machine, 50), 0);
    assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(false));
    let now = machine.get(TICK_CELL);
    machine.put(form.core1 + core1::SEEN_TICK, now);
    assert_eq!(watch_ticks(&mut machine, page::WATCH_TICKS), 1);
    assert_eq!(machine.get(form.core1 + page::watch::REPORTS), 2);
}

#[test]
fn core_1_gives_the_lamp_back_when_core_0_ticks_again_and_core_0s_fault_is_sent() {
    let form = &forms::k::FORM;
    for phase_then in [phase::STREAM, phase::STEADY] {
        let mut machine = core1_machine();
        machine.put(form.core0 + core0::PHASE, phase_then);
        machine.put(TICK_CELL, 700);
        for _ in 0..page::STALL_TICKS + 5 {
            crate::core1::tick(&mut machine, form);
        }
        assert_eq!(machine.get(form.core0 + core0::OWNER), owner::CORE1);
        assert_eq!(machine.get(form.core0 + core0::LEVEL), 1);
        machine.advance_tick(false);
        crate::core1::tick(&mut machine, form);
        assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
        if phase_then == phase::STEADY {
            assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(false));
        }
        machine.put(form.record_a + 4 + 0x3c, 0x0072_1b10);
        let sent = machine.lamp.len();
        fault::fault(&mut machine, form, 4, form.record_a + 4, false, false);
        assert!(machine.lamp.len() > sent + 50);
        assert_eq!(machine.get(form.core0 + core0::FAULT_FRAME + 4), 0x0072_1b10);
    }
}

#[test]
fn a_wait_on_core_1_stops_sending_within_a_half_bit_of_core_0s_return() {
    let form = &forms::k::FORM;
    let mut machine = core1_machine();
    machine.read_step = 300;
    machine.put(TICK_CELL, 5);
    machine.put(CORE1_WAIT.lock, 0x00b2_10d0);
    // The model's other core clears the word it is given: here the tick cell, which so moves.
    let half = 10 * TIMER_RELOAD as u64;
    machine.release = Some((3 * half + half / 2, TICK_CELL));
    crate::core1::expired(&mut machine, form, CORE1_WAIT, 5, 0x00b2_10d0);
    assert!(machine.counts <= 4 * half + half / 4);
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
}

#[test]
fn after_core_0s_fault_frames_core_1_takes_the_lamp() {
    let form = &forms::k::FORM;
    let mut machine = core1_machine();
    machine.put(TICK_CELL, 700);
    fault::fault(&mut machine, form, 4, form.record_a + 4, false, false);
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
    let sent = machine.lamp.len();
    for _ in 0..page::STALL_TICKS {
        crate::core1::tick(&mut machine, form);
    }
    assert_eq!(machine.lamp.len(), sent);
    crate::core1::tick(&mut machine, form);
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::CORE1);
    for _ in 0..500 {
        crate::core1::tick(&mut machine, form);
    }
    assert!(machine.lamp.len() > sent);
}

#[test]
fn a_wait_leaves_the_lamp_dark_and_its_level_true() {
    let form = &forms::k::FORM;
    for phase_then in [phase::STREAM, phase::STEADY, phase::FAULT] {
        for level in [0, 1] {
            for half_bits in 1..12 {
                let mut machine = core1_machine();
                machine.read_step = 300;
                machine.put(TICK_CELL, 5);
                machine.put(form.core0 + core0::PHASE, phase_then);
                machine.put(form.core0 + core0::LEVEL, level);
                machine.put(form.core0 + core0::STORES, 1);
                machine.put(form.core0 + core0::CYCLE, 1);
                machine.put(CORE1_WAIT.lock, 0x00b2_10d0);
                machine.release = Some((half_bits * 10 * TIMER_RELOAD as u64 - 5000, CORE1_WAIT.lock));
                crate::core1::expired(&mut machine, form, CORE1_WAIT, 5, 0x00b2_10d0);
                assert_eq!(machine.lamp.last().map(|&(_, lit)| lit), Some(false));
                assert_eq!(machine.get(form.core0 + core0::LEVEL), 0);
                assert_eq!(machine.get(form.core0 + core0::CYCLE), 0);
                assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
            }
        }
    }
}

#[test]
fn core_1s_fault_frame_starts_again_after_core_0_took_the_lamp_back() {
    let form = &forms::k::FORM;
    let sent = |machine: &mut Machine| {
        let from = machine.lamp.len();
        for _ in 0..page::STALL_TICKS + 600 {
            machine.advance_tick(true);
            crate::core1::tick(machine, form);
        }
        let first = machine.lamp[from].0;
        machine.lamp[from..].iter().map(|&(at, lit)| (at - first, lit)).collect::<Vec<_>>()
    };
    let mut machine = core1_machine();
    machine.put(TICK_CELL, 700);
    machine.put(form.core0 + core0::PHASE, phase::FAULT);
    machine.put(form.record_a, 4);
    crate::core1::tick(&mut machine, form);
    let first = sent(&mut machine);
    machine.advance_tick(false);
    crate::core1::tick(&mut machine, form);
    assert_eq!(machine.get(form.core0 + core0::OWNER), owner::LEAF);
    assert_eq!(sent(&mut machine), first);
}

fn region_ticks(machine: &mut Machine, count: u32) {
    for _ in 0..count {
        machine.advance_tick(false);
        crate::core1::tick(machine, &forms::k::FORM);
    }
}

#[test]
fn a_changed_register_of_any_region_is_recorded_with_its_value() {
    let form = &forms::k::FORM;
    let block = form.core1;
    let pass = 8 * crate::regions::PERIOD;
    for region in 0..8u32 {
        for register in 0..2u32 {
            let mut machine = core1_machine();
            machine.put(crate::regions::SETTLED_AT, 141);
            region_ticks(&mut machine, 2 * pass);
            assert_eq!(machine.get(block + core1::REGION_CHANGE), 0);
            machine.regions[region as usize][register as usize] ^= 0x1000;
            region_ticks(&mut machine, pass);
            assert_eq!(machine.get(block + core1::REGION_CHANGE), 1 << 16 | region << 4 | register);
            assert_eq!(machine.get(block + core1::REGION_VALUE), crate::regions::SETTLED[region as usize][register as usize] ^ 0x1000);
            assert!(machine.lamp.is_empty());
        }
    }
}

#[test]
fn image_4s_guards_are_no_change_until_the_sampler_saw_them_cleared() {
    let form = &forms::k::FORM;
    let mut machine = core1_machine();
    machine.regions[6] = [0x0110_0000, 0x0003_0027];
    // Stock's window with its length already 0, before core 1's own clear.
    machine.put(0x40a6_c7e0, 0x0146_0000);
    region_ticks(&mut machine, 256);
    assert_eq!(machine.get(form.core1 + core1::REGION_CHANGE), 0);
    machine.put(crate::regions::SETTLED_AT, 141);
    region_ticks(&mut machine, 256);
    assert_eq!(machine.get(form.core1 + core1::REGION_CHANGE), 1 << 16 | 6 << 4);
}

#[test]
fn a_frame_from_core_1_says_its_regions_changed() {
    let form = &forms::k::FORM;
    let mut machine = core1_machine();
    machine.regions[0][1] = 0x1303_003b;
    region_ticks(&mut machine, 256);
    let (words, _) = crate::core1::frame(&mut machine, form, CORE1_WAIT, 1);
    assert_eq!(words[1] & status::CORE1_REGIONS, status::CORE1_REGIONS);
}
