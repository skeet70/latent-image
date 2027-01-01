//! Makes the next picture's name a free one before the shot. Stock's screen refuses the shot when no number is left.

#![cfg_attr(not(test), no_std)]

#[cfg(not(test))]
mod stock;
#[cfg(not(test))]
#[path = "../../dcf_numbering/src/taken.rs"]
mod taken;
#[cfg(test)]
mod tests;

/// `L:\\DCIM\\NNN_SSSSS\\PPPPFFFF`, its end, and room for the extension.
pub const PATH_BYTES: usize = 32;
pub type Path = [u8; PATH_BYTES];
/// Offset of the file number, and of the dot behind it.
pub const NUMBER: usize = 21;
pub const STEM_END: usize = 25;

/// A name passed over later costs nothing but its number; this many in a row end the search.
const LONGEST_RUN: u32 = 100;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Answer {
    Free,
    Taken,
    /// The folder has no place for another file.
    FolderFull,
    NeedsCheck,
    Unreadable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum NextName {
    Free = 1,
    NoneLeft = 2,
    /// The card did not answer, or [`LONGEST_RUN`] names in a row are taken.
    Unknown = 3,
    /// The card's file system needs a check; nothing is written to it.
    NeedsCheck = 4,
}

pub trait Card {
    /// Whether the next name carries the counting prefix. Asking for such a name uses it up.
    fn counting_prefix(&self) -> bool;
    /// The next name without an extension, or `None` when there is none.
    fn next_name(&mut self, path: &mut Path) -> Option<()>;
    fn ask(&mut self, path: &Path) -> Answer;
    fn number_taken(&mut self, path: &Path);
}

pub fn settle(card: &mut impl Card) -> NextName {
    if card.counting_prefix() {
        return NextName::Free;
    }
    for _ in 0..LONGEST_RUN {
        let mut path = [0; PATH_BYTES];
        if card.next_name(&mut path).is_none() {
            return NextName::NoneLeft;
        }
        [path[STEM_END], path[STEM_END + 1], path[STEM_END + 2], path[STEM_END + 3]] = *b".JPG";
        match card.ask(&path) {
            Answer::Free => return NextName::Free,
            Answer::Unreadable => return NextName::Unknown,
            Answer::NeedsCheck => return NextName::NeedsCheck,
            Answer::FolderFull => [path[NUMBER], path[NUMBER + 1], path[NUMBER + 2], path[NUMBER + 3]] = *b"9999",
            Answer::Taken => {}
        }
        card.number_taken(&path);
    }
    NextName::Unknown
}
