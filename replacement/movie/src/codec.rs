//! The microphones' converter: what stock's lists `0x8291cc`, `0x7d1c90`, `0x7d1e80` and `0x7d1b34` write to the
//! companion chip, for the camera's own microphones at 48 kHz.

use core::slice;
use core::time::Duration;

use crate::sound::Speed;

/// Stock's `0x69f8fc` reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConfigurationByte(pub u16);

/// The menu's microphone level.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    One,
    Two,
    Three,
    Four,
}

impl Level {
    const fn byte(self) -> ConfigurationByte {
        ConfigurationByte(0x34e + self as u16)
    }
}

/// A register of the companion chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Address(pub u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Write { to: Address, value: u8 },
    SetClock(Speed),
    Wait(Duration),
}

#[derive(Clone, Copy)]
enum Item {
    Set(u8, u8),
    Load(u8, u16),
    Gain(u8),
    /// Bit 0 comes from the second byte.
    Offset(u8, u16, u16),
    Clock,
    Idle,
    Wait(Duration),
}
use Item::*;

/// Between two steps of stock's lists.
const STEP: Item = Wait(Duration::from_millis(1));
const SHORT: Item = Wait(Duration::from_micros(10));

const START_UP: &[Item] = &[
    Set(0x07, 0x00),
    STEP,
    Set(0x04, 0x1b),
    STEP,
    Set(0x01, 0x2c),
    STEP,
    Load(0x08, 0x348),
    STEP,
    Load(0x09, 0x349),
    STEP,
    Load(0x0a, 0x34a),
    STEP,
    Load(0x0b, 0x34b),
    STEP,
    Set(0x10, 0x00),
    STEP,
    Idle,
    STEP,
    Set(0x05, 0x26),
    STEP,
    Set(0x06, 0x18),
    STEP,
    Set(0x00, 0x20),
    STEP,
    Load(0x0e, 0x302),
    STEP,
    Load(0x17, 0x30b),
    STEP,
    Load(0x18, 0x321),
    Load(0x19, 0x322),
    Load(0x1a, 0x323),
    Load(0x1b, 0x324),
    Load(0x1c, 0x325),
    Load(0x1d, 0x326),
    Load(0x1e, 0x327),
    Load(0x1f, 0x328),
    Load(0x2c, 0x329),
    STEP,
    Set(0x01, 0x2c),
    Wait(Duration::from_millis(7)),
    Set(0x01, 0x0c),
    STEP,
];

const RECORD: &[Item] = &[
    Clock,
    STEP,
    Set(0x05, 0x26),
    STEP,
    Set(0x06, 0x18),
    STEP,
    Set(0x01, 0x4c),
    STEP,
    Gain(0x0c),
    STEP,
    Load(0x03, 0x306),
    STEP,
    Load(0x0e, 0x307),
    STEP,
    Load(0x17, 0x309),
    STEP,
    Load(0x18, 0x30c),
    SHORT,
    Load(0x19, 0x30d),
    SHORT,
    Load(0x1a, 0x30e),
    SHORT,
    Load(0x1b, 0x30f),
    SHORT,
    Load(0x1c, 0x310),
    SHORT,
    Load(0x1d, 0x311),
    SHORT,
    Load(0x1e, 0x312),
    SHORT,
    Load(0x1f, 0x313),
    Load(0x20, 0x314),
    Load(0x21, 0x315),
    Load(0x22, 0x316),
    Load(0x23, 0x317),
    Load(0x24, 0x318),
    Load(0x25, 0x319),
    Load(0x26, 0x31a),
    Load(0x27, 0x31b),
    Load(0x2c, 0x31c),
    Load(0x2d, 0x31d),
    Load(0x2f, 0x31e),
    STEP,
    Offset(0x08, 0x348, 0x31f),
    SHORT,
    Load(0x12, 0x320),
    STEP,
    Set(0x01, 0x0c),
    STEP,
    Set(0x00, 0x30),
    STEP,
    Set(0x01, 0x0e),
    Wait(Duration::from_millis(51)),
    Set(0x04, 0x1e),
    STEP,
];

const REST: &[Item] = &[
    Set(0x04, 0x1b),
    Wait(Duration::from_millis(21)),
    Set(0x01, 0x0c),
    STEP,
    Set(0x00, 0x20),
    STEP,
    Set(0x01, 0x4c),
    STEP,
    Load(0x0e, 0x302),
    STEP,
    Load(0x17, 0x30b),
    STEP,
    Load(0x18, 0x321),
    Load(0x19, 0x322),
    Load(0x1a, 0x323),
    Load(0x1b, 0x324),
    Load(0x1c, 0x325),
    Load(0x1d, 0x326),
    Load(0x1e, 0x327),
    Load(0x1f, 0x328),
    Load(0x2c, 0x329),
    STEP,
    Set(0x01, 0x0c),
    STEP,
    Idle,
    STEP,
    Set(0x05, 0x26),
    STEP,
    Set(0x06, 0x18),
    Wait(Duration::from_millis(6)),
];

const OFF: &[Item] = &[Set(0x00, 0x00), STEP];

pub struct Steps<C> {
    items: slice::Iter<'static, Item>,
    configuration: C,
    level: Level,
    speed: Speed,
}

impl<C: Fn(ConfigurationByte) -> u8> Steps<C> {
    fn new(items: &'static [Item], configuration: C, level: Level, speed: Speed) -> Self {
        Self { items: items.iter(), configuration, level, speed }
    }

    /// Once after the camera's start.
    pub fn start_up(configuration: C) -> Self {
        Self::new(START_UP, configuration, Level::One, Speed::Idle)
    }

    /// Before the sound unit starts.
    pub fn record(configuration: C, level: Level, speed: Speed) -> Self {
        Self::new(RECORD, configuration, level, speed)
    }

    /// After the sound unit has stopped.
    pub fn rest(configuration: C) -> Self {
        Self::new(REST, configuration, Level::One, Speed::Idle)
    }

    /// Before the camera switches off.
    pub fn off(configuration: C) -> Self {
        Self::new(OFF, configuration, Level::One, Speed::Idle)
    }

    fn load(&self, to: u8, from: ConfigurationByte) -> Step {
        Step::Write { to: Address(to), value: (self.configuration)(from) }
    }
}

impl<C: Fn(ConfigurationByte) -> u8> Iterator for Steps<C> {
    type Item = Step;

    fn next(&mut self) -> Option<Step> {
        Some(match *self.items.next()? {
            Set(to, value) => Step::Write { to: Address(to), value },
            Load(to, from) => self.load(to, ConfigurationByte(from)),
            Gain(to) => self.load(to, self.level.byte()),
            Offset(to, from, lowest) => {
                let [value, lowest] = [from, lowest].map(|from| (self.configuration)(ConfigurationByte(from)));
                Step::Write { to: Address(to), value: value | lowest & 1 }
            }
            Clock => Step::SetClock(self.speed),
            Idle => Step::SetClock(Speed::Idle),
            Wait(time) => Step::Wait(time),
        })
    }
}
