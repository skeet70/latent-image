//! What of a picture is on the card, for the shot sequence and the screen.

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Files(u32);

impl Files {
    pub(crate) const NONE: Self = Self(0);
    pub(crate) const JPEG: Self = Self(1);
    pub(crate) const RAF: Self = Self(2);

    pub(crate) fn with_if(self, present: bool, files: Self) -> Self {
        if present { Self(self.0 | files.0) } else { self }
    }
    fn lacks(self, due: Self) -> bool {
        due.0 & !self.0 != 0
    }
}

/// Why a due file is missing. 1 to 6 are the card writer's.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub(crate) enum Loss {
    CardFull = 1,
    CardLocked = 2,
    CardRemoved = 3,
    WriteFailed = 4,
    CardNeedsCheck = 5,
    Other = 6,
    Development = 7,
    DeviceSilent = 8,
}

impl Loss {
    pub(crate) fn from_card_writer(word: u32) -> Option<Self> {
        Some(match word {
            1 => Self::CardFull,
            2 => Self::CardLocked,
            3 => Self::CardRemoved,
            4 => Self::WriteFailed,
            5 => Self::CardNeedsCheck,
            6 => Self::Other,
            _ => return None,
        })
    }
}

/// The folder and file number in the name of a saved file, or 0 when none of the picture's files is on the card.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Name(pub(crate) u32);

impl Name {
    /// From `L:\DCIM\NNN_SSSSS\PPPPFFFF`.
    pub(crate) fn of(path: &[u8; 25]) -> Self {
        let number = |digits: &[u8]| digits.iter().fold(0, |value, digit| 10 * value + u32::from(digit.wrapping_sub(b'0')));
        Self(number(&[path[8], path[9], path[10]]) << 16 | number(&[path[21], path[22], path[23], path[24]]))
    }
}

/// `last`: bit 0 a JPEG was due, bit 1 a RAF, bits 2 and 3 the same files on the card, bits 8 to 19 the pictures ended, bits 20 to
/// 31 those with a due file missing. The other words are about the last picture with a due file missing; `losses` changes last.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) struct Report {
    pub(crate) last: u32,
    pub(crate) name: Name,
    /// Bits 0 to 3 as in `last`, the [`Loss`] from bit 8 on.
    pub(crate) loss: u32,
    pub(crate) losses: u32,
}

const COUNT: u32 = 0xfff;
const ENDED: u32 = 8;
const INCOMPLETE: u32 = 20;

impl Report {
    pub(crate) fn ended(self) -> u32 {
        self.last >> ENDED & COUNT
    }
    pub(crate) fn after(self, due: Files, saved: Files, name: Name, loss: Loss) -> Self {
        let files = due.0 | saved.0 << 2;
        let missing = saved.lacks(due);
        let count = |at: u32, more: bool| (self.last >> at).wrapping_add(u32::from(more)) & COUNT;
        let last = files | count(ENDED, true) << ENDED | count(INCOMPLETE, missing) << INCOMPLETE;
        if missing {
            Self { last, name: if saved == Files::NONE { Name(0) } else { name }, loss: files | (loss as u32) << 8, losses: self.losses.wrapping_add(1) }
        } else {
            Self { last, ..self }
        }
    }
}
