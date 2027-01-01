//! The menu: groups of settings, and a list of rows in each.

use crate::state::{AutomaticProgram, Bank, BankAction, BankSlot, Settings, Shooting, Store};
use crate::values::{Aspect, Choice, ImageFormat, ImageSize, Stops};
use crate::entry_name::{EntryName, NamePlace};
use crate::adapter::{Corner, FocalLength, LensLength, DISTORTION, ILLUMINATION};
use crate::shift::{ColorShift, Shifted};
use crate::stored::{Change, Stored};
use settings_table::{self as table, PropertyId, StoredCode};
use ui_drawing::{Label, Short};
use xm1_clock_chip::calendar::{DateTime, LAST_YEAR};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Group {
    Exposure,
    Focus,
    Image,
    Drive,
    Flash,
    Lens,
    Display,
    Camera,
}

/// A line of a group's list.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Line {
    Setting(Row),
    Clock,
    /// The bank at C.
    Bank,
    /// Whether the card keeps the settings.
    Store,
    /// For the lens on the adapter.
    FocalLength,
    Shift(Shifted),
}

/// A setting with a list of values.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Row {
    AutoIsoLowest,
    AutoIsoHighest,
    AutoIsoShutter,
    FaceDetection,
    ManualFocusAssist,
    PeakingLevel,
    FocusRing,
    DistanceUnits,
    ImageSize,
    AspectRatio,
    Color,
    Sharpness,
    Highlights,
    Shadows,
    NoiseReduction,
    DateStamp,
    SelfTimer,
    ExposureBracket,
    IsoBracket,
    FilmBracket1,
    FilmBracket2,
    FilmBracket3,
    FlashStrength,
    RedEye,
    SaveOriginal,
    ShootWithoutLens,
    AdapterLens,
    Distortion,
    DarkCorners,
    Guidelines,
    Sunlight,
    AutoPowerOff,
}

/// Why a row's value cannot be changed now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowLocked {
    Automatic(AutomaticProgram),
    /// A raw file has one size.
    RawOnly,
    /// No place keeps the bank.
    NoBank,
    FixedLength,
}

/// How AUTO and SR+ treat a setting, from stock's table `0x79944c`.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Automatic {
    Free,
    AutoOnly,
    Never,
}

type Words = &'static [(StoredCode, &'static str)];

enum Values {
    /// In the order of the list.
    Named(Words),
    /// Thirds of a stop.
    Stops,
}

enum Source {
    One(PropertyId),
    /// Each lens on the adapter has its own.
    PerLens(&'static [PropertyId; 6]),
}

struct Specification {
    name: &'static str,
    property: Source,
    values: Values,
    automatic: Automatic,
}

macro_rules! words {
    ($setting:ident: $($code:ident $word:literal),+ $(,)?) => {
        (Source::One(table::$setting::ID), Values::Named(&[$((table::$setting::$code, $word)),+]))
    };
}

impl Group {
    pub const ALL: [Self; 8] = [Self::Exposure, Self::Focus, Self::Image, Self::Drive, Self::Flash, Self::Lens, Self::Display, Self::Camera];
    pub const COLUMNS: usize = 4;

    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Exposure => "EXPOSURE",
            Self::Focus => "FOCUS",
            Self::Image => "IMAGE",
            Self::Drive => "DRIVE",
            Self::Flash => "FLASH",
            Self::Lens => "LENS",
            Self::Display => "DISPLAY",
            Self::Camera => "CAMERA",
        }
    }
    pub(crate) const fn contents(self) -> &'static str {
        match self {
            Self::Exposure => "AUTO ISO",
            Self::Focus => "Faces, manual focus",
            Self::Image => "Size, color, tone",
            Self::Drive => "Self-timer, brackets",
            Self::Flash => "Strength, red eyes",
            Self::Lens => "Lenses on an adapter",
            Self::Display => "Guidelines, sunlight",
            Self::Camera => "Date, settings at C",
        }
    }
    pub const fn lines(self) -> &'static [Line] {
        use Line::Setting;
        match self {
            Self::Exposure => &[Setting(Row::AutoIsoLowest), Setting(Row::AutoIsoHighest), Setting(Row::AutoIsoShutter)],
            Self::Focus => &[
                Setting(Row::FaceDetection), Setting(Row::ManualFocusAssist), Setting(Row::PeakingLevel), Setting(Row::FocusRing),
                Setting(Row::DistanceUnits),
            ],
            Self::Image => &[
                Setting(Row::ImageSize), Setting(Row::AspectRatio), Setting(Row::Color), Setting(Row::Sharpness), Setting(Row::Highlights),
                Setting(Row::Shadows), Setting(Row::NoiseReduction), Line::Shift(Shifted::WhiteBalance),
            ],
            Self::Drive => &[
                Setting(Row::SelfTimer), Setting(Row::ExposureBracket), Setting(Row::IsoBracket), Setting(Row::FilmBracket1),
                Setting(Row::FilmBracket2), Setting(Row::FilmBracket3),
            ],
            Self::Flash => &[Setting(Row::FlashStrength), Setting(Row::RedEye), Setting(Row::SaveOriginal)],
            Self::Lens => &[
                Setting(Row::ShootWithoutLens), Setting(Row::AdapterLens), Line::FocalLength, Setting(Row::Distortion), Setting(Row::DarkCorners),
                Line::Shift(Shifted::Corner(Corner::TopLeft)), Line::Shift(Shifted::Corner(Corner::TopRight)),
                Line::Shift(Shifted::Corner(Corner::BottomLeft)), Line::Shift(Shifted::Corner(Corner::BottomRight)),
            ],
            Self::Display => &[Setting(Row::Guidelines), Setting(Row::Sunlight)],
            Self::Camera => &[Line::Clock, Line::Bank, Line::Store, Setting(Row::AutoPowerOff), Setting(Row::DateStamp)],
        }
    }
    fn index(self) -> usize {
        self as usize
    }
    /// `steps` on in reading order. It ends at the first and the last.
    pub fn along(self, steps: i8) -> Self {
        Self::ALL[self.index().saturating_add_signed(steps.into()).min(Self::ALL.len() - 1)]
    }
    /// The group a line above or below, or itself at the edge.
    pub fn across(self, lines: i8) -> Self {
        let to = self.index() as isize + isize::from(lines) * Self::COLUMNS as isize;
        usize::try_from(to).ok().and_then(|to| Self::ALL.get(to)).copied().unwrap_or(self)
    }
}

impl Line {
    pub fn locked(self, settings: &Settings) -> Option<RowLocked> {
        match (self, settings.shooting) {
            (Self::Setting(row), _) => row.locked(settings),
            (Self::Shift(Shifted::WhiteBalance), Shooting::Automatic { program, .. }) => Some(RowLocked::Automatic(program)),
            _ => None,
        }
    }
    pub fn group(self) -> Group {
        Group::ALL.into_iter().find(|group| group.lines().contains(&self)).unwrap_or(Group::Exposure)
    }
    /// `steps` down in the group. It ends at the first and the last.
    pub fn along(self, steps: i8) -> Self {
        let lines = self.group().lines();
        lines[self.index().saturating_add_signed(steps.into()).min(lines.len() - 1)]
    }
    pub(crate) fn index(self) -> usize {
        self.group().lines().iter().position(|line| *line == self).unwrap_or(0)
    }
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Setting(row) => row.specification().name,
            Self::Clock => "DATE AND TIME",
            Self::Bank => "SETTINGS AT C",
            Self::Store => "SAVE SETTINGS",
            Self::FocalLength => "LENS FOCAL LENGTH",
            Self::Shift(Shifted::WhiteBalance) => "WHITE BALANCE SHIFT",
            Self::Shift(Shifted::Corner(corner)) => match corner {
                Corner::TopLeft => "LENS COLOR, TOP LEFT",
                Corner::TopRight => "LENS COLOR, TOP RIGHT",
                Corner::BottomLeft => "LENS COLOR, BOTTOM LEFT",
                Corner::BottomRight => "LENS COLOR, BOTTOM RIGHT",
            },
        }
    }
}

impl Row {
    const fn specification(self) -> Specification {
        use Automatic::{AutoOnly, Free, Never};
        let (name, automatic, (property, values)) = match self {
            Self::AutoIsoLowest => ("AUTO ISO, LOWEST", Never, words! { auto_iso_default:
                ISO_200 "200", ISO_250 "250", ISO_320 "320", ISO_400 "400", ISO_500 "500", ISO_640 "640", ISO_800 "800", ISO_1000 "1000",
                ISO_1250 "1250", ISO_1600 "1600", ISO_2000 "2000", ISO_2500 "2500", ISO_3200 "3200", ISO_4000 "4000", ISO_5000 "5000", ISO_6400 "6400",
            }),
            Self::AutoIsoHighest => ("AUTO ISO, HIGHEST", Never, words! { auto_iso_maximum:
                ISO_400 "400", ISO_800 "800", ISO_1600 "1600", ISO_3200 "3200", ISO_6400 "6400",
            }),
            Self::AutoIsoShutter => ("AUTO ISO, SLOWEST SHUTTER", Never, words! { auto_iso_slowest_shutter:
                S_1_4 "1/4", S_1_8 "1/8", S_1_15 "1/15", S_1_30 "1/30", S_1_40 "1/40", S_1_60 "1/60", S_1_80 "1/80", S_1_100 "1/100", S_1_125 "1/125",
            }),
            Self::FaceDetection => ("FACE DETECTION", AutoOnly, words! { face_detection: OFF "OFF", ON "ON" }),
            Self::ManualFocusAssist => ("MANUAL FOCUS HELP", AutoOnly, words! { manual_focus_assist: STANDARD "OFF", PEAKING "PEAKING" }),
            Self::PeakingLevel => ("PEAKING LEVEL", AutoOnly, words! { focus_peaking_level: LOW "LOW", HIGH "HIGH" }),
            Self::FocusRing => ("FOCUS RING, NEAR TO FAR", Free, words! { focus_ring_direction: CLOCKWISE "CLOCKWISE", COUNTER_CLOCKWISE "COUNTERCLOCKWISE" }),
            Self::DistanceUnits => ("DISTANCES IN", Free, words! { focus_scale_units: METERS "METERS", FEET "FEET" }),
            Self::ImageSize => ("IMAGE SIZE", Free, words! { image_size: SMALL "S", MEDIUM "M", LARGE "L" }),
            Self::AspectRatio => ("ASPECT RATIO", Free, words! { image_aspect: THREE_TWO "3:2", SIXTEEN_NINE "16:9", SQUARE "1:1" }),
            Self::Color => ("COLOR", Never, words! { color: MINUS_2 "-2", MINUS_1 "-1", ZERO "0", PLUS_1 "+1", PLUS_2 "+2" }),
            Self::Sharpness => ("SHARPNESS", Never, words! { sharpness: MINUS_2 "-2", MINUS_1 "-1", ZERO "0", PLUS_1 "+1", PLUS_2 "+2" }),
            Self::Highlights => ("HIGHLIGHT TONE", Never, words! { highlight_tone: MINUS_2 "-2", MINUS_1 "-1", ZERO "0", PLUS_1 "+1", PLUS_2 "+2" }),
            Self::Shadows => ("SHADOW TONE", Never, words! { shadow_tone: MINUS_2 "-2", MINUS_1 "-1", ZERO "0", PLUS_1 "+1", PLUS_2 "+2" }),
            Self::NoiseReduction => ("NOISE REDUCTION", Never, words! { noise_reduction: MINUS_2 "-2", MINUS_1 "-1", ZERO "0", PLUS_1 "+1", PLUS_2 "+2" }),
            Self::DateStamp => ("DATE ON THE PICTURE", Free, words! { date_stamp: OFF "OFF", DATE "DATE", DATE_AND_TIME "DATE AND TIME" }),
            Self::SelfTimer => ("SELF-TIMER", Free, words! { self_timer: OFF "OFF", TWO_SECONDS "2 SEC", TEN_SECONDS "10 SEC" }),
            Self::ExposureBracket => ("EXPOSURE BRACKET STEP", Never, words! { exposure_bracket_step: THIRD "1/3", TWO_THIRDS "2/3", ONE "1" }),
            Self::IsoBracket => ("ISO BRACKET STEP", Never, words! { iso_bracket_step: THIRD "1/3", TWO_THIRDS "2/3", ONE "1" }),
            Self::FilmBracket1 => ("FILM BRACKET, 1ST PICTURE", Never, words! { film_bracket_1:
                PROVIA "PROVIA", VELVIA "VELVIA", ASTIA "ASTIA", MONOCHROME "B&W", SEPIA "SEPIA",
            }),
            Self::FilmBracket2 => ("FILM BRACKET, 2ND PICTURE", Never, words! { film_bracket_2:
                PROVIA "PROVIA", VELVIA "VELVIA", ASTIA "ASTIA", MONOCHROME "B&W", SEPIA "SEPIA",
            }),
            Self::FilmBracket3 => ("FILM BRACKET, 3RD PICTURE", Never, words! { film_bracket_3:
                PROVIA "PROVIA", VELVIA "VELVIA", ASTIA "ASTIA", MONOCHROME "B&W", SEPIA "SEPIA",
            }),
            Self::FlashStrength => ("FLASH STRENGTH", Never, (Source::One(table::flash_compensation::ID), Values::Stops)),
            Self::RedEye => ("RED EYE REMOVAL", Free, words! { red_eye_removal: OFF "OFF", ON "ON" }),
            Self::SaveOriginal => ("ALSO SAVE WITH RED EYES", Free, words! { save_original_image: OFF "OFF", ON "ON" }),
            Self::ShootWithoutLens => ("SHOOT WITHOUT LENS", Free, words! { shoot_without_lens: OFF "OFF", ON "ON" }),
            Self::AdapterLens => ("LENS ON THE ADAPTER", Free, words! { adapter_lens:
                LENS_1 "LENS 1", LENS_2 "LENS 2", LENS_3 "LENS 3", LENS_4 "LENS 4", LENS_5 "LENS 5", LENS_6 "LENS 6",
            }),
            Self::Distortion => ("LENS DISTORTION", Free, {
                use table::adapter_lens_1_distortion::*;
                const WORDS: Words = &[
                    (BARREL_STRONG, "BARREL, STRONG"), (BARREL_MEDIUM, "BARREL, MEDIUM"), (BARREL_WEAK, "BARREL, WEAK"), (OFF, "OFF"),
                    (PINCUSHION_WEAK, "PINCUSHION, WEAK"), (PINCUSHION_MEDIUM, "PINCUSHION, MEDIUM"), (PINCUSHION_STRONG, "PINCUSHION, STRONG"),
                ];
                (Source::PerLens(&DISTORTION), Values::Named(WORDS))
            }),
            Self::DarkCorners => ("LENS CORNERS, DARKER OR BRIGHTER", Free, {
                const WORDS: Words = &[
                    (StoredCode(10), "-5"), (StoredCode(9), "-4"), (StoredCode(8), "-3"), (StoredCode(7), "-2"), (StoredCode(6), "-1"), (StoredCode(5), "0"),
                    (StoredCode(4), "+1"), (StoredCode(3), "+2"), (StoredCode(2), "+3"), (StoredCode(1), "+4"), (StoredCode(0), "+5"),
                ];
                (Source::PerLens(&ILLUMINATION), Values::Named(WORDS))
            }),
            Self::Guidelines => ("GUIDELINES", Free, words! { framing_guideline: GRID_9 "3 x 3", GRID_24 "6 x 4", HD_FRAMING "HD FRAME" }),
            Self::Sunlight => ("SUNLIGHT MODE", Free, words! { sunlight_mode: OFF "OFF", ON "ON" }),
            Self::AutoPowerOff => ("AUTO POWER OFF", Free, words! { auto_power_off: TWO_MINUTES "2 MIN", FIVE_MINUTES "5 MIN", OFF "OFF" }),
        };
        Specification { name, property, values, automatic }
    }

    pub const fn property(self, settings: &Settings) -> PropertyId {
        match self.specification().property {
            Source::One(property) => property,
            Source::PerLens(properties) => properties[settings.adapter as usize],
        }
    }

    pub(crate) fn choices(self) -> impl Iterator<Item = (StoredCode, Label)> + Clone {
        let (words, stops): (Words, &'static [Stops]) = match self.specification().values {
            Values::Named(words) => (words, &[]),
            Values::Stops => (&[], Stops::ALL),
        };
        words.iter().map(|(code, word)| (*code, Label::from(*word))).chain(stops.iter().map(|stops| (stops.code(), stops.label())))
    }
    /// The word for a stored code. `None` for a code this version leaves out.
    pub(crate) fn word(self, code: StoredCode) -> Option<Label> {
        self.choices().find(|(choice, _)| *choice == code).map(|(_, word)| word)
    }
    /// The code `steps` on in the list. It ends at the first and the last, and a code left out becomes the first.
    pub fn moved(self, code: StoredCode, steps: i8) -> StoredCode {
        let last = self.choices().count() - 1;
        let to = self.choices().position(|(choice, _)| choice == code).map_or(0, |from| from.saturating_add_signed(steps.into()).min(last));
        self.choices().nth(to).map_or(code, |(choice, _)| choice)
    }

    pub fn locked(self, settings: &Settings) -> Option<RowLocked> {
        match (settings.shooting, self.specification().automatic) {
            (Shooting::Automatic { program, .. }, Automatic::Never)
            | (Shooting::Automatic { program: program @ AutomaticProgram::SceneRecognition, .. }, Automatic::AutoOnly) => {
                return Some(RowLocked::Automatic(program));
            }
            _ => {}
        }
        (matches!(self, Self::ImageSize | Self::AspectRatio) && settings.format == ImageFormat::Raw).then_some(RowLocked::RawOnly)
    }

    /// What setting `code` asks of the camera. `None` for a code this version leaves out.
    pub fn change(self, code: StoredCode, settings: &Settings) -> Option<RowChange> {
        let shape = |to: fn(ImageSize, Aspect, StoredCode) -> Option<(ImageSize, Aspect)>| match settings.format {
            ImageFormat::Jpeg { size, aspect, .. } => to(size, aspect, code).map(|(size, aspect)| RowChange::Shape(size, aspect)),
            ImageFormat::Raw => None,
        };
        match self {
            Self::ImageSize => shape(|_, aspect, code| Some((ImageSize::from_code(code)?, aspect))),
            Self::AspectRatio => shape(|size, _, code| Some((size, Aspect::from_code(code)?))),
            _ => self.word(code).map(|_| RowChange::Property(Change { property: self.property(settings), code })),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RowChange {
    Property(Change),
    /// Stock sets both with one row of its menu.
    Shape(ImageSize, Aspect),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClockField {
    Year,
    Month,
    Day,
    Hour,
    Minute,
}

impl ClockField {
    pub const ALL: [Self; 5] = [Self::Year, Self::Month, Self::Day, Self::Hour, Self::Minute];

    /// It ends at the first and the last.
    pub fn along(self, steps: i8) -> Self {
        Self::ALL[(self as usize).saturating_add_signed(steps.into()).min(Self::ALL.len() - 1)]
    }
    pub(crate) const fn name(self) -> &'static str {
        match self {
            Self::Year => "YEAR",
            Self::Month => "MONTH",
            Self::Day => "DAY",
            Self::Hour => "HOUR",
            Self::Minute => "MINUTE",
        }
    }
    /// `time` with this field `steps` on, from the last value to the first. A day the month does not have becomes its last.
    /// The clock then starts with a full minute.
    pub fn moved(self, time: DateTime, steps: i8) -> DateTime {
        let (first, values) = match self {
            Self::Year => (0, LAST_YEAR + 1),
            Self::Month => (1, 12),
            Self::Day => (1, 31),
            Self::Hour => (0, 24),
            Self::Minute => (0, 60),
        };
        let mut fields = time.fields();
        let field = &mut fields[self as usize];
        *field = first + (i16::from(*field - first) + i16::from(steps)).rem_euclid(values.into()) as u8;
        let [year, month, day, hour, minute, _] = fields;
        (1..=day).rev().find_map(|day| DateTime::new(year, month, day, hour, minute, 0)).unwrap_or(time)
    }
    pub(crate) fn value(self, time: DateTime) -> Label {
        let value = time.fields()[self as usize];
        match self {
            Self::Year => Short::default().number(2000 + u32::from(value)).into(),
            Self::Month => MONTHS[usize::from(value - 1)].into(),
            Self::Day => Short::default().number(value.into()).into(),
            Self::Hour | Self::Minute => Short::default().text(if value < 10 { "0" } else { "" }).number(value.into()).into(),
        }
    }
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

fn date(time: DateTime) -> Label {
    let [year, month, day, ..] = time.fields();
    Short::default().text(MONTHS[usize::from(month - 1)]).text(" ").number(day.into()).text(", ").number(2000 + u32::from(year)).into()
}

/// The one focused element of the menu.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MenuFocus {
    Group(Group),
    Line(Line),
    /// A row with the code it would set.
    Editing(Row, StoredCode),
    /// The time it would set.
    Clock(ClockField, DateTime),
    /// The list of the bank's entries.
    Bank(BankSlot),
    /// What it would do with an entry.
    BankAction(BankSlot, BankAction),
    /// The name under which it would save.
    BankName(BankSlot, EntryName, NamePlace),
    /// The question whether this card is to keep the settings, and the answer in focus.
    KeepSettings(bool),
    FocalLength(FocalLength),
    /// The shift it would set.
    Shift(Shifted, ColorShift),
}

/// The menu with the values of the open group.
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    pub focus: MenuFocus,
    lines: [Option<LineState>; Self::MOST_LINES],
    pub(crate) bank: Option<Bank>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LineState {
    pub line: Line,
    pub value: Option<Label>,
    pub locked: Option<RowLocked>,
}

impl Menu {
    const MOST_LINES: usize = 9;

    pub fn read(focus: MenuFocus, settings: &Settings, clock: Option<DateTime>, bank: Option<Bank>, store: Store, get: impl Fn(PropertyId) -> StoredCode) -> Self {
        let lines = match focus {
            MenuFocus::Group(_) | MenuFocus::Clock(..) | MenuFocus::Bank(_) | MenuFocus::BankAction(..) | MenuFocus::BankName(..) | MenuFocus::Shift(..)
            | MenuFocus::FocalLength(_) => &[],
            MenuFocus::Line(line) => line.group().lines(),
            MenuFocus::KeepSettings(_) => Line::Store.group().lines(),
            MenuFocus::Editing(row, _) => Line::Setting(row).group().lines(),
        };
        let state = |line: Line| match line {
            Line::Setting(row) => LineState { line, value: row.word(get(row.property(settings))), locked: row.locked(settings) },
            Line::Store => LineState { line, value: Some(store.words().into()), locked: None },
            Line::Clock => LineState { line, value: clock.map(date), locked: None },
            Line::Shift(of) => LineState { line, value: Some(ColorShift::read(of, settings, &get).words()), locked: line.locked(settings) },
            Line::FocalLength => match settings.adapter.length(&get) {
                LensLength::Fixed(length) => LineState { line, value: Some(length.words()), locked: Some(RowLocked::FixedLength) },
                LensLength::Chosen(length) => LineState { line, value: Some(length.words()), locked: None },
            },
            Line::Bank => LineState {
                line,
                value: bank.and_then(|bank| bank.current_name()).map(Label::from),
                locked: bank.is_none().then_some(RowLocked::NoBank),
            },
        };
        Self { focus, lines: core::array::from_fn(|index| lines.get(index).copied().map(state)), bank }
    }
    pub(crate) fn lines(&self) -> impl Iterator<Item = LineState> + '_ {
        self.lines.iter().flatten().copied()
    }
}

const _: () = {
    let mut group = 0;
    while group < Group::ALL.len() {
        assert!(Group::ALL[group].lines().len() <= Menu::MOST_LINES);
        group += 1;
    }
};
