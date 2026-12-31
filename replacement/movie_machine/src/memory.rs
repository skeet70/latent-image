//! What the recording task keeps for a clip. A word whose purpose is not identified carries its offset as its name.
use core::ptr::{read_volatile, write_volatile};

pub const RECORD: u32 = 0x0157_bdf0;
/// The state of the module that the machine belongs to.
const STAGE: *mut u16 = 0x0157_bd24 as *mut u16;
/// Pictures lost in this clip.
const LOST: *mut u32 = 0x0157_bde8 as *mut u32;

#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Word {
    /// The number of the clip's file. 0: another part of the task ends the work.
    File = 0x1e18,
    Word1e1c = 0x1e1c,
    /// The number of the picture that goes to the engine next, from 1.
    NextPicture = 0x81d4,
    /// The picture after which the clip ends.
    LastPicture = 0x81d8,
    /// Pictures that the sensor gives in a second, and that the file has.
    SensorRate = 0x81dc,
    FileRate = 0x81e0,
    Word81e4 = 0x81e4,
    /// The first word of the first picture's message.
    FirstPicture = 0x81e8,
    ThumbnailWork = 0x81ec,
    Thumbnail = 0x81f0,
    /// Bit 3 has come in one of the writer's answers.
    Word81f4 = 0x81f4,
    Layout = 0x17084,
    Turn = 0x17088,
    PictureCount = 0x1708c,
    ReferenceCount = 0x18e50,
    References = 0x18e54,
    /// Pictures that have come from the sensor.
    Arrived = 0x18e5c,
    /// The writer has a picture and has not answered.
    Coding = 0x18e60,
    LatestPicture = 0x18e68,
    LatestNumber = 0x18e6c,
    FirstCopyNumber = 0x18e70,
    SecondCopyNumber = 0x192b0,
    Word196f0 = 0x196f0,
    Request = 0x31d64,
    Word31d68 = 0x31d68,
}

#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Byte {
    Byte1f44 = 0x1f44,
    Byte1f45 = 0x1f45,
    Byte81d0 = 0x81d0,
    /// 2 once the first coded picture is no longer kept.
    FirstPictureKept = 0x81d1,
    SecondNoticed = 0x81d2,
    Byte18e64 = 0x18e64,
    Byte18e65 = 0x18e65,
}

pub fn read(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
pub fn write(address: u32, value: u32) { unsafe { write_volatile(address as *mut u32, value) } }
pub fn write_half(address: u32, value: u16) { unsafe { write_volatile(address as *mut u16, value) } }

impl Word {
    pub fn get(self) -> u32 { read(RECORD + self as u32) }
    pub fn set(self, value: u32) { write(RECORD + self as u32, value) }
}

impl Byte {
    fn at(self) -> *mut u8 { (RECORD + self as u32) as *mut u8 }
    pub fn get(self) -> u8 { unsafe { read_volatile(self.at()) } }
    pub fn set(self, value: u8) { unsafe { write_volatile(self.at(), value) } }
}

/// Copies words that do not overlap.
pub fn copy(to: u32, from: u32, words: u32) {
    for index in 0..words { write(to + 4 * index, read(from + 4 * index)); }
}

#[repr(u16)]
#[derive(Clone, Copy)]
pub enum Stage { AtRest = 0, Emptied = 3, Ending = 6 }
pub fn enter(stage: Stage) { unsafe { write_volatile(STAGE, stage as u16) } }

pub fn lost() -> u32 { unsafe { read_volatile(LOST) } }
pub fn set_lost(count: u32) { unsafe { write_volatile(LOST, count) } }

/// One of the task's records of a request under way.
#[derive(Clone, Copy)]
pub struct Work(pub u32);
impl Work {
    fn at(self, offset: u32) -> u32 { RECORD + 0x1a000 + 464 * self.0 + offset }
    pub fn settings_place(self) -> u32 { self.at(0x9f4) }
    pub fn request_place(self) -> u32 { self.at(0x9f0) }
    pub fn message_place(self) -> u32 { self.at(0x9f8) }
    pub fn notice(self) -> u32 { read(self.at(0xa04)) }
    pub fn seconds(self) -> u32 { read(self.at(0xa08)) }
    pub fn notice_value(self) -> u32 { read(self.at(0xa0c)) }
    pub fn marks(self) -> u32 { self.at(0xb60) }
    pub fn clear_times(self) {
        write(self.at(0xb80), 0);
        write(self.at(0xb84), 0);
    }
}

/// The settings that the picture under way was asked with.
#[derive(Clone, Copy)]
pub struct Settings(pub u32);
#[repr(u32)]
#[derive(Clone, Copy)]
pub enum Setting {
    Kind = 0x4ec,
    /// 1: 60 pictures a second. It also chooses the thumbnail's shape.
    Rate = 0x510,
    /// 1: a picture may go to the engine more than once.
    Repeats = 0x600,
    Word690 = 0x690,
    WithPlace = 0x167c,
    Selected = 0x220c,
}
impl Settings {
    pub fn get(self, setting: Setting) -> u32 { read(self.0 + setting as u32) }
    pub fn set(self, setting: Setting, value: u32) { write(self.0 + setting as u32, value) }
}

/// The picture formats of a clip with sound.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Kind { Hd, Vga, Full }
impl Kind {
    /// `None`: high-speed films, which our interface does not offer.
    pub fn of(settings: Settings) -> Option<Self> {
        match settings.get(Setting::Kind) {
            3 => Some(Self::Hd),
            4 => Some(Self::Vga),
            6 => Some(Self::Full),
            _ => None,
        }
    }
}
