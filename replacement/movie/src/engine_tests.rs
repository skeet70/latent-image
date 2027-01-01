use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use crate::clip::{BusAddress, Coded, Part};
use crate::engine::{register, Bank, Banks, Coder, CodingStep, FinishStep, Port, Register, Source, StreamFault};
use crate::format::{Format, Rate, Size};

const BANKS: Banks = Banks { first: Part { at: BusAddress(0x1000), bytes: 0x100 }, second: Part { at: BusAddress(0x3000), bytes: 0x100 } };
const RESET: u32 = 0x800;

#[derive(Default)]
struct Chip {
    registers: RefCell<BTreeMap<u32, u32>>,
    memory: RefCell<BTreeMap<u32, u8>>,
    cleaned: Cell<bool>,
    commands: RefCell<Vec<u32>>,
}

impl Chip {
    fn set(&self, register: Register, value: u32) {
        self.registers.borrow_mut().insert(register.0, value);
    }

    fn get(&self, register: Register) -> u32 {
        self.registers.borrow().get(&register.0).copied().unwrap_or(0)
    }
}

impl Port for &Chip {
    fn read(&mut self, register: Register) -> u32 {
        self.get(register)
    }

    fn write(&mut self, register: Register, value: u32) {
        const PICTURE: u32 = 0b11 << 14;
        if register == register::COMMAND && value & PICTURE != 0 {
            assert!(self.cleaned.take(), "the engine gets what memory held before");
        }
        if register == register::COMMAND {
            self.commands.borrow_mut().push(value);
        }
        self.set(register, value);
    }

    fn clean_cache(&mut self) {
        self.cleaned.set(true);
    }

    fn fetch(&mut self, from: BusAddress, to: &mut [u8]) {
        for (index, byte) in to.iter_mut().enumerate() {
            *byte = self.memory.borrow()[&(from.0 + index as u32)];
        }
    }
}

/// Codes one picture that starts at `offset` of the first bank.
fn code<'a>(chip: &'a Chip, offset: u32, stream: &[u8]) -> (Coder<&'a Chip>, Result<Coded, StreamFault>, Option<Bank>) {
    let coder = Coder::start(chip, Format::new(Size::Vga, Rate::Thirty).unwrap(), 2979, BANKS);
    chip.set(register::OFFSET, offset);
    let mut coding = coder.code(Source([BusAddress(0); 3]));
    for (index, &byte) in stream.iter().enumerate() {
        let at = offset + index as u32;
        chip.memory.borrow_mut().insert(if at < 0x100 { 0x1000 + at } else { 0x3000 + at - 0x100 }, byte);
    }
    chip.set(register::BITS_LOW, 8 * stream.len() as u32);
    if offset + stream.len() as u32 >= 0x100 {
        chip.set(register::NOTICES, 1 << 9);
        coding = match coding.interrupt() {
            CodingStep::Busy(busy) => busy,
            CodingStep::Done { .. } => panic!("a bank is not a picture"),
        };
    }
    chip.set(register::NOTICES, 1 << 12);
    match coding.interrupt() {
        CodingStep::Done { coder, picture, done } => (coder, picture, done),
        CodingStep::Busy(_) => panic!("the picture is ready"),
    }
}

fn stream(units: &[(u8, usize)]) -> Vec<u8> {
    units.iter().flat_map(|&(kind, bytes)| [0, 0, 0, 1, kind].into_iter().chain(vec![9; bytes - 1])).collect()
}

const FIRST: [(u8, usize); 3] = [(0x67, 28), (0x68, 4), (0x65, 50)];
const SETS_BYTES: u32 = 40;

#[test]
fn a_picture_starts_behind_the_parameter_sets_even_in_the_other_bank() {
    for (offset, first, second) in [(0, (0x1028, 54), None), (0xc8, (0x10f0, 16), Some((0x3000, 38))), (0xd8, (0x3000, 54), None), (0xe0, (0x3008, 54), None)] {
        let chip = Chip::default();
        let (_, picture, done) = code(&chip, offset, &stream(&FIRST));
        let part = |(at, bytes)| Part { at: BusAddress(at), bytes };
        assert_eq!(picture, Ok(Coded { first: part(first), second: second.map(part) }), "offset {offset:#x}");
        assert_eq!(done, (offset + SETS_BYTES + 54 >= 0x100).then_some(Bank::First));
    }
}

/// Stock counts repeated sets into the picture's length.
#[test]
fn repeated_parameter_sets_are_left_out_too() {
    let chip = Chip::default();
    let (coder, ..) = code(&chip, 0, &stream(&FIRST));
    let known = *coder.parameter_sets().unwrap();
    chip.set(register::OFFSET, 0);
    let coding = coder.code(Source([BusAddress(0); 3]));
    chip.set(register::NOTICES, 1 << 12);
    let CodingStep::Done { coder, picture, .. } = coding.interrupt() else { panic!("the picture is ready") };
    assert_eq!(picture, Ok(Coded { first: Part { at: BusAddress(0x1000 + SETS_BYTES), bytes: 54 }, second: None }));
    assert_eq!(coder.parameter_sets(), Some(&known));
}

#[test]
fn streams_that_cannot_be_stored_are_refused() {
    let chip = Chip::default();
    assert_eq!(code(&chip, 0, &stream(&FIRST[2..])).1, Err(StreamFault::NoParameterSets));
    for units in [&[(0x67, 27), (0x68, 4), (0x65, 50)][..], &[(0x67, 28), (0x68, 5), (0x65, 50)], &[(0x67, 28), (0x68, 4)], &[(0x67, 28), (0x68, 4), (0x66, 50)]] {
        assert_eq!(code(&chip, 0, &stream(units)).1, Err(StreamFault::Malformed), "{units:x?}");
    }
    assert_eq!(code(&chip, 0, &[1, 2, 3]).1, Err(StreamFault::Malformed));
}

#[test]
fn a_silent_engine_is_reset() {
    let chip = Chip::default();
    let (coder, ..) = code(&chip, 0, &stream(&FIRST));
    let FinishStep::Busy(finishing) = coder.finish().interrupt() else { panic!("no notice came") };
    finishing.abandon();
    assert_eq!(chip.get(register::COMMAND), RESET);
}

#[test]
fn the_end_starts_the_last_picture_again() {
    const PICTURES: [Register; 3] = [Register(0xfff6_0400), Register(0xfff6_0404), Register(0xfff6_0408)];
    let source = Source([BusAddress(0x10), BusAddress(0x20), BusAddress(0x30)]);
    let chip = Chip::default();
    let (coder, ..) = code(&chip, 0, &stream(&FIRST));
    chip.set(register::OFFSET, 0);
    let CodingStep::Done { coder, .. } = coder.code(source).interrupt() else { panic!("the picture is ready") };
    for register in PICTURES {
        chip.set(register, 0);
    }
    chip.commands.borrow_mut().clear();
    chip.set(register::NOTICES, 0);
    coder.finish();
    assert_eq!(*chip.commands.borrow(), [1 << 13, 1 << 15]);
    assert_eq!(PICTURES.map(|register| chip.get(register)), [0x10, 0x20, 0x30]);
}

#[test]
fn an_engine_that_has_finished_is_not_started_again() {
    let chip = Chip::default();
    let (coder, ..) = code(&chip, 0, &stream(&FIRST));
    chip.commands.borrow_mut().clear();
    chip.set(register::NOTICES, 1 << 15);
    coder.finish();
    assert_eq!(*chip.commands.borrow(), [1 << 13]);
}

#[test]
fn an_end_without_a_picture_starts_none() {
    let chip = Chip::default();
    let coder = Coder::start(&chip, Format::new(Size::Vga, Rate::Thirty).unwrap(), 2979, BANKS);
    chip.commands.borrow_mut().clear();
    coder.finish();
    assert_eq!(*chip.commands.borrow(), [1 << 13]);
}

#[test]
fn a_bank_is_given_back_even_when_its_notice_is_late() {
    let chip = Chip::default();
    let coder = Coder::start(&chip, Format::new(Size::Vga, Rate::Thirty).unwrap(), 2979, BANKS);
    chip.set(register::OFFSET, 0xc8);
    let coding = coder.code(Source([BusAddress(0); 3]));
    let bytes = stream(&FIRST);
    for (index, &byte) in bytes.iter().enumerate() {
        let at = 0xc8 + index as u32;
        chip.memory.borrow_mut().insert(if at < 0x100 { 0x1000 + at } else { 0x3000 + at - 0x100 }, byte);
    }
    chip.set(register::BITS_LOW, 8 * bytes.len() as u32);
    chip.set(register::BANKS, 1 << 5);
    chip.set(register::NOTICES, 1 << 12);
    let CodingStep::Done { done, .. } = coding.interrupt() else { panic!("the picture is ready") };
    assert_eq!(done, Some(Bank::First));
}

#[test]
fn a_late_notice_for_the_bank_before_gives_back_none() {
    let chip = Chip::default();
    let (coder, ..) = code(&chip, 0, &stream(&FIRST));
    chip.set(register::OFFSET, 0);
    chip.set(register::BANKS, 1 << 5);
    for (index, byte) in stream(&FIRST[2..]).into_iter().enumerate() {
        chip.memory.borrow_mut().insert(0x3000 + index as u32, byte);
    }
    let coding = coder.code(Source([BusAddress(0); 3]));
    chip.set(register::BITS_LOW, 8 * 54);
    chip.set(register::BANKS, 1 << 5);
    chip.set(register::NOTICES, 1 << 9);
    let CodingStep::Busy(coding) = coding.interrupt() else { panic!("a bank is not a picture") };
    chip.set(register::NOTICES, 1 << 12);
    let CodingStep::Done { done, .. } = coding.interrupt() else { panic!("the picture is ready") };
    assert_eq!(done, None);
}
