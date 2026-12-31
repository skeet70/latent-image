//! Sector access shared by the file code and its media.

use crate::filesystem_format::{FormatError, Sector};

const LARGEST_SECTOR: usize = 2048;

/// What a sector reads as after its write failed.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Holds {
    Before,
    Intended,
    /// Something else, or nothing: the card must not be written again before the next start.
    Neither,
}

/// A write that did not both end well and read back as intended. The read-back can come from the card's own buffer, so a
/// `reported` error counts even where the sector reads as intended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WriteFault {
    pub reported: bool,
    pub holds: Holds,
}

/// Writes one sector that read as `before` and reads it back into `read`.
pub(crate) fn write_checked(io: &mut impl SectorIo, sector: Sector, before: &[u8], intended: &[u8], read: &mut [u8]) -> Result<(), WriteFault> {
    let reported = io.write(sector, intended).and_then(|()| io.flush()).is_err();
    let holds = match io.read(sector, read) {
        Ok(()) if read == intended => Holds::Intended,
        Ok(()) if read == before => Holds::Before,
        _ => Holds::Neither,
    };
    if !reported && holds == Holds::Intended { Ok(()) } else { Err(WriteFault { reported, holds }) }
}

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
