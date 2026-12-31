//! The chip's counter as a date, and the time difference.

const MINUTE: u32 = 60;
const HOUR: u32 = 60 * MINUTE;
const DAY: u32 = 24 * HOUR;
const DAYS_IN_FOUR_YEARS: u32 = 4 * 365 + 1;

/// Years since 2000.
pub const LAST_YEAR: u8 = 50;
/// Days before 2051.
const DAYS: u32 = 12 * DAYS_IN_FOUR_YEARS + 366 + 2 * 365;
const RANGE: u32 = DAYS * DAY;

/// Seconds since the start of 2000.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Counter(u32);

impl Counter {
    /// `None` after 2050, where stock writes a date of its own into the chip.
    pub const fn new(seconds: u32) -> Option<Self> {
        if seconds < RANGE { Some(Self(seconds)) } else { None }
    }

    pub const fn seconds(self) -> u32 {
        self.0
    }

    /// After the last second of 2050 comes the first of 2000, as in stock's `0x6b1770` and `0x6b19cc`.
    pub const fn plus(self, difference: Difference) -> Self {
        Self((self.0 + difference.seconds()) % RANGE)
    }

    pub const fn minus(self, difference: Difference) -> Self {
        Self((self.0 + RANGE - difference.seconds()) % RANGE)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    year: u8,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
    second: u8,
}

#[inline(never)]
const fn days_in_month(year: u8, month: u8) -> u8 {
    match month {
        2 if year % 4 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

impl DateTime {
    pub const fn new(year: u8, month: u8, day: u8, hour: u8, minute: u8, second: u8) -> Option<Self> {
        let valid = year <= LAST_YEAR && 1 <= month && month <= 12 && 1 <= day && day <= days_in_month(year, month) && hour < 24 && minute < 60 && second < 60;
        if valid { Some(Self { year, month, day, hour, minute, second }) } else { None }
    }

    pub const fn fields(self) -> [u8; 6] {
        [self.year, self.month, self.day, self.hour, self.minute, self.second]
    }

    pub const fn counter(self) -> Counter {
        let mut days = self.year as u32 * 365 + (self.year as u32).div_ceil(4) + self.day as u32 - 1;
        let mut month = 1;
        while month < self.month {
            days += days_in_month(self.year, month) as u32;
            month += 1;
        }
        Counter(days * DAY + self.hour as u32 * HOUR + self.minute as u32 * MINUTE + self.second as u32)
    }
}

impl From<Counter> for DateTime {
    fn from(Counter(seconds): Counter) -> Self {
        let mut days = seconds / DAY;
        let mut year = 4 * (days / DAYS_IN_FOUR_YEARS) as u8;
        days %= DAYS_IN_FOUR_YEARS;
        while days >= if year % 4 == 0 { 366 } else { 365 } {
            days -= if year % 4 == 0 { 366 } else { 365 };
            year += 1;
        }
        let mut month = 1;
        while days >= days_in_month(year, month).into() {
            days -= u32::from(days_in_month(year, month));
            month += 1;
        }
        let time = seconds % DAY;
        Self {
            year,
            month,
            day: days as u8 + 1,
            hour: (time / HOUR) as u8,
            minute: (time % HOUR / MINUTE) as u8,
            second: (time % MINUTE) as u8,
        }
    }
}

/// Less than a day, in quarters of an hour.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Difference {
    hours: u8,
    quarters: u8,
}

impl Difference {
    pub const fn new(hours: u8, quarters: u8) -> Option<Self> {
        if hours < 24 && quarters < 4 { Some(Self { hours, quarters }) } else { None }
    }

    const fn seconds(self) -> u32 {
        self.hours as u32 * HOUR + self.quarters as u32 * (HOUR / 4)
    }
}
