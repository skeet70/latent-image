//! The conditions of a picture in P, S, A or M, under which stock's step tables (`0xe8a850`, `0xe8a5bc`) apply. Stock sets them in
//! `0xe804c0`, again after every event.

/// A numbered start, end or mark of stock's step tables.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event(pub u32);
impl Event {
    pub const EXPOSED: Self = Self(0x01);
    pub const DARK_FRAME_READ: Self = Self(0x03);
    const EXPOSURE_BEGUN: Self = Self(0x0a);
    const DARK_FRAME_BEGUN: Self = Self(0x0b);
    const CORRECTED: Self = Self(0x35);
    const CORRECTED_ENCODED: Self = Self(0x3b);
    const SEARCHED: Self = Self(0x47);
    const RED_EYE_SEARCHED: Self = Self(0x80);
    const SEARCH_CUT_SHORT: Self = Self(0xbf);
    pub const BUFFER_FREE: Self = Self(0xd3);
    pub const SERIES_EXPOSED: Self = Self(0xd4);
    pub const EXPOSING: Self = Self(0xd5);
    pub const EXPOSING_DARK_FRAME: Self = Self(0xd6);
}

/// How far a picture's steps are. A failed step sends its end and its marks like any other.
pub trait Progress {
    fn reached(&self, event: Event) -> bool;
    /// Whether the step that ends with `end` failed.
    fn failed(&self, end: Event) -> bool;
    fn over(&self, end: Event) -> bool { self.reached(end) || self.failed(end) }
}

/// Free buffers by stock's pools.
pub trait Pools {
    fn free(&self, pool: Pool) -> u32;
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pool(pub u32);
impl Pool {
    const SENSOR: Self = Self(0x16);
    const RAW: Self = Self(0x14);
    const SECOND_RAW: Self = Self(0x2b);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drive {
    Single,
    ExposureBracket,
    RangeBracket,
    FilmBracket,
    IsoBracket,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files { Jpeg, Raw, RawAndJpeg }

/// The dark frame that follows a long exposure, `+0x640`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DarkFrame {
    None,
    /// Read into the picture's own buffer.
    InPlace,
    /// Read into a buffer of its own.
    Buffered,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RedEye {
    /// The picture is searched, record `+0x394`.
    pub searched: bool,
    /// The search found an eye to correct, `+0x275c`.
    pub found: bool,
    /// SAVE ORG IMAGE, `+0x5b0`.
    pub keep_original: bool,
    /// The setting as the picture's record was opened, `+0x390`.
    pub wanted: bool,
    /// The setting for the next search, capture record `+0x5a8`.
    pub pending: bool,
}

/// What stock shows after the shot. Nothing in 0.1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Review {
    /// IMAGE DISP. is not OFF.
    pub shown: bool,
    /// IMAGE DISP. holds the picture until a key.
    pub held: bool,
    /// The picture for the screen is developed on its own, record `+0x39c`.
    pub developed: bool,
    /// Faces are marked although IMAGE DISP. is OFF.
    pub faces: bool,
}

/// The exposures that belong to one press of the shutter button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Series {
    /// Another series has begun since.
    Past,
    Current { all_begun: bool, latest: Latest },
}

/// The picture exposed last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Latest {
    pub exposed: bool,
    pub dark_frame: bool,
    pub dark_frame_read: bool,
}
impl Series {
    const fn exposed(self) -> bool {
        match self {
            Self::Past => true,
            Self::Current { all_begun, latest } => all_begun && latest.exposed && (!latest.dark_frame || latest.dark_frame_read),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Picture {
    pub drive: Drive,
    /// From 1 in a bracket, `+0x1680`.
    pub frame: u16,
    /// The exposures begun since the shutter button was pressed.
    pub exposures_begun: u32,
    /// No picture was exposed after this one.
    pub latest: bool,
    pub files: Files,
    pub dark_frame: DarkFrame,
    pub date_stamp: bool,
    pub red_eye: RedEye,
    pub review: Review,
    pub series: Series,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conditions(u64);
impl Conditions {
    pub const fn words(self) -> [u32; 2] { [self.0 as u32, (self.0 >> 32) as u32] }
    pub const fn holds(self, condition: u32) -> bool { condition < 64 && self.0 >> condition & 1 == 1 }
    const fn with(self, condition: u32) -> Self { Self(self.0 | 1 << condition) }
    const fn with_if(self, holds: bool, condition: u32) -> Self { if holds { self.with(condition) } else { self } }
    const fn either(self, first: bool, conditions: [u32; 2]) -> Self { self.with(conditions[!first as usize]) }
}

/// The marks that are set or taken back with the conditions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Marks {
    pub series_exposed: bool,
    pub exposing: bool,
    pub exposing_dark_frame: bool,
    /// Absent without a buffered dark frame, which alone waits for it.
    pub buffer_free: Option<bool>,
}

impl Picture {
    /// Conditions 0, 1, 7, 8, `0x0b`, `0x0c`, `0x0f` to `0x11`, `0x13`, `0x15` to `0x1b`, `0x1e` and `0x23` follow from the shot and
    /// stay as they are after a failure. The others:
    /// - `0x0d` and `0x0e`, the plain and the corrected picture: a failed search or correction gives the plain picture.
    /// - `0x1c`, `0x1d` and `0x32`, the end of the series: a failed exposure counts as over.
    /// - `0x1f` and `0x20`, the whole or the shortened search: a failure leaves `0x1f`.
    pub fn conditions(&self, progress: &impl Progress) -> Conditions {
        let first_development = !matches!(self.drive, Drive::FilmBracket | Drive::IsoBracket) || self.frame == 1;
        let [reported, developed] = match self.drive {
            Drive::Single => [self.review.shown || self.red_eye.wanted || self.review.faces, self.review.developed],
            _ => [first_development, true],
        };
        let corrected = self.red_eye.searched && self.red_eye.found && progress.reached(Event::RED_EYE_SEARCHED)
            && ![Event::SEARCHED, Event::CORRECTED, Event::CORRECTED_ENCODED].into_iter().any(|end| progress.failed(end));
        let plain = if self.red_eye.searched { self.red_eye.keep_original || !corrected } else { self.files != Files::Raw };
        let last = self.latest && self.series.exposed();
        Conditions(0)
            .either(self.drive == Drive::Single, [0x00, 0x01])
            .with_if(first_development, 0x07)
            .with(0x08)
            .either(self.dark_frame != DarkFrame::None, [0x0b, 0x0c])
            .with_if(plain, 0x0d)
            .with_if(corrected, 0x0e)
            .with_if(self.files != Files::Jpeg, 0x0f)
            .either(self.red_eye.searched && self.red_eye.keep_original, [0x11, 0x10])
            .with(0x13)
            .with(match self.dark_frame { DarkFrame::None => 0x15, DarkFrame::InPlace => 0x16, DarkFrame::Buffered => 0x17 })
            .either(reported, [0x19, 0x18])
            .either(developed, [0x1a, 0x1b])
            .either(last, [0x1c, 0x1d])
            .with_if(self.red_eye.searched, 0x1e)
            .either(progress.reached(Event::SEARCH_CUT_SHORT), [0x20, 0x1f])
            .with_if(reported && self.date_stamp && self.files != Files::Raw, 0x23)
            .with_if(last, 0x32)
    }

    pub fn marks(&self, progress: &impl Progress, pools: &impl Pools) -> Marks {
        Marks {
            series_exposed: self.series.exposed(),
            exposing: progress.reached(Event::EXPOSURE_BEGUN) && !progress.over(Event::EXPOSED),
            exposing_dark_frame: progress.reached(Event::DARK_FRAME_BEGUN) && !progress.over(Event::DARK_FRAME_READ),
            buffer_free: (self.dark_frame == DarkFrame::Buffered).then(|| self.dark_frame_buffer_free(pools)),
        }
    }

    fn dark_frame_buffer_free(&self, pools: &impl Pools) -> bool {
        let holds_sensor = self.drive != Drive::Single && self.exposures_begun != 1;
        let second = !self.red_eye.pending && !self.date_stamp && (self.drive != Drive::Single || !self.review.held);
        (holds_sensor || pools.free(Pool::SENSOR) != 0) && (pools.free(Pool::RAW) != 0 || second && pools.free(Pool::SECOND_RAW) != 0)
    }
}
