//! Sector access to a card, with one held sector.

use crate::filesystem_format::{FormatError, Sector, SectorCount};
use crate::filesystem_sector::SectorIo;

pub const CARD_SECTOR_BYTES: usize = 512;

/// One sector, aligned to a cache line for the controller's DMA.
#[repr(C, align(32))]
pub struct Page([u8; CARD_SECTOR_BYTES]);
impl Page {
    pub const fn new() -> Self {
        Self([0; CARD_SECTOR_BYTES])
    }
}
impl Default for Page {
    fn default() -> Self {
        Self::new()
    }
}

pub trait CardTransfer {
    /// Fills `output` from consecutive sectors.
    fn transfer(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError>;
    fn store(&mut self, _first: Sector, _bytes: &[u8]) -> Result<(), FormatError> {
        Err(FormatError::WriteProtected)
    }
}

/// The held sector goes stale when anything else writes the card, so a `CardSectors` lives no longer than one operation.
pub struct CardSectors<'page, T> {
    card: T,
    capacity: SectorCount,
    page: &'page mut Page,
    held: Option<Sector>,
}
impl<'page, T: CardTransfer> CardSectors<'page, T> {
    pub fn new(card: T, capacity: SectorCount, page: &'page mut Page) -> Self {
        Self { card, capacity, page, held: None }
    }

    pub fn capacity(&self) -> SectorCount {
        self.capacity
    }

    fn within(&self, first: Sector, bytes: usize) -> Result<(), FormatError> {
        if bytes == 0 || bytes % CARD_SECTOR_BYTES != 0 {
            return Err(FormatError::InvalidGeometry);
        }
        let count = u32::try_from(bytes / CARD_SECTOR_BYTES).map_err(|_| FormatError::InvalidGeometry)?;
        match first.0.checked_add(count) {
            Some(end) if end <= self.capacity.0 => Ok(()),
            _ => Err(FormatError::InvalidGeometry),
        }
    }
}
impl<T: CardTransfer> SectorIo for CardSectors<'_, T> {
    fn sector_bytes(&self) -> u16 {
        CARD_SECTOR_BYTES as u16
    }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.read_run(sector, output)
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        self.held = None;
        self.within(sector, bytes.len())?;
        self.card.store(sector, bytes)
    }
    fn flush(&mut self) -> Result<(), FormatError> {
        Ok(())
    }
    fn read_bytes(&mut self, sector: Sector, offset: usize, output: &mut [u8]) -> Result<(), FormatError> {
        if self.held != Some(sector) {
            self.within(sector, CARD_SECTOR_BYTES)?;
            self.held = None;
            self.card.transfer(sector, &mut self.page.0)?;
            self.held = Some(sector);
        }
        let end = offset.checked_add(output.len()).ok_or(FormatError::InvalidGeometry)?;
        output.copy_from_slice(self.page.0.get(offset..end).ok_or(FormatError::InvalidGeometry)?);
        Ok(())
    }
    fn read_run(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.within(first, output.len())?;
        self.card.transfer(first, output)
    }
}
