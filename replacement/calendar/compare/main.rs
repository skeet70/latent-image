//! `calendar-image-compare MEMORY ELF SEED [CHECK=COUNT ...]`: the image's clock and stock's, from the task's creation.

use std::process::ExitCode;

use stock_compare::task::Task;
use stock_compare::{Fault, PlacedCheck, Random, Requests, Stock};
use xm1_calendar::Fields;
use xm1_clock_chip::calendar::DateTime;

type Case = stock_compare::Case<Fault>;

const CHECKS: [PlacedCheck<Fault>; 1] = [("sessions", sessions_check, 1500)];

const CREATE: u32 = 0x0069_d2e8;
const SHUT_DOWN: u32 = 0x0069_d2f8;
const PAUSE: u32 = 0x0069_d308;
const RESUME: u32 = 0x0069_d318;
const SHOWN: u32 = 0x0069_d328;
const HOME: u32 = 0x0069_d338;
const LOCAL: u32 = 0x0069_d348;
const SET: u32 = 0x0069_d358;
const TEXT: u32 = 0x0069_d384;
const SHOWN_TEXT: u32 = 0x0069_d534;

const SECONDS_TEXT: u32 = 0x0069_d56c;
const TEXT_SECONDS: u32 = 0x0069_d894;
const SHOWN_SECONDS: u32 = 0x006b_2014;

const STATE: u32 = 0x409c_3498;
const STATE_WORDS: usize = 13;

/// No device of the camera: calls are stored here.
const LOG: u32 = 0xfff7_0000;
const CHIP: u32 = 0x7001_3000;
const INPUT: u32 = CHIP + 0x10;
const RESULT: u32 = CHIP + 0x20;
const STOPPED: u32 = CHIP + 0x40;
const DONE: u32 = CHIP + 0x60;
const SETTINGS: u32 = 0x409c_281c;

fn prepare(stock: &mut Stock) {
    const BACK: u32 = 0xe12f_ff1e;
    stock.add_devices(LOG);
    Task::prepare(stock);
    // The critical pair, the text log, and the queue's and the task's deletion.
    for call in [0x0072_35d8, 0x0072_36b0, 0x0072_6658, 0x0072_4f08, 0x0072_612c] {
        stock.answer(call, 0);
    }
    stock.answer(0x0072_3cb8, 3);
    // ldr r1, [pc, #8]; rsb r0, r0, #46; ldrb r0, [r1, r0]
    stock.write_words(0x006a_5ce8, &[0xe59f_1008, 0xe260_002e, 0xe7d1_0000, BACK, CHIP]);
    // ldr r1, [pc, #20]; ldr r2, [r0]; ldrh r3, [r0, #4]; str r2, [r1]; str r3, [r1, #4]; mov r0, #0
    stock.write_words(0x006a_5ed0, &[0xe59f_1014, 0xe590_2000, 0xe1d0_30b4, 0xe581_2000, 0xe581_3004, 0xe3a0_0000, BACK, LOG]);
    stock.log_calls(STOPPED, LOG + 8);
    stock.log_calls(DONE, LOG + 12);
}

#[derive(Clone, Copy, Debug)]
enum Event {
    Second(Fields),
    Set(Fields, u16, bool),
    Pause(bool),
    Resume,
    ShutDown,
    Text(Fields, u32),
    ShownText(u32),
    SecondsText(u32, u32),
    /// A text that `SecondsText` gives for these seconds.
    TextSeconds(u32, u32),
    ShownSeconds(u32),
    Settings([u8; 4]),
}

fn date(random: &mut Random) -> Fields {
    let at_an_end = random.one_in(2);
    let mut part = |low: u32, high: u32| if at_an_end { random.pick(&[low, high]) } else { random.within(low, high + 1) } as u8;
    let (mut year, mut month, hour, minute, second) = (part(0, 50), part(1, 12), part(0, 23), part(0, 59), part(0, 59));
    // The ends of the other months, and February's in every kind of year.
    if at_an_end && random.one_in(2) {
        (year, month) = (random.within(0, 51) as u8, if random.one_in(3) { 2 } else { random.within(1, 13) as u8 });
    }
    if at_an_end && random.one_in(2) {
        return DateTime::new(year, month, 1, hour, minute, second).expect("each part is in its range").fields();
    }
    (28..=31).rev().find_map(|day| DateTime::new(year, month, day, hour, minute, second)).filter(|_| at_an_end)
        .or_else(|| DateTime::new(year, month, random.within(1, 29) as u8, hour, minute, second)).expect("each part is in its range").fields()
}

/// Since 1990, near a new year in one of two.
fn seconds(random: &mut Random) -> u32 {
    if random.one_in(2) { random.below(u32::MAX) } else { (random.below(100) * 31_556_952).wrapping_add(random.below(200_000)) }
}

fn run(machine: &Stock, first: Fields, events: &[Event]) -> Result<Requests, Fault> {
    machine.write_words(STATE, &[0; STATE_WORDS]);
    machine.write(CHIP, &first);
    let mut task = Task::new(machine, CREATE, &[0])?;
    let mut seen = Vec::new();
    for &event in events {
        let answer = match event {
            Event::Second(date) => {
                machine.write(CHIP, &date);
                match task.timer() {
                    Some((ended, _)) => machine.call_beside(ended, &[]).map(|_| 0)?,
                    None => 0,
                }
            }
            Event::Set(date, selection, done) => {
                machine.write(INPUT, &date);
                machine.call_beside(SET, &[INPUT, selection.into(), if done { DONE } else { 0 }])?
            }
            Event::Pause(answers) => machine.call_beside(PAUSE, &[if answers { STOPPED } else { 0 }])?,
            Event::Resume => machine.call_beside(RESUME, &[])?,
            Event::ShutDown => machine.call_beside(SHUT_DOWN, &[STOPPED])?,
            Event::Text(date, order) => {
                machine.write(INPUT, &date);
                machine.call_beside(TEXT, &[RESULT, INPUT, order])?;
                0
            }
            Event::ShownText(order) => machine.call_beside(SHOWN_TEXT, &[RESULT, order])?,
            Event::SecondsText(seconds, order) => {
                machine.call_beside(SECONDS_TEXT, &[RESULT, seconds, order])?;
                0
            }
            Event::TextSeconds(seconds, order) => {
                machine.call_beside(SECONDS_TEXT, &[INPUT, seconds, order])?;
                machine.call_beside(TEXT_SECONDS, &[INPUT, RESULT, order])?;
                0
            }
            Event::ShownSeconds(epoch) => machine.call_beside(SHOWN_SECONDS, &[epoch, RESULT])?,
            Event::Settings([local, behind, hours, minutes]) => {
                for (offset, byte) in [(0x5c, local), (0x5b, behind), (0x28, hours), (0x20, minutes)] {
                    machine.write(SETTINGS + offset, &[byte]);
                }
                0
            }
        };
        seen.push(vec![answer]);
        if matches!(event, Event::Text(..) | Event::ShownText(_) | Event::SecondsText(..)) {
            seen.push(machine.bytes(RESULT, 18).into_iter().map(u32::from).collect());
        }
        if matches!(event, Event::TextSeconds(..) | Event::ShownSeconds(0..=2)) {
            seen.push(machine.bytes(RESULT, 4).into_iter().map(u32::from).collect());
        }
        let mut others = task.take_posts(machine.take_writes());
        while let Some(message) = task.next_message() {
            task.deliver(message)?;
            others.extend(task.take_posts(machine.take_writes()));
        }
        // `STOPPED` has no argument.
        seen.extend(others.into_iter().map(|write| vec![write.address, if write.address == LOG + 8 { 0 } else { write.value }]));
        for read in [SHOWN, HOME, LOCAL] {
            machine.call_beside(read, &[RESULT])?;
            seen.push(machine.bytes(RESULT, 6).into_iter().map(u32::from).collect());
        }
        seen.push(vec![task.timer().map_or(0, |(_, time)| time)]);
        if matches!(event, Event::ShutDown) {
            // Without its deletion stock's task goes on.
            break;
        }
    }
    Ok(seen)
}

fn sessions_check(random: &mut Random, stock: &Stock, owned: &Stock) -> Case {
    let first = date(random);
    let mut events: Vec<Event> = vec![Event::Settings(std::array::from_fn(|_| random.below(256) as u8))];
    events.extend((0..random.within(2, 20)).map(|_| match random.below(15) {
        0 => Event::Settings(std::array::from_fn(|_| random.below(256) as u8)),
        1 | 2 => Event::Set(date(random), random.below(0x1_0000) as u16, random.one_in(2)),
        3 => Event::Pause(random.one_in(2)),
        4 | 5 => Event::Resume,
        6 => Event::Text(date(random), random.below(4)),
        7 => Event::ShownText(random.below(4)),
        12 => Event::SecondsText(seconds(random), random.below(4)),
        13 => Event::TextSeconds(seconds(random), random.below(4)),
        14 => Event::ShownSeconds(random.below(4)),
        8 if random.one_in(4) => Event::ShutDown,
        _ => Event::Second(date(random)),
    }));
    Case { input: format!("{first:?} {events:?}"), owned: run(owned, first, &events), stock: run(stock, first, &events) }
}

fn main() -> ExitCode {
    stock_compare::run_placed(&CHECKS, prepare)
}
