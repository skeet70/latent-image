#![forbid(unsafe_code)]

use xm1_saclac_profile_geometry::{ports::ConfigOffset, profile::{ProfileHandle, ProfileKind, ProfileTables, Profiles}};

/// Hundredths of a stop; an exposure's speed counts from one second and grows as the time gets shorter.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Stops(pub i16);

/// A time in eighths of a sensor line of the mode.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct LineEighths(pub u32);

/// How a mode's rows are reset before the exposure, bits 0 and 1 of its flags.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ResetMode(pub u8);

/// Which pixel clock a caller asks for: 27 MHz for 1 and 3, else 54 MHz.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ClockSelection(pub u32);

impl ClockSelection {
    const fn kilohertz(self) -> u32 { if matches!(self.0, 1 | 3) { 27_000 } else { 54_000 } }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModeTiming {
    pub row: u32,
    pub flags: u16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FrameTiming {
    pub lines: u32,
    /// Pixel clocks of 54 MHz.
    pub line_clocks: u32,
    /// Thousandths of a frame per second at `lines`.
    pub rate: u32,
}

pub trait SensorTables {
    fn mode(&self, mode: ProfileHandle) -> ModeTiming;
    fn frame(&self, row: u32) -> FrameTiming;
    /// Millionths of 2^(index / 100 - 1), for 1 to 199.
    fn power_of_two(&self, index: usize) -> u32;
    fn scan_words(&self, scan: ScanClock) -> [ConfigOffset; 2];
    /// Ten-thousandths of log2(1 + index / 10,000), below 10,000.
    fn binary_logarithm(&self, index: usize) -> u16;
    /// 10,000 times 10^(index / 10,000 - 1), below 20,000.
    fn power_of_ten(&self, index: usize) -> u32;
}

pub trait ConfigurationBytes {
    /// 0x69f8fc.
    fn byte(&self, offset: ConfigOffset) -> u8;
}

pub(crate) fn word(configuration: &impl ConfigurationBytes, low: ConfigOffset) -> u16 {
    u16::from_le_bytes([configuration.byte(low), configuration.byte(ConfigOffset(low.0.wrapping_add(1)))])
}

/// The row and column of a pair of configuration words.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ScanClock { pub row: u32, pub column: u32 }

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FrameSpan {
    pub frame: LineEighths,
    /// The longest exposure that needs no further frame.
    pub within: LineEighths,
}

/// The electronic shutter's words of the configuration, and the place its first pulse falls on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ShutterPlace {
    pub start: u16,
    /// 0x8000 is no offset.
    pub offset: u16,
    pub margin: u16,
    pub line: u16,
    pub eighth: i16,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LinePlace { pub line: u32, pub clock: u32 }

const LINE_CLOCK_MHZ: u32 = 54;
const SHUTTER_START: ConfigOffset = ConfigOffset(0x1acc);
const SHUTTER_OFFSET: ConfigOffset = ConfigOffset(0x1af2);
const SHUTTER_MARGIN: ConfigOffset = ConfigOffset(0x1bb9);

/// `value / 10`, rounded to the nearest, a half up.
pub(crate) const fn tenth(value: u64) -> u64 { value / 10 + (value % 10 > 4) as u64 }

/// 0x1003518.
pub const fn nearest_line(time: LineEighths) -> LineEighths { LineEighths((time.0 & !7).wrapping_add(if time.0 & 7 > 3 { 8 } else { 0 })) }

/// Millionths of 2^(stops / 100) (0x1003544).
pub(crate) fn power(tables: &impl SensorTables, stops: Stops) -> u64 {
    let (whole, rest) = (stops.0 / 100, stops.0 % 100 + 100);
    let fraction = tables.power_of_two(rest as usize) as u64;
    if whole < 0 {
        fraction * (0x1_0000u32.checked_shr(-whole as u32).unwrap_or(0) as u64) >> 16
    } else {
        fraction.wrapping_mul(1u64.checked_shl(whole as u32).unwrap_or(0))
    }
}

pub struct Timing<S, P, C> { pub(crate) tables: S, pub(crate) profiles: Profiles<P>, pub(crate) configuration: C }

impl<S: SensorTables, P: ProfileTables, C: ConfigurationBytes> Timing<S, P, C> {
    pub const fn new(tables: S, profiles: P, configuration: C) -> Self { Self { tables, profiles: Profiles::new(profiles), configuration } }

    /// 0x1003704.
    pub fn reset_mode(&self, mode: ProfileHandle) -> ResetMode { ResetMode(self.tables.mode(mode).flags as u8 & 3) }

    fn frame(&self, mode: ProfileHandle) -> FrameTiming { self.tables.frame(self.tables.mode(mode).row) }

    /// The highest rate of the mode in thousandths of a frame per second (0x1003860).
    pub fn highest_rate(&self, mode: ProfileHandle) -> u32 { self.frame(mode).rate }

    /// The frame's length (0x10058ec, without stock's load test). `programmed` is the line count the sensor was last given.
    /// `None` for a mode whose kind has no frame.
    pub fn frame_length(&self, mode: ProfileHandle, programmed: impl FnOnce() -> u16) -> Option<LineEighths> {
        let frame = self.frame(mode);
        let lines = match self.profiles.entry(mode).kind {
            ProfileKind(1 | 5) => frame.lines,
            ProfileKind(2 | 3) => programmed() as u32,
            ProfileKind(4) => {
                let selected = self.profiles.selected_threshold(mode) as u32 * 1000;
                let lines = if selected >= frame.rate { frame.lines } else { tenth((frame.rate * frame.lines * 10).checked_div(selected).unwrap_or(u32::MAX) as u64) as u32 };
                lines & !1
            }
            _ => return None,
        };
        Some(LineEighths(lines << 3))
    }

    /// 0x1005c34.
    pub fn shutter_place(&self) -> ShutterPlace {
        let start = word(&self.configuration, SHUTTER_START) << 3;
        let offset = word(&self.configuration, SHUTTER_OFFSET);
        let place = start as i32 + offset as i32 - 0x8000;
        let line = (place / 8) as u16;
        ShutterPlace { start, offset, margin: word(&self.configuration, SHUTTER_MARGIN) << 2, line: if line == 0 { 1 } else { line }, eighth: (place % 8) as i16 }
    }

    /// 0x1005d0c. `None` leaves the caller's values: exposure in such a mode is set by its reset alone.
    pub fn frame_span(&self, mode: ProfileHandle, programmed: impl FnOnce() -> u16) -> Option<FrameSpan> {
        let kind = self.profiles.entry(mode).kind;
        if kind == ProfileKind(0) { return Some(FrameSpan::default()); }
        if kind != ProfileKind(1) { return self.frame_length(mode, programmed).map(|frame| FrameSpan { frame, within: LineEighths(0) }); }
        let frame = self.frame_length(mode, programmed)?;
        match self.reset_mode(mode) {
            ResetMode(1) => None,
            ResetMode(3) => Some(FrameSpan { frame, within: frame }),
            _ => {
                let place = self.shutter_place();
                Some(FrameSpan { frame, within: LineEighths(place.start.wrapping_add(place.margin) as u32) })
            }
        }
    }

    /// An exposure's length in `parts` per line, at least 1 (0x1003884).
    pub fn exposure_length(&self, clock: ClockSelection, mode: ProfileHandle, parts: u8, speed: Stops) -> u32 {
        let divisor = power(&self.tables, speed).wrapping_mul(self.frame(mode).line_clocks as u16 as u64);
        if divisor == 0 { return 1; }
        let clocks = (parts as u64 * 10_000_000_000).wrapping_mul(clock.kilohertz() as u64);
        match tenth(clocks / divisor) {
            0 => 1,
            length => length as u32,
        }
    }

    /// The line and pixel clock two clocks before `time` (0x100398c).
    pub fn line_place(&self, mode: ProfileHandle, time: LineEighths) -> LinePlace {
        let clocks = self.frame(mode).line_clocks;
        let place = (clocks.wrapping_mul(time.0) >> 3).wrapping_sub(2);
        LinePlace { line: place.checked_div(clocks).unwrap_or(u32::MAX), clock: place.checked_rem(clocks).unwrap_or(place) }
    }

    fn scan(&self, scan: ScanClock) -> [u32; 2] { self.tables.scan_words(scan).map(|offset| word(&self.configuration, offset) as u32) }

    /// A frame's time in microseconds in the modes that time their exposure by the reset alone (0x1005f60).
    pub fn frame_time(&self, mode: ProfileHandle, programmed: impl FnOnce() -> u16) -> Option<u32> {
        if !matches!(self.profiles.entry(mode).kind, ProfileKind(2 | 3 | 5)) { return None; }
        let frame = self.frame_length(mode, programmed)?;
        Some((frame.0 >> 3).wrapping_mul(self.frame(mode).line_clocks) / LINE_CLOCK_MHZ)
    }

    /// 1,000,000 times the first word over the second (0x1007d94).
    pub fn scan_ratio(&self, scan: ScanClock) -> u32 {
        let [first, second] = self.scan(scan);
        tenth((first as u64 * 10_000_000 / second.max(1) as u64) as u32 as u64) as u32
    }

    /// 100 times the second word over the first (0x1007ce0); 0 over 0, where stock traps.
    pub fn scan_rate(&self, scan: ScanClock) -> u32 {
        let [first, second] = self.scan(scan);
        (second * 100).checked_div(first).unwrap_or(0)
    }
}
