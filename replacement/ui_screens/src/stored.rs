//! The values' codes in the shared table of settings (`replacement/settings_table`), which also says what is offered.

use crate::edit::Effect;
use crate::state::{AreaSize, Editor, Exposure, FocusArea, IsoChoice, Settings, Shooting};
use crate::values::*;
use settings_table::{self as table, PropertyId, Setting, StoredCode};

/// A value the property service keeps as one code.
pub trait Stored: Choice {
    const SETTING: Setting;
    fn code(self) -> StoredCode;

    /// Whether the screens offer it. The table's codes are those that the settings store keeps.
    fn is_offered(self) -> bool {
        Self::SETTING.allows(self.code())
    }
    /// `None` for a code this version leaves out.
    fn from_code(code: StoredCode) -> Option<Self> {
        offered().find(|value: &Self| value.code() == code)
    }
}

/// The choices the screens offer, in the order of the editors.
pub(crate) fn offered<T: Stored>() -> impl Iterator<Item = T> + Clone {
    T::ALL.iter().copied().filter(|value| value.is_offered())
}

macro_rules! stored {
    ($name:ident in $setting:ident { $($variant:ident = $code:expr),+ $(,)? }) => {
        impl Stored for $name {
            const SETTING: Setting = table::$setting::SETTING;
            fn code(self) -> StoredCode {
                use table::$setting::*;
                match self { $(Self::$variant => $code),+ }
            }
        }
    };
}

impl Stored for WhiteBalance {
    const SETTING: Setting = table::white_balance::SETTING;
    fn code(self) -> StoredCode {
        use table::white_balance::*;
        match self {
            Self::Auto => AUTO,
            Self::Custom => CUSTOM,
            Self::Fine => FINE,
            Self::Shade => SHADE,
            Self::Fluorescent1 => FLUORESCENT_1,
            Self::Fluorescent2 => FLUORESCENT_2,
            Self::Fluorescent3 => FLUORESCENT_3,
            Self::Incandescent => INCANDESCENT,
        }
    }
    /// The measurement is lost at switch-off.
    fn is_offered(self) -> bool {
        self == Self::Custom || Self::SETTING.allows(self.code())
    }
}
stored! { FocusMode in focus_mode { Area = AREA, Multi = MULTI, Continuous = CONTINUOUS, Manual = MANUAL } }
stored! { Metering in metering { Multi = MULTI, Spot = SPOT, Average = AVERAGE } }
stored! { Drive in drive {
    Single = SINGLE, ExposureBracket = EXPOSURE_BRACKET, IsoBracket = ISO_BRACKET, FilmBracket = FILM_BRACKET, RangeBracket = RANGE_BRACKET,
} }
stored! { FlashMode in flash_mode { Auto = AUTO, Forced = FORCED, Suppressed = SUPPRESSED, Slow = SLOW, Rear = REAR } }
stored! { DynamicRange in dynamic_range { Auto = AUTO, Dr100 = DR100, Dr200 = DR200, Dr400 = DR400 } }
stored! { FilmSimulation in film_simulation { Provia = PROVIA, Velvia = VELVIA, Astia = ASTIA, Monochrome = MONOCHROME, Sepia = SEPIA } }
stored! { ImageSize in image_size { Large = LARGE, Medium = MEDIUM, Small = SMALL } }
stored! { Aspect in image_aspect { ThreeTwo = THREE_TWO, Wide = SIXTEEN_NINE, Square = SQUARE } }

impl Stored for Iso {
    const SETTING: Setting = table::iso::SETTING;
    fn code(self) -> StoredCode {
        use table::iso::*;
        match self.number() {
            100 => L100,
            12_800 => H12800,
            25_600 => H25600,
            _ => StoredCode(ISO_200.0 + self.index() - 1),
        }
    }
}

/// S and M have a property each, with the same codes.
impl Stored for ShutterSpeed {
    const SETTING: Setting = table::shutter_manual::SETTING;
    fn code(self) -> StoredCode {
        StoredCode(table::shutter_manual::FIRST.0 + self.index())
    }
}

/// A and M have a property each, with the same codes.
impl Stored for Aperture {
    const SETTING: Setting = table::aperture_manual::SETTING;
    fn code(self) -> StoredCode {
        StoredCode(self.hundredths() as u16)
    }
}

/// Exposure and flash compensation have a property each, with the same codes.
impl Stored for Stops {
    const SETTING: Setting = table::exposure_compensation::SETTING;
    fn code(self) -> StoredCode {
        StoredCode(table::exposure_compensation::FIRST.0 + (self.thirds() + Self::LIMIT) as u16)
    }
}

impl Sensitivity {
    /// `fixed` and `iso` are the codes of `0x146` and `0x141`. Under AUTO the second holds the limit.
    pub fn from_codes(fixed: StoredCode, iso: StoredCode) -> Option<Self> {
        match fixed {
            table::iso_is_fixed::AUTO => Some(Self::Auto { picked: None }),
            table::iso_is_fixed::FIXED => Iso::from_code(iso).map(Self::Fixed),
            _ => None,
        }
    }
}

impl AutoIso {
    /// The code of `0x141` for AUTO with this maximum.
    fn limit_code(self) -> StoredCode {
        use table::iso::*;
        match self.maximum().number() {
            ..=400 => AUTO_400,
            ..=800 => AUTO_800,
            ..=1600 => AUTO_1600,
            ..=3200 => AUTO_3200,
            _ => AUTO_6400,
        }
    }
}

impl ImageFormat {
    pub fn from_codes(files: StoredCode, size: StoredCode, aspect: StoredCode) -> Option<Self> {
        use table::image_quality::*;
        let (quality, with_raw) = match files {
            RAW => return Some(Self::Raw),
            FINE => (JpegQuality::Fine, false),
            NORMAL => (JpegQuality::Normal, false),
            FINE_RAW => (JpegQuality::Fine, true),
            NORMAL_RAW => (JpegQuality::Normal, true),
            _ => return None,
        };
        Some(Self::Jpeg { size: ImageSize::from_code(size)?, aspect: Aspect::from_code(aspect)?, quality, with_raw })
    }
    fn files_code(self) -> StoredCode {
        use table::image_quality::*;
        match self {
            Self::Raw => RAW,
            Self::Jpeg { quality: JpegQuality::Fine, with_raw: false, .. } => FINE,
            Self::Jpeg { quality: JpegQuality::Normal, with_raw: false, .. } => NORMAL,
            Self::Jpeg { quality: JpegQuality::Fine, with_raw: true, .. } => FINE_RAW,
            Self::Jpeg { quality: JpegQuality::Normal, with_raw: true, .. } => NORMAL_RAW,
        }
    }
}

impl AreaSize {
    const ALL: [Self; 5] = [Self::Percent50, Self::Percent75, Self::Percent100, Self::Percent125, Self::Percent150];
}

/// Stock counts the rows from the bottom.
impl FocusArea {
    pub fn read(get: impl Fn(PropertyId) -> StoredCode) -> Option<Self> {
        let cell = |id| u8::try_from(get(id).0).ok();
        let size = AreaSize::ALL.get(usize::from(get(table::focus_area_size::ID).0))?;
        Self::new(cell(table::focus_point_x::ID)?, (Self::CELLS - 1).checked_sub(cell(table::focus_point_y::ID)?)?, *size)
    }
    /// The three properties that hold it: column, row and size.
    pub fn stored(self) -> [Change; 3] {
        let change = |property, code: u8| Change { property, code: StoredCode(code.into()) };
        [
            change(table::focus_point_x::ID, self.column()),
            change(table::focus_point_y::ID, Self::CELLS - 1 - self.row()),
            change(table::focus_area_size::ID, self.size as u8),
        ]
    }
}

/// One property to commit. The commit also sets the property's companions.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Change {
    pub property: PropertyId,
    pub code: StoredCode,
}

/// The commits that apply a value, in their order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Changes([Option<Change>; 2]);

impl Changes {
    pub fn iter(&self) -> impl Iterator<Item = Change> + '_ {
        self.0.iter().flatten().copied()
    }
}

impl Settings {
    /// What applying `value` commits. Nothing for an entry of the bank, which is a record and not a property.
    pub fn changes(&self, value: Editor, effect: Effect) -> Changes {
        fn of<T: Stored>(value: T) -> Option<Change> {
            at(T::SETTING.id, value)
        }
        fn at(property: PropertyId, value: impl Stored) -> Option<Change> {
            Some(Change { property, code: value.code() })
        }
        let manual = matches!(self.shooting, Shooting::Dial(Exposure::Manual { .. }) | Shooting::Custom { exposure: Exposure::Manual { .. }, .. });
        let before = match effect {
            Effect::Alone => None,
            Effect::LowersRange(range) => of(range),
        };
        let change = match value {
            Editor::Bank(_) => None,
            Editor::WhiteBalance(value) => of(value),
            Editor::Focus(value) => of(value),
            Editor::Aperture(value) => at(if manual { table::aperture_manual::ID } else { table::aperture_priority::ID }, value),
            Editor::Shutter(value) => at(if manual { table::shutter_manual::ID } else { table::shutter_priority::ID }, value),
            Editor::Sensitivity(IsoChoice::Fixed(iso)) => of(iso),
            Editor::Sensitivity(IsoChoice::Auto) => self.auto_iso.map(|auto| Change { property: table::iso::ID, code: auto.limit_code() }),
            Editor::Exposure(value) => of(value),
            Editor::Metering(value) => of(value),
            Editor::Drive(value) => of(value),
            Editor::Flash(value) => of(value),
            Editor::DynamicRange(value) => of(value),
            Editor::Film(value) => of(value),
            Editor::Format(format) => Some(Change { property: table::image_quality::ID, code: format.files_code() }),
        };
        Changes([before, change])
    }
}
