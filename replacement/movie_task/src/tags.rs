//! The thumbnail and the camera's Exif block, which stock makes. Stock writes its own whole header into spare memory, and
//! the block is taken from it.
use xm1_movie::engine::level;
use xm1_movie::file::HEADER_BYTES;
use xm1_movie::format::{Format, Size};

use crate::messages::{post, Code};
use crate::stock::*;

/// Behind the clip's slots, in stock's ring.
pub const SPARE: u32 = 0x0b80_0000;
/// As in stock's request. The planner needs more than the header takes.
pub const SPARE_BYTES: u32 = 1 << 20;
const BOXES: u32 = DATA + 744;
const PLACES: u32 = DATA + 660;
const HEADER_PLACE: u32 = DATA + 656;
/// The block's box is the last one before the space up to the data, and has room for 64 KiB.
const SEARCHED: usize = 0x1_0100;
const SECOND: u32 = 1;

/// Gives stock's header what it reads of the writer's memory (`0x11d9df8`).
pub fn prepare(format: Format, limit: u16, seconds: u16, space: u64) {
    let (size, pictures) = (format.size(), format.rate().pictures());
    let hundredths = match pictures {
        60 => 0x176a,
        30 => 0xbb5,
        _ => 0x960,
    };
    for (offset, value) in [(480, size.width()), (482, size.coded_height()), (484, hundredths), (486, limit), (488, seconds)] { write_half(DATA + offset, value); }
    write_byte(DATA + 490, pictures as u8);
    write_byte(DATA + 491, pictures as u8 / 2);
    write(DATA + 492, level(format).into());
    for offset in [472, 476, 496, 616, 620, 624, 632, 640, 644, BOXES - DATA, BOXES + 4 - DATA] { write(DATA + offset, 0); }
    write(DATA + 636, format.rate().sound_bytes());
    write(DATA + 648, space as u32);
    write(DATA + 652, (space >> 32) as u32);
    write(BOXES + 12, DATA + 776);
    write_half(BOXES + 8, pictures as u16);
    write_half(BOXES + 10, seconds);
    unsafe {
        xm1_stock_plan_header(BOXES, SPARE, SPARE_BYTES, PLACES);
        write(HEADER_PLACE, read(DATA + 736).wrapping_sub(read(PLACES)));
        xm1_stock_begin_header(BOXES);
    }
}

pub fn make_thumbnail() {
    let (width, coded_height) = unsafe { (((DATA + 480) as *const u16).read_volatile(), ((DATA + 482) as *const u16).read_volatile()) };
    let height = if coded_height == Size::Full.coded_height() { Size::Full.height() } else { coded_height };
    let start = Place::Start.at();
    unsafe {
        xm1_stock_convert_thumbnail(read(start + 8), read(start + 180), width.into(), 0, height.into());
        xm1_stock_code_thumbnail(1, start + 12, thumbnail_is_ready);
    }
}
extern "C" fn thumbnail_is_ready(_: u32) { post(Code::Thumbnail, 0) }

pub fn file_time() -> u32 {
    let mut seconds = 0;
    unsafe { xm1_stock_file_time(SECOND, &mut seconds) };
    seconds
}

/// Empty when stock's header has none.
pub fn block() -> &'static [u8] {
    let header = unsafe {
        xm1_stock_name_tags(BOXES, read(Place::Start.at() + 184));
        xm1_stock_date_header(BOXES, 1, 1);
        xm1_stock_finish_header(BOXES);
        xm1_stock_write_header(BOXES, SPARE, read(HEADER_PLACE));
        // No line of it may reach memory after the clip.
        xm1_stock_clean_cache(0, 0);
        core::slice::from_raw_parts(SPARE as *const u8, HEADER_BYTES)
    };
    let tail = &header[HEADER_BYTES - SEARCHED..];
    let Some(at) = tail.windows(4).position(|name| name == b"MVTG") else { return &[] };
    let word = |at: usize| tail.get(at..at + 4).map_or(0, |bytes| u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])) as usize;
    tail.get(at + 20..at + 16 + word(at + 12)).unwrap_or(&[])
}
