//! What the owned interface asks for, and the state it reads.

use crate::erase::{Progress, Target};
use crate::{Tag, ZoomKey, ZoomMarks};
use xm1_player::session::{DecodeFailure, Failure, ReadFailure};
use xm1_player::view::Grid;
use xm1_player::zoom::Direction;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// To the next or the last picture, over the ends of the card.
    Step(i32),
    /// The selection moves by the steps and stops at the ends.
    Page(Grid, i32),
    /// The selected picture alone.
    Single,
    Zoom(ZoomKey),
    Details(bool),
    Erase(Target),
    /// The number of the `Erase` command it answers.
    EraseConfirmed(Tag),
    StopErasing,
}

impl Command {
    pub fn of(kind: u32, argument: u32) -> Option<Self> {
        Some(match kind {
            0 => Self::Step(argument as i32),
            1 => Self::Page(Grid::Nine, argument as i32),
            2 => Self::Page(Grid::Hundred, argument as i32),
            3 => Self::Single,
            4 => Self::Zoom(ZoomKey::Closer),
            5 => Self::Zoom(ZoomKey::Farther),
            6 => Self::Zoom(ZoomKey::FocusPoint),
            7 => Self::Zoom(ZoomKey::Move(match argument {
                0 => Direction::Up,
                1 => Direction::Down,
                2 => Direction::Right,
                3 => Direction::Left,
                _ => return None,
            })),
            8 => Self::Details(argument != 0),
            9 => Self::Erase(match argument {
                0 => Target::Shown,
                1 => Target::All,
                _ => return None,
            }),
            10 => Self::EraseConfirmed(Tag(argument)),
            11 => Self::StopErasing,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Screen {
    Nothing = 0,
    Loading = 1,
    Preview = 2,
    Photo = 3,
    Page = 4,
    CannotDisplay = 5,
    NoPictures = 6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Reason {
    None = 0,
    NoCard = 1,
    File = 2,
    Damaged = 3,
    TooLarge = 4,
    Unsupported = 5,
    NoAnswer = 6,
    /// Until the camera starts again.
    DeviceLost = 7,
    Display = 8,
}

impl From<Failure> for Reason {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Read(ReadFailure::NoCard) => Self::NoCard,
            Failure::Read(ReadFailure::File) => Self::File,
            Failure::Decode(DecodeFailure::Damaged) => Self::Damaged,
            Failure::Decode(DecodeFailure::TooLarge) => Self::TooLarge,
            Failure::Request(_) => Self::Unsupported,
            Failure::NoAnswer(_) => Self::NoAnswer,
            Failure::Unusable(_) => Self::DeviceLost,
            Failure::Display => Self::Display,
        }
    }
}

/// The low bits of the byte at `+0x7c` of stock's picture record: 1 a JPEG, 4 a RAF, both for a pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Kind(pub u8);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Name {
    pub folder: u16,
    pub file: u16,
    /// Eight characters, a point and three more; zero behind the end.
    pub text: [u8; 12],
    pub kind: Kind,
}

impl Kind {
    pub fn is_pair(self) -> bool {
        self.0 & 5 == 5
    }
}

impl Name {
    pub const NONE: Self = Self { folder: 0, file: 0, text: [0; 12], kind: Kind(0) };
}

/// Offsets are the interface's contract; `VERSION` grows with a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct State {
    /// The number of the last command taken.
    pub command: u32,
    pub screen: Screen,
    pub reason: Reason,
    pub pictures: u32,
    /// Of the picture shown or selected, from 0.
    pub place: u32,
    pub name: Name,
    pub zoom: ZoomMarks,
    /// Cells of the page's grid, 0 without a page.
    pub cells: u32,
    /// The place of the page's first picture.
    pub first: u32,
    /// Bit n: cell n cannot be shown.
    pub failed: [u32; 4],
    /// The block behind `Exif\0\0`, 0 for none.
    pub exif: u32,
    pub exif_bytes: u32,
    /// Four histograms of 256 words, luma, red, green and blue, then a bit for each blown pair of pixels; 0 for none.
    pub measured: u32,
    /// Stays until the next command.
    pub erase: Progress,
}

const _: () = assert!(core::mem::offset_of!(State, erase) + 8 == 0x58);

/// Stock's code lies at the place in an image without the player.
pub const VERSION: u32 = u32::from_le_bytes(*b"PLY2");

impl State {
    pub const NOTHING: Self = Self {
        command: 0,
        screen: Screen::Nothing,
        reason: Reason::None,
        pictures: 0,
        place: 0,
        name: Name::NONE,
        zoom: ZoomMarks { level: 0, levels: 0, moves: [0; 4] },
        cells: 0,
        first: 0,
        failed: [0; 4],
        exif: 0,
        exif_bytes: 0,
        measured: 0,
        erase: Progress::NONE,
    };

    /// A picture or a page starts to load.
    pub fn load(&mut self) {
        *self = Self { command: self.command, screen: Screen::Loading, pictures: self.pictures, place: self.place, name: self.name, erase: self.erase, ..Self::NOTHING };
    }
}

/// A command with the interface's number for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Numbered(pub Tag, pub Command);
