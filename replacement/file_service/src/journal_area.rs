//! Copies each generation of the startup journal from `xm1trace.bin` to the card area before the first partition.

use core::hint::black_box;
use xm1_settings_file::area::{leaves_the_area_free, read_marker, Place, SectorPage, SlotPage, Unit};
use xm1_settings_file::record::crc32;
use xm1_trace_wire::journal::area::{CRC_OFFSET, GAP_BYTES, GAP_OFFSET, TAG};
use xm1_trace_wire::journal_area_progress::{Step, ALIAS, COPIES, FAILED_SHIFT, LAST_FAILURE, LAST_GENERATION_SHIFT};

use crate::journal_writer::{is_generation, read_pages, write_pages, Lane, Lba, Volume, SECTORS};
use crate::media_io::Sectors;
use crate::stock::{read_word, write_word};

/// The generation in `source`, once written there.
pub(crate) struct Written {
    pub(crate) generation: u32,
    pub(crate) build: u32,
    pub(crate) source: Lba,
}

/// Transfers through the journal's page.
struct Transfers<'a> { page: u32, expected: Volume, lane: Option<&'a Lane>, clean: bool }

impl Transfers<'_> {
    #[inline(never)]
    fn read(&mut self, first: u32, count: Sectors) -> bool {
        let passed = read_pages(self.page, Lba(first), count, None, self.expected, self.lane);
        self.clean &= passed;
        passed
    }

    fn write(&mut self, first: u32) -> bool {
        let passed = write_pages(self.page, Lba(first), self.expected, self.lane);
        self.clean &= passed;
        passed
    }

    fn bytes(&mut self) -> &mut SlotPage { unsafe { &mut *(self.page as *mut SlotPage) } }

    fn sector(&mut self) -> &SectorPage { unsafe { &*(self.page as *const SectorPage) } }

    fn copy(&mut self, written: &Written) -> Result<(), Step> {
        if !self.read(0, Sectors(1)) || !leaves_the_area_free(self.sector()) { return Err(Step::Table); }
        if !self.read(Unit::Marker.first().0, Sectors(1)) { return Err(Step::Marker); }
        let Some(card) = read_marker(self.sector()) else { return Err(Step::Marker) };
        let place = Place { card, unit: if written.generation % 2 == 0 { Unit::JournalB } else { Unit::JournalA } };
        let target = place.unit.first().0;
        if !self.read(target, SECTORS) || !place.wrote(self.bytes()) { return Err(Step::Target); }
        if !self.read(written.source.0, SECTORS) || !is_generation(self.bytes(), written.generation, written.build) {
            return Err(Step::Source);
        }
        shorten(self.bytes());
        place.encode_in_place(self.bytes());
        if self.write(target) { Ok(()) } else { Err(Step::Write) }
    }
}

/// Whether every transfer passed; what is wrong with the area is only counted.
#[inline(never)]
pub(crate) fn copy(written: &Written, page: u32, expected: Volume, lane: Option<&Lane>) -> bool {
    let mut transfers = Transfers { page, expected, lane, clean: true };
    let mut shift = 0;
    if let Err(step) = transfers.copy(written) {
        write_word(LAST_FAILURE | ALIAS, written.generation << LAST_GENERATION_SHIFT | step as u32);
        shift = FAILED_SHIFT;
    }
    write_word(COPIES | ALIAS, read_word(COPIES | ALIAS) | 1 << (shift + written.generation));
    transfers.clean
}

/// Makes the file's record the area's, at the page's front.
fn shorten(page: &mut SlotPage) {
    for at in GAP_OFFSET as usize..CRC_OFFSET as usize {
        // The black box keeps the loop from becoming a call to `memmove`.
        if let (Some(byte), Some(to)) = (black_box(page.get(at + GAP_BYTES as usize).copied()), page.get_mut(at)) { *to = byte; }
    }
    page[..TAG.len()].copy_from_slice(&TAG);
    let crc = crc32(&[&page[..CRC_OFFSET as usize]]);
    page[CRC_OFFSET as usize..CRC_OFFSET as usize + 4].copy_from_slice(&crc.to_le_bytes());
}
