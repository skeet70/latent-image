//! The controller's memory under [`xm1_develop_settings::conditions`], in stock's layout.
#![no_std]

use xm1_develop_settings::{conditions::*, record::StockData, shot::Scene};

const CONTROLLER: u32 = 0x157_bdf0;
const RECORDS: u32 = CONTROLLER + 0x1_a800;
const RECORD_BYTES: u32 = 464;
const CAPTURE_BYTES: u32 = 0x326c;
const PICTURES: u32 = 201;
/// The adjustment byte that says how faces are used.
const FACE_USE: u32 = 0xa440;

mod controller {
    /// Pairs of a picture and its kind, the picture exposed last first, up to a picture of -1.
    pub const PICTURES: u32 = 0x20;
    pub const CAPTURES: u32 = 0x1f4c;
    pub const SERVICE: [u32; 2] = [0x1f44, 0x1f45];
    pub const EXPOSURES_WANTED: u32 = 0x6170;
    pub const EXPOSURES_BEGUN: u32 = 0x1_a9d4;
}
mod record {
    pub const CONDITIONS: u32 = 0x304;
    pub const REACHED: u32 = 0x328;
    pub const REVIEW: u32 = 0x38c;
    pub const RED_EYE_WANTED: u32 = 0x390;
    pub const RED_EYE_SEARCHED: u32 = 0x394;
    pub const REVIEW_KIND: u32 = 0x39c;
}
mod capture {
    pub const DRIVE: u32 = 0x4a8;
    pub const MULTIPLE_EXPOSURE: u32 = 0x4ac;
    pub const MODE: u32 = 0x4b4;
    pub const RECOGNISED: u32 = 0x638;
    pub const FLASH: u32 = 0x4e8;
    pub const REVIEW: u32 = 0x550;
    pub const FILES: u32 = 0x578;
    pub const FACE_DETECTION: u32 = 0x5a0;
    pub const RED_EYE_PENDING: u32 = 0x5a8;
    pub const KEEP_ORIGINAL: u32 = 0x5b0;
    pub const FACE_MARKS: u32 = 0x5c4;
    pub const DATE_STAMPS: [u32; 2] = [0x614, 0x61c];
    pub const DARK_FRAME: u32 = 0x640;
    pub const ORIGIN: u32 = 0x710;
    pub const FRAME: u32 = 0x1680;
    pub const RED_EYE_FOUND: u32 = 0x275c;
    pub const NOT_SAVED: u32 = 0x27ac;
    pub const SERIES: u32 = 0x2fa0;
}

/// Why a picture gets no conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Refusal {
    /// The controller holds no such picture.
    Unknown = 1,
    /// Not P, S, A, M or SR+ with a scene that has coefficients.
    Mode,
    /// Continuous shooting, or a code no menu gives.
    Drive,
    /// Multiple exposure, a picture made of several frames, or one that is not saved.
    Combined,
    /// A shot of the service interface.
    Service,
    /// A value that stock does not know either.
    Value,
}

/// Reads one 32-bit word, halfword or byte of the controller.
#[derive(Clone, Copy)]
struct Place(u32);
impl Place {
    const fn at(self, offset: u32) -> Self { Self(self.0.wrapping_add(offset)) }
    unsafe fn word(self) -> u32 { unsafe { (self.0 as *const u32).read_volatile() } }
    unsafe fn half(self) -> u16 { unsafe { (self.0 as *const u16).read_volatile() } }
    unsafe fn byte(self) -> u8 { unsafe { (self.0 as *const u8).read_volatile() } }
    unsafe fn put(self, value: u32) { unsafe { (self.0 as *mut u32).write_volatile(value) } }
}

/// A picture the controller has room for.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Index(u32);
impl Index {
    fn new(picture: u32) -> Result<Self, Refusal> { if picture < PICTURES { Ok(Self(picture)) } else { Err(Refusal::Unknown) } }
    fn record(self) -> Place { Place(RECORDS).at(self.0 * RECORD_BYTES) }
    unsafe fn capture(self) -> Place { Place(unsafe { Place(CONTROLLER + controller::CAPTURES).word() }).at(self.0 * CAPTURE_BYTES) }
    unsafe fn reached(self, event: Event) -> bool { (unsafe { self.record().at(record::REACHED + event.0 / 32 * 4).word() }) >> (event.0 % 32) & 1 == 1 }
}

struct Steps<'a, L> { index: Index, failed: &'a L }
impl<L: Fn(u32, Event) -> bool> Progress for Steps<'_, L> {
    fn reached(&self, event: Event) -> bool { unsafe { self.index.reached(event) } }
    fn failed(&self, end: Event) -> bool { (self.failed)(self.index.0, end) }
}

unsafe fn drive(capture: Place) -> Result<Drive, Refusal> {
    Ok(match unsafe { capture.at(capture::DRIVE).word() } {
        0 => Drive::Single,
        4 => Drive::ExposureBracket,
        5 => Drive::FilmBracket,
        6 => Drive::RangeBracket,
        8 => Drive::IsoBracket,
        _ => return Err(Refusal::Drive),
    })
}

unsafe fn dark_frame(capture: Place) -> Result<DarkFrame, Refusal> {
    Ok(match unsafe { capture.at(capture::DARK_FRAME).word() } { 0 => DarkFrame::None, 1 => DarkFrame::InPlace, 2 => DarkFrame::Buffered, _ => return Err(Refusal::Value) })
}

/// The pictures exposed for the shutter button, the last one first.
unsafe fn exposed() -> impl Iterator<Item = Result<Index, Refusal>> {
    (0..PICTURES).map(|place| Place(CONTROLLER + controller::PICTURES).at(8 * place))
        .take_while(|entry| unsafe { entry.word() } != u32::MAX)
        .filter(|entry| unsafe { entry.at(4).word() } == 1)
        .map(|entry| Index::new(unsafe { entry.word() }))
}

unsafe fn latest() -> Result<Index, Refusal> { Index::new(unsafe { Place(CONTROLLER + controller::PICTURES).word() }) }

unsafe fn series(index: Index, own_dark_frame: DarkFrame, failed: &impl Fn(u32, Event) -> bool) -> Result<Series, Refusal> {
    let controller = Place(CONTROLLER);
    let latest = unsafe { latest()? };
    let own = unsafe { index.capture().at(capture::SERIES).word() };
    let mut newest = None;
    for picture in unsafe { exposed() } {
        let picture = picture?;
        newest = Some(picture);
        if unsafe { picture.capture().at(capture::SERIES).word() } == own { break; }
    }
    if newest.ok_or(Refusal::Unknown)? != latest { return Ok(Series::Past); }
    let steps = Steps { index: latest, failed };
    Ok(Series::Current {
        all_begun: unsafe { controller.at(controller::EXPOSURES_BEGUN).word() >= controller.at(controller::EXPOSURES_WANTED).word() },
        latest: Latest {
            exposed: steps.over(Event::EXPOSED),
            dark_frame: if latest == index { own_dark_frame != DarkFrame::None } else { (unsafe { latest.record().at(record::CONDITIONS).word() }) & 1 << 0x0b != 0 },
            dark_frame_read: steps.over(Event::DARK_FRAME_READ),
        },
    })
}

unsafe fn picture(index: Index, failed: &impl Fn(u32, Event) -> bool, stock: &impl StockData) -> Result<Picture, Refusal> {
    let (controller, record, capture) = (Place(CONTROLLER), index.record(), unsafe { index.capture() });
    let word = |offset| unsafe { capture.at(offset).word() };
    if controller::SERVICE.iter().any(|flag| unsafe { controller.at(*flag).byte() } == 1) { return Err(Refusal::Service); }
    if !matches!(word(capture::MODE), 1 | 0x21..=0x24) { return Err(Refusal::Mode); }
    let drive = unsafe { drive(capture)? };
    if word(capture::MULTIPLE_EXPOSURE) == 1 || word(capture::NOT_SAVED) == 1 || drive == Drive::Single && word(capture::ORIGIN) & 0x400 != 0 { return Err(Refusal::Combined); }
    if Scene::new(word(capture::MODE), word(capture::RECOGNISED), false).is_none() { return Err(Refusal::Mode); }
    let dark_frame = unsafe { dark_frame(capture)? };
    Ok(Picture {
        drive,
        frame: unsafe { capture.at(capture::FRAME).half() },
        exposures_begun: unsafe { controller.at(controller::EXPOSURES_BEGUN).word() },
        latest: unsafe { latest()? } == index,
        files: match word(capture::FILES) { 0 => Files::Jpeg, 1 => Files::Raw, 2 => Files::RawAndJpeg, _ => return Err(Refusal::Value) },
        dark_frame,
        date_stamp: capture::DATE_STAMPS.iter().any(|stamp| word(*stamp) != 0),
        red_eye: RedEye {
            searched: unsafe { record.at(record::RED_EYE_SEARCHED).word() } == 1,
            found: word(capture::RED_EYE_FOUND) == 1,
            keep_original: word(capture::KEEP_ORIGINAL) == 1,
            wanted: unsafe { record.at(record::RED_EYE_WANTED).word() } == 1,
            pending: word(capture::RED_EYE_PENDING) == 1,
        },
        review: Review {
            shown: unsafe { record.at(record::REVIEW).word() } != 0x81,
            held: matches!(word(capture::REVIEW), 0x97 | 0x98),
            developed: match unsafe { record.at(record::REVIEW_KIND).word() } { 0 | 1 => false, 2..=8 => true, _ => return Err(Refusal::Value) },
            faces: word(capture::FACE_DETECTION) == 1 && word(capture::FACE_MARKS) == 1 && word(capture::FLASH) != 4 || stock.configured(FACE_USE) == 3,
        },
        series: unsafe { series(index, dark_frame, failed)? },
    })
}

/// Sets the conditions of `picture` and the marks that go with them, as `0xe804c0` does. A refused picture has no condition, so
/// no list of steps applies to it.
///
/// `failed` answers for a picture and the end of a step.
///
/// # Safety
/// The controller and its table of captures stand at stock's addresses, and nothing else changes them during the call.
pub unsafe fn set_conditions(picture_number: u32, failed: impl Fn(u32, Event) -> bool, stock: &impl StockData, pools: &impl Pools) -> Result<Conditions, Refusal> {
    let index = Index::new(picture_number)?;
    let progress = Steps { index, failed: &failed };
    let conditions = index.record().at(record::CONDITIONS);
    let picture = match unsafe { picture(index, &failed, stock) } {
        Ok(picture) => picture,
        Err(refusal) => {
            for word in 0..2 { unsafe { conditions.at(4 * word).put(0) }; }
            return Err(refusal);
        }
    };
    let holding = picture.conditions(&progress);
    let marks = picture.marks(&progress, pools);
    for (offset, word) in [0, 4].into_iter().zip(holding.words()) { unsafe { conditions.at(offset).put(word) }; }
    let mark = |event: Event, holds: bool| {
        let place = index.record().at(record::REACHED + event.0 / 32 * 4);
        let bit = 1 << (event.0 % 32);
        unsafe { place.put(if holds { place.word() | bit } else { place.word() & !bit }) };
    };
    if let Some(free) = marks.buffer_free { mark(Event::BUFFER_FREE, free); }
    mark(Event::SERIES_EXPOSED, marks.series_exposed);
    mark(Event::EXPOSING, marks.exposing);
    mark(Event::EXPOSING_DARK_FRAME, marks.exposing_dark_frame);
    Ok(holding)
}
