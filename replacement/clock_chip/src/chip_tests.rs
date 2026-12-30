use std::collections::BTreeMap;
use std::time::Duration;

use crate::calendar::Counter;
use crate::chip::{register, Chip, ClockFault, Port, Register, Silent, Status};

#[derive(Default)]
struct Bench {
    unit: BTreeMap<u32, u32>,
    chip: BTreeMap<u8, u8>,
    now: Duration,
    selected: bool,
    received: u8,
    answers: Option<usize>,
    busy: bool,
    /// The clock ticks before each of these transfers.
    ticks_before: Vec<usize>,
    transfers: usize,
}

impl Bench {
    fn with(counter: u32) -> Self {
        let mut bench = Self::default();
        bench.set_counter(counter);
        bench.chip.insert(0x45, 1);
        bench.chip.insert(0x60, 0x16);
        bench
    }

    fn set_counter(&mut self, counter: u32) {
        self.chip.extend((0x41..).zip(counter.to_le_bytes()));
    }

    fn counter(&self) -> u32 {
        u32::from_le_bytes([0x41, 0x42, 0x43, 0x44].map(|address| self.chip[&address]))
    }
}

impl Port for Bench {
    fn read(&mut self, register: Register) -> u32 {
        let kept = self.unit.get(&register.0).copied().unwrap_or(0);
        match register {
            register::RECEIVE => self.received.into(),
            register::STATUS if self.answers == Some(0) => kept & !(1 << 9),
            register::CONTROL => kept | u32::from(self.busy),
            _ => kept,
        }
    }

    fn write(&mut self, register: Register, value: u32) {
        let kept = if register == register::CONTROL { value & !1 } else { value };
        self.unit.insert(register.0, kept);
        match register {
            register::SELECT => self.selected = value & 8 == 0,
            register::TRANSMIT => {
                assert!(self.selected, "a command without the chip selected");
                if self.answers == Some(0) {
                    return;
                }
                self.answers = self.answers.map(|left| left - 1);
                if self.ticks_before.contains(&self.transfers) {
                    self.set_counter(self.counter() + 1);
                }
                self.transfers += 1;
                let address = (value >> 8) as u8 & 0x7f;
                if value & 0x8000 != 0 {
                    self.chip.insert(address, value as u8);
                } else {
                    self.received = self.chip.get(&address).copied().unwrap_or(0);
                }
            }
            _ => (),
        }
    }

    fn hold(&mut self, time: Duration) {
        self.now += time;
    }

    fn now(&mut self) -> Duration {
        self.now += Duration::from_micros(1);
        self.now
    }
}

fn counter(seconds: u32) -> Counter {
    Counter::new(seconds).unwrap()
}

#[test]
fn the_clock_reads_back_what_was_set() {
    let mut chip = Chip(Bench::with(5));
    chip.set_clock(counter(0x3344_5566)).unwrap();
    assert_eq!(chip.clock(), Ok(counter(0x3344_5566)));
}

#[test]
fn a_carry_between_two_bytes_is_not_taken_for_the_time() {
    for transfer in 0..14 {
        let mut chip = Chip(Bench { ticks_before: vec![transfer], ..Bench::with(0xffff) });
        let read = chip.clock();
        assert!([Ok(counter(0xffff)), Ok(counter(0x1_0000))].contains(&read), "tick before transfer {transfer}: {read:x?}");
    }
}

#[test]
fn a_clock_that_never_settles_is_a_fault() {
    let mut chip = Chip(Bench { ticks_before: (0..40).collect(), ..Bench::with(7) });
    assert_eq!(chip.clock(), Err(ClockFault::Unsteady));
}

#[test]
fn a_setting_cut_short_shows_as_a_stopped_clock() {
    for transfers in 1..6 {
        let mut chip = Chip(Bench { answers: Some(transfers), ..Bench::with(7) });
        assert_eq!(chip.set_clock(counter(9)), Err(Silent));
        chip.0.answers = None;
        assert_eq!(chip.clock(), Err(ClockFault::Stopped), "after {transfers} transfers");
    }
}

#[test]
fn a_counter_after_2050_is_out_of_range() {
    assert_eq!(Chip(Bench::with(u32::MAX)).clock(), Err(ClockFault::OutOfRange));
}

#[test]
fn a_silent_chip_is_released_and_works_again_later() {
    for busy in [false, true] {
        let mut chip = Chip(Bench { answers: Some(0), busy, ..Bench::with(7) });
        let start = chip.0.now;
        assert_eq!(chip.status(), Err(Silent));
        assert!(chip.0.now - start < Duration::from_millis(20));
        assert!(!chip.0.selected);
        (chip.0.answers, chip.0.busy) = (None, false);
        assert_eq!(chip.status(), Ok(Status(0x16)));
    }
}

#[test]
fn acknowledging_a_start_keeps_the_other_bits() {
    let mut chip = Chip(Bench::with(7));
    chip.acknowledge_start().unwrap();
    assert_eq!(chip.status(), Ok(Status(0x12)));
    chip.announce_power_off().unwrap();
    assert_eq!(chip.status(), Ok(Status(0xf0)));
}
