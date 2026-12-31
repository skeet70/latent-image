//! Copies each generation of the startup journal from `xm1trace.bin` to the card area before the first partition.

use core::hint::black_box;
use xm1_settings_file::area::{leaves_the_area_free, read_marker, Place, SectorPage, SlotPage, Unit};
use xm1_settings_file::record::crc32;
use xm1_trace_wire::journal::area::{self, GAP_BYTES, GAP_OFFSET};
use xm1_trace_wire::journal::{self, CAPACITY, CRC_OFFSET, RECORDS_OFFSET, RING_HEADER_BYTES, WRAP_CAPACITY, WRAP_OFFSET};
use xm1_trace_wire::journal_area_progress::{failure, Step, COPIES, FAILURE, TOO_SLOW};
use xm1_trace_wire::RECORD_BYTES;

use crate::completion::RawStatus;
use crate::media_io::Sectors;

/// The generation whose slot in the file starts at `source`, once written there.
pub struct Written {
    pub generation: u32,
    pub build: u32,
    pub source: u32,
}

/// Status 0 of a failed transfer: the volume is not the one the journal began on.
pub trait Port {
    fn page(&mut self) -> &mut SlotPage;
    /// Fills the front of `page`.
    fn read(&mut self, first: u32, count: Sectors) -> Result<(), RawStatus>;
    /// Writes all of `page`.
    fn write(&mut self, first: u32) -> Result<(), RawStatus>;
    /// The words of `journal_area_progress`.
    fn word(&self, at: u32) -> u32;
    fn set_word(&mut self, at: u32, value: u32);
}

/// Two seconds, in ticks of 10 ms. The longest of 32 writes measured on Body B took 202 ms. One try that fails takes 20 s, and stock's
/// driver reports a write whose four tries failed as good.
const LONGEST_TRANSFER: u32 = 200;

/// A transfer's status with the mark of one that took too long.
#[inline(always)]
pub fn timed(raw: u32, ticks: u32) -> u32 {
    if ticks > LONGEST_TRANSFER { raw | TOO_SLOW } else { raw }
}

/// `transfer` is the status of a transfer that failed, `None` for contents that are not as expected.
struct Failure { step: Step, transfer: Option<RawStatus> }

const SLOT: Sectors = Sectors(8);

#[inline(never)]
fn read<P: Port>(port: &mut P, step: Step, first: u32, count: Sectors) -> Result<&mut SlotPage, Failure> {
    match port.read(first, count) {
        Ok(()) => Ok(port.page()),
        Err(status) => Err(Failure { step, transfer: Some(status) }),
    }
}

fn check(step: Step, holds: bool) -> Result<(), Failure> {
    if holds { Ok(()) } else { Err(Failure { step, transfer: None }) }
}

fn sector(page: &SlotPage) -> &SectorPage {
    const { assert!(size_of::<SectorPage>() <= size_of::<SlotPage>()) };
    page.first_chunk().unwrap_or(&[0; 512])
}

fn transact<P: Port>(port: &mut P, written: &Written) -> Result<(), Failure> {
    check(Step::Table, leaves_the_area_free(sector(read(port, Step::Table, 0, Sectors(1))?)))?;
    let marker = read(port, Step::Marker, Unit::Marker.first().0, Sectors(1))?;
    let Some(card) = read_marker(sector(marker)) else { return check(Step::Marker, false) };
    let place = Place { card, unit: if written.generation % 2 == 0 { Unit::JournalB } else { Unit::JournalA } };
    let target = place.unit.first().0;
    check(Step::Target, place.wrote(read(port, Step::Target, target, SLOT)?))?;
    let page = read(port, Step::Source, written.source, SLOT)?;
    check(Step::Source, is_generation(page, written.generation, written.build))?;
    shorten(page);
    place.encode_in_place(page);
    port.write(target).map_err(|status| Failure { step: Step::Write, transfer: Some(status) })
}

/// Whether every transfer passed. The first failure of any kind ends the copies until the next start.
#[inline(never)]
pub fn copy<P: Port>(port: &mut P, written: &Written) -> bool {
    if port.word(FAILURE) != 0 { return true; }
    let Err(Failure { step, transfer }) = transact(port, written) else {
        port.set_word(COPIES, port.word(COPIES) | 1 << written.generation);
        return true;
    };
    port.set_word(FAILURE, failure(written.generation, step, transfer.map(|status| status.0)));
    transfer.is_none()
}

/// Makes the file's record the area's, at the page's front.
fn shorten(page: &mut SlotPage) {
    for at in GAP_OFFSET as usize..area::CRC_OFFSET as usize {
        // The black box keeps the loop from becoming a call to `memmove`.
        if let (Some(byte), Some(to)) = (black_box(page.get(at + GAP_BYTES as usize).copied()), page.get_mut(at)) { *to = byte; }
    }
    page[..area::TAG.len()].copy_from_slice(&area::TAG);
    let crc = crc32(&[&page[..area::CRC_OFFSET as usize]]);
    page[area::CRC_OFFSET as usize..area::CRC_OFFSET as usize + 4].copy_from_slice(&crc.to_le_bytes());
}

/// Whether `page` is the file's record of `generation` by `build`.
#[inline(never)]
pub fn is_generation(page: &SlotPage, generation: u32, build: u32) -> bool {
    let word = |at: usize| u32::from_le_bytes([page[at], page[at + 1], page[at + 2], page[at + 3]]);
    let (ring, wrap, crc) = ((RECORDS_OFFSET - RING_HEADER_BYTES) as usize, WRAP_OFFSET as usize, CRC_OFFSET as usize);
    page[..16] == journal::TAG && word(16) == generation && word(20) == build
        && word(ring) == RECORD_BYTES && word(ring + 4) == CAPACITY && word(ring + 8) <= CAPACITY
        && word(wrap) == RECORD_BYTES && word(wrap + 4) == WRAP_CAPACITY && word(wrap + 8) <= word(wrap + 12)
        && word(crc) == crc32(&[&page[..crc]])
}
