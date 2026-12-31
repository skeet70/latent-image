//! The order of the work while a clip is recorded, and the reasons for its end.
//!
//! Each slot of the ring holds one second as it stands in the file.

use crate::file::{FileTime, Full, Header, ParameterSets, Piece, StoredLength, HEADER_BYTES, MOST_SECONDS};
use crate::format::Format;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct BusAddress(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Button,
    Play,
    TimeLimit,
    CardFull,
    CardTooSlow,
    /// A second did not fit into its slot. The clip ends with the one before.
    SecondTooLarge,
    WriteFailed,
    CardOut,
    EngineSilent,
    LowBattery,
    SwitchOff,
}

/// The coded picture's place in the engine's own store, which it uses as a ring.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Coded {
    pub first: Part,
    pub second: Option<Part>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub at: BusAddress,
    pub bytes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Any content.
    WriteHeaderSpace,
    /// Follows the sound asked for before.
    RecordSound { to: BusAddress, bytes: u32 },
    /// `prefix` replaces the first four bytes, and zeros fill up to `stored`.
    Store { from: Coded, to: BusAddress, stored: StoredLength },
    Write { from: BusAddress, piece: Piece },
    StopDevices,
    WriteHeader,
    Close,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    Code,
    /// The one before it is not finished.
    Lost,
    Enough,
}

/// Stock ends a clip after as many (`0xe72af0`).
const MOST_LOST: u32 = 10;
const SOUND_AHEAD: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ring {
    pub at: BusAddress,
    pub slot_bytes: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Card {
    Idle,
    Writing,
    Gone,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Opening,
    Running,
    /// The devices have been told to stop.
    Emptying,
    Closing,
    Done,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Picture {
    None,
    Coding,
    Coded(Coded, StoredLength),
    Storing(StoredLength),
}

pub struct Clip<'a, const SLOTS: usize> {
    header: Header<'a>,
    format: Format,
    ring: Ring,
    pieces: [Option<Piece>; SLOTS],
    stage: Stage,
    card: Card,
    picture: Picture,
    /// Pictures given to the engine.
    taken: u32,
    lost: u32,
    /// Bytes of the open second that are in its slot.
    filled: u32,
    sounds_asked: u32,
    sounds_done: u32,
    written: u32,
    /// In seconds.
    length: u32,
    end: End,
}

impl<'a, const SLOTS: usize> Clip<'a, SLOTS> {
    /// `most_seconds` is stock's limit for the format or the space on the card, whichever is less.
    /// `most_bytes` is the space on the card, `u32::MAX` for more of it, on exFAT too: PTP counts a file in 32 bits.
    pub fn new(header: &'a mut [u8; HEADER_BYTES], format: Format, ring: Ring, most_seconds: u32, most_bytes: u32) -> Self {
        const { assert!(SLOTS as u32 > SOUND_AHEAD) };
        Self {
            header: Header::new(header, format, most_bytes),
            format,
            ring,
            pieces: [None; SLOTS],
            stage: Stage::Opening,
            card: Card::Idle,
            picture: Picture::None,
            taken: 0,
            lost: 0,
            filled: 0,
            sounds_asked: 0,
            sounds_done: 0,
            written: 0,
            length: most_seconds.min(MOST_SECONDS),
            end: End::TimeLimit,
        }
    }

    pub const fn end(&self) -> End {
        self.end
    }

    pub const fn seconds(&self) -> u32 {
        self.taken / self.format.rate().pictures()
    }

    pub const fn is_done(&self) -> bool {
        matches!(self.stage, Stage::Done)
    }

    /// `None`: something has to finish first.
    pub fn next(&mut self) -> Option<Command> {
        match self.stage {
            _ if self.card == Card::Writing && self.stage != Stage::Running => None,
            Stage::Opening if self.length == 0 => self.leave(),
            Stage::Opening => {
                self.card = Card::Writing;
                Some(Command::WriteHeaderSpace)
            }
            Stage::Running => self.run(),
            Stage::Emptying => self.empty(),
            Stage::Closing => {
                self.stage = Stage::Done;
                Some(Command::Close)
            }
            Stage::Done => None,
        }
    }

    /// A picture arrived from the sensor.
    pub fn picture(&mut self) -> Taken {
        let second = self.seconds();
        if self.stage != Stage::Running || second >= self.length {
            return Taken::Enough;
        }
        if self.picture != Picture::None || second >= self.sounds_asked {
            self.lost += 1;
            if self.lost == MOST_LOST {
                self.finish(End::CardTooSlow);
            }
            return Taken::Lost;
        }
        self.picture = Picture::Coding;
        self.taken += 1;
        Taken::Code
    }

    pub fn coded(&mut self, coded: Coded) {
        if self.picture != Picture::Coding {
            return;
        }
        let bytes = coded.first.bytes + coded.second.map_or(0, |part| part.bytes);
        self.picture = match StoredLength::of(bytes) {
            Some(stored) if self.has_room(stored) => Picture::Coded(coded, stored),
            Some(_) => {
                self.cut(End::SecondTooLarge, self.header.seconds());
                Picture::None
            }
            None => {
                self.break_off(End::EngineSilent);
                Picture::None
            }
        };
    }

    pub fn stored(&mut self) {
        let Picture::Storing(stored) = self.picture else { return };
        self.picture = Picture::None;
        self.filled += stored.bytes();
        let second = self.header.seconds();
        match self.header.picture(stored) {
            Ok(None) => {}
            Ok(Some(piece)) => {
                self.pieces[second as usize % SLOTS] = Some(piece);
                self.filled = 0;
            }
            Err(Full) => {
                self.filled = 0;
                self.end = End::CardFull;
                self.length = second;
            }
        }
    }

    /// The oldest sound asked for is complete.
    pub fn sound_done(&mut self) {
        self.sounds_done += 1;
        if self.sounds_done == self.sounds_asked && self.sounds_done < self.length {
            self.cut(End::CardTooSlow, self.sounds_done);
        }
    }

    /// The last sound asked for came too late to follow the one before.
    pub fn sound_late(&mut self) {
        self.sounds_asked -= 1;
        self.cut(End::CardTooSlow, self.sounds_asked);
    }

    pub fn written(&mut self) {
        if self.card != Card::Writing {
            return;
        }
        self.card = Card::Idle;
        match self.stage {
            Stage::Opening => self.stage = Stage::Running,
            Stage::Running | Stage::Emptying => {
                self.pieces[self.written as usize % SLOTS] = None;
                self.written += 1;
                self.length = self.length.max(self.written);
            }
            Stage::Closing | Stage::Done => {}
        }
    }

    pub fn write_failed(&mut self) {
        self.card = Card::Idle;
        match self.stage {
            Stage::Opening => self.cut(End::WriteFailed, 0),
            Stage::Closing => self.end = End::WriteFailed,
            _ => self.break_off(End::WriteFailed),
        }
    }

    pub fn card_out(&mut self) {
        self.card = Card::Gone;
        self.break_off(End::CardOut);
    }

    /// The engine or the sound unit did not answer in time.
    pub fn silent(&mut self) {
        self.break_off(End::EngineSilent);
    }

    /// The clip goes on to the end of the second that has begun, as in stock.
    pub fn finish(&mut self, end: End) {
        self.cut(end, self.taken.div_ceil(self.format.rate().pictures()));
    }

    /// For [`Command::WriteHeader`].
    pub fn header(&mut self, created: FileTime, sets: &ParameterSets, tags: &[u8]) -> Option<&[u8; HEADER_BYTES]> {
        self.header.finish(created, sets, tags)
    }

    fn cut(&mut self, end: End, length: u32) {
        if length < self.length {
            (self.end, self.length) = (end, length);
        }
    }

    /// Only the seconds on the card stay.
    fn break_off(&mut self, end: End) {
        if matches!(self.stage, Stage::Closing | Stage::Done) {
            return;
        }
        (self.end, self.length) = (end, self.written);
        self.picture = Picture::None;
    }

    fn slot(&self, second: u32) -> BusAddress {
        BusAddress(self.ring.at.0 + second % SLOTS as u32 * self.ring.slot_bytes)
    }

    fn has_room(&self, stored: StoredLength) -> bool {
        self.format.rate().sound_bytes() + self.filled + stored.bytes() <= self.ring.slot_bytes
    }

    fn run(&mut self) -> Option<Command> {
        let recorded = self.header.seconds() >= self.length && self.sounds_done >= self.length;
        if recorded || self.length <= self.written {
            self.stage = Stage::Emptying;
            return Some(Command::StopDevices);
        }
        if let Some(store) = self.store() {
            return Some(store);
        }
        let wanted = (self.sounds_done + SOUND_AHEAD).min(self.length);
        if self.sounds_asked < wanted && self.sounds_asked < self.written + SLOTS as u32 {
            let to = self.slot(self.sounds_asked);
            self.sounds_asked += 1;
            return Some(Command::RecordSound { to, bytes: self.format.rate().sound_bytes() });
        }
        self.write()
    }

    fn store(&mut self) -> Option<Command> {
        let Picture::Coded(from, stored) = self.picture else { return None };
        self.picture = Picture::Storing(stored);
        let to = self.slot(self.header.seconds()).0 + self.format.rate().sound_bytes() + self.filled;
        Some(Command::Store { from, to: BusAddress(to), stored })
    }

    fn write(&mut self) -> Option<Command> {
        if self.card != Card::Idle || self.written >= self.sounds_done.min(self.length) {
            return None;
        }
        let piece = self.pieces[self.written as usize % SLOTS]?;
        self.card = Card::Writing;
        Some(Command::Write { from: self.slot(self.written), piece })
    }

    fn empty(&mut self) -> Option<Command> {
        if self.written < self.length {
            return self.write();
        }
        if self.length == 0 || self.card == Card::Gone {
            return self.leave();
        }
        self.header.keep(self.length);
        self.stage = Stage::Closing;
        self.card = Card::Writing;
        Some(Command::WriteHeader)
    }

    fn leave(&mut self) -> Option<Command> {
        self.stage = Stage::Done;
        Some(if self.card == Card::Gone { Command::Close } else { Command::Delete })
    }
}
