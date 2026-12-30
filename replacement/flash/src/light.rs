//! From the wanted light to the pulse of the built-in flash.

/// Hundredths of a stop.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Light(pub i16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Compensation(i16);

impl Compensation {
    pub const NONE: Self = Self(0);

    pub fn new(hundredths: i16) -> Option<Self> {
        (-200..=200).contains(&hundredths).then_some(Self(hundredths))
    }
}

impl Light {
    #[must_use]
    pub const fn compensated(self, by: Compensation) -> Self {
        Self(self.0.saturating_add(by.0))
    }
}

pub const POINTS: usize = 46;
/// Thousandths of a stop at the first point, and between two points.
const FIRST: i32 = 10_000;
const STEP: i32 = 500;

/// The longest pulse the timer can count.
const LONGEST: u32 = 0x14d5_407f;

/// Made by a `PulseTable` only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct PulseLength {
    nanoseconds: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TableError {
    Empty(usize),
    TooLong(usize),
    Rising(usize),
}

/// A body's adjustment: nanoseconds for each half stop, from the most light to the least.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PulseTable([u32; POINTS]);

impl PulseTable {
    /// `bytes` are configuration items `0x13bc..0x1446` or `0x1447..0x14d1`: three bytes a point, in tens of nanoseconds.
    pub fn read(bytes: &[u8; POINTS * 3]) -> Result<Self, TableError> {
        let mut points = [0; POINTS];
        for (index, (point, bytes)) in points.iter_mut().zip(bytes.chunks_exact(3)).enumerate() {
            *point = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], 0]) * 10;
            match *point {
                0 => return Err(TableError::Empty(index)),
                LONGEST.. => return Err(TableError::TooLong(index)),
                _ => {}
            }
        }
        match points.windows(2).position(|pair| pair[1] > pair[0]) {
            Some(index) => Err(TableError::Rising(index + 1)),
            None => Ok(Self(points)),
        }
    }

    pub fn length(&self, light: Light) -> PulseLength {
        let wanted = i32::from(light.0) * 10;
        let below = (FIRST - wanted + STEP - 1).div_euclid(STEP);
        let nanoseconds = match usize::try_from(below) {
            Err(_) | Ok(0) => self.0[0],
            Ok(point) if point < POINTS => self.between(point, wanted),
            Ok(_) => self.0[POINTS - 1],
        };
        PulseLength { nanoseconds: nanoseconds.clamp(self.0[POINTS - 1], self.0[0]) }
    }

    /// Stock's rounding: both products are divided on their own, as unsigned 64-bit numbers.
    fn between(&self, point: usize, wanted: i32) -> u32 {
        let slope = u64::from(self.0[point - 1] - self.0[point]) * 1000 / STEP as u64;
        let at = |light: i32| slope.wrapping_mul(i64::from(light) as u64) / 1000;
        let start = FIRST - STEP * point as i32;
        self.0[point].wrapping_add(at(wanted).wrapping_sub(at(start)) as u32)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Divider {
    By1,
    By8,
    By32,
    By128,
}

/// What the pulse timer is given, at its 24 MHz clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PulseCount {
    pub divider: Divider,
    pub counts: u16,
}

impl PulseLength {
    pub const fn nanoseconds(self) -> u32 {
        self.nanoseconds
    }

    pub fn count(self) -> PulseCount {
        let (divider, per_ten_milliseconds) = match self.nanoseconds {
            ..=0x0029_aa80 => (Divider::By1, 240_000),
            ..=0x014d_5407 => (Divider::By8, 30_000),
            ..=0x0535_501f => (Divider::By32, 7500),
            _ => (Divider::By128, 1875),
        };
        PulseCount { divider, counts: (u64::from(self.nanoseconds) * per_ten_milliseconds / 10_000_000) as u16 + 1 }
    }
}
