//! The codes stock posts to its application task for the keys, the dials and the shutter button
//! (`reports/input-map-150.md`).

use core::num::NonZeroU8;
use input::{Dial, Direction, FlashLever, InputKind, Key, KeyChange, ModePosition, Shutter};

/// A message code of stock's application task.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StockCode(pub u32);

const REPEATED: u32 = 0x40;
const RELEASED: u32 = 0x80;
const MENU_OK: u32 = 0x01;
const RIGHT: u32 = 0x05;
const PLAY: u32 = 0x0b;
const SUB_DIAL: u32 = 0x2b;

fn key(code: u32) -> Option<Key> {
    Some(match code {
        MENU_OK => Key::MenuOk,
        0x02 => Key::Up,
        0x03 => Key::Down,
        0x04 => Key::Left,
        RIGHT => Key::Right,
        0x09 => Key::DispBack,
        PLAY => Key::Play,
        0x28 => Key::Fn,
        SUB_DIAL => Key::SubDial,
        0x32 => Key::Q,
        0x34 => Key::Movie,
        _ => return None,
    })
}

impl StockCode {
    pub const PLAY_PRESSED: Self = Self(PLAY);
    pub const PLAY_RELEASED: Self = Self(PLAY | RELEASED);
    pub const RIGHT_PRESSED: Self = Self(RIGHT);
    pub const RIGHT_RELEASED: Self = Self(RIGHT | RELEASED);
    pub const SUB_DIAL_PUSHED: Self = Self(SUB_DIAL);
    pub const SUB_DIAL_RELEASED: Self = Self(SUB_DIAL | RELEASED);
    pub const MENU_PRESSED: Self = Self(MENU_OK);
    pub const MENU_RELEASED: Self = Self(MENU_OK | RELEASED);

    /// One step of a dial.
    const fn step(dial: Dial, direction: Direction) -> Self {
        Self(match (dial, direction) {
            (Dial::Main, Direction::Right) => 0x1d,
            (Dial::Main, Direction::Left) => 0x1e,
            (Dial::Sub, Direction::Left) => 0x2c,
            (Dial::Sub, Direction::Right) => 0x2d,
        })
    }

    /// `None` for a message that comes from no control of 0.1.
    pub fn input(self) -> Option<InputKind> {
        if let Some(mode) = self.mode() {
            return Some(InputKind::Mode(mode));
        }
        for dial in [Dial::Main, Dial::Sub] {
            for direction in [Direction::Left, Direction::Right] {
                if self == Self::step(dial, direction) {
                    return Some(InputKind::Turn { dial, direction, steps: NonZeroU8::MIN });
                }
            }
        }
        Some(match self.0 {
            0x07 => InputKind::Shutter(Shutter::HalfPressed),
            0x08 => InputKind::Shutter(Shutter::FullPressed),
            0x88 => InputKind::Shutter(Shutter::FullReleased),
            0x87 => InputKind::Shutter(Shutter::HalfReleased),
            0x1c => InputKind::Flash(FlashLever::Raised),
            0x9c => InputKind::Flash(FlashLever::Lowered),
            code => {
                let change = match code & (REPEATED | RELEASED) {
                    0 => KeyChange::Pressed,
                    REPEATED => KeyChange::Repeated,
                    RELEASED => KeyChange::Released,
                    _ => return None,
                };
                InputKind::Key(key(code & !(REPEATED | RELEASED))?, change)
            }
        })
    }

    pub const fn mode(self) -> Option<ModePosition> {
        Some(match self.0 {
            0x302 => ModePosition::Auto,
            0x304 => ModePosition::Scene,
            0x306 => ModePosition::SrAuto,
            0x307 => ModePosition::Portrait,
            0x308 => ModePosition::Landscape,
            0x309 => ModePosition::Sport,
            0x30e => ModePosition::Program,
            0x30f => ModePosition::Shutter,
            0x310 => ModePosition::Aperture,
            0x312 => ModePosition::Manual,
            0x317 => ModePosition::Custom,
            0x31c => ModePosition::Advanced,
            _ => return None,
        })
    }
}
