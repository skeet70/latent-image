use std::panic::{catch_unwind, AssertUnwindSafe};

use crate::bus::{TICK_CELL, TIMER_RELOAD};
use crate::forms;
use crate::model::Machine;
use crate::page;
use crate::off::{self, Cause, CLEANING, POWER_HOLD, SHOT_STATE, TIMERS};
use xm1_trace_wire::{guard_progress, switch_off_progress as state};

const STATE: u32 = state::ALIAS | state::BASE;
const MOTOR_A_LEVELS: u32 = 0xfff8_9040;
const DRIVE_B_LEVELS: u32 = 0xfff8_90c0;
/// The outputs' level stores, and the pins back to GPIO.
const OUTPUTS_LOW: [(u32, u32); 9] = [
    (0xfff8_9040, 0x0007_0000),
    (0xfff8_904c, 0x003f_0000),
    (0xfff8_90c0, 0x00b0_0000),
    (0xfff8_90cc, 0xcf00_0000),
    (0xfff8_91c0, 0x003b_0000),
    (0xfff8_91cc, 0x0fcf_0000),
    (0xfff8_9080, 0x8000_0000),
    (0xfff8_9080, 0x4000_0000),
    (0xfff8_9080, 0x0800_0000),
];

const LENS_STOP_STORES: usize = 14;

/// Ports 0, 2 and 13.
fn on_lens_port(&(at, _): &(u32, u32)) -> bool {
    matches!(at & !0x3f, 0xfff8_9000 | 0xfff8_9080 | 0xfff8_9340)
}

fn arm(class: u32) -> u32 {
    STATE + state::ARMED + 4 * class
}

fn machine() -> Machine {
    let mut machine = Machine::new();
    machine.read_step = 3000;
    machine.put(TICK_CELL, 1000);
    machine.put(POWER_HOLD, 0x1234_0001);
    machine.put(off::PARTS_DONE, off::ALL_PARTS);
    machine
}

/// Record 1's release, or ours, which leaves the lamp's pin alone and the charger's driven low.
fn stock_release(ours: bool) -> Vec<(u32, u32)> {
    let mut stores = Vec::new();
    for port in 0..16 {
        let at = 0xfff8_9000 + 0x40 * port;
        let (pins, function) = match port {
            15 if ours => (0xfffb_0000, 0xffcf_0000),
            7 if ours => (0xffef_0000, 0xfcff_0000),
            _ => (0xffff_0000, 0xffff_0000),
        };
        stores.extend([(at + 0x18, 0), (at + 0x0c, function), (at + 0x10, 0xffff_0000), (at + 0x08, pins), (at + 0x04, pins), (at, pins)]);
    }
    if ours {
        stores.extend([(0xfff8_91c8, 0x0010_0010), (0xfff8_91c4, 0x0010_0010)]);
    }
    stores
}

/// The state a pad ends in after `stores`: level, `+0x08` and direction per port.
fn pads(stores: &[(u32, u32)]) -> std::collections::HashMap<u32, u32> {
    let mut words = std::collections::HashMap::new();
    for &(address, value) in stores {
        if (0xfff8_9000..0xfff8_9400).contains(&address) && address & 0x3f <= 8 {
            let word = words.entry(address).or_insert(0xffff);
            *word = *word & !(value >> 16) | value & value >> 16;
        }
    }
    words
}

#[test]
fn outputs_go_low_before_the_pads_and_the_hold_are_released() {
    let mut machine = machine();
    assert!(off::switch_off(&mut machine, 0, Cause::Fault as u32, 0x0072_1b10));
    let mut wanted = OUTPUTS_LOW.to_vec();
    wanted.extend(stock_release(true));
    wanted.push((POWER_HOLD, 0x1234_0000));
    assert_eq!(machine.devices[..wanted.len()], wanted);
    assert_eq!(machine.devices[wanted.len()], (TIMERS, 0x0fff_0000));
}

#[test]
fn a_fault_during_the_motors_reset_leaves_the_camera_on() {
    for (core, cause) in [(0, Cause::Fault), (0, Cause::Panic), (1, Cause::Core0Stopped)] {
        let mut machine = machine();
        machine.put(arm(state::MOTOR_RESET), state::ARMED_BIT | 1300);
        assert!(off::switch_off(&mut machine, core, cause as u32, 0));
        assert_eq!(machine.devices[..18], [OUTPUTS_LOW, OUTPUTS_LOW].concat());
        assert_eq!((machine.get(POWER_HOLD), machine.get(STATE + state::HOLD)), (0x1234_0001, 0x1234_0001));

        // The other core, wherever it drove a motor to, leaves the outputs idle before it parks, once.
        machine.devices.clear();
        for _ in 0..2 {
            assert!(!off::switch_off(&mut machine, 1 - core, Cause::Deadline as u32, 0));
            assert_eq!(machine.devices, OUTPUTS_LOW);
        }
    }
}

#[test]
fn a_camera_that_stays_on_after_a_fault_has_its_lens_stopped() {
    let lens_pads = |arm_class: u32, run: &dyn Fn(&mut Machine)| {
        let mut machine = machine();
        machine.put(0xfff8_9358, 0x0003_0cf0);
        machine.put(arm(arm_class), state::ARMED_BIT | 1000);
        run(&mut machine);
        machine.devices
    };
    let expired = lens_pads(state::LENS, &|machine| {
        off::tick(machine, &forms::k::FORM);
    });
    let faulted = lens_pads(state::MOTOR_RESET, &|machine| {
        off::switch_off(machine, 0, Cause::Fault as u32, 0);
    });
    assert!(expired.len() > 9);
    assert_eq!(faulted[18..], expired);
}

#[test]
fn only_a_fault_a_panic_or_a_stopped_core_during_a_sound_reset_word_keeps_the_hold() {
    for (word, cause) in [(state::ARMED_BIT | 1300, Cause::Test), (1300, Cause::Fault), (1300, Cause::Deadline)] {
        let mut machine = machine();
        machine.put(arm(state::MOTOR_RESET), word);
        off::switch_off(&mut machine, 0, cause as u32, 0);
        assert_eq!(machine.get(POWER_HOLD) & 1, 0, "{word:#x} {cause:?}");
    }
}

#[test]
fn a_shot_during_the_motors_reset_still_releases_the_hold() {
    let mut machine = machine();
    machine.put(arm(state::MOTOR_RESET), state::ARMED_BIT | 1300);
    machine.put(arm(state::SHUTTER), state::ARMED_BIT | 1300);
    off::switch_off(&mut machine, 0, Cause::Fault as u32, 0);
    assert_eq!(machine.get(POWER_HOLD) & 1, 0);
}

#[test]
fn a_camera_that_stays_on_drives_its_outputs_low_again() {
    let mut machine = machine();
    off::switch_off(&mut machine, 0, Cause::Fault as u32, 0);
    let pads = pads(&machine.devices);
    for (at, pins) in [(0xfff8_9040, 0x0007), (0xfff8_90c0, 0x00b0), (0xfff8_91c0, 0x003b), (0xfff8_9080, 0xc000), (0xfff8_9100, 0x0001), (0xfff8_9140, 0x0080)] {
        assert_eq!((pads[&at] & pins, pads[&(at + 4)] & pins, pads[&(at + 8)] & pins), (0, pins, pins), "{at:#x}");
    }
    assert_eq!(machine.get(POWER_HOLD) & 1, 0);
    assert!(machine.counts >= 200 * TIMER_RELOAD as u64);
}

#[test]
fn the_cleaning_drive_is_touched_only_while_it_is_armed() {
    for armed in [false, true] {
        let mut machine = machine();
        machine.put(CLEANING, 0x31);
        machine.put(arm(state::CLEANING), if armed { state::ARMED_BIT | 9000 } else { 0 });
        off::switch_off(&mut machine, 0, Cause::Fault as u32, 0);
        assert_eq!(machine.get(CLEANING), if armed { 0x30 } else { 0x31 });
        assert_eq!(machine.devices.iter().any(|&(at, _)| at == CLEANING), armed);
    }
}

#[test]
fn a_fault_at_any_device_still_releases_the_hold() {
    let reached = {
        let mut machine = machine();
        off::switch_off(&mut machine, 0, Cause::Fault as u32, 0);
        machine.devices
    };
    for address in reached.iter().map(|&(address, _)| address).filter(|&address| address != POWER_HOLD) {
        let mut machine = machine();
        machine.faulting = Some(address);
        let mut entries = 0;
        while catch_unwind(AssertUnwindSafe(|| off::switch_off(&mut machine, 0, Cause::Fault as u32, 7))).is_err() {
            entries += 1;
            assert!(entries < 12, "{address:#x} never ends");
        }
        assert!(entries > 0, "{address:#x}");
        assert_eq!(machine.get(POWER_HOLD) & 1, 0, "{address:#x}");
        let cause = machine.get(STATE + state::CAUSE);
        assert_eq!((cause & 0xff, (cause >> state::FAULTED_SHIFT).count_ones()), (Cause::Fault as u32, entries), "{address:#x}");
        assert_eq!(machine.get(STATE + state::DETAIL), 7);
    }
}

#[test]
fn the_second_core_leaves_the_outputs_to_the_first() {
    let mut machine = machine();
    assert!(off::switch_off(&mut machine, 1, Cause::Core0Stopped as u32, 0));
    let stores = machine.devices.len();
    assert!(!off::switch_off(&mut machine, 0, Cause::Fault as u32, 0));
    assert_eq!(machine.devices[stores..], OUTPUTS_LOW);
    assert!(off::tick(&mut machine, &forms::k::FORM).is_some());
}

#[test]
fn a_stopped_timer_still_ends_the_wait() {
    let mut machine = machine();
    machine.timer_stopped = true;
    assert!(off::switch_off(&mut machine, 0, Cause::Fault as u32, 0));
}

#[test]
fn a_class_is_due_from_its_tick_on_across_the_wrap() {
    let form = &forms::k::FORM;
    for due in [1000u32, 0x3fff_ffff, 0x4000_0000, 0xffff_ffff, 0] {
        for class in [state::SHUTTER, state::CHARGER, state::CLEANING] {
            for (offset, taken) in [(-1i32, None), (0, Some(Cause::Deadline)), (1, Some(Cause::Deadline))] {
                let mut machine = Machine::new();
                machine.put(POWER_HOLD, 1);
                machine.put(TICK_CELL, due.wrapping_add_signed(offset));
                machine.put(arm(class), state::ARMED_BIT | due & 0x3fff_ffff);
                assert_eq!(off::tick(&mut machine, form), taken, "{due:#x} {offset} class {class}");
            }
        }
    }
}

#[test]
fn a_damaged_word_is_due_and_nothing_armed_is_not() {
    let mut machine = machine();
    assert_eq!(off::tick(&mut machine, &forms::k::FORM), None);
    machine.put(arm(state::LENS), 0x0001_0000);
    assert_eq!(off::tick(&mut machine, &forms::k::FORM), Some(Cause::Deadline));
}

#[test]
fn a_motor_left_running_is_switched_off_long_before_the_shot_is_due() {
    for (motor, runs, stands) in [(off::COMMAND_A, 1, 2), (off::COMMAND_B, 1, 0), (off::COMMAND_B, 2, 0)] {
        let mut machine = machine();
        machine.put(arm(state::SHUTTER), state::ARMED_BIT | 9000);
        machine.put(SHOT_STATE, 3);
        machine.put(motor, runs);
        let ticks = (1..200).find(|_| {
            machine.advance_tick(false);
            off::tick(&mut machine, &forms::k::FORM) == Some(Cause::Drive)
        });
        assert_eq!(ticks, Some(state::SHOT_DRIVE_TICKS));
        machine.put(motor, stands);
        assert_eq!(off::tick(&mut machine, &forms::k::FORM), None);
    }
}

#[test]
fn a_shutter_armed_as_due_ends_at_the_next_tick() {
    let mut machine = machine();
    machine.put(off::COMMAND_A, 1);
    machine.put(arm(state::SHUTTER), state::ARMED_BIT | machine.get(TICK_CELL));
    assert_eq!(off::tick(&mut machine, &forms::k::FORM), Some(Cause::Deadline));
}

#[test]
fn the_shutter_is_disarmed_once_its_shot_has_run_and_its_motors_stand() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    let word = arm(state::SHUTTER);
    machine.put(word, state::ARMED_BIT | 9000);
    assert_eq!(off::tick(&mut machine, form), None);
    machine.put(SHOT_STATE, 9);
    assert_eq!(off::tick(&mut machine, form), None);
    assert_ne!(machine.get(word), 0, "before the image task took the shot, with the last one's state");
    machine.put(SHOT_STATE, 1);
    machine.put(off::COMMAND_A, 1);
    assert_eq!(off::tick(&mut machine, form), None);
    machine.put(off::COMMAND_A, 0);
    assert_eq!(off::tick(&mut machine, form), None);
    assert_ne!(machine.get(word), 0, "during the exposure");
    machine.put(SHOT_STATE, 9);
    for (a, b) in [(1, 0), (2, 0), (0, 1), (0, 2)] {
        machine.put(off::COMMAND_A, a);
        machine.put(off::COMMAND_B, b);
        assert_eq!(off::tick(&mut machine, form), None);
        assert_ne!(machine.get(word), 0, "{a} {b}");
    }
    machine.put(off::COMMAND_B, 0);
    assert_eq!(off::tick(&mut machine, form), None);
    assert_eq!(machine.get(word), 0);
}

#[test]
fn the_motors_reset_is_watched_until_its_tick_and_then_until_they_stand() {
    let form = &forms::k::FORM;
    let word = arm(state::MOTOR_RESET);
    let mut machine = machine();
    machine.put(word, state::ARMED_BIT | 1002);
    machine.put(TICK_CELL, 1001);
    assert_eq!(off::tick(&mut machine, form), None);
    assert_ne!(machine.get(word), 0);
    machine.put(off::COMMAND_A, 1);
    machine.put(TICK_CELL, 1002);
    assert_eq!(off::tick(&mut machine, form), None);
    assert_ne!(machine.get(word), 0, "a motor still runs");
    machine.put(off::COMMAND_A, 2);
    assert_eq!(off::tick(&mut machine, form), None);
    assert_eq!(machine.get(word), 0);
    assert_eq!(machine.get(STATE + state::SWITCH_OFF) & state::RESET_LATE_BIT, 0);
    machine.put(word, 5);
    assert_eq!(off::tick(&mut machine, form), Some(Cause::Deadline), "a damaged word");
}

#[test]
fn a_curtain_output_never_drives_the_level_it_held_behind_the_hardware_function() {
    let mut machine = machine();
    off::switch_off(&mut machine, 0, Cause::Fault as u32, 0);
    let first = |address: u32, pin: u32| machine.devices.iter().position(|&(at, value)| at == address && value >> 16 + pin & 1 == 1).unwrap();
    for pin in [0, 1, 3, 4, 5] {
        assert!(first(0xfff8_91c0, pin) < first(0xfff8_91cc, 2 * pin), "7.{pin}");
    }
}

#[test]
fn an_expired_lens_loses_its_supply_once_and_the_camera_stays_on() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    let word = arm(state::LENS);
    machine.put(word, state::ARMED_BIT | 1001);
    machine.put(0xfff8_9358, 0x0003_0cf0);
    assert_eq!(off::tick(&mut machine, form), None);
    assert!(machine.devices.is_empty());
    for _ in 0..3 {
        machine.advance_tick(false);
        assert_eq!(off::tick(&mut machine, form), None);
    }
    let wanted = [
        (0xfff8_9080, 0x8000_0000),
        (0xfff8_9080, 0x4000_0000),
        (0xfff8_9004, 0x0080_0000),
        (0xfff8_900c, 0xc000_0000),
        (0xfff8_9084, 0x1000_0000),
        (0xfff8_9090, 0x0300_0000),
        (0xfff8_9344, 0x0100_0000),
        (0xfff8_9350, 0x0003_0000),
        (0xfff8_9358, 0x0cf0),
        (0xfff8_9344, 0x0004_0000),
        (0xfff8_934c, 0x0030_0000),
        (0xfff8_9344, 0x0020_0000),
        (0xfff8_934c, 0x0c00_0000),
        (0xfff8_9358, 0x00f0),
    ];
    assert_eq!(machine.devices, wanted);
    assert_eq!(machine.get(word) & state::EXPIRED_BIT, state::EXPIRED_BIT);
    assert_eq!(machine.get(POWER_HOLD) & 1, 1);
}

#[test]
fn a_camera_still_powered_two_seconds_after_stocks_switch_off_says_so() {
    let form = &forms::k::FORM;
    let ticks = |machine: &mut Machine| {
        (1..400).find(|_| {
            machine.advance_tick(false);
            off::tick(machine, form) == Some(Cause::StillPowered)
        })
    };
    let mut machine = machine();
    assert_eq!(ticks(&mut machine), None);
    machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
    machine.put(POWER_HOLD, 0x1234_0000);
    assert_eq!(ticks(&mut machine), Some(201));
    machine.put(POWER_HOLD, 0x1234_0001);
    machine.advance_tick(false);
    assert_eq!(off::tick(&mut machine, form), None);
    machine.put(POWER_HOLD, 0x1234_0000);
    assert_eq!(ticks(&mut machine), Some(201), "the count starts again");
    off::announce(&mut machine, form);
    let pads = pads(&machine.devices);
    for (at, pins) in [(0xfff8_9040, 0x0007), (0xfff8_90c0, 0x00b0), (0xfff8_91c0, 0x003b), (0xfff8_9080, 0xc000)] {
        assert_eq!((pads[&at] & pins, pads[&(at + 4)] & pins), (0, pins), "{at:#x}");
    }
    assert_eq!(pads[&0xfff8_93c4] & 4, 4);
    let stores = machine.devices.len();
    assert!(!off::switch_off(&mut machine, 1, Cause::Core0Stopped as u32, 0));
    assert_eq!(machine.devices[stores..], OUTPUTS_LOW);
}

#[test]
fn a_hung_switch_off_shows_how_far_it_came() {
    let form = &forms::k::FORM;
    let calls = guard_progress::ALIAS | guard_progress::BACKUP_REQUESTS;
    let ticks = |machine: &mut Machine| {
        (1..7000).find(|_| {
            machine.advance_tick(false);
            off::tick(machine, form) == Some(Cause::StillPowered)
        })
    };
    for (made, released, want) in [(0, false, 6000), (1, false, 6000), (5, true, 201)] {
        let mut machine = machine();
        machine.put(calls, 3);
        machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
        machine.advance_tick(false);
        assert_eq!(off::tick(&mut machine, form), None);
        machine.put(calls, 3 + made);
        if released {
            // A release late in the switch-off starts the count again.
            for _ in 0..1000 {
                machine.advance_tick(false);
                assert_eq!(off::tick(&mut machine, form), None);
            }
            machine.put(POWER_HOLD, 0x1234_0000);
        }
        assert_eq!(ticks(&mut machine), Some(want), "{made} {released}");
        off::announce(&mut machine, form);
        let cause = machine.get(STATE + state::CAUSE);
        assert_eq!(cause, Cause::StillPowered as u32 | made << 8 | state::CAUSE_BEGUN | state::CAUSE_HELD | off::ALL_PARTS << state::CAUSE_PARTS_SHIFT);
        assert_eq!(machine.get(STATE + state::HOLD) & 1, !released as u32);
        if !released {
            assert_eq!(machine.devices[..OUTPUTS_LOW.len()], OUTPUTS_LOW, "the frame ends the motors' handlers");
            let rest = &machine.devices[OUTPUTS_LOW.len()..];
            assert!(rest[..LENS_STOP_STORES].iter().all(on_lens_port), "{rest:#x?}");
            assert!(rest[LENS_STOP_STORES..].iter().all(|&(at, _)| at >= 0xfff8_93c0), "stock released no pad before the hold");
        }
    }
}

#[test]
fn stock_asks_no_part_before_a_picture_has_ended() {
    let form = &forms::k::FORM;
    for before in [0, off::ALL_PARTS] {
        let mut machine = machine();
        machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
        machine.put(off::PARTS_DONE, before);
        for _ in 0..5000 {
            machine.advance_tick(false);
            assert_eq!(off::tick(&mut machine, form), None, "{before:#x}");
        }
        let wait = |machine: &mut Machine| {
            (1..7000).find(|_| {
                machine.advance_tick(false);
                off::tick(machine, form) == Some(Cause::StillPowered)
            })
        };
        assert_eq!(wait(&mut machine), Some(1001), "{before:#x}: a picture that never ends");
    }
}

#[test]
fn a_file_task_that_is_still_busy_has_a_minute() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
    for tick in 0..6000 {
        machine.put(off::PARTS_DONE, if tick < 20 { off::ALL_PARTS } else { off::ALL_PARTS & !off::FILE_PART });
        machine.advance_tick(false);
        assert_eq!(off::tick(&mut machine, form), None);
    }
    let ticks = (1..3000).find(|_| {
        machine.advance_tick(false);
        off::tick(&mut machine, form) == Some(Cause::StillPowered)
    });
    assert_eq!(ticks, Some(21), "from the change at its 21st tick on");
}

#[test]
fn the_second_core_takes_the_lamp_with_the_path() {
    let owner = forms::k::FORM.core0 + page::core0::OWNER;
    for (core, before, after) in [(1, 0, page::owner::CORE1), (1, page::owner::CORE0, page::owner::CORE0), (0, 0, 0)] {
        let mut machine = machine();
        machine.put(owner, before);
        off::switch_off(&mut machine, core, Cause::Core0Stopped as u32, 0);
        assert_eq!(machine.get(owner), after);
    }
}

/// The lamp's stores, one per half-bit, as frames of `words` words each.
fn sent(machine: &Machine, words: &[usize]) -> Vec<Vec<u32>> {
    let mut levels = machine.lamp.iter().map(|&(_, lit)| lit);
    let frames = words
        .iter()
        .map(|&words| {
            assert_eq!(levels.by_ref().take(6).collect::<Vec<_>>(), [true, true, true, false, false, false]);
            (0..words)
                .map(|_| {
                    let halves: Vec<bool> = levels.by_ref().take(66).collect();
                    halves.chunks(2).take(32).fold(0, |word, pair| word << 1 | pair[0] as u32)
                })
                .collect()
        })
        .collect();
    assert_eq!(levels.next(), None);
    frames
}

#[test]
fn core_1_sends_the_frame_of_core_0s_wait_before_its_own() {
    let form = &forms::k::FORM;
    let spin_frame = form.core0 + page::core0::SPIN_FRAME;
    let wait = [0x24e5_1e22, 0x22, 0x0071_15a4, 1, 2, 3];
    for (waiting, words) in [(true, &[6, 4][..]), (false, &[4])] {
        let mut machine = machine();
        machine.put(spin_frame, 0xdead_beef);
        off::switch_off(&mut machine, 1, Cause::Core0Stopped as u32, 0x126);
        machine.lamp.clear();
        if waiting {
            for (index, word) in wait.iter().enumerate() {
                machine.put(spin_frame + 4 * index as u32, *word);
            }
        }
        off::blink(&mut machine, form, 1);
        let frames = sent(&machine, words);
        assert_eq!(frames.last().unwrap()[1..3], [Cause::Core0Stopped as u32, 0x126]);
        assert_eq!(frames.last().unwrap()[3], machine.get(STATE + state::HOLD));
        if waiting {
            assert_eq!(frames[0], wait);
        }
    }
}

#[test]
fn a_core_sends_nothing_while_the_other_owns_the_lamp() {
    let form = &forms::k::FORM;
    for (core, other) in [(1, page::owner::CORE0), (0, page::owner::CORE1)] {
        let mut machine = machine();
        machine.put(form.core0 + page::core0::OWNER, other);
        off::switch_off(&mut machine, core, Cause::Core0Stopped as u32, 0);
        machine.lamp.clear();
        off::blink(&mut machine, form, core);
        assert!(machine.lamp.is_empty());
        machine.put(form.core0 + page::core0::OWNER, page::owner::LEAF);
        off::blink(&mut machine, form, core);
        assert_eq!(sent(&machine, &[4]).len(), 1);
    }
}

#[test]
fn each_ended_picture_gives_the_switch_off_its_time_again_until_the_parts_are_asked() {
    let form = &forms::k::FORM;
    let ended = state::ALIAS | state::PICTURE_ENDED;
    let count = state::ALIAS | state::PICTURES_ENDED;
    let ticks = |machine: &mut Machine| {
        (1..7000).find(|_| {
            machine.advance_tick(false);
            off::tick(machine, form) == Some(Cause::StillPowered)
        })
    };
    for asked in [false, true] {
        let mut machine = machine();
        machine.put(ended, 1);
        machine.put(count, 9);
        machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
        for _ in 0..6 {
            for _ in 0..5000 {
                machine.advance_tick(false);
                assert_eq!(off::tick(&mut machine, form), None);
            }
            machine.put(ended, 1);
        }
        if asked {
            machine.put(off::PARTS_DONE, 0);
        }
        assert_eq!(ticks(&mut machine), Some(if asked { 1501 } else { 6001 }));
        assert_eq!(machine.get(count), if asked { 5 } else { 6 });
    }
}

#[test]
fn a_part_that_never_answers_is_reported_from_the_last_answer_on() {
    let form = &forms::k::FORM;
    for answers in [[0u32, 0x008, 0x1f8, 0x1fe], [0, 0x020, 0x068, 0x168]] {
        let mut machine = machine();
        machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
        for parts in answers {
            machine.put(off::PARTS_DONE, parts);
            for _ in 0..1000 {
                machine.advance_tick(false);
                assert_eq!(off::tick(&mut machine, form), None, "{parts:#x}");
            }
        }
        let ticks = (1..3000).find(|_| {
            machine.advance_tick(false);
            off::tick(&mut machine, form) == Some(Cause::StillPowered)
        });
        assert_eq!(ticks, Some(501), "{answers:#x?}");
        off::announce(&mut machine, form);
        assert_eq!(machine.get(STATE + state::CAUSE) >> state::CAUSE_PARTS_SHIFT, answers[3]);
    }
}

#[test]
fn a_hold_that_always_reads_0_neither_stops_a_start_nor_counts_as_released() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    machine.put(POWER_HOLD, 0);
    machine.put(off::SCREEN_STATE, 3);
    for _ in 0..4000 {
        machine.advance_tick(false);
        assert_eq!(off::tick(&mut machine, form), None);
    }
    machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
    let ticks = (1..7000).find(|_| {
        machine.advance_tick(false);
        off::tick(&mut machine, form) == Some(Cause::StillPowered)
    });
    assert_eq!(ticks, Some(6001));
    assert_eq!(machine.devices[..OUTPUTS_LOW.len()], OUTPUTS_LOW);
    assert_eq!(machine.devices.len(), OUTPUTS_LOW.len() + LENS_STOP_STORES);
    assert!(machine.devices[OUTPUTS_LOW.len()..].iter().all(on_lens_port), "no other pad is released");
    off::announce(&mut machine, form);
    assert_eq!(machine.get(STATE + state::CAUSE), Cause::StillPowered as u32 | state::CAUSE_BEGUN | off::ALL_PARTS << state::CAUSE_PARTS_SHIFT);
}

#[test]
fn a_screen_that_leaves_the_switch_off_again_starts_no_frame() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    for state in [off::SCREEN_SWITCHING_OFF, 0xe, 0xc].into_iter().cycle().take(6) {
        machine.put(off::SCREEN_STATE, state);
        for _ in 0..1400 {
            machine.advance_tick(false);
            assert_eq!(off::tick(&mut machine, form), None, "{state:#x}");
        }
    }
}

#[test]
fn core_1s_fault_frame_keeps_the_lamp() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    machine.put(form.core0 + page::core0::OWNER, page::owner::CORE1);
    assert_eq!(off::tick(&mut machine, form), None);
    machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
    machine.put(POWER_HOLD, 0);
    for _ in 0..400 {
        machine.advance_tick(false);
        assert_eq!(off::tick(&mut machine, form), None);
    }
    let pads = pads(&machine.devices);
    for (at, pins) in [(0xfff8_9040, 0x0007), (0xfff8_90c0, 0x00b0), (0xfff8_91c0, 0x003b), (0xfff8_9080, 0xc000)] {
        assert_eq!((pads[&at] & pins, pads[&(at + 4)] & pins), (0, pins), "{at:#x}");
        assert_eq!(machine.devices.iter().filter(|&&(address, _)| address == at + 4).count(), 1, "driven once");
    }
}

#[test]
fn a_motors_limit_counts_from_the_arming() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    machine.put(off::COMMAND_A, 1);
    for _ in 0..500 {
        machine.advance_tick(false);
        assert_eq!(off::tick(&mut machine, form), None);
    }
    machine.put(arm(state::SHUTTER), state::ARMED_BIT | 9000);
    let ticks = (1..200).find(|_| {
        machine.advance_tick(false);
        off::tick(&mut machine, form) == Some(Cause::Drive)
    });
    assert_eq!(ticks, Some(state::SHOT_DRIVE_TICKS));
}

fn logged(machine: &Machine) -> Vec<(u32, u32)> {
    let log = state::ALIAS | state::LOG;
    let count = (machine.get(log + state::LOG_COUNT) & 0xffff).min(state::LOG_ENTRIES);
    (0..count).map(|entry| log + state::LOG_FIRST + state::LOG_ENTRY_BYTES * entry).map(|at| (machine.get(at), machine.get(at + 4))).collect()
}

#[test]
fn the_log_holds_each_change_of_the_motors_levels_with_its_tick() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    machine.put(DRIVE_B_LEVELS, 0x8000);
    assert_eq!(off::tick(&mut machine, form), None);
    assert!(logged(&machine).is_empty(), "at rest with nothing armed");
    machine.put(arm(state::MOTOR_RESET), state::ARMED_BIT | 1300);
    let mut wanted = Vec::new();
    for (b, a) in [(0x8000, 0), (0x8010, 0), (0x80b0, 0), (0x80b0, 2), (0x80b0, 6), (0x8000, 0)] {
        machine.put(DRIVE_B_LEVELS, b);
        machine.put(MOTOR_A_LEVELS, a);
        for held in 0..3 {
            machine.advance_tick(false);
            assert_eq!(off::tick(&mut machine, form), None);
            if held == 0 {
                wanted.push((machine.get(TICK_CELL), b << 16 | a));
            }
        }
    }
    assert_eq!(logged(&machine), wanted);
}

#[test]
fn a_command_whose_levels_do_not_show_is_logged() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    machine.put(arm(state::MOTOR_RESET), state::ARMED_BIT | 1300);
    let mut wanted = Vec::new();
    for (a, b) in [(0, 0), (1, 0), (2, 0), (2, 2), (0, 1)] {
        machine.put(off::COMMAND_A, a);
        machine.put(off::COMMAND_B, b);
        for _ in 0..2 {
            machine.advance_tick(false);
            assert_eq!(off::tick(&mut machine, form), None);
        }
        wanted.push((b << 30 | a << 28 | machine.get(TICK_CELL) - 1, 0));
    }
    assert_eq!(logged(&machine), wanted);
}

#[test]
fn an_unarmed_run_is_logged_with_its_end_and_a_full_log_keeps_the_first_changes() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    for change in 0..100 {
        machine.put(MOTOR_A_LEVELS, [2, 6][change % 2]);
        machine.put(off::COMMAND_A, [1, 2][change % 2]);
        machine.advance_tick(false);
        assert_eq!(off::tick(&mut machine, form), None);
    }
    let wanted: Vec<_> = (0..state::LOG_ENTRIES).map(|change| ([1, 2][change as usize % 2] << 28 | 1001 + change, [2, 6][change as usize % 2])).collect();
    assert_eq!(logged(&machine), wanted);
    assert_eq!(machine.get(state::ALIAS | state::LOG), 2 << 28 | 100);
    assert_eq!(machine.get(STATE), 0, "the words above the log");
}

#[test]
fn levels_that_never_look_equal_decide_nothing() {
    let form = &forms::k::FORM;
    for (levels, one) in [(MOTOR_A_LEVELS, 0x0004), (DRIVE_B_LEVELS, 0x0020)] {
        let mut machine = machine();
        machine.put(levels, one);
        machine.put(arm(state::MOTOR_RESET), state::ARMED_BIT | 1300);
        machine.put(arm(state::SHUTTER), state::ARMED_BIT | 9000);
        for _ in 0..2000 {
            machine.advance_tick(false);
            machine.put(SHOT_STATE, if machine.get(TICK_CELL) < 1200 { 3 } else { 9 });
            assert_eq!(off::tick(&mut machine, form), None, "{levels:#x}");
            assert_eq!(machine.get(arm(state::MOTOR_RESET)) != 0, machine.get(TICK_CELL) < 1300);
            assert_eq!(machine.get(arm(state::SHUTTER)) != 0, machine.get(TICK_CELL) < 1200);
        }
        assert_eq!(machine.get(STATE + state::UNEQUAL_TICKS), 2000);
        assert_eq!(machine.get(STATE + state::SWITCH_OFF) & state::RESET_LATE_BIT, 0);
    }
}

#[test]
fn a_reset_that_never_ends_is_disarmed_by_time_and_the_frame_says_so() {
    let form = &forms::k::FORM;
    for (motor, runs) in [(off::COMMAND_A, 1), (off::COMMAND_B, 2)] {
        let mut machine = machine();
        machine.put(motor, runs);
        machine.put(arm(state::MOTOR_RESET), state::ARMED_BIT | 1300);
        for _ in 0..2000 {
            machine.advance_tick(false);
            assert_eq!(off::tick(&mut machine, form), None, "{motor:#x}");
            assert_eq!(machine.get(arm(state::MOTOR_RESET)) != 0, machine.get(TICK_CELL) < 1600);
        }
        assert_eq!(machine.get(STATE + state::UNEQUAL_TICKS), 2000 << 16);
        machine.put(off::SCREEN_STATE, off::SCREEN_SWITCHING_OFF);
        machine.put(POWER_HOLD, 0);
        let ticks = (1..400).find(|_| {
            machine.advance_tick(false);
            off::tick(&mut machine, form) == Some(Cause::StillPowered)
        });
        assert_eq!(ticks, Some(201));
        off::announce(&mut machine, form);
        assert_ne!(machine.get(STATE + state::CAUSE) & state::CAUSE_RESET_LATE, 0);
    }
}

#[test]
fn a_motor_run_with_nothing_armed_is_only_measured() {
    let form = &forms::k::FORM;
    let mut machine = machine();
    for run in [30u32, 200, 70] {
        machine.put(MOTOR_A_LEVELS, 0x0002);
        machine.put(off::COMMAND_A, 1);
        for _ in 0..run {
            machine.advance_tick(false);
            assert_eq!(off::tick(&mut machine, form), None);
        }
        machine.put(MOTOR_A_LEVELS, 0x0006);
        machine.put(off::COMMAND_A, 2);
        machine.advance_tick(false);
        assert_eq!(off::tick(&mut machine, form), None);
    }
    assert_eq!(machine.get(STATE + state::UNEQUAL_TICKS), 200 << 16 | 300);
}
