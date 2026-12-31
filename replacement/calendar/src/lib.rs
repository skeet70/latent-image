//! The camera's clock, once a second from the companion chip, in home and local time: stock's task 8.
//!
//! Stock addresses are X-M1 1.50, read from the bytes and from x70view
//! `55436fc85c0560dd252b0410af6f2427fe198cd3`.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

#[cfg(test)]
mod tests;

use xm1_clock_chip::calendar::{DateTime, Difference, LAST_YEAR};

/// Year from 2000, month, day, hour, minute, second.
pub type Fields = [u8; 6];

pub const MIDNIGHT_2000: DateTime = match DateTime::new(0, 1, 1, 0, 0, 0) {
    Some(date) => date,
    None => unreachable!(),
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Date(DateTime),
    /// A year past 2050.
    Lost,
    /// Another field out of its range. The last date stays.
    Damaged,
}

impl From<Fields> for Reading {
    fn from([year, month, day, hour, minute, second]: Fields) -> Self {
        match DateTime::new(year, month, day, hour, minute, second) {
            Some(date) => Self::Date(date),
            None if year > LAST_YEAR => Self::Lost,
            None => Self::Damaged,
        }
    }
}

/// Local time against home time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Zone {
    Ahead(Difference),
    Behind(Difference),
}

impl Zone {
    /// Stock `0x6b1770`.
    pub fn local(self, home: DateTime) -> DateTime {
        match self {
            Self::Ahead(difference) => home.counter().plus(difference),
            Self::Behind(difference) => home.counter().minus(difference),
        }
        .into()
    }

    /// Stock `0x6b19cc`.
    pub fn home(self, local: DateTime) -> DateTime {
        match self {
            Self::Ahead(difference) => local.counter().minus(difference),
            Self::Behind(difference) => local.counter().plus(difference),
        }
        .into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    YearMonthDay,
    MonthDayYear,
    DayMonthYear,
}

pub const TEXT_BYTES: usize = 18;

/// The date and time with a zero byte at the end, stock `0x69d384`.
pub fn text(date: DateTime, order: Order) -> [u8; TEXT_BYTES] {
    let [year, month, day, hour, minute, second] = date.fields();
    let (first, second_field, third, between) = match order {
        Order::YearMonthDay => (year, month, day, b'/'),
        Order::MonthDayYear => (month, day, year, b'.'),
        Order::DayMonthYear => (day, month, year, b'/'),
    };
    let mut text = [0; TEXT_BYTES];
    let parts = [(first, between), (second_field, between), (third, b' '), (hour, b':'), (minute, b':'), (second, 0)];
    for (place, (number, after)) in text.chunks_exact_mut(3).zip(parts) {
        place.copy_from_slice(&[b'0' + number / 10, b'0' + number % 10, after]);
    }
    text
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Before the first start.
    New,
    /// Shut down. The last time stays readable.
    Off,
    Runs,
    Paused,
}

/// The numbers of the date's parts at the chip's reader `0x6a5ce8`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Part {
    Second = 41,
    Minute = 42,
    Hour = 43,
    Day = 44,
    Month = 45,
    Year = 46,
}

/// The chip and the timer.
pub trait Board {
    fn read(&mut self, part: Part) -> u8;
    fn write(&mut self, date: DateTime);
    /// Every second.
    fn start_timer(&mut self);
    fn stop_timer(&mut self);
}

/// Readings of a lost clock, a second apart, before the camera sets it.
const LOST_READINGS: u8 = 3;
const SEEN: u8 = u8::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Clock {
    /// Home time.
    pub now: DateTime,
    pub mode: Mode,
    /// Lost readings in a row, `SEEN` once a date was read.
    lost: u8,
}

/// Each part is a reading of its own. The seconds fall between the first and the last if a minute ended in between.
fn read(board: &mut impl Board) -> Fields {
    let before = board.read(Part::Second);
    let mut fields = [Part::Year, Part::Month, Part::Day, Part::Hour, Part::Minute, Part::Second].map(|part| board.read(part));
    if fields[5] < before {
        fields = [Part::Year, Part::Month, Part::Day, Part::Hour, Part::Minute, Part::Second].map(|part| board.read(part));
    }
    fields
}

impl Clock {
    pub const NEW: Self = Self { now: MIDNIGHT_2000, mode: Mode::New, lost: 0 };

    pub fn start(&mut self, board: &mut impl Board) {
        self.refresh(board);
        board.start_timer();
        self.mode = Mode::Runs;
    }

    /// Stock `0x6b11ec` sets the chip at the first lost reading. An answer that did not come reads as lost too.
    pub fn refresh(&mut self, board: &mut impl Board) {
        match read(board).into() {
            Reading::Date(date) => {
                self.now = date;
                self.lost = SEEN;
            }
            Reading::Lost if self.lost < LOST_READINGS => {
                self.lost += 1;
                if self.lost == LOST_READINGS {
                    self.set(MIDNIGHT_2000, board);
                }
            }
            Reading::Lost | Reading::Damaged => {}
        }
    }

    pub fn set(&mut self, date: DateTime, board: &mut impl Board) {
        self.now = date;
        board.write(date);
    }

    pub fn stop(&mut self, mode: Mode, board: &mut impl Board) {
        board.stop_timer();
        self.mode = mode;
    }
}
