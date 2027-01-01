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

/// What the companion chip's reader gives for each part when the chip did not answer.
pub const NO_ANSWER: u8 = 0xff;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Date(DateTime),
    /// A year past 2050, and every part was answered.
    Lost,
    /// No answer, or a field out of its range. The last date stays.
    Damaged,
}

impl From<Fields> for Reading {
    fn from(fields: Fields) -> Self {
        let [year, month, day, hour, minute, second] = fields;
        match DateTime::new(year, month, day, hour, minute, second) {
            Some(date) => Self::Date(date),
            None if year > LAST_YEAR && !fields.contains(&NO_ANSWER) => Self::Lost,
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
    written(date.fields(), order)
}

/// The year is its last two digits.
fn written([year, month, day, hour, minute, second]: Fields, order: Order) -> [u8; TEXT_BYTES] {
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

const MINUTE: u32 = 60;
const HOUR: u32 = 60 * MINUTE;
const DAY: u32 = 24 * HOUR;

/// Seconds since 1990.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Since1990(pub u32);

/// Days from the first of March of the year 0 to the first of January 1990.
const DAYS_TO_1990: u32 = 726_773;
const FOUR_CENTURIES: u32 = 4 * 36_524 + 1;

/// Days before a month of a year that begins with March.
const fn days_before(month: u32) -> u32 {
    (153 * month + 2) / 5
}

impl Since1990 {
    /// Stock `0x69d56c`.
    pub fn text(self, order: Order) -> [u8; TEXT_BYTES] {
        let (days, second) = (self.0 / DAY + DAYS_TO_1990, self.0 % DAY);
        let (cycle, day) = (days / FOUR_CENTURIES, days % FOUR_CENTURIES);
        let year = (day - day / 1_460 + day / 36_524 - day / 146_096) / 365;
        let day = day - (365 * year + year / 4 - year / 100);
        let month = (5 * day + 2) / 153;
        let day = day - days_before(month) + 1;
        let (year, month) = if month < 10 { (year, month + 3) } else { (year + 1, month - 9) };
        written([(400 * cycle + year) % 100, month, day, second / HOUR, second / MINUTE % 60, second % 60].map(|part| part as u8), order)
    }

    /// Years up to 89 are after 2000. None for a text that is no date and time.
    ///
    /// Stock `0x69d894` takes what it read before the first byte that is no digit.
    pub fn from_text(text: &[u8; TEXT_BYTES], order: Order) -> Option<Self> {
        let mut parts = [0; 6];
        for (part, digits) in parts.iter_mut().zip(text.chunks_exact(3)) {
            for digit in &digits[..2] {
                if !digit.is_ascii_digit() {
                    return None;
                }
                *part = *part * 10 + u32::from(digit - b'0');
            }
        }
        let [first, second_part, third, hour, minute, second] = parts;
        let (year, month, day) = match order {
            Order::YearMonthDay => (first, second_part, third),
            Order::MonthDayYear => (third, first, second_part),
            Order::DayMonthYear => (third, second_part, first),
        };
        if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
            return None;
        }
        let year = if year < 90 { 2000 + year } else { 1900 + year };
        let (year, month) = if month > 2 { (year, month - 3) } else { (year - 1, month + 9) };
        let days = 365 * year + year / 4 - year / 100 + year / 400 + days_before(month) + day - 1 - DAYS_TO_1990;
        Some(Self(days * DAY + hour * HOUR + minute * MINUTE + second))
    }
}

/// Where a count of seconds begins, by stock's numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Epoch {
    Year1900 = 0,
    Year1904 = 1,
    Year2000 = 2,
}

impl Epoch {
    /// The seconds to 2000, with the 22 leap seconds until then in the first two.
    const fn seconds_to_2000(self) -> u32 {
        match self {
            Self::Year1900 => 36_524 * DAY + 22,
            Self::Year1904 => 35_064 * DAY + 22,
            Self::Year2000 => 0,
        }
    }

    /// Stock `0x6b1eb8`: with the leap seconds at the ends of 2005 and 2008, and none after them. The first two epochs turn over in 2036 and 2040.
    pub fn seconds(self, date: DateTime) -> u32 {
        let [year, ..] = date.fields();
        self.seconds_to_2000().wrapping_add(date.counter().seconds() + u32::from(year > 5) + u32::from(year > 8))
    }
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

/// Each part is a reading of its own, and the date can turn over in between.
fn read(board: &mut impl Board) -> Reading {
    [Part::Year, Part::Month, Part::Day, Part::Hour, Part::Minute, Part::Second].map(|part| board.read(part)).into()
}

/// Seconds that a date may have moved on since the one before it.
const STEP: u32 = 3;

fn follows(date: DateTime, before: DateTime) -> bool {
    date.counter().seconds().wrapping_sub(before.counter().seconds()) <= STEP
}

impl Clock {
    pub const NEW: Self = Self { now: MIDNIGHT_2000, mode: Mode::New, lost: 0 };

    pub fn start(&mut self, board: &mut impl Board) {
        self.refresh(board);
        board.start_timer();
        self.mode = Mode::Runs;
    }

    /// Stock `0x6b11ec` sets the chip at the first lost reading. A date that does not follow the last one counts once a
    /// second reading follows it.
    pub fn refresh(&mut self, board: &mut impl Board) {
        let mut reading = read(board);
        if let Reading::Date(date) = reading {
            if !follows(date, self.now) {
                reading = match read(board) {
                    Reading::Date(again) if follows(again, date) => Reading::Date(again),
                    _ => Reading::Damaged,
                };
            }
        }
        match reading {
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
