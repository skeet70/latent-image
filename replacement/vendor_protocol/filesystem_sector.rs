//! Sector access shared by the file code and its media.

use crate::filesystem_format::{FormatError, Sector};

const LARGEST_SECTOR: usize = 2048;

pub trait SectorIo {
    fn sector_bytes(&self) -> u16;
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError>;
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError>;
    fn flush(&mut self) -> Result<(), FormatError>;

    /// Reads part of one sector.
    fn read_bytes(&mut self, sector: Sector, offset: usize, output: &mut [u8]) -> Result<(), FormatError> {
        let mut buffer = [0; LARGEST_SECTOR];
        self.read(sector, &mut buffer[..usize::from(self.sector_bytes())])?;
        output.copy_from_slice(&buffer[offset..offset + output.len()]);
        Ok(())
    }

    /// Reads whole consecutive sectors.
    fn read_run(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        for (index, sector) in output.chunks_exact_mut(usize::from(self.sector_bytes())).enumerate() {
            self.read(Sector(first.0.checked_add(index as u32).ok_or(FormatError::InvalidGeometry)?), sector)?;
        }
        Ok(())
    }
}
