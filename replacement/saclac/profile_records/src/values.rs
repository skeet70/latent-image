#![forbid(unsafe_code)]

//! Values of the named fields.

use core::num::NonZeroU32;

use xm1_saclac_interface::stock::StockCallbackWord;

use crate::field::{Setting, Value};
use crate::memory::{Location, Memory};

/// A value stored as one unsigned scalar.
macro_rules! stored_as {
    ($($type:ty: $raw:ty, $from:expr, $to:expr;)*) => {$(
        impl Value for $type {
            const BYTES: usize = <$raw as Value>::BYTES;
            const ALIGN: usize = <$raw as Value>::ALIGN;
            fn load(memory: &impl Memory, at: Location<Self>) -> Self { $from(<$raw>::load(memory, at.retype())) }
            fn store(self, memory: &mut impl Memory, at: Location<Self>) { $to(self).store(memory, at.retype()) }
            fn decode(bytes: &[u8]) -> Self { $from(<$raw>::decode(bytes)) }
            fn encode(self, into: &mut [u8]) { $to(self).encode(into) }
        }
    )*};
}

/// Settings stored as one byte; a byte without a name is kept as it is.
macro_rules! settings {
    ($($(#[$doc:meta])* $name:ident { $($value:ident = $byte:literal),* $(,)? })*) => {$(
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
        pub struct $name(pub u8);

        impl $name { $(pub const $value: Self = Self($byte);)* }

        impl From<$name> for u32 { fn from(setting: $name) -> Self { Self::from(setting.0) } }

        impl Setting for $name {}

        stored_as! { $name: u8, $name, |setting: $name| setting.0; }
    )*};
}

settings! {
    /// The drive mode.
    DriveMode { SINGLE = 0, CONTINUOUS = 1, EXPOSURE_BRACKETING = 2, FILM_SIMULATION_BRACKETING = 12, DYNAMIC_RANGE_BRACKETING = 13, ISO_BRACKETING = 14 }
    /// The files a shot leaves. The menus give 1 to 3; stock writes 4 and 6 for request values no menu gives, and its readers also ask for 7 to 10.
    ShotFiles { JPEG = 1, RAW = 2, BOTH = 3 }
    /// The film simulation.
    FilmSimulation { PROVIA = 0, ASTIA = 1, VELVIA = 3, MONOCHROME = 4, SEPIA = 5 }
    /// The metering.
    Metering { MULTI = 0, SPOT = 1, AVERAGE = 2 }
    /// How the ISO is chosen.
    IsoChoice { AUTO_6400 = 0, AUTO_3200 = 1, SET_OR_AUTO_1600 = 2, AUTO_800 = 3, AUTO_400 = 4 }
    /// The white balance.
    WhiteBalance { AUTO = 0, FINE = 1, SHADE = 2, FLUORESCENT_1 = 3, FLUORESCENT_2 = 4, FLUORESCENT_3 = 5, INCANDESCENT = 6 }
    /// The aid in manual focus. A reader also asks for 2, which no menu gives.
    ManualFocusAssist { NONE = 0, PEAKING = 1 }
    /// The flash mode. A second request word can force 6 or 7, whose meaning no menu shows.
    FlashMode { AUTO = 0, FORCED = 1, SUPPRESSED = 2, SLOW = 3, REAR = 5 }
    /// The focus mode.
    FocusMode { MANUAL = 0, MULTI = 1, AREA = 2, CONTINUOUS = 6 }
    /// The strength of focus peaking.
    PeakingLevel { LOW = 0, HIGH = 1 }
    /// The color setting.
    ColorSetting { ZERO = 0, PLUS_2 = 2, PLUS_1 = 3, MINUS_1 = 4, MINUS_2 = 5 }
    /// The noise reduction setting.
    NoiseReduction { ZERO = 0, MINUS_2 = 1, MINUS_1 = 2, PLUS_1 = 3, PLUS_2 = 4 }
}

/// Bits 0, 1 and 2 of the word, which the measurement tick tests in that order (0xf328b0,
/// 0xf328dc, 0xf328ec); no writer sets another bit.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct StatisticsInUse {
    pub primary: bool,
    pub search: bool,
    pub auxiliary: bool,
}

impl StatisticsInUse {
    const fn from_word(word: u32) -> Self { Self { primary: word & 1 != 0, search: word & 2 != 0, auxiliary: word & 4 != 0 } }

    const fn word(self) -> u32 { self.primary as u32 | (self.search as u32) << 1 | (self.auxiliary as u32) << 2 }
}

/// The guest address of the buffer measurement captures go to; the word is 0 while none is
/// attached.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CaptureBuffer(NonZeroU32);

impl CaptureBuffer {
    pub const fn new(address: u32) -> Option<Self> {
        match NonZeroU32::new(address) {
            Some(address) => Some(Self(address)),
            None => None,
        }
    }

    pub const fn address(self) -> u32 { self.0.get() }

    const fn from_word(word: u32) -> Option<Self> { Self::new(word) }

    const fn word(buffer: Option<Self>) -> u32 {
        match buffer {
            Some(buffer) => buffer.address(),
            None => 0,
        }
    }
}

/// How the record's profile selects its measurement.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum MeasurementSelection {
    #[default]
    Unselected,
    Record,
    Other(u8),
}

impl MeasurementSelection {
    pub(crate) const fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Unselected,
            1 => Self::Record,
            other => Self::Other(other),
        }
    }

    const fn byte(self) -> u8 {
        match self {
            Self::Unselected => 0,
            Self::Record => 1,
            Self::Other(other) => other,
        }
    }
}

/// The measurement kinds the round is offered; 0 offers none.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct OfferedMeasurements(pub u32);

/// What the profile does with the frame-interval history.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct IntervalTracking(pub u8);

/// The status of the latest window calculation.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WindowStatus(pub u32);

/// The window position, low halfword first (0x758198..0x7581a4).
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct WindowPosition(pub [u16; 2]);

impl WindowPosition {
    const fn from_word(word: u32) -> Self { Self([word as u16, (word >> 16) as u16]) }

    const fn word(self) -> u32 { self.0[0] as u32 | (self.0[1] as u32) << 16 }
}

const fn callback_word(callback: StockCallbackWord) -> u32 { callback.0 }

stored_as! {
    StatisticsInUse: u32, StatisticsInUse::from_word, StatisticsInUse::word;
    Option<CaptureBuffer>: u32, CaptureBuffer::from_word, CaptureBuffer::word;
    MeasurementSelection: u8, MeasurementSelection::from_byte, MeasurementSelection::byte;
    OfferedMeasurements: u32, OfferedMeasurements, |offered: OfferedMeasurements| offered.0;
    IntervalTracking: u8, IntervalTracking, |tracking: IntervalTracking| tracking.0;
    WindowStatus: u32, WindowStatus, |status: WindowStatus| status.0;
    WindowPosition: u32, WindowPosition::from_word, WindowPosition::word;
    StockCallbackWord: u32, StockCallbackWord, callback_word;
}
