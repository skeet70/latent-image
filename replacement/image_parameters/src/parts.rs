//! The parts of a configuration that a request can ask for, and the groups of registers they change.
use crate::fields::{Configuration, Group, Snapshot};

/// The parts done since the registers were last written, in stock's word.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Done(pub u32);
impl Done {
    /// Group 0 with any part of bits 17 to 30; each other group with its own.
    fn changes(self, group: Group) -> bool { self.0 & if group.number() == 0 { 0x7ffe_0000 } else { 1 << (16 + group.number()) } != 0 }
    #[inline(never)]
    pub fn pack(self, configuration: &Configuration, registers: &mut Snapshot) {
        for group in Group::all() { if self.changes(group) { group.pack(configuration, registers); } }
    }
    /// Hands each word of the changed groups to `write`, with its register's offset in the block.
    pub fn write(self, registers: &Snapshot, mut write: impl FnMut(u32, u32)) {
        for (group, (offset, words)) in Group::places() {
            if self.changes(group) { for (index, word) in registers.get(words).unwrap_or_default().iter().enumerate() { write(offset + 4 * index as u32, *word); } }
        }
    }
}

/// When a request asks for a part.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    Always,
    /// The byte at this offset is 1.
    One(u8),
    /// The byte at this offset is not 0.
    Set(u8),
}
impl Asked {
    pub fn by(self, byte: impl FnOnce(u8) -> u8) -> bool {
        match self { Self::Always => true, Self::One(at) => byte(at) == 1, Self::Set(at) => byte(at) != 0 }
    }
}
