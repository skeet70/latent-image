use core::num::NonZeroU8;
use input::{Dial, Direction};
use settings_table::{PropertyId, StoredCode};
use ui_screens::{Change, FocusArea};

/// What the interface asks stock's application task to do, where stock's own menus change the settings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Commit(Change),
    /// Steps of a dial, for the values whose choices depend on the lens or the metering.
    Turn { dial: Dial, direction: Direction, steps: NonZeroU8 },
    /// The three properties of the focus area in one step.
    SetFocusArea(FocusArea),
    OpenPlayback,
    OpenMenu,
}

const COMMIT: u32 = 0;
const TURN: u32 = 1;
const FOCUS: u32 = 2;
const PLAYBACK: u32 = 3;
const MENU: u32 = 4;

impl Request {
    pub fn words(self) -> [u32; 2] {
        match self {
            Self::Commit(change) => [COMMIT, u32::from(change.property.0) << 16 | u32::from(change.code.0)],
            Self::Turn { dial, direction, steps } => {
                [TURN, u32::from(dial == Dial::Sub) << 9 | u32::from(direction == Direction::Right) << 8 | u32::from(steps.get())]
            }
            Self::SetFocusArea(area) => {
                [FOCUS, area.stored().iter().fold(0, |word, change| word << 8 | u32::from(change.code.0))]
            }
            Self::OpenPlayback => [PLAYBACK, 0],
            Self::OpenMenu => [MENU, 0],
        }
    }

    pub fn from_words([kind, word]: [u32; 2]) -> Option<Self> {
        Some(match kind {
            COMMIT => Self::Commit(Change { property: PropertyId((word >> 16) as u16), code: StoredCode(word as u16) }),
            TURN => Self::Turn {
                dial: if word & 1 << 9 != 0 { Dial::Sub } else { Dial::Main },
                direction: if word & 1 << 8 != 0 { Direction::Right } else { Direction::Left },
                steps: NonZeroU8::new(word as u8)?,
            },
            FOCUS => {
                use settings_table::{focus_area_size, focus_point_x, focus_point_y};
                Self::SetFocusArea(FocusArea::read(|property| StoredCode(u16::from(match property {
                    focus_point_x::ID => (word >> 16) as u8,
                    focus_point_y::ID => (word >> 8) as u8,
                    focus_area_size::ID => word as u8,
                    _ => u8::MAX,
                })))?)
            }
            PLAYBACK => Self::OpenPlayback,
            MENU => Self::OpenMenu,
            _ => return None,
        })
    }
}
