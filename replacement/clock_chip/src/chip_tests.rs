use crate::calendar::Counter;
use crate::chip::{Chip, ClockFault, Field, Link, Part, PowerWrite, Silent, Status};

struct Bench {
    registers: [u8; 128],
    open: bool,
    /// Transfers left before the chip falls silent.
    answers: Option<usize>,
    /// The clock ticks before each of these transfers.
    ticks_before: Vec<usize>,
    transfers: usize,
}

impl Bench {
    fn with(counter: u32) -> Self {
        let mut bench = Self { registers: [0; 128], open: false, answers: None, ticks_before: Vec::new(), transfers: 0 };
        bench.set_counter(counter);
        bench.registers[0x45] = 1;
        bench.registers[0x60] = 0x16;
        bench
    }

    fn set_counter(&mut self, counter: u32) {
        self.registers[0x41..0x45].copy_from_slice(&counter.to_le_bytes());
    }

    fn counter(&self) -> u32 {
        u32::from_le_bytes(self.registers[0x41..0x45].try_into().unwrap())
    }
}

impl Link for Bench {
    fn open(&mut self, _: Part) -> Result<(), Silent> {
        assert!(!self.open, "opened twice");
        self.open = true;
        Ok(())
    }

    fn transfer(&mut self, command: u16) -> Result<u8, Silent> {
        assert!(self.open, "a transfer on a closed link");
        if self.answers == Some(0) {
            return Err(Silent);
        }
        self.answers = self.answers.map(|left| left - 1);
        if self.ticks_before.contains(&self.transfers) {
            self.set_counter(self.counter() + 1);
        }
        self.transfers += 1;
        let register = &mut self.registers[usize::from(command >> 8 & 0x7f)];
        if command & 0x8000 != 0 {
            *register = command as u8;
        }
        Ok(*register)
    }

    fn close(&mut self) {
        self.open = false;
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
    let mut chip = Chip(Bench { answers: Some(0), ..Bench::with(7) });
    assert_eq!(chip.status(), Err(Silent));
    assert!(!chip.0.open);
    chip.0.answers = None;
    assert_eq!(chip.status(), Ok(Status(0x16)));
}

#[test]
fn a_start_whose_status_cannot_be_read_is_not_acknowledged() {
    let mut chip = Chip(Bench { answers: Some(0), ..Bench::with(7) });
    assert_eq!(chip.acknowledge_start(), Err(Silent));
    assert_eq!(chip.0.registers[0x60], 0x16);
}

#[test]
fn no_power_write_reaches_the_clock_or_the_settings_header() {
    let kept = |bench: &Bench| [&bench.registers[..0x49], &bench.registers[0x50..0x60], &bench.registers[0x69..]].concat();
    for field in 0..=u8::MAX {
        for value in 0..=u8::MAX {
            for keep in 0..3 {
                let mut chip = Chip(Bench::with(7));
                let before = kept(&chip.0);
                if let Some(write) = PowerWrite::new(field.into(), value.into(), keep) {
                    chip.power_write(write).unwrap();
                }
                assert_eq!(kept(&chip.0), before, "field {field} value {value:#x} keep {keep}");
            }
        }
    }
}

#[test]
fn a_field_is_its_part_of_the_register() {
    let mut chip = Chip(Bench::with(7));
    let mut read = |number| chip.field(Field::new(number).unwrap());
    assert_eq!((read(5), read(6), read(7), read(8)), (Ok(0x16), Ok(1), Ok(1), Ok(2)));
    assert_eq!((Field::new(4), Field::new(35)), (None, None));
}

#[test]
fn acknowledging_a_start_keeps_the_other_bits() {
    let mut chip = Chip(Bench::with(7));
    chip.acknowledge_start().unwrap();
    assert_eq!(chip.status(), Ok(Status(0x12)));
    chip.announce_power_off().unwrap();
    assert_eq!(chip.status(), Ok(Status(0xf0)));
}
