//! Which raw frame an exposure gets, and whether there is one.

use super::picture_order_stock::picture_record;
use super::pictures::{begun, drop_exposure, loadtest_takes_single, Bracket, Class, Picture, BASE_FRAME, DARK_FRAME, DRIVE, MODE, MODE_FAST_SERIES, MULTIPLE_EXPOSURE, SERIES, TAKEN};
use super::shared::{Address32, ByteOffset};

/// Where an entry of a pool lies, and to whom it belongs.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub(super) struct Entry(Address32);
/// An entry kept from all others: its pool in the first half word, 0 for none.
#[repr(C)]
#[derive(Clone, Copy)]
struct Kept([u32; 3]);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Pool {
    RequestBlock = 7,
    RawFrames = 20,
    StillWork = 22,
    /// Raw frames that other pictures' steps may take too.
    SharedFrames = 43,
}
/// What an entry is to its picture.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Use {
    Work = 0,
    Frame = 1,
    BaseFrame = 10,
    DarkFrame = 12,
}
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub(super) enum Shutter {
    Open = 0,
    Closed = 1,
}

unsafe extern "C" {
    fn xm1_pipeline_objects_free(pool: Pool) -> u32;
    fn xm1_pictures_pool_size(pool: Pool) -> u32;
    fn xm1_pictures_pool_next(pool: Pool) -> Entry;
    fn xm1_pictures_pool_at(pool: Pool, index: u32) -> Entry;
    fn xm1_pictures_pool_owned(holder: Address32, pool: Pool, kind: Use) -> Entry;
    fn xm1_pictures_pool_take(holder: Address32, pool: Pool, kind: Use, wanted: u32);
    fn xm1_pictures_pool_keep(pool: Pool, kept: *mut Kept);
    fn xm1_pictures_pool_give_back(kept: *mut Kept);
}

const HOLDER: u32 = 0x7c;
const KEEPS_ORDER: u32 = 0x27a8;
const NO_SECOND_POOL: u32 = 0x5a8;
const PROGRAM: u32 = 0x550;
const SPECIAL: [u32; 2] = [0x614, 0x61c];

const FRAME_POOL: ByteOffset = ByteOffset(0x3ac);
const FRAME_USE: ByteOffset = ByteOffset(0x3b0);

/// Frames that a series shares: series, pool, use and the kept entry, 0 in the series for a free place.
const SHARED: Address32 = Address32(0x0157_d484);
const SHARED_BYTES: u32 = 52;
const SHARED_PLACES: u32 = 32;
const SHARED_SEARCHED: u32 = 10;
const KEPT: ByteOffset = ByteOffset(0xc);
const KEPT_ENTRY: ByteOffset = ByteOffset(0x14);

/// The pictures a composed one keeps frames for, in order.
const MOST_KEPT: usize = 5;

impl Entry {
    fn address(self) -> u32 {
        unsafe { self.0.offset(ByteOffset(4)).word() }
    }
    fn position(self) -> u32 {
        let size = unsafe { xm1_pictures_pool_size(Pool::RawFrames) };
        (0..size).find(|&at| unsafe { xm1_pictures_pool_at(Pool::RawFrames, at) }.address() == self.address()).unwrap_or(size)
    }
}

fn shared_place(at: u32) -> Address32 {
    SHARED.offset(ByteOffset(at * SHARED_BYTES))
}
fn shared_frame(series: u32, pool: Pool, kind: Use) -> Entry {
    let key = [series, pool as u32, kind as u32];
    let read = |at: u32| [0, 4, 8].map(|field| unsafe { shared_place(at).offset(ByteOffset(field)).word() });
    if let Some(free) = (0..SHARED_PLACES).find(|&at| read(at)[0] == 0) {
        let place = shared_place(free);
        unsafe { xm1_pictures_pool_keep(pool, place.offset(KEPT).0 as *mut Kept) };
        for (field, value) in [0, 4, 8].into_iter().zip(key) {
            unsafe { place.offset(ByteOffset(field)).write_word(value) };
        }
    }
    let at = (0..SHARED_SEARCHED).find(|&at| read(at) == key).unwrap_or(SHARED_SEARCHED);
    Entry(Address32(unsafe { shared_place(at).offset(KEPT_ENTRY).word() }))
}

impl Picture {
    fn holder(self) -> Address32 {
        self.at(HOLDER)
    }
    fn owned(self, pool: Pool, kind: Use) -> Entry {
        unsafe { xm1_pictures_pool_owned(self.holder(), pool, kind) }
    }
    fn take(self, pool: Pool, kind: Use) -> Entry {
        unsafe { xm1_pictures_pool_take(self.holder(), pool, kind, 1) };
        self.owned(pool, kind)
    }

    /// Whether this exposure needs a still buffer, which the later ones of its picture or series share.
    fn takes_still_buffer(self, class: Class) -> bool {
        match class {
            Class::Series if self.word(MODE) != MODE_FAST_SERIES => begun() == 1,
            Class::Composed => self.base() == Some(self),
            Class::Mode29 => false,
            _ => true,
        }
    }

    fn uses_shared_frames(self) -> bool {
        let plain = self.word(DRIVE) == 0 && matches!(self.word(PROGRAM), 0x97 | 0x98);
        self.word(NO_SECOND_POOL) != 1 && !plain && self.word(MULTIPLE_EXPOSURE) != 1 && SPECIAL.iter().all(|&field| self.word(field) == 0)
    }

    fn has_room(self) -> bool {
        let class = self.class();
        let every_frame = class == Class::Series && self.drive_3_or_7() && self.exposures_ended();
        let free = |pool| unsafe { xm1_pipeline_objects_free(pool) };
        let needed = if every_frame { [Pool::RawFrames, Pool::SharedFrames].into_iter().map(|pool| unsafe { xm1_pictures_pool_size(pool) }).sum() } else { 1 };
        if self.takes_still_buffer(class) && free(Pool::StillWork) == 0 {
            return false;
        }
        let shared = |frames| if self.uses_shared_frames() { frames + free(Pool::SharedFrames) } else { frames };
        needed <= shared(free(Pool::RawFrames))
    }

    fn frame_use(self, class: Class, shutter: Shutter) -> Use {
        match (shutter, class) {
            (Shutter::Closed, _) => Use::DarkFrame,
            (_, Class::Composed) if self.word(MODE) != 0x1a && self.word(BASE_FRAME) != 1 => Use::Frame,
            (_, Class::Composed) => Use::BaseFrame,
            _ if loadtest_takes_single() || class == Class::Mode29 => Use::Frame,
            _ => Use::BaseFrame,
        }
    }

    /// Whether exposure `number` of a composition, the third or fourth, may lie in `entry`: between the frames it is composed with.
    fn keeps_order(self, number: u32, entry: Entry) -> bool {
        let frame = |picture: Option<Picture>, kind| picture.map(|picture| picture.owned(Pool::RawFrames, kind));
        let above = |entry: Entry, other: Entry| entry.address() > other.address();
        let at = |index| unsafe { xm1_pictures_pool_at(Pool::RawFrames, index) };
        match number {
            3 => {
                frame(self.last(), Use::Frame).is_some_and(|last| above(entry, last))
                    && frame(self.base(), Use::BaseFrame).is_some_and(|base| base.position().checked_sub(1).is_some_and(|before| above(at(before), entry)))
            }
            4 => {
                let base = self.base();
                frame(base.and_then(|base| base.before(1, TAKEN)), Use::Frame).is_some_and(|next| above(entry, next))
                    && frame(base, Use::BaseFrame).is_some_and(|base| above(base, entry))
            }
            _ => false,
        }
    }

    /// The raw frame for an exposure, twice in stock's form. `None` for a dark frame that was not asked for.
    pub(super) fn take_frame(self, class: Class, shutter: Shutter) -> Option<Entry> {
        let size = unsafe { xm1_pictures_pool_size(Pool::RawFrames) };
        let kind = self.frame_use(class, shutter);
        let pool = if unsafe { xm1_pipeline_objects_free(Pool::RawFrames) } as i32 > 0 { Pool::RawFrames } else { Pool::SharedFrames };
        let mut kept = [Kept([0; 3]); MOST_KEPT];
        let kept = &mut kept[..(size.saturating_sub(4) as usize).min(MOST_KEPT)];
        let ordered = class == Class::Composed && self.word(KEEPS_ORDER) == 1;
        if ordered && shutter == Shutter::Open && begun() > 2 {
            for place in kept.iter_mut() {
                if self.keeps_order(begun(), unsafe { xm1_pictures_pool_next(Pool::RawFrames) }) {
                    break;
                }
                unsafe { xm1_pictures_pool_keep(pool, place) };
            }
        }
        let frame = (shutter == Shutter::Open || self.word(DARK_FRAME) != 1).then(|| {
            let frame = if self.bracket() == Bracket::OneExposure { shared_frame(self.word(SERIES), pool, kind) } else { self.take(pool, kind) };
            if shutter == Shutter::Open {
                let record = picture_record(self.0);
                unsafe { record.offset(FRAME_POOL).write_word(pool as u32); record.offset(FRAME_USE).write_word(kind as u32) };
            }
            frame
        });
        if class == Class::Series && shutter == Shutter::Closed {
            drop_exposure(self);
        }
        for place in kept.iter_mut().filter(|place| place.0[0] as u16 != 0) {
            unsafe { xm1_pictures_pool_give_back(place) };
        }
        frame
    }

    /// Its address, 0 for an exposure that takes none.
    pub(super) fn take_still_buffer(self, class: Class, shutter: Shutter) -> u32 {
        if shutter == Shutter::Open && self.takes_still_buffer(class) { self.take(Pool::StillWork, Use::Work).address() } else { 0 }
    }
    pub(super) fn take_request_block(self) {
        unsafe { xm1_pictures_pool_take(self.holder(), Pool::RequestBlock, Use::Work, 1) };
    }
}

impl Shutter {
    pub(super) fn parse(word: u32) -> Self {
        if word == 0 { Self::Open } else { Self::Closed }
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_have_room(picture: u32) -> u32 {
    Picture(picture).has_room().into()
}

#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_take_frame(picture: u32, class: u32, kind: u32, first: *mut Entry, second: *mut Entry) {
    let Some(class) = Class::parse(class) else { return };
    if let Some(frame) = Picture(picture).take_frame(class, Shutter::parse(kind)) {
        unsafe { first.write(frame); second.write(frame) };
    }
}

/// `address` gets 0 for an exposure that takes none.
#[unsafe(no_mangle)]
unsafe extern "C" fn xm1_pictures_take_still_buffer(picture: u32, class: u32, kind: u32, address: *mut u32) {
    let buffer = Class::parse(class).map_or(0, |class| Picture(picture).take_still_buffer(class, Shutter::parse(kind)));
    unsafe { address.write(buffer) };
}
