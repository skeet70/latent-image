use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
use xm1_settings_file::notes::Tick;
use xm1_settings_file::record::{crc32, CardNumber, Counter, Gains, Note};
use xm1_settings_file::store::{Busy, NotKept};
use xm1_settings_keeper::{Body, Custom, Payload, Reply, Request, Shown};
use xm1_settings_table::{PropertyId, StoredCode};

use crate::bank;
use crate::card::body;
use crate::message::{tell_application_later, tell_media};

/// Stock's record of the settings, its copies and its load address.
const RECORD: u32 = 0x0096_cc64;
const RECORD_BYTES: u32 = 0x1c2;
const NAMED_COPY: u32 = 0x0096_ce26;
const PREVIOUS: u32 = 0x0089_ec00;
const RECORD_BODY: u32 = RECORD + 0x10;
/// The header's live copy: file number, folder number.
const HEADER: u32 = 0x409c_281c;
const GAINS: u32 = HEADER + 0x128;
/// The record a value belongs to: 0 for C's own.
const ORDINARY: u32 = 1;

unsafe extern "C" {
    fn xm1_stock_get(property: u32, copy: u32, previous: u32, record: u32) -> u32;
    fn xm1_stock_set(property: u32, code: u32, copy: u32, record: u32) -> u32;
    fn xm1_stock_load_record(body: u32) -> i32;
    fn xm1_stock_save_record(body: u32) -> i32;
    fn xm1_stock_building_live(on: u32);
    fn xm1_stock_build_live(mode: u32, reason: u32);
    fn xm1_stock_copy_live(to: u32, from: u32);
    fn xm1_stock_send_live(parts: u32) -> i32;
    fn xm1_stock_sleep(milliseconds: u32);
    fn xm1_stock_input_event(code: u32, argument: u32) -> i32;
}

/// Why the settings are not kept, as `NotKept` numbers it, or 0.
#[unsafe(no_mangle)]
#[unsafe(link_section = ".bss.XM1_SETTINGS_NOT_KEPT")]
static XM1_SETTINGS_NOT_KEPT: AtomicU32 = AtomicU32::new(0);

/// # Safety
/// `address` is a `T` that stock keeps for as long as it runs.
pub unsafe fn stock<T: Copy>(address: u32) -> T {
    read_volatile(address as *const T)
}

pub struct Camera;

impl Camera {
    /// A session with values of its own, which end with it.
    pub fn in_temporary_session(&self) -> bool {
        unsafe { stock::<u32>(0x0095_4510) == 1 }
    }
}

/// Files are open, or a shot is not finished.
fn pictures_open() -> bool {
    const OPEN_FILES: u32 = 0x0091_0218 + 0x70;
    const SHOT: u32 = 0x016f_83ac;
    unsafe { stock::<u32>(OPEN_FILES) != 0 || !matches!(stock::<u32>(SHOT), 0 | 8 | 9) }
}

/// A device that has to come to rest is moving. The words are zero in an image without the fault path.
fn armed() -> bool {
    const WORDS: u32 = 0x40b2_0fc0;
    (0..5).any(|class| unsafe { stock::<u32>(WORDS + 4 * class) } & 1 << 31 != 0)
}

/// Another mode than shooting and playback, or on the way to one. A computer gets the card only there.
fn usb_session() -> bool {
    const MODE: u32 = 0x0095_00ec;
    const NEXT_MODE: u32 = 0x0095_00f8;
    unsafe { !matches!(stock::<u32>(MODE), 3 | 4) || stock::<u32>(NEXT_MODE) != 0 }
}

/// The media task looks again before it writes. The shutter button is the desk's to know.
pub fn holds() -> Busy {
    Busy { pictures_open: pictures_open(), armed: armed(), half_pressed: false, usb_session: usb_session() }
}

fn copy_record(to: u32) {
    for at in 0..RECORD_BYTES {
        unsafe { write_volatile((to + at) as *mut u8, stock(RECORD + at)) };
    }
}

/// C's values within a record, and where stock loads them from.
const CUSTOM_IN_RECORD: u32 = 0x140;
const CUSTOM_STORED: u32 = 0x409c_295c;

impl Custom for Camera {
    /// Most setters then change C's record.
    fn at_custom(&self) -> bool {
        const DIAL_RECORD: u32 = 0x0095_1564;
        const CUSTOM: u32 = 3;
        unsafe { stock::<u32>(DIAL_RECORD) == CUSTOM }
    }

    fn custom(&self) -> Payload {
        unsafe { stock(RECORD + CUSTOM_IN_RECORD) }
    }

    fn put_custom(&mut self, payload: &Payload) {
        for to in [RECORD + CUSTOM_IN_RECORD, NAMED_COPY + CUSTOM_IN_RECORD, PREVIOUS + CUSTOM_IN_RECORD, CUSTOM_STORED] {
            for (at, &byte) in (to..).zip(payload) {
                unsafe { write_volatile(at as *mut u8, byte) };
            }
        }
    }

    fn enter_custom(&mut self) -> bool {
        const DIAL_AT_C: u32 = 0x317;
        const PRESSED: u32 = 0x110;
        unsafe { xm1_stock_input_event(DIAL_AT_C, PRESSED) == 0 }
    }

    fn request(&self) -> Option<Request> {
        bank::request()
    }

    fn reply(&mut self, reply: Reply) {
        bank::reply(reply);
    }

    fn show_bank(&mut self, shown: &Shown) {
        bank::show(shown);
    }
}

impl Body for Camera {
    fn now(&self) -> Tick {
        Tick(unsafe { stock(0x400c_0800) })
    }

    fn holds(&self) -> Busy {
        holds()
    }

    fn ordinary(&self, id: PropertyId) -> StoredCode {
        StoredCode(unsafe { xm1_stock_get(id.0.into(), 0, 0, ORDINARY) } as u16)
    }

    /// As stock's setter does for one value. The copies are what stock restores the record from.
    fn put(&mut self, settings: impl Iterator<Item = Note>) {
        unsafe { xm1_stock_load_record(RECORD_BODY) };
        for note in settings {
            unsafe { xm1_stock_set(note.id.0.into(), note.code.0.into(), 0, ORDINARY) };
        }
        unsafe { xm1_stock_save_record(RECORD_BODY) };
        copy_record(NAMED_COPY);
        copy_record(PREVIOUS);
    }

    /// As stock does when the dial turns (`0xd1a7d8`). Its build at the start, `0x6439ac`, would also reset the count of
    /// pictures left.
    fn take_up(&mut self) {
        const START: u32 = 0x0095_00ec;
        const SHOOTING: u32 = 3;
        const LIVE: u32 = 0x0095_6838;
        const LIVE_COPY: u32 = 0x0095_a6b4;
        const DIAL_TURNED: u32 = 0x1b;
        const ALL: u32 = 0x7e;
        unsafe {
            if stock::<u32>(START) != SHOOTING {
                return;
            }
            xm1_stock_building_live(1);
            xm1_stock_build_live(stock(LIVE), DIAL_TURNED);
            xm1_stock_building_live(0);
            xm1_stock_copy_live(LIVE_COPY, LIVE);
            xm1_stock_send_live(ALL);
        }
    }

    fn counter(&self) -> Counter {
        unsafe { Counter { folder: stock(HEADER + 2), file: stock(HEADER) } }
    }

    fn gains(&self) -> Gains {
        unsafe { stock(GAINS) }
    }

    /// Stock has filled the live copy and the pictures' copy before the card was read, and a photo has what these hold.
    /// Both start with green, the stored gains with red (`0xd1d368`).
    fn put_gains(&mut self, gains: Gains) {
        const LIVE: u32 = 0x0094_33f8;
        const PICTURES: u32 = 0x0152_9fd8;
        let Gains([r, g, b, r2, g2, b2]) = gains;
        for (to, gains) in [(GAINS, gains.0), (LIVE, [g, r, b, g2, r2, b2]), (PICTURES, [g, r, b, g2, r2, b2])] {
            for (at, gain) in (to..).step_by(2).zip(gains) {
                unsafe { write_volatile(at as *mut u16, gain) };
            }
        }
    }

    /// From the ticks since the start, the timer's count below them and the body.
    fn new_card_number(&self) -> CardNumber {
        let ticks = self.now().0.to_le_bytes();
        let timer = unsafe { stock::<u32>(0xfff9_1000) }.to_le_bytes();
        let body = body().0;
        let half = |salt: u8| crc32(&[&[salt], &ticks, &timer, &body]).to_le_bytes();
        let ([a, b, c, d], [e, f, g, h]) = (half(1), half(2));
        CardNumber([a, b, c, d, e, f, g, h])
    }

    /// Stock writes the header to the clock chip with its next save, which the guards refuse.
    fn put_counter(&mut self, counter: Counter) {
        unsafe {
            write_volatile((HEADER + 2) as *mut u16, counter.folder);
            write_volatile(HEADER as *mut u16, counter.file);
        }
    }

    fn tell_media(&mut self) -> bool {
        tell_media()
    }

    fn wake_later(&mut self) {
        tell_application_later();
    }

    fn sleep(&mut self) {
        const TICK_MS: u32 = 10;
        unsafe { xm1_stock_sleep(TICK_MS) };
    }

    fn show(&mut self, not_kept: Option<NotKept>) {
        XM1_SETTINGS_NOT_KEPT.store(not_kept.map_or(0, |reason| reason as u32), Relaxed);
    }
}
