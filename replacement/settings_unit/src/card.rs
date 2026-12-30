//! The unit's part of stock's media task.

use xm1_file_service::media_io::Sectors;
use xm1_file_service::raw_card::{self, file_service_read_pages, file_service_write_pages, AttachMark, Volume};
use xm1_settings_file::area::{Sector, SlotPage, SLOT_SECTORS};
use xm1_settings_file::raw::{Card, Raw, Transfer};
use xm1_settings_keeper::Event;
use xm1_settings_file::record::{crc32, BodyIdentity, BuildId};

use crate::camera::{holds, stock};
use crate::message::{tell_application, SETTINGS};
use crate::DESK;

const ATTACH: u16 = 0x2c00;
/// The uncached view of memory.
const ALIAS: u32 = 0x4000_0000;

/// Aligned, so that stock's driver moves it by DMA. Word by word, each try of a write that fails would take 20 s.
#[repr(C, align(32))]
struct Page(SlotPage);

/// Reached through `ALIAS` alone.
static mut PAGE: Page = Page([0; SLOT_SECTORS * 512]);

unsafe extern "C" {
    fn xm1_stock_attach(done: extern "C" fn()) -> i32;
}

extern "C" fn attached() {}

struct MediaCard;

impl MediaCard {
    fn page(&self) -> u32 {
        (&raw const PAGE) as u32 + ALIAS
    }

    fn transfer(&self, service: unsafe extern "C" fn(u32, u32, u32, u32) -> u32, Sector(first): Sector, count: usize) -> Transfer {
        let Some(volume) = raw_card::volume() else { return Transfer::Failed };
        match raw_card::transfer(service, self.page(), first, Sectors(count as u32), volume) {
            Ok(()) => Transfer::Passed,
            Err(status) if raw_card::took_too_long(status) => Transfer::TooSlow,
            Err(_) => Transfer::Failed,
        }
    }
}

impl Card for MediaCard {
    type Volume = Volume;
    type AttachMark = AttachMark;

    fn volume(&self) -> Option<Volume> {
        raw_card::volume()
    }

    fn locked(&self) -> bool {
        const PORT_12_INPUT: u32 = 0xfff8_9314;
        unsafe { stock::<u32>(PORT_12_INPUT) & 1 << 6 != 0 }
    }

    fn page(&mut self) -> &mut SlotPage {
        // SAFETY: only the media task reaches the page, and only through the card it has borrowed.
        unsafe { &mut *(MediaCard::page(self) as *mut SlotPage) }
    }

    fn read(&mut self, first: Sector, count: usize) -> Transfer {
        self.transfer(file_service_read_pages, first, count)
    }

    fn write(&mut self, first: Sector) -> Transfer {
        self.transfer(file_service_write_pages, first, SLOT_SECTORS)
    }

    fn attach_mark(&self) -> AttachMark {
        AttachMark::take()
    }

    fn restore(&mut self, mark: AttachMark) {
        mark.restore();
    }

    fn request_attach(&mut self) {
        unsafe { xm1_stock_attach(attached) };
    }
}

/// A CRC over each quarter of 256 bytes of the body's adjustment data that differ between two bodies and that no capture
/// of one body found changed.
fn body() -> BodyIdentity {
    const ADJUSTMENT: u32 = 0x41ac_d800 + 0x5_1000;
    let mut identity = [0; 16];
    for (quarter, crc) in identity.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let bytes: [u8; 64] = core::array::from_fn(|at| unsafe { stock(ADJUSTMENT + 64 * quarter as u32 + at as u32) });
        *crc = crc32(&[&bytes]).to_le_bytes();
    }
    BodyIdentity(identity)
}

fn build() -> BuildId {
    BuildId(unsafe { stock(0x40ac_a410) })
}

static mut CARD: Raw<MediaCard> = Raw::new(MediaCard);

/// After each request of the media task, whose header is stock's: the code in the first half word.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_settings_media(header: *const u16) {
    let card = &mut *(&raw mut CARD);
    let event = match header.read_volatile() {
        ATTACH => Event::Mounted,
        SETTINGS => Event::Asked,
        _ => return,
    };
    if DESK.serve(card, event, || (body(), build()), || !holds().any()) {
        tell_application();
    }
}
