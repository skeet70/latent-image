//! Raw page transfers on the mounted card, for Task 28.

use crate::completion::{readiness, ClientStatus, Media, RawStatus, ReadinessMode};
use crate::media_io::{Device, Sectors};
use crate::stock::{read_byte, read_word, write_word, ATTACH_STATE};
use xm1_trace_wire::journal_area_progress::TOO_SLOW;

pub const DEVICE: Device = Device(0);
const CONTEXT: u32 = 0x42163800;
const TICK: u32 = 0x400c0800;

/// Two seconds, in ticks of 10 ms. The longest of 32 writes measured on Body B took 202 ms. A try without an answer from the card takes
/// 20 s. Stock's driver makes four and reports good even if all failed; tries that end with an error can fail within the limit.
const LONGEST_TRANSFER: u32 = 200;

/// A transfer's status with the mark of one that took too long.
#[inline(always)]
pub fn timed(raw: u32, ticks: u32) -> u32 {
    if ticks > LONGEST_TRANSFER { raw | TOO_SLOW } else { raw }
}

extern "C" {
    pub fn file_service_read_pages(device: u32, first: u32, count: u32, buffer: u32) -> u32;
    pub fn file_service_write_pages(device: u32, first: u32, count: u32, buffer: u32) -> u32;
}

/// The mounted card, as long as both stay the same.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Volume {
    pub registration: u32,
    pub capacity: Sectors,
}

pub fn volume() -> Option<Volume> {
    if read_word(0x910204) != CONTEXT || read_word(CONTEXT + 0x114) != DEVICE.0
        || read_word(0x917f6c) != 6 || read_word(0x95c9a4) != DEVICE.0
        || read_word(0x9738c8) != 6 {
        return None;
    }
    let registration = read_word(0x95c998);
    let capacity = Sectors(read_word(CONTEXT + 0x16c50));
    let flags = read_byte(CONTEXT + 0x16bd8);
    (registration != 0 && readiness(Media::Present { flags }, ReadinessMode(1)).status == ClientStatus::OK)
        .then_some(Volume { registration, capacity })
}

/// The word by which an attach knows that it need not mount again. Each raw transfer clears it; one outside the mounted
/// volume's FAT, directories and catalog may put it back.
#[derive(Clone, Copy)]
pub struct AttachMark(u32);

impl AttachMark {
    pub fn take() -> Self { Self(read_word(ATTACH_STATE)) }
    pub fn restore(self) { write_word(ATTACH_STATE, self.0) }
}

pub fn took_too_long(status: RawStatus) -> bool {
    status.0 & TOO_SLOW != 0
}

/// Marks the volume detached and transfers `count` sectors at `page`. Status 0 of a failure: the volume is not `expected`.
#[inline(never)]
pub fn transfer(service: unsafe extern "C" fn(u32, u32, u32, u32) -> u32, page: u32, first: u32, count: Sectors, expected: Volume) -> Result<(), RawStatus> {
    if volume() != Some(expected) { return Err(RawStatus(0)); }
    write_word(ATTACH_STATE, u32::MAX);
    let began = read_word(TICK);
    let raw = unsafe { service(DEVICE.0, first, count.0, page) };
    let raw = timed(raw, read_word(TICK).wrapping_sub(began));
    if raw == 0 && volume() == Some(expected) { Ok(()) } else { Err(RawStatus(raw)) }
}
