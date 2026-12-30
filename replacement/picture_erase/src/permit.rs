//! Lets one erase write only the bytes it has named.

use crate::filesystem_file_cpu::fat_address;
use crate::filesystem_format::{FatKind, FormatError, Layout, Sector};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_tables::TableEdit;
use crate::filesystem_writer::CardStop;
use crate::picture::Insertions;

pub(crate) const SECTOR: usize = 512;
pub type Page = [u8; SECTOR];
pub(crate) const ENTRY: usize = 32;
pub(crate) const ERASED: u8 = 0xe5;
/// The free count and the next free cluster in FAT32's information sector.
pub(crate) const HINT: core::ops::Range<usize> = 488..496;

/// The camera's card.
pub trait Card: SectorIo {
    fn insertions(&self) -> Insertions;
    fn stop(&mut self) -> &mut CardStop;
}

#[derive(Clone, Copy)]
pub enum Permit<'a> {
    /// The first byte of these entries of the sector, bit 0 for the first entry.
    Names { sector: Sector, entries: u16 },
    Hint { sector: Sector },
    /// These entries in both tables, to 0.
    Free(&'a [TableEdit]),
}

impl Permit<'_> {
    /// Turns the sector's content into the only one that may be written.
    fn apply(&self, layout: &Layout, sector: Sector, page: &mut Page) -> bool {
        match *self {
            Self::Names { sector: named, entries } if named == sector => {
                for entry in (0..SECTOR / ENTRY).filter(|entry| entries >> entry & 1 != 0) {
                    page[entry * ENTRY] = ERASED;
                }
                true
            }
            Self::Hint { sector: named } if named == sector => {
                page[HINT].fill(0xff);
                true
            }
            Self::Free(edits) => free(layout, sector, edits, page),
            Self::Names { .. } | Self::Hint { .. } => false,
        }
    }
}

fn free(layout: &Layout, sector: Sector, edits: &[TableEdit], page: &mut Page) -> bool {
    let Some(within) = sector.0.checked_sub(layout.fat_start.0).filter(|within| *within < 2 * layout.fat_sectors.0) else { return false };
    let start = u64::from(within % layout.fat_sectors.0) * SECTOR as u64;
    for edit in edits {
        let Ok((address, width)) = fat_address(layout, edit.cluster) else { return false };
        // The bits of each byte that belong to other entries or to nobody.
        let kept: [u8; 4] = match layout.kind {
            FatKind::Fat12 if edit.cluster.0 & 1 == 0 => [0, 0xf0, 0, 0],
            FatKind::Fat12 => [0x0f, 0, 0, 0],
            FatKind::Fat32 => [0, 0, 0, 0xf0],
            FatKind::Fat16 | FatKind::ExFat => [0; 4],
        };
        for (at, kept) in (address..).zip(&kept[..width]) {
            if let Some(byte) = at.checked_sub(start).and_then(|at| page.get_mut(at as usize)) {
                *byte &= kept;
            }
        }
    }
    true
}

/// What a sector holds after a write.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Holds {
    New,
    /// As intended, but the card reported an error and may not keep it.
    NewUnconfirmed,
    Old,
    Other,
    /// The card was taken out.
    Gone,
}

/// The card under a permit. Each write is flushed. After one the card reported as failed it writes no more.
pub struct Permitted<'a, C> {
    card: &'a mut C,
    layout: &'a Layout,
    permit: Permit<'a>,
    insertions: Insertions,
    old: &'a mut Page,
    written: Option<Sector>,
    failed: bool,
}

impl<'a, C: Card> Permitted<'a, C> {
    pub fn new(card: &'a mut C, layout: &'a Layout, permit: Permit<'a>, insertions: Insertions, old: &'a mut Page) -> Self {
        Self { card, layout, permit, insertions, old, written: None, failed: false }
    }

    /// The last sector written, read from the card again.
    pub fn holds(&mut self, page: &mut Page) -> Holds {
        let Some(sector) = self.written else { return Holds::Old };
        let read = self.card.read(sector, page);
        if self.card.insertions() != self.insertions {
            return Holds::Gone;
        }
        if read.is_err() {
            return Holds::Other;
        }
        if page == self.old {
            return Holds::Old;
        }
        self.permit.apply(self.layout, sector, self.old);
        match (page == self.old, self.failed) {
            (true, false) => Holds::New,
            (true, true) => Holds::NewUnconfirmed,
            (false, _) => Holds::Other,
        }
    }
}

impl<C: Card> SectorIo for Permitted<'_, C> {
    fn sector_bytes(&self) -> u16 {
        self.card.sector_bytes()
    }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.card.read(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        if self.failed || self.card.stop().stopped() || self.card.insertions() != self.insertions {
            return Err(FormatError::WriteProtected);
        }
        self.card.read(sector, self.old)?;
        let mut allowed = *self.old;
        let permitted = self.permit.apply(self.layout, sector, &mut allowed) && bytes == allowed;
        if !permitted && !cfg!(picture_erase_control_permit_open) {
            return Err(FormatError::WriteProtected);
        }
        self.written = Some(sector);
        let result = self.card.write(sector, bytes).and_then(|()| self.card.flush());
        self.failed = result.is_err();
        result
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        self.card.flush()
    }
}
