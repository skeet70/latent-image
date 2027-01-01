use serde::{Deserialize, Serialize};

/// Value in bits 31 to 16, acknowledgement bit 15, command in 14 to 6, sum in 5 to 1.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(crate) struct Word(u32);

pub(crate) const RESET: Word = Word(0xa55a_3cc3);
pub(crate) const RESET_ANSWER: Word = Word(0xc33c_a55a);
/// The lens's last byte of a page it took.
pub(crate) const PAGE_TAKEN: u8 = 0x5a;

const ACKNOWLEDGES: u32 = 1 << 15;
const BUSY: u32 = 1 << 20;
/// Bits 16 to 19 name a fault, bit 20 says there was nothing to acknowledge.
const NOT_ACCEPTED: u32 = 0x1f << 16;

impl Word {
    pub(crate) fn from_wire(bytes: [u8; 4]) -> Self { Self(u32::from_be_bytes(bytes)) }
    pub(crate) fn to_wire(self) -> [u8; 4] { self.0.to_be_bytes() }

    fn summed(word: u32) -> Self {
        let sum = [27, 22, 17, 12, 7].iter().fold(word >> 6 & 1, |sum, shift| sum + (word >> shift & 31));
        Self(word & !0x3f | (sum & 31) << 1)
    }
    pub(crate) fn reply(id: CommandId, value: u16) -> Self { Self::summed(u32::from(value) << 16 | u32::from(id.0) << 6) }
    pub(crate) fn acknowledgement(sequence: Sequence, id: CommandId, busy: bool) -> Self {
        Self::summed(0x0800_0000 | u32::from(sequence.0) << 24 | ACKNOWLEDGES | u32::from(id.0) << 6 | if busy { BUSY } else { 0 })
    }

    pub(crate) fn with_wrong_sum(self) -> Self { Self(self.0 ^ 1 << 1) }
    pub(crate) fn of_another_command(self) -> Self { Self::reply(CommandId(self.id().0 ^ 1), self.value()) }

    pub(crate) fn sound(self) -> bool { self == Self::summed(self.0) }
    pub(crate) fn acknowledges(self) -> bool { self.0 & ACKNOWLEDGES != 0 }
    pub(crate) fn accepts(self, reply: Self) -> bool { self.id() == reply.id() && self.0 & NOT_ACCEPTED == 0 }
    pub(crate) fn id(self) -> CommandId { CommandId((self.0 >> 6 & 0x1ff) as u16) }
    pub(crate) fn value(self) -> u16 { (self.0 >> 16) as u16 }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(crate) struct Sequence(u8);
impl Sequence {
    pub(crate) fn next(self) -> Self { Self((self.0 + 1) & 7) }
    pub(crate) fn wrong(self) -> Self { Self(self.0 ^ 4) }
}

/// A command's number on the wire, with the camera's request that sends it.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(transparent)]
pub(crate) struct CommandId(pub(crate) u16);
impl CommandId {
    /// `0x7207`.
    pub(crate) const DESCRIPTION: Self = Self(0x14);
    /// `0x7208`.
    pub(crate) const CAMERA_PAGE: Self = Self(0x15);
    /// `0x720c`.
    pub(crate) const STATUS: Self = Self(0x20);
    /// `0x720d`.
    pub(crate) const PLACE: Self = Self(0x21);
    /// `0x720e`.
    pub(crate) const APERTURE: Self = Self(0x22);
    /// `0x7210`.
    pub(crate) const FOCAL_LENGTH: Self = Self(0x24);
    /// `0x7218`.
    pub(crate) const START: Self = Self(0x40);
    /// `0x721a`.
    pub(crate) const UNKNOWN_ORDER: Self = Self(0x50);
    /// `0x721d` first word, `0x721e`.
    pub(crate) const SPEED: Self = Self(0x54);
    /// `0x721d` last word.
    pub(crate) const TARGET: Self = Self(0x56);
    /// `0x721f`. Stock sends it in a search drive once the contrast has fallen again, then waits for the drive's end.
    pub(crate) const FOCUS_STOP: Self = Self(0x58);
    /// `0x7222` last word.
    pub(crate) const STOP: Self = Self(0x62);
    /// `0x725c`.
    pub(crate) const SECOND_PAGE: Self = Self(0x96);
    /// `0x722b`.
    pub(crate) const SHOW: Self = Self(0xa0);
    /// `0x722e`.
    pub(crate) const PROFILE: Self = Self(0xc0);
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Page { Description, Second, Camera, Profile }

/// A page's number, or a step of the exchange.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(transparent)]
pub(crate) struct PageHeader(pub(crate) u16);
impl PageHeader {
    pub(crate) const FIRST: Self = Self(0);
    pub(crate) const END: Self = Self(0xff00);
    pub(crate) fn from_wire(bytes: [u8; 2]) -> Self { Self(u16::from_be_bytes(bytes)) }
    pub(crate) fn to_wire(self) -> [u8; 2] { self.0.to_be_bytes() }
}
