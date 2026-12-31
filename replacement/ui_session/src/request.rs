use settings_table::{PropertyId, StoredCode};
use ui_screens::{Aspect, BankAction, BankSlot, Change, Counter, DateTime, FocusArea, ImageSize, Stored};

/// What the interface asks stock's application task to do, where stock's own menus change the settings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Commit(Change),
    /// A code of the shutter speed of S and M.
    SetShutter(StoredCode),
    /// Steps in the list of the lens in use, towards the higher f-number if positive.
    StepAperture(i8),
    /// Steps along the pairs of shutter speed and aperture that P allows.
    ShiftProgram(i8),
    /// The three properties of the focus area in one step.
    SetFocusArea(FocusArea),
    SetPictureShape(ImageSize, Aspect),
    SetClock(DateTime),
    /// Loads an entry of the bank at C.
    UseEntry(BankSlot),
    ChangeBank(BankSlot, BankAction),
    OpenPlayback,
    OpenMenu,
    /// Stock's list, as its RIGHT key opens it.
    OpenWhiteBalances,
    /// OK on stock's screen.
    PressOk,
}

const COMMIT: u32 = 0;
const SHUTTER: u32 = 1;
const FOCUS: u32 = 2;
const PLAYBACK: u32 = 3;
const MENU: u32 = 4;
const APERTURE: u32 = 5;
const SHIFT: u32 = 6;
const SHAPE: u32 = 7;
const CLOCK: u32 = 8;
const USE_ENTRY: u32 = 9;
const SAVE_ENTRY: u32 = 10;
const DEFAULT_ENTRY: u32 = 11;
const CLEAR_ENTRY: u32 = 12;
const WHITE_BALANCES: u32 = 13;
const OK: u32 = 14;

impl Request {
    pub fn words(self) -> [u32; 2] {
        match self {
            Self::Commit(change) => [COMMIT, u32::from(change.property.0) << 16 | u32::from(change.code.0)],
            Self::SetShutter(code) => [SHUTTER, code.0.into()],
            Self::StepAperture(steps) => [APERTURE, i32::from(steps) as u32],
            Self::ShiftProgram(steps) => [SHIFT, i32::from(steps) as u32],
            Self::SetFocusArea(area) => {
                [FOCUS, area.stored().iter().fold(0, |word, change| word << 8 | u32::from(change.code.0))]
            }
            Self::SetPictureShape(size, aspect) => [SHAPE, u32::from(size.code().0) << 16 | u32::from(aspect.code().0)],
            Self::SetClock(time) => [CLOCK, time.counter().seconds()],
            Self::UseEntry(slot) => [USE_ENTRY, slot.index().into()],
            Self::ChangeBank(slot, action) => {
                let kind = match action { BankAction::Save => SAVE_ENTRY, BankAction::MakeDefault => DEFAULT_ENTRY, BankAction::Clear => CLEAR_ENTRY };
                [kind, slot.index().into()]
            }
            Self::OpenPlayback => [PLAYBACK, 0],
            Self::OpenMenu => [MENU, 0],
            Self::OpenWhiteBalances => [WHITE_BALANCES, 0],
            Self::PressOk => [OK, 0],
        }
    }

    pub fn from_words([kind, word]: [u32; 2]) -> Option<Self> {
        Some(match kind {
            COMMIT => Self::Commit(Change { property: PropertyId((word >> 16) as u16), code: StoredCode(word as u16) }),
            SHUTTER => Self::SetShutter(StoredCode(word as u16)),
            APERTURE => Self::StepAperture(word as i8),
            SHIFT => Self::ShiftProgram(word as i8),
            FOCUS => {
                use settings_table::{focus_area_size, focus_point_x, focus_point_y};
                Self::SetFocusArea(FocusArea::read(|property| StoredCode(u16::from(match property {
                    focus_point_x::ID => (word >> 16) as u8,
                    focus_point_y::ID => (word >> 8) as u8,
                    focus_area_size::ID => word as u8,
                    _ => u8::MAX,
                })))?)
            }
            SHAPE => Self::SetPictureShape(ImageSize::from_code(StoredCode((word >> 16) as u16))?, Aspect::from_code(StoredCode(word as u16))?),
            CLOCK => Self::SetClock(Counter::new(word)?.into()),
            USE_ENTRY => Self::UseEntry(BankSlot::new(word as u8)?),
            SAVE_ENTRY => Self::ChangeBank(BankSlot::new(word as u8)?, BankAction::Save),
            DEFAULT_ENTRY => Self::ChangeBank(BankSlot::new(word as u8)?, BankAction::MakeDefault),
            CLEAR_ENTRY => Self::ChangeBank(BankSlot::new(word as u8)?, BankAction::Clear),
            PLAYBACK => Self::OpenPlayback,
            MENU => Self::OpenMenu,
            WHITE_BALANCES => Self::OpenWhiteBalances,
            OK => Self::PressOk,
            _ => return None,
        })
    }
}
