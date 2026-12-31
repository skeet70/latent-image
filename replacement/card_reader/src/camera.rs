//! Stock's volume read as the reader's card.

use crate::filesystem_card::{CardTransfer, CARD_SECTOR_BYTES};
use crate::filesystem_format::{FormatError, Sector};

extern "C" {
    /// 0x00700cd8. Refuses a volume that stock has not mounted.
    fn card_reader_volume_read(volume: u32, first: u32, count: u32, buffer: *mut u8) -> u32;
    /// 0x007021b0. All ones for a letter without a volume.
    #[cfg(any(card_reader_survey, card_reader_trial))]
    fn card_reader_volume_of(letter: u32) -> u32;
}

/// Stock's volume index.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Volume(pub u32);

#[cfg(any(card_reader_survey, card_reader_trial))]
impl Volume {
    /// Stock gives the drive letters out itself: a card is not always `A`.
    pub fn of(letter: u8) -> Self {
        // SAFETY: the function reads three words.
        Self(unsafe { card_reader_volume_of(letter.to_ascii_uppercase().into()) })
    }
}

pub struct StockVolume(pub Volume);

impl CardTransfer for StockVolume {
    fn transfer(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        let count = (output.len() / CARD_SECTOR_BYTES) as u32;
        // SAFETY: the read stores `count` whole sectors, no more than `output` holds.
        match unsafe { card_reader_volume_read(self.0 .0, first.0, count, output.as_mut_ptr()) } {
            0 => Ok(()),
            status => Err(FormatError::Device(status)),
        }
    }
}
