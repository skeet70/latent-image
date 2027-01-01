//! The record in which the player orders an erase and Task 28 answers. The order goes with stock's delete request for the
//! picture's path.

/// `None` for a word that is no order.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Ask {
    /// Writes nothing and fills the identity.
    Identify = 1,
    Erase = 2,
    /// After the second question about a damaged chain.
    EraseNameOnly = 3,
    /// Before a list: whether two chains cross anywhere on the card. The picture of the path counts for nothing.
    CheckCard = 4,
}
impl Ask {
    pub fn from_word(word: u32) -> Option<Self> {
        [Self::Identify, Self::Erase, Self::EraseNameOnly, Self::CheckCard].into_iter().find(|ask| *ask as u32 == word)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Answer {
    Identified = 1,
    Erased = 2,
    ErasedSpaceKept = 3,
    /// Erased, and the card takes no other write until the next start.
    ErasedCardClosed = 4,
    Protected = 5,
    WriteProtected = 6,
    SupplyLow = 7,
    FileOpen = 8,
    CardClosed = 9,
    /// Another card, or the file is not the one shown.
    Changed = 10,
    /// Its name alone can go, after a second question.
    ChainDamaged = 11,
    ReadFailed = 12,
    NotErased = 13,
    FolderDamaged = 14,
    TableDamaged = 15,
    CardGone = 16,
    Unsupported = 17,
    /// No two chains cross.
    CardSound = 18,
    /// The RAW or the JPEG of the same picture has come beside it since the question.
    Pair = 19,
    /// One file of the pair is gone. The other stays, unless the card was taken out.
    HalfErased = 20,
    /// One file of the pair is gone, the other in doubt, and the card takes no other write until the next start.
    HalfErasedCardClosed = 21,
}
impl Answer {
    pub fn from_word(word: u32) -> Option<Self> {
        use Answer::*;
        [
            Identified, Erased, ErasedSpaceKept, ErasedCardClosed, Protected, WriteProtected, SupplyLow, FileOpen, CardClosed, Changed,
            ChainDamaged, ReadFailed, NotErased, FolderDamaged, TableDamaged, CardGone, Unsupported, CardSound, Pair, HalfErased, HalfErasedCardClosed,
        ]
        .into_iter()
        .find(|answer| *answer as u32 == word)
    }
    pub fn erased(self) -> bool {
        matches!(self, Self::Erased | Self::ErasedSpaceKept | Self::ErasedCardClosed)
    }
}

/// [`crate::identity::PictureIdentity`] as the record holds it. The player compares `bytes` and `head` with the file it shows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct Identity {
    pub folder: [u8; 11],
    pub file: [u8; 11],
    pub reserved: [u8; 2],
    pub bytes: u32,
    pub first: u32,
    pub modified: u32,
    pub head: u32,
    pub insertions: u32,
}

/// The part of a file that its digest covers.
pub const HEAD_BYTES: u32 = 4096;

/// The digest of no bytes.
pub const NO_BYTES: u32 = u32::MAX;

/// CRC-32 without the last inversion, continued over `bytes`.
pub fn digest(of: u32, bytes: &[u8]) -> u32 {
    bytes.iter().fold(of, |crc, &byte| (0..8).fold(crc ^ u32::from(byte), |word, _| (word >> 1) ^ ((word & 1).wrapping_neg() & 0xedb8_8320)))
}

impl Identity {
    pub fn is_none(&self) -> bool {
        self.file[0] == 0
    }
    pub const NONE: Self = Self { folder: [0; 11], file: [0; 11], reserved: [0; 2], bytes: 0, first: 0, modified: 0, head: 0, insertions: 0 };
}

/// Another word stands at [`EraseOrder::present`] in an image without the worker.
pub const PRESENT: u32 = u32::from_le_bytes(*b"ERS1");

#[derive(Debug)]
#[repr(C)]
pub struct EraseOrder {
    pub present: u32,
    /// [`Ask`], written last by the player and taken back by Task 28.
    pub ask: u32,
    /// [`Answer`], 0 while the order is open.
    pub answer: u32,
    /// Memory no device uses until the answer.
    pub memory: u32,
    pub memory_bytes: u32,
    /// After [`Ask::CheckCard`] it holds the insertions alone.
    pub identity: Identity,
    /// The other file of a RAW and JPEG pair, which goes with it. Without a pair its name is zeros.
    pub partner: Identity,
}
impl EraseOrder {
    pub const fn new() -> Self {
        Self { present: PRESENT, ask: 0, answer: 0, memory: 0, memory_bytes: 0, identity: Identity::NONE, partner: Identity::NONE }
    }
}
impl Default for EraseOrder {
    fn default() -> Self {
        Self::new()
    }
}

/// In [`EraseOrder::ask`]: list the folder in the identity's `folder`, or `DCIM` if that is zeros. After
/// [`Answer::Identified`] the identity's `first` is the address of a [`Listing`] in the lent memory.
pub const ASK_LIST: u32 = 5;

pub const LISTING_BYTES: usize = 16;
pub const LISTED_BYTES: usize = 24;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Listing {
    pub cluster_bytes: u32,
    pub clusters: u32,
    pub free: u32,
    /// Of the [`Listed`] behind it.
    pub count: u32,
}
impl Listing {
    pub fn to_bytes(self) -> [u8; LISTING_BYTES] {
        words([self.cluster_bytes, self.clusters, self.free, self.count])
    }
    pub fn from_bytes(bytes: &[u8; LISTING_BYTES]) -> Self {
        let word = |index| word(bytes, index);
        Self { cluster_bytes: word(0), clusters: word(1), free: word(2), count: word(3) }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Listed {
    /// `DSCF0001.JPG`, zeros behind the end.
    pub name: [u8; 12],
    pub bytes: u32,
    /// The date in the upper half, as FAT writes both.
    pub written: u32,
    pub folder: bool,
}
impl Listed {
    pub fn to_bytes(self) -> [u8; LISTED_BYTES] {
        let mut bytes = [0; LISTED_BYTES];
        bytes[..12].copy_from_slice(&self.name);
        bytes[12..].copy_from_slice(&words::<3, 12>([self.bytes, self.written, self.folder.into()]));
        bytes
    }
    pub fn from_bytes(bytes: &[u8; LISTED_BYTES]) -> Self {
        let mut name = [0; 12];
        name.copy_from_slice(&bytes[..12]);
        Self { name, bytes: word(bytes, 3), written: word(bytes, 4), folder: word(bytes, 5) != 0 }
    }
}

fn words<const WORDS: usize, const BYTES: usize>(words: [u32; WORDS]) -> [u8; BYTES] {
    let mut bytes = [0; BYTES];
    for (to, word) in bytes.chunks_exact_mut(4).zip(words) {
        to.copy_from_slice(&word.to_le_bytes());
    }
    bytes
}
fn word(bytes: &[u8], index: usize) -> u32 {
    let at = index * 4;
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
