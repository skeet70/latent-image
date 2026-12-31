use crate::shared::{Callback, Shared};

/// The link's number for a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Number(pub(crate) u16);

/// One word to the lens. The link adds sequence and checksum.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Command(pub(crate) u32);
impl Command {
    pub(crate) const fn new(id: u16, value: u16) -> Self { Self((id as u32) << 6 | (value as u32) << 16) }
    pub(crate) const fn plain(id: u16) -> Self { Self::new(id, 0) }
}

/// The payload of a request that sends commands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Commands { pub(crate) caller: Callback, commands: [Command; 10], count: u32 }
impl Commands {
    pub(crate) fn new<const COUNT: usize>(caller: Callback, commands: [Command; COUNT]) -> Self {
        let mut words = [Command(0); 10];
        for (word, command) in words.iter_mut().zip(commands) { *word = command; }
        Self { caller, commands: words, count: COUNT as u32 }
    }
}
const _: () = assert!(core::mem::size_of::<Commands>() == 0x30);

fn bit(byte: u8, at: u32) -> u16 { u16::from(byte & 1) << at }

/// What accompanies a question for a value.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Question { place: u8, high: u8, low: u8 }
impl Question {
    pub(crate) fn wide(self) -> u16 { u16::from(self.place) << 8 | bit(self.high, 4) | bit(self.low, 0) }
    pub(crate) fn narrow(self) -> u16 { Self { place: self.place & 0xf, ..self }.wide() }
}

/// The page exchange a request announces.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Announced { page: u16, unused_2: u16, exponent: u32, checked: u8 }
impl Announced {
    pub(crate) fn value(self) -> u16 { self.page & 0x7ff | (self.exponent as u16 & 0xf) << 11 | bit(self.checked, 15) }
}

/// Two switches in one request, in stock's order of bytes.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Pair { pub(crate) first: u8, pub(crate) second: u8 }
impl Pair {
    pub(crate) fn first_low(self) -> u16 { bit(self.first, 0) | bit(self.second, 1) }
    pub(crate) fn second_low(self) -> u16 { bit(self.second, 0) | bit(self.first, 1) }
    pub(crate) fn switch_and_count(self) -> u16 { bit(self.first, 15) | u16::from(self.second & 0x7f) }
}

/// Lenses from this version on take the drive's class in four bits.
const WIDE_CLASS_VERSION: u16 = 200;
/// The focus group's drive, request `0x721d`. The target is a place, not a distance.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Drive {
    pub(crate) speed: u16,
    pub(crate) first: u8,
    pub(crate) second: u8,
    pub(crate) third: u8,
    pub(crate) fourth: u8,
    pub(crate) class: u8,
    pub(crate) unused_7: u8,
    pub(crate) target: i16,
}
impl Drive {
    pub(crate) fn commands(self, caller: Callback, version: u16) -> Commands {
        let class = u16::from(self.class);
        let class = if version >= WIDE_CLASS_VERSION { (class & 0xf) << 4 } else if class < 3 { class << 14 } else { 0 };
        let how = bit(self.first, 0) | bit(self.second, 1) | bit(self.third, 8) | u16::from(self.fourth & 3) << 12 | class;
        Commands::new(caller, [Command::new(0x54, self.speed & 0x7fff), Command::new(0x55, how), Command::new(0x56, self.target as u16)])
    }
}

/// The aperture's drive, request `0x7222`.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Aperture { pub(crate) speed: u16, pub(crate) first: u8, pub(crate) second: u8, pub(crate) third: u8, pub(crate) fourth: u8, pub(crate) target: u16 }
impl Aperture {
    pub(crate) fn commands(self, caller: Callback) -> Commands {
        let how = bit(self.first, 15) | bit(self.second, 13) | bit(self.third, 14) | bit(self.fourth, 12) | self.target & 0xfff;
        Commands::new(caller, [Command::new(0x61, self.speed & 0x7fff), Command::new(0x62, how)])
    }
}

#[repr(transparent)]
pub(crate) struct Count(Shared<u16>);
impl Count { pub(crate) fn count(&self) { self.0.set(self.0.get().saturating_add(1)); } }
/// A request the camera never sends, and who asked for it last.
#[repr(C)]
pub(crate) struct Refused { count: Count, task: Shared<u16> }
impl Refused {
    pub(crate) fn note(&self, task: u32) {
        self.count.count();
        self.task.set(task as u16);
    }
}
/// Counts since the watch began, in three words of its memory that nothing else uses.
#[repr(C)]
pub(crate) struct Moves {
    pub(crate) refused_7241: Refused,
    pub(crate) refused_7242: Refused,
    pub(crate) focus_drives: Count,
    pub(crate) aperture_drives: Count,
}
const _: () = assert!(core::mem::size_of::<Moves>() == 0xc);

