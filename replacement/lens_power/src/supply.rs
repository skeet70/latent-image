/// Registers of the pin controller. A port's level and direction take a mask of pins in the upper half. The names
/// `Function`, `Pull` and `Drive` are guesses from use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Register {
    Port0Function = 0xfff8_900c,
    Port0Input = 0xfff8_9014,
    Port2Level = 0xfff8_9080,
    Port2Direction = 0xfff8_9084,
    Port2Pull = 0xfff8_9090,
    Port2Input = 0xfff8_9094,
    Port13Level = 0xfff8_9340,
    Port13Direction = 0xfff8_9344,
    Port13Function = 0xfff8_934c,
    Port13Pull = 0xfff8_9350,
    Port13Input = 0xfff8_9354,
    Port13Drive = 0xfff8_9358,
}
use Register::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Ticks(pub(crate) u32);

pub(crate) trait Pins {
    fn load(&mut self, register: Register) -> u32;
    fn store(&mut self, register: Register, value: u32);
    /// Clears and sets bits with interrupts masked.
    fn update(&mut self, register: Register, clear: u32, set: u32);
    fn wait(&mut self, ticks: Ticks);
}

/// The words of stock's start request `0x7301`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Start { pub(crate) first: bool, pub(crate) second: bool }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Contacts { Fitting = 0, Refused = 1, Alternate = 2 }

const DETECTION: u32 = 1 << 4;
const ATTENTION: u32 = 1 << 7;
const PORT0_WITH_LENS: u32 = 0xc000_4000;
const SUPPLY: u32 = 1 << 14;
const LOGIC: u32 = 1 << 15;
const SIGNAL: u32 = 1 << 12;
const fn high(pins: u32) -> u32 { pins << 16 | pins }
const fn low(pins: u32) -> u32 { pins << 16 }
const SIGNAL_PULL: u32 = 0x0300_0000;
const DRIVE_LOW: (u32, u32) = (0xc00, 0x400);
const DRIVE_HIGH: (u32, u32) = (0x3_0000, 0x1_0000);
const SETTLES: Ticks = Ticks(19);

/// Gives the lens its supply and looks at its contacts. Only a fitting lens gets the link's pins.
pub(crate) fn switch_on(pins: &mut impl Pins, start: Start) -> Contacts {
    pins.store(Port2Level, high(SUPPLY));
    pins.update(Port13Drive, DRIVE_LOW.0, DRIVE_LOW.1);
    pins.update(Port13Drive, DRIVE_HIGH.0, DRIVE_HIGH.1);
    if start.first || start.second { hold_signal(pins, low(SIGNAL)); }
    pins.wait(SETTLES);
    let signal = if start.second { None } else { Some(start.first) };
    let contacts = if fits(pins, signal, LEVELS) { Contacts::Fitting }
        else if fits(pins, signal.map(|_| false), ALTERNATE_LEVELS) { Contacts::Alternate }
        else { Contacts::Refused };
    match contacts {
        Contacts::Fitting => {
            pins.store(Port2Level, high(LOGIC));
            select_port0(pins);
            if !start.second { hold_signal(pins, high(SIGNAL)); }
            for (register, value) in [(Port13Pull, 0x3_0001), (Port13Direction, 0x100_0100), (Port13Function, 0x30_0010), (Port13Direction, 0x4_0004), (Port13Function, 0xc00_0400), (Port13Direction, 0x20_0000)] {
                pins.store(register, value);
            }
        }
        Contacts::Alternate => {
            pins.store(Port2Level, high(LOGIC));
            confirm(pins, start);
        }
        Contacts::Refused => {}
    }
    contacts
}

struct Levels { attention: Option<bool>, line8: bool, line2: bool }
const LEVELS: Levels = Levels { attention: Some(true), line8: true, line2: false };
const ALTERNATE_LEVELS: Levels = Levels { attention: None, line8: false, line2: true };

/// `signal` is the level at which the signal pin does not fit.
fn fits(pins: &mut impl Pins, signal: Option<bool>, levels: Levels) -> bool {
    let detected = detected(pins);
    let attention = levels.attention.is_none_or(|level| attention_low(pins) != level);
    let signal = signal.is_none_or(|unfit| (pins.load(Port2Input) & SIGNAL != 0) != unfit);
    let line8 = (pins.load(Port13Input) & 1 << 8 != 0) == levels.line8;
    let line2 = (pins.load(Port13Input) & 1 << 2 != 0) == levels.line2;
    let line5 = pins.load(Port13Input) & 1 << 5 != 0;
    detected & attention & signal & line8 & line2 & line5
}

fn hold_signal(pins: &mut impl Pins, level: u32) {
    pins.store(Port2Level, level);
    pins.store(Port2Pull, SIGNAL_PULL);
    pins.store(Port2Direction, high(SIGNAL));
}

/// After the lens has pulled the attention pin.
pub(crate) fn release_drive(pins: &mut impl Pins, start: Start) {
    if start.second { return; }
    pins.update(Port13Drive, DRIVE_LOW.0, 0);
    pins.update(Port13Drive, DRIVE_HIGH.0, 0);
}

/// Before the first command.
pub(crate) fn confirm(pins: &mut impl Pins, start: Start) { if start.second { hold_signal(pins, high(SIGNAL)); } }

/// Takes the supply away. Nothing asks whether the lens still moves. `rest` follows.
pub(crate) fn cut(pins: &mut impl Pins) {
    pins.store(Port2Level, low(LOGIC));
    pins.store(Port2Level, low(SUPPLY));
}

/// The lens pulls this line while it is on the camera.
pub(crate) fn detected(pins: &mut impl Pins) -> bool { pins.load(Port0Input) & DETECTION == 0 }
/// The alternate contacts, with the attention line low.
pub(crate) fn attention_low(pins: &mut impl Pins) -> bool { pins.load(Port0Input) & ATTENTION == 0 }
pub(crate) fn select_port0(pins: &mut impl Pins) { pins.store(Port0Function, PORT0_WITH_LENS); }

/// The pins without a lens.
pub(crate) fn rest(pins: &mut impl Pins) {
    for (register, value) in [(Port0Function, 0xc000_0000), (Port2Direction, low(SIGNAL)), (Port2Pull, SIGNAL_PULL), (Port2Level, high(SIGNAL)), (Port13Direction, 0x100_0000), (Port13Pull, 0x3_0000)] {
        pins.store(register, value);
    }
    pins.update(Port13Drive, DRIVE_HIGH.0, 0);
    for (register, value) in [(Port13Level, 0x100_0100), (Port13Direction, 0x4_0000), (Port13Function, 0x30_0000), (Port13Level, 0x4_0004), (Port13Direction, 0x20_0000), (Port13Function, 0xc00_0000)] {
        pins.store(register, value);
    }
    pins.update(Port13Drive, DRIVE_LOW.0, 0);
    pins.store(Port13Level, 0x20_0020);
}
