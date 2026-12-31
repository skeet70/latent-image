use std::cell::RefCell;
use std::collections::BTreeMap;
use std::time::Duration;

use crate::clip::{BusAddress, Part};
use crate::engine::Register;
use crate::format::Rate;
use crate::sound::{register, set_clock, Heard, Port, Recording, Silent, Speed};

const SPILL: Part = Part { at: BusAddress(0x100), bytes: 2048 };
const RECEIVE: u32 = 1 << 16;
/// In one second.
const MOST_PIECES: u32 = 21;
const NEXT_READY: u32 = 1 << 28;
const RESET: u32 = 1 << 3;

fn buffer(index: u32, rate: Rate) -> Part {
    Part { at: BusAddress(0x10_0000 * (index + 1)), bytes: rate.sound_bytes() }
}

/// The unit and its channel. Every sound frame has its own number.
#[derive(Default)]
struct Unit {
    registers: BTreeMap<u32, u32>,
    running: Option<(u32, u32)>,
    frames: u32,
    memory: BTreeMap<u32, u32>,
    dead: bool,
    cleaned: bool,
    now: Duration,
}

impl Unit {
    fn get(&self, register: Register) -> u32 {
        self.registers.get(&register.0).copied().unwrap_or(0)
    }
}

#[derive(Clone, Copy)]
struct Wires<'a>(&'a RefCell<Unit>);

impl Wires<'_> {
    /// To the end of the part that is running.
    fn hear(&self) {
        let mut unit = self.0.borrow_mut();
        assert_ne!(unit.get(register::FORMAT) & RECEIVE, 0, "the unit is off");
        let (at, bytes) = unit.running.take().expect("the channel ran dry");
        for offset in (0..bytes).step_by(4) {
            let frame = unit.frames;
            unit.memory.insert(at + offset, frame);
            unit.frames += 1;
        }
        let mode = unit.get(register::MODE);
        if mode & NEXT_READY != 0 {
            unit.running = Some((unit.get(register::NEXT_TO), unit.get(register::NEXT_BYTES)));
            unit.registers.insert(register::MODE.0, mode & !NEXT_READY);
        }
    }

    fn first_frames(&self, buffer: Part) -> Option<u32> {
        let unit = self.0.borrow();
        let first = *unit.memory.get(&buffer.at.0)?;
        (0..buffer.bytes / 4).all(|index| unit.memory.get(&(buffer.at.0 + 4 * index)) == Some(&(first + index))).then_some(first)
    }
}

impl Port for Wires<'_> {
    fn read(&mut self, register: Register) -> u32 {
        let unit = self.0.borrow();
        match register {
            register::STATUS if unit.dead => 0,
            register::STATUS => u32::from(unit.running.is_some()) * 0b101,
            register::GENERATOR if !unit.dead => unit.get(register) | 1 << 24,
            _ => unit.get(register),
        }
    }

    fn write(&mut self, register: Register, value: u32) {
        let mut unit = self.0.borrow_mut();
        unit.registers.insert(register.0, value);
        if register == register::CONTROL {
            assert!(value != 1 || core::mem::take(&mut unit.cleaned), "old lines of the cache cover the sound");
            unit.running = (value == 1 && !unit.dead).then(|| (unit.get(register::TO), unit.get(register::BYTES)));
        }
    }

    fn change(&mut self, register: Register, clear: u32, set: u32) {
        let value = self.read(register);
        self.write(register, value & !clear | set);
    }

    fn clean_cache(&mut self) {
        self.0.borrow_mut().cleaned = true;
    }

    fn now(&mut self) -> Duration {
        let mut unit = self.0.borrow_mut();
        unit.now += Duration::from_micros(10);
        unit.now
    }
}

fn start(unit: Wires, buffer: Part) -> Recording<Wires> {
    Recording::start(unit, SPILL, buffer).unwrap_or_else(|_| panic!("the channel answers"))
}

fn next<'a>(unit: Wires, recording: Recording<Wires<'a>>) -> Heard<Wires<'a>> {
    unit.hear();
    recording.interrupt().unwrap_or_else(|_| panic!("the channel answers"))
}

/// To the end of the oldest buffer.
fn fill<'a>(unit: Wires, mut recording: Recording<Wires<'a>>) -> Recording<Wires<'a>> {
    for _ in 0..MOST_PIECES {
        recording = match next(unit, recording) {
            Heard::More(recording) => recording,
            Heard::Buffer(recording) => return recording,
            Heard::End(_) => panic!("nobody stopped it"),
        }
    }
    panic!("the buffer never fills");
}

fn end(unit: Wires, mut recording: Recording<Wires>) {
    recording.stop();
    for _ in 0..MOST_PIECES {
        recording = match next(unit, recording) {
            Heard::More(running) => running,
            Heard::Buffer(_) => panic!("a buffer nobody named"),
            Heard::End(_) => return,
        };
    }
    panic!("the unit never stops");
}

#[test]
fn seconds_follow_each_other_without_a_gap() {
    for rate in [Rate::Sixty, Rate::Thirty, Rate::TwentyFour] {
        let unit = RefCell::default();
        let unit = Wires(&unit);
        let buffers = [0, 1, 2, 3].map(|index| buffer(index, rate));
        let mut recording = start(unit, buffers[0]);
        recording.follow(buffers[1]).unwrap();
        for (index, &filled) in buffers.iter().enumerate() {
            recording = fill(unit, recording);
            assert_eq!(unit.first_frames(filled), Some(index as u32 * rate.sound_frames()), "{rate:?} second {index}");
            if let Some(&buffer) = buffers.get(index + 2) {
                recording.follow(buffer).unwrap();
            }
        }
        end(unit, recording);
        let inside = |at: u32| [SPILL].iter().chain(&buffers).any(|part| (part.at.0..part.at.0 + part.bytes).contains(&at));
        assert!(unit.0.borrow().memory.keys().all(|&at| inside(at)));
        assert_eq!(unit.0.borrow().get(register::FORMAT) & RECEIVE, 0);
    }
}

#[test]
fn a_buffer_that_would_leave_a_gap_is_refused() {
    let unit = RefCell::default();
    let unit = Wires(&unit);
    let [first, second] = [0, 1].map(|index| buffer(index, Rate::Thirty));
    let mut recording = start(unit, first);
    let pieces = first.bytes / 9600;
    for _ in 1..pieces {
        recording = match next(unit, recording) {
            Heard::More(running) => running,
            _ => panic!("the buffer is not full"),
        };
    }
    assert!(recording.follow(second).is_err());
    let recording = fill(unit, recording);
    assert_eq!(unit.first_frames(first), Some(0));
    end(unit, recording);
    assert_eq!(unit.first_frames(second), None);
}

#[test]
fn breaking_off_leaves_nothing_running() {
    let unit = RefCell::default();
    let unit = Wires(&unit);
    start(unit, buffer(0, Rate::Thirty)).break_off();
    assert_eq!(unit.0.borrow().running, None);
    assert_eq!(unit.0.borrow().get(register::FORMAT) & RECEIVE, 0);
}

#[test]
fn a_dead_unit_is_a_fault_and_stays_off() {
    let unit = RefCell::new(Unit { dead: true, ..Unit::default() });
    let mut unit = Wires(&unit);
    assert_eq!(set_clock(&mut unit, Speed::Recording), Err(Silent));
    assert!(matches!(Recording::start(unit, SPILL, buffer(0, Rate::Thirty)), Err((_, Silent))));
    assert_eq!(unit.0.borrow().get(register::FORMAT) & RECEIVE, 0);
    assert_ne!(unit.0.borrow().get(register::CONTROL) & RESET, 0, "a late answer would still start the channel");
}
