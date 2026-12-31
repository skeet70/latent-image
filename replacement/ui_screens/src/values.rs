//! Values a screen shows, each with its text.

use ui_drawing::{Label, Short};

/// A value chosen from a fixed order, as its editor lists it.
pub trait Choice: Copy + Eq + Sized + 'static {
    const ALL: &'static [Self];
    fn label(self) -> Label;
}

macro_rules! choices {
    ($(#[$meta:meta])* $name:ident { $($(#[$variant_meta:meta])* $variant:ident => $label:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, PartialEq)]
        pub enum $name { $($(#[$variant_meta])* $variant),+ }
        impl Choice for $name {
            const ALL: &'static [Self] = &[$(Self::$variant),+];
            fn label(self) -> Label {
                match self { $(Self::$variant => $label.into()),+ }
            }
        }
    };
}

/// A value whose third-stop steps are the rows of a table.
macro_rules! steps {
    ($(#[$meta:meta])* $name:ident [$($label:literal),+ $(,)?]) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
        pub struct $name(u8);
        impl $name {
            const LABELS: &'static [&'static str] = &[$($label),+];
            pub(crate) const fn index(self) -> u16 {
                self.0 as u16
            }
            /// The step written `label`.
            pub fn named(label: &str) -> Option<Self> {
                Self::LABELS.iter().position(|step| *step == label).map(|index| Self(index as u8))
            }
        }
        impl Choice for $name {
            const ALL: &'static [Self] = &{
                let mut all = [Self(0); Self::LABELS.len()];
                let mut index = 0;
                while index < all.len() {
                    all[index] = Self(index as u8);
                    index += 1;
                }
                all
            };
            fn label(self) -> Label {
                Self::LABELS[usize::from(self.index())].into()
            }
        }
    };
}

steps! {
    Aperture ["F1.0", "F1.1", "F1.2", "F1.4", "F1.6", "F1.8", "F2.0", "F2.2", "F2.5", "F2.8", "F3.2", "F3.5", "F4.0", "F4.5",
        "F5.0", "F5.6", "F6.4", "F7.1", "F8.0", "F9.0", "F10", "F11", "F13", "F14", "F16", "F18", "F20", "F22"]
}
steps! {
    /// 30 seconds to 1/4000. Bulb is not in this version.
    ShutterSpeed ["30\"", "25\"", "20\"", "15\"", "13\"", "10\"", "8\"", "6\"", "5\"", "4\"", "3\"", "2.5\"", "2\"", "1.6\"",
        "1.3\"", "1\"", "1/1.3", "1/1.6", "1/2", "1/2.5", "1/3", "1/4", "1/5", "1/6", "1/8", "1/10", "1/13", "1/15", "1/20",
        "1/25", "1/30", "1/40", "1/50", "1/60", "1/80", "1/100", "1/125", "1/160", "1/200", "1/250", "1/320", "1/400",
        "1/500", "1/640", "1/800", "1/1000", "1/1250", "1/1600", "1/2000", "1/2500", "1/3200", "1/4000"]
}
steps! {
    Iso ["L100", "200", "250", "320", "400", "500", "640", "800", "1000", "1250", "1600", "2000", "2500", "3200", "4000", "5000",
        "6400", "H12800", "H25600"]
}

/// The decimal number in `label` from byte `at` on, times 100, without its other characters.
const fn hundredths(label: &str, mut at: usize) -> u32 {
    let text = label.as_bytes();
    let mut value = 0;
    let mut factor = 100;
    let mut fraction = false;
    while at < text.len() {
        match text[at] {
            b'.' => fraction = true,
            digit @ b'0'..=b'9' => {
                value = 10 * value + (digit - b'0') as u32;
                if fraction {
                    factor /= 10;
                }
            }
            _ => {}
        }
        at += 1;
    }
    value * factor
}

/// `hundredths` of every step's label.
macro_rules! numbers {
    ($name:ident) => {
        impl $name {
            const NUMBERS: [u32; Self::LABELS.len()] = {
                let mut numbers = [0; Self::LABELS.len()];
                let mut index = 0;
                while index < numbers.len() {
                    numbers[index] = hundredths(Self::LABELS[index], Self::number_from(Self::LABELS[index]));
                    index += 1;
                }
                numbers
            };
        }
    };
}
numbers!(Aperture);
numbers!(ShutterSpeed);
numbers!(Iso);

impl ShutterSpeed {
    const fn is_fraction(label: &str) -> bool {
        let text = label.as_bytes();
        text.len() > 2 && text[0] == b'1' && text[1] == b'/'
    }
    const fn number_from(label: &str) -> usize {
        if Self::is_fraction(label) { 2 } else { 0 }
    }
    /// As stock keeps it: 6000 is 1/60 and -250 is 2.5 seconds.
    pub(crate) const fn hundredths(self) -> i32 {
        let number = Self::NUMBERS[self.0 as usize] as i32;
        if Self::is_fraction(Self::LABELS[self.0 as usize]) { number } else { -number }
    }
}

impl Aperture {
    const fn number_from(_: &str) -> usize {
        0
    }
    pub(crate) const fn hundredths(self) -> u32 {
        Self::NUMBERS[self.0 as usize]
    }
}

impl Iso {
    const fn number_from(_: &str) -> usize {
        0
    }
    const WHOLE: [u32; Self::NUMBERS.len()] = {
        let mut whole = Self::NUMBERS;
        let mut index = 0;
        while index < whole.len() {
            whole[index] /= 100;
            index += 1;
        }
        whole
    };
    pub(crate) const fn number(self) -> u32 {
        Self::WHOLE[self.0 as usize]
    }
    /// The step at `index` from L100.
    pub(crate) const fn at(index: u8) -> Self {
        assert!((index as usize) < Self::LABELS.len());
        Self(index)
    }
}

/// An exposure or flash compensation, or a metered deviation, in thirds of a stop within the camera's two stops.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Stops(i8);

impl Stops {
    pub const LIMIT: i8 = 6;
    pub const ZERO: Self = Self(0);

    pub const fn from_thirds(thirds: i8) -> Option<Self> {
        if thirds >= -Self::LIMIT && thirds <= Self::LIMIT { Some(Self(thirds)) } else { None }
    }
    pub const fn thirds(self) -> i8 {
        self.0
    }
}

impl Choice for Stops {
    const ALL: &'static [Self] = &{
        let mut all = [Self(0); 2 * Self::LIMIT as usize + 1];
        let mut index = 0;
        while index < all.len() {
            all[index] = Self(index as i8 - Self::LIMIT);
            index += 1;
        }
        all
    };
    fn label(self) -> Label {
        let sign = match self.0 {
            0 => return "0".into(),
            1.. => "+",
            _ => "-",
        };
        let thirds = u32::from(self.0.unsigned_abs());
        let tenths = [".0", ".3", ".7"][(thirds % 3) as usize];
        Short::default().text(sign).number(thirds / 3).text(tenths).into()
    }
}

choices! { WhiteBalance {
    Auto => "AUTO", Custom => "CUSTOM", Fine => "DAYLIGHT", Shade => "SHADE", Fluorescent1 => "FLUOR 1", Fluorescent2 => "FLUOR 2",
    Fluorescent3 => "FLUOR 3", Incandescent => "INCAND",
} }
choices! {
    FocusMode {
        /// The movable point.
        Area => "AF-S",
        /// The camera picks among the points.
        Multi => "AF-S MULTI",
        Continuous => "AF-C", Manual => "MF",
    }
}
choices! { Metering { Multi => "MULTI", Spot => "SPOT", Average => "AVERAGE" } }
choices! {
    /// Any drive mode but single switches the flash off.
    Drive { Single => "SINGLE", ExposureBracket => "AE BKT", IsoBracket => "ISO BKT", FilmBracket => "FILM BKT", RangeBracket => "DR BKT" }
}
choices! { FlashMode { Auto => "AUTO", Forced => "ON", Suppressed => "OFF", Slow => "SLOW", Rear => "REAR" } }
choices! { DynamicRange { Auto => "AUTO", Dr100 => "100%", Dr200 => "200%", Dr400 => "400%" } }
choices! { FilmSimulation { Provia => "PROVIA", Velvia => "VELVIA", Astia => "ASTIA", Monochrome => "B&W", Sepia => "SEPIA" } }
choices! { ImageSize { Large => "L", Medium => "M", Small => "S" } }
choices! { Aspect { ThreeTwo => "3:2", Wide => "16:9", Square => "1:1" } }
choices! { JpegQuality { Fine => "FINE", Normal => "NORMAL" } }

/// The files one shot makes. A RAW file alone has no size or quality.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ImageFormat {
    Raw,
    Jpeg { size: ImageSize, aspect: Aspect, quality: JpegQuality, with_raw: bool },
}

impl ImageFormat {
    /// The five file choices at this size and aspect, as the editor lists them. RAW alone has neither and takes L 3:2.
    pub(crate) fn siblings(self) -> [Self; 5] {
        let (size, aspect) = match self { Self::Jpeg { size, aspect, .. } => (size, aspect), Self::Raw => (ImageSize::Large, Aspect::ThreeTwo) };
        let jpeg = |quality, with_raw| Self::Jpeg { size, aspect, quality, with_raw };
        [jpeg(JpegQuality::Fine, false), jpeg(JpegQuality::Normal, false), jpeg(JpegQuality::Fine, true), jpeg(JpegQuality::Normal, true), Self::Raw]
    }
    pub(crate) fn files(self) -> &'static str {
        match self {
            Self::Raw => "RAW",
            Self::Jpeg { quality: JpegQuality::Fine, with_raw: false, .. } => "FINE",
            Self::Jpeg { quality: JpegQuality::Fine, with_raw: true, .. } => "F+RAW",
            Self::Jpeg { quality: JpegQuality::Normal, with_raw: false, .. } => "NORMAL",
            Self::Jpeg { quality: JpegQuality::Normal, with_raw: true, .. } => "N+RAW",
        }
    }
    pub(crate) fn dimensions(self) -> Option<Label> {
        match self {
            Self::Raw => None,
            Self::Jpeg { size, aspect, .. } => Some(Short::default().text(size.label().as_str()).text(" ").text(aspect.label().as_str()).into()),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Sensitivity {
    Fixed(Iso),
    /// What the camera picked, once it has metered.
    Auto { picked: Option<Iso> },
}

/// What AUTO picks from: the default, raised up to the maximum when the shutter would be slower than `slowest`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AutoIso {
    default: Iso,
    maximum: Iso,
    slowest: ShutterSpeed,
}

impl AutoIso {
    /// A default above the maximum becomes the maximum, as in the owner's manual.
    pub fn new(default: Iso, maximum: Iso, slowest: ShutterSpeed) -> Self {
        Self { default: default.min(maximum), maximum, slowest }
    }
    pub(crate) fn label(self) -> Label {
        let short = |text: Short, label: Label| text.text(label.as_str());
        let range = short(short(Short::default(), self.default.label()).text("-"), self.maximum.label());
        short(range.text(" "), self.slowest.label()).into()
    }
}

/// A sensitivity with a dynamic range it allows: DR200 needs ISO 400 and DR400 ISO 800 (byte-read, `0xd52684`).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Gain {
    sensitivity: Sensitivity,
    range: DynamicRange,
}

/// The lowest sensitivity the dynamic range needs.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RangeNeeds(pub Iso);

impl Gain {
    /// AUTO's and SR+'s.
    pub const fn automatic(picked: Option<Iso>) -> Self {
        Self { sensitivity: Sensitivity::Auto { picked }, range: DynamicRange::Auto }
    }
    pub fn new(sensitivity: Sensitivity, range: DynamicRange) -> Result<Self, RangeNeeds> {
        const ISO_400: Iso = Iso::at(4);
        const ISO_800: Iso = Iso::at(7);
        let needed = match range {
            DynamicRange::Auto | DynamicRange::Dr100 => None,
            DynamicRange::Dr200 => Some(ISO_400),
            DynamicRange::Dr400 => Some(ISO_800),
        };
        match (needed, sensitivity) {
            (Some(needed), Sensitivity::Fixed(iso)) if iso < needed => Err(RangeNeeds(needed)),
            _ => Ok(Self { sensitivity, range }),
        }
    }
    pub const fn sensitivity(self) -> Sensitivity {
        self.sensitivity
    }
    pub const fn range(self) -> DynamicRange {
        self.range
    }
}
