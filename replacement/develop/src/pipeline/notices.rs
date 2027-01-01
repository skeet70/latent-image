//! What the frame module tells the program that asked for a picture.

use super::picture_order_stock::picture_record;
use super::pictures::{in_service, Class, Picture, SERVICE};
use super::shared::{Address32, ByteOffset};

/// Set while a session of its own kind takes the pictures.
const SESSION: Address32 = Address32(0x0157_dc08);
const LISTENER: ByteOffset = ByteOffset(0x204);
/// What the program gave for the listener, by the form of the notice.
const OF_BYTES: ByteOffset = ByteOffset(0x20c);
const OF_SERVICE: ByteOffset = ByteOffset(0x210);
const OF_SINGLE: ByteOffset = ByteOffset(0x214);
const OF_SERIES: ByteOffset = ByteOffset(0x21c);
const TOLD: ByteOffset = ByteOffset(0x380);
const TOLD_EXPOSED: u32 = 8;

#[derive(Clone, Copy)]
#[repr(u32)]
pub(super) enum Notice {
    Ended = 0x6a,
    ExposureRequested = 0x101,
    DarkFrameRequested = 0x102,
    FrameArrived = 0x103,
    ExposureBegins = 0x105,
    ExposureEnds = 0x106,
    ExposureOver = 0x107,
    Exposed = 0x108,
    SeriesExposureRequested = 0x10b,
    SeriesFilled = 0x113,
    SmallImageBegins = 0x114,
    SmallImageEnds = 0x115,
    CompositionBegins = 0x116,
}

type InBytes = unsafe extern "C" fn(u32, u32, u32);
type InService = unsafe extern "C" fn(u32, u32, u32, u32, u32);
type OfMode29 = unsafe extern "C" fn(u32, u32, u32, u32, u32, u32, u32, u32);
type OfSeries = unsafe extern "C" fn(u32, u32, i32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32);
type OfSingle = unsafe extern "C" fn(u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32, u32);

/// What a notice says of the frame; addresses, 0 for nothing.
#[derive(Clone, Copy, Default)]
pub(super) struct Details {
    pub(super) small_image: u32,
    pub(super) faces: u32,
    /// Where the detector looks, for a single picture.
    pub(super) area: u32,
    pub(super) detects: bool,
}

fn session() -> u32 {
    unsafe { SESSION.word() }
}

impl Notice {
    fn given(picture: Picture, field: ByteOffset) -> u32 {
        unsafe { picture_record(picture.0).offset(field).word() }
    }
    fn listener(picture: Picture) -> Option<usize> {
        let listener = Self::given(picture, LISTENER);
        (listener != 0).then_some(listener as usize)
    }

    pub(super) fn of_single(self, picture: Picture) {
        self.of_single_with(picture, Details::default());
    }
    fn of_single_with(self, picture: Picture, details: Details) {
        let Some(listener) = Self::listener(picture) else { return };
        let listener: OfSingle = unsafe { core::mem::transmute(listener) };
        unsafe { listener(self as u32, session(), details.small_image, 0, 0, 0, 0, details.faces, details.area, 0, details.detects.into(), 1, 0, 0, Self::given(picture, OF_SINGLE)) };
    }
    pub(super) fn of_series(self, picture: Picture) {
        self.of_series_with(picture, Details::default());
    }
    pub(super) fn of_series_with(self, picture: Picture, details: Details) {
        let Some(listener) = Self::listener(picture) else { return };
        let listener: OfSeries = unsafe { core::mem::transmute(listener) };
        unsafe { listener(self as u32, session(), -1, details.small_image, 0, 0, 0, details.faces, details.detects.into(), 1, 0, 0, 0, Self::given(picture, OF_SERIES)) };
    }
    pub(super) fn of_mode_29(self, picture: Picture) {
        let Some(listener) = Self::listener(picture) else { return };
        let listener: OfMode29 = unsafe { core::mem::transmute(listener) };
        unsafe { listener(self as u32, session(), 0, 0, 0, 0, 0, Self::given(picture, OF_SERVICE)) };
    }

    pub(super) fn of_exposure(self, picture: Picture, details: Details) {
        let [service, bytes] = SERVICE.map(|flag| unsafe { flag.byte() } == 1);
        if !service && !bytes {
            return self.of_single_with(picture, details);
        }
        let Some(listener) = Self::listener(picture) else { return };
        if service {
            let listener: InService = unsafe { core::mem::transmute(listener) };
            unsafe { listener(self as u32, 0, 0, 0, Self::given(picture, OF_SERVICE)) };
        } else {
            let listener: InBytes = unsafe { core::mem::transmute(listener) };
            unsafe { listener(self as u32, 0, Self::given(picture, OF_BYTES)) };
        }
    }
    pub(super) fn of_small_image(self, picture: Picture) {
        match picture.class() {
            Class::Single if !in_service() => self.of_single(picture),
            Class::Series => self.of_series(picture),
            _ => {}
        }
    }
}

impl Picture {
    pub(super) fn tell_exposed(self) {
        match self.class() {
            Class::Single => Notice::Exposed.of_single(self),
            Class::Series => Notice::Exposed.of_series(self),
            _ => {}
        }
        self.keep_told(TOLD_EXPOSED);
    }
    pub(super) fn keep_told(self, what: u32) {
        let told = picture_record(self.0).offset(TOLD);
        unsafe { told.write_word(told.word() | what) };
    }
    pub(super) fn tell_ended(self) {
        if session() != 0 {
            return;
        }
        match self.class() {
            Class::Single | Class::Composed => Notice::Ended.of_single(self),
            Class::Series => Notice::Ended.of_series(self),
            Class::Mode29 => Notice::Ended.of_mode_29(self),
            Class::Mode44 => {}
        }
    }
}

macro_rules! entries {
    ($($name:ident($picture:ident) $body:expr;)*) => {$(
        #[unsafe(no_mangle)]
        unsafe extern "C" fn $name(picture: u32) { let $picture = Picture(picture); $body }
    )*};
}

entries! {
    xm1_pictures_tell_exposure_begins(picture) Notice::ExposureBegins.of_exposure(picture, Details::default());
    xm1_pictures_tell_exposure_ends(picture) Notice::ExposureEnds.of_exposure(picture, Details::default());
    xm1_pictures_tell_small_image_begins(picture) Notice::SmallImageBegins.of_small_image(picture);
    xm1_pictures_tell_small_image_ends(picture) Notice::SmallImageEnds.of_small_image(picture);
    xm1_pictures_tell_exposed(picture) picture.tell_exposed();
    xm1_pictures_tell_ended(picture) picture.tell_ended();
}
