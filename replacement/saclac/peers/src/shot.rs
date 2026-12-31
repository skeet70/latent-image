//! The one still the separate Root image may take: the shot stock was measured to take on the body.

use xm1_kernel::PostError;
use xm1_saclac_interface::{still_sequence, stock::img_dc_operation, ImgDcOperation, PeerOperation};

use super::PeerError;

pub const CALLBACKS: usize = 6;
pub const REQUEST_BYTES: usize = 152;
/// 0xfffca0 fires no flash while the request's byte here is 0 (0x016f82fc + 0xab after 0x1000860's copy).
pub const FLASH_BYTE: usize = 0x93;
/// Where the request holds its exposure level, 100 times the binary logarithm of one over the seconds.
const LEVEL_BYTES: [usize; 2] = [0x24, 0x25];
pub const TICK_US: u64 = 10_000;
/// A limit is at least this much of the longest time stock was measured to take.
pub const RESERVE_PERCENT: u32 = 150;
const FOLLOWING: usize = 8;
/// `xm1_trace_wire::switch_off_progress` compares ticks within half of 30 bits.
const TICK_LIMIT: u64 = 1 << 29;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShotSource {
    Camera,
    /// No camera may run it: the card tool refuses its image.
    Emulator,
}

/// Read from stock's own shot, except `reserve_percent`, which the session's page states.
#[derive(Clone, Copy, Debug)]
pub struct MeasuredShot {
    pub source: ShotSource,
    /// Which of 0x3f49's six callback words are not 0.
    pub callbacks: [bool; CALLBACKS],
    /// The bytes after the callbacks.
    pub request: [u8; REQUEST_BYTES],
    /// `[start, end)` of the bytes that differed between shots with the same settings.
    pub varies: &'static [(usize, usize)],
    pub frame_us: u32,
    pub exposure_us: u32,
    /// From the send of 0x3f49 to the last motor pin off, in the slowest shot.
    pub movement_us: u32,
    /// The longest run of one drive.
    pub drive_us: u32,
    /// 100 is the measured time itself.
    pub reserve_percent: u32,
    /// What Task 43 sent the image task after 0x3f49, in order, up to the end of the shot.
    pub following: &'static [ImgDcOperation],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TableError {
    FlashFires,
    /// The flash byte lies in `varies`, or a range of it is not one.
    Varies,
    /// Stock arms the closing edge late when the exposure is longer than a frame.
    LongerThanFrame,
    Time,
    /// `following` holds a second shot, a change of a running exposure or the cleaning.
    Following,
}

/// The table as the link holds it. `Replacement.RootTask.RootImage` reads this layout.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ShotLimits {
    request: [u8; REQUEST_BYTES],
    /// 1 for a byte that differed between shots with the same settings.
    varies: [u8; REQUEST_BYTES],
    callbacks: [u8; 8],
    /// Message numbers, then zeros.
    following: [u16; FOLLOWING],
    ticks: u32,
    movement_us: u32,
    drive_us: u32,
    exposure_us: u32,
    frame_us: u32,
    /// The longest exposure that is no longer than a frame.
    least_level: i32,
}

impl ShotLimits {
    /// The block of an image that takes no shot.
    pub const NONE: Self = Self {
        request: [0; REQUEST_BYTES], varies: [0; REQUEST_BYTES], callbacks: [0; 8], following: [0; FOLLOWING],
        ticks: 0, movement_us: 0, drive_us: 0, exposure_us: 0, frame_us: 0, least_level: 0,
    };

    pub const fn new(shot: MeasuredShot) -> Result<Self, TableError> {
        use ImgDcOperation::{Request18, Request49, Request4a, Request4f};
        let mut limits = Self::NONE;
        if shot.request[FLASH_BYTE] != 0 { return Err(TableError::FlashFires); }
        limits.request = shot.request;
        let mut at = 0;
        while at < shot.varies.len() {
            let (start, end) = shot.varies[at];
            if start >= end || end > REQUEST_BYTES || (start <= FLASH_BYTE && FLASH_BYTE < end) { return Err(TableError::Varies); }
            let mut byte = start;
            while byte < end {
                limits.varies[byte] = 1;
                byte += 1;
            }
            at += 1;
        }
        let mut at = 0;
        while at < CALLBACKS {
            limits.callbacks[at] = shot.callbacks[at] as u8;
            at += 1;
        }
        if shot.exposure_us == 0 || shot.movement_us <= shot.exposure_us || shot.reserve_percent < RESERVE_PERCENT { return Err(TableError::Time); }
        if shot.drive_us == 0 || shot.drive_us > shot.movement_us { return Err(TableError::Time); }
        if shot.exposure_us > shot.frame_us { return Err(TableError::LongerThanFrame); }
        limits.least_level = least_level(shot.frame_us);
        if !limits.varies_in_level() && limits.least_level > limits.measured_level().0 as i32 { return Err(TableError::LongerThanFrame); }
        // The tick that is running when the word is armed is a partial one.
        let ticks = (shot.movement_us as u64 * shot.reserve_percent as u64).div_ceil(100 * TICK_US) + 1;
        if ticks >= TICK_LIMIT { return Err(TableError::Time); }
        (limits.ticks, limits.movement_us, limits.drive_us) = (ticks as u32, shot.movement_us, shot.drive_us);
        (limits.exposure_us, limits.frame_us) = (shot.exposure_us, shot.frame_us);
        if shot.following.len() > FOLLOWING { return Err(TableError::Following); }
        let mut at = 0;
        while at < shot.following.len() {
            if matches!(shot.following[at], Request18 | Request49 | Request4a | Request4f) { return Err(TableError::Following); }
            limits.following[at] = img_dc_operation(shot.following[at]);
            at += 1;
        }
        Ok(limits)
    }

    const fn varies_in_level(&self) -> bool { self.varies[LEVEL_BYTES[0]] != 0 && self.varies[LEVEL_BYTES[1]] != 0 }

    const fn measured_level(&self) -> ExposureLevel { ExposureLevel::of(&self.request) }

    /// What the send of a still with this measurement will find, as far as the measurement decides it.
    pub fn next(&self, measured: Measured) -> NextShot {
        if !measured.flash_blocked && measured.flash != FlashMode::OFF { return NextShot::FlashMayFire; }
        if i32::from(measured.level.0) < self.least_level { return NextShot::LongerThanFrame; }
        if self.varies_in_level() || measured.level == self.measured_level() { NextShot::Takes } else { NextShot::OutsideTable }
    }

    /// Ticks of 10 ms from the send to the time by which every output must be off.
    pub const fn ticks(&self) -> u32 { self.ticks }

    /// Whether `ticks` for one run of a drive keep `RESERVE_PERCENT` of the longest one.
    pub const fn allows_drive_limit(&self, ticks: u32) -> bool {
        self.drive_us as u64 * RESERVE_PERCENT as u64 <= ticks as u64 * TICK_US * 100
    }

    /// The payload the table was taken from, with 1 for every callback it had.
    pub fn payload(&self) -> [u8; 4 * CALLBACKS + REQUEST_BYTES] {
        let mut bytes = [0; 4 * CALLBACKS + REQUEST_BYTES];
        for (at, present) in self.callbacks[..CALLBACKS].iter().enumerate() { bytes[4 * at] = *present; }
        bytes[4 * CALLBACKS..].copy_from_slice(&self.request);
        bytes
    }

    pub fn varies(&self, at: usize) -> bool { self.varies[at] != 0 }

    pub fn check(&self, payload: &[u8]) -> Result<(), ShotRefusal> {
        let Some((callbacks, request)) = payload.split_at_checked(4 * CALLBACKS) else { return Err(ShotRefusal::Length); };
        if request.len() != REQUEST_BYTES { return Err(ShotRefusal::Length); }
        if callbacks.chunks_exact(4).zip(self.callbacks).any(|(word, present)| (word != [0; 4]) != (present != 0)) {
            return Err(ShotRefusal::Callbacks);
        }
        match request.iter().zip(&self.request).enumerate().position(|(at, (byte, measured))| byte != measured && !self.varies(at)) {
            Some(at) => Err(ShotRefusal::Request(at)),
            None if i32::from(ExposureLevel::of(request).0) < self.least_level => Err(ShotRefusal::LongerThanFrame),
            None => Ok(()),
        }
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExposureLevel(pub i16);
impl ExposureLevel {
    const fn of(request: &[u8]) -> Self { Self(i16::from_le_bytes([request[LEVEL_BYTES[0]], request[LEVEL_BYTES[1]]])) }
}

/// The smallest level whose time is at most `frame_us`.
const fn least_level(frame_us: u32) -> i32 {
    /// 2 to the power of 1/100, with 30 bits after the point.
    const STEP: u64 = 1_081_210_289;
    let (mut level, mut time) = (0, frame_us as u64);
    while time * 2 <= 1_000_000 {
        time *= 2;
        level += 100;
    }
    let mut factor = 1 << 30;
    while time * factor < 1_000_000 << 30 {
        factor = factor * STEP >> 30;
        level += 1;
    }
    level
}

/// Record byte `0x3f`.
#[repr(transparent)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FlashMode(pub u8);
impl FlashMode {
    /// The mode of every recorded shot without a flash.
    pub const OFF: Self = Self(6);
}

/// What a half press leaves in its record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Measured { pub level: ExposureLevel, pub flash: FlashMode, pub flash_blocked: bool }

#[repr(u8)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NextShot { NotMeasured, Takes, LongerThanFrame, FlashMayFire, OutsideTable, NoTable }

pub fn next_shot(limits: Option<&ShotLimits>, measured: Measured) -> NextShot {
    limits.map_or(NextShot::NoTable, |limits| limits.next(measured))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShotRefusal {
    NotMeasured,
    /// The shutter of the last shot is not known to be at rest.
    Armed,
    Length,
    Callbacks,
    /// The first byte that differs from the measured request.
    Request(usize),
    /// Not the message stock sent at this point of the shot.
    Order,
    /// A shutter drive was still commanded to run at the end of its limit.
    DriveRuns,
    LongerThanFrame,
}

impl ShotRefusal {
    /// The cause from 1 in the high half, the request's byte in the low one.
    pub const fn word(self) -> u32 {
        match self {
            Self::NotMeasured => 1 << 16,
            Self::Armed => 2 << 16,
            Self::Length => 3 << 16,
            Self::Callbacks => 4 << 16,
            Self::Request(at) => 5 << 16 | at as u32,
            Self::Order => 6 << 16,
            Self::DriveRuns => 7 << 16,
            Self::LongerThanFrame => 8 << 16,
        }
    }
}

/// Stock's last commands to the shutter's drives (setters 0x1006f10 and 0x1007008).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DriveCommands { pub motor_a: u32, pub drive_b: u32 }

impl DriveCommands {
    fn run(self) -> bool { self.motor_a == 1 || matches!(self.drive_b, 1 | 2) }
}

/// The shutter's armed word and drives, and how much of `following` has been sent.
pub trait ShotState {
    fn commands(&self) -> DriveCommands;
    /// Ticks until the watch's limit ends the longest open run.
    fn run_ticks_left(&self) -> u32;
    fn wait_tick(&self);
    fn count_hold(&self);
    /// Keeps `ShotRefusal::word`; the sender panics without it.
    fn keep_refusal(&self, word: u32);
    fn armed(&self) -> bool;
    fn arm(&self, ticks: u32);
    fn disarm(&self);
    /// `None` before the first shot.
    fn sent(&self) -> Option<usize>;
    fn set_sent(&self, sent: usize);
}

/// 0x3f13, and what makes a stopped image unit send itself 0x3f13 first (0xfe8f20; tables 0xfe9198 and 0xfe9254).
fn starts_image_unit(operation: ImgDcOperation) -> bool {
    use ImgDcOperation::{Request13, Request1a, Request1e, Request26, Request42, Request46, Request49, Request56, Request57};
    matches!(operation, Request13 | Request1a | Request1e | Request26 | Request42 | Request46 | Request49 | Request56 | Request57)
}

/// The image unit's start clears stock's drive commands and leaves the pins (0x100965c).
fn hold_image_unit(state: &impl ShotState) -> Result<(), ShotRefusal> {
    if !state.commands().run() { return Ok(()); }
    state.count_hold();
    for _ in 0..state.run_ticks_left() {
        state.wait_tick();
        if !state.commands().run() { return Ok(()); }
    }
    // Due at once: the watch's next tick switches the outputs off. Task 43's panic only parks it.
    if !state.armed() { state.arm(0); }
    Err(ShotRefusal::DriveRuns)
}

#[inline]
pub fn send(limits: Option<&ShotLimits>, state: &impl ShotState, operation: ImgDcOperation, payload: &[u8],
    post: impl FnOnce() -> Result<(), PostError>) -> Result<(), PeerError> {
    let sent = admit(limits, state, operation, payload, post);
    if let Err(PeerError::Shot(refusal)) = &sent { state.keep_refusal(refusal.word()); }
    sent
}

#[inline]
fn admit(limits: Option<&ShotLimits>, state: &impl ShotState, operation: ImgDcOperation, payload: &[u8],
    post: impl FnOnce() -> Result<(), PostError>) -> Result<(), PeerError> {
    let still = still_sequence(PeerOperation::ImgDc(operation));
    let Some(limits) = limits else {
        if still { return Err(PeerError::Shot(ShotRefusal::NotMeasured)); }
        return post().map_err(PeerError::Refused);
    };
    if starts_image_unit(operation) { hold_image_unit(state).map_err(PeerError::Shot)?; }
    if operation == ImgDcOperation::Request49 {
        if state.armed() { return Err(PeerError::Shot(ShotRefusal::Armed)); }
        limits.check(payload).map_err(PeerError::Shot)?;
        state.arm(limits.ticks);
        return match post() {
            Ok(()) => { state.set_sent(0); Ok(()) }
            Err(error) => { state.disarm(); Err(PeerError::Refused(error)) }
        };
    }
    if let Some(sent) = state.sent() {
        if limits.following.get(sent) == Some(&img_dc_operation(operation)) {
            post().map_err(PeerError::Refused)?;
            state.set_sent(sent + 1);
            return Ok(());
        }
    }
    if still || state.armed() { return Err(PeerError::Shot(ShotRefusal::Order)); }
    post().map_err(PeerError::Refused)
}

#[cfg(test)]
#[path = "shot_tests.rs"]
mod tests;
