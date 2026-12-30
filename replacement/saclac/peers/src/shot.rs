//! The one still the separate Root image may take: the shot stock was measured to take on the body.

use xm1_kernel::PostError;
use xm1_saclac_interface::{still_sequence, ImgDcOperation, PeerOperation};

use super::PeerError;

pub const CALLBACKS: usize = 6;
pub const REQUEST_BYTES: usize = 152;
/// 0xfffca0 fires no flash while the request's byte here is 0 (0x016f82fc + 0xab after 0x1000860's copy).
pub const FLASH_BYTE: usize = 0x93;
const TICK_US: u64 = 10_000;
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

#[derive(Clone, Copy, Debug)]
pub struct ShotLimits { shot: MeasuredShot, ticks: u32 }

impl ShotLimits {
    pub const fn new(shot: MeasuredShot) -> Result<Self, TableError> {
        use ImgDcOperation::{Request18, Request49, Request4a, Request4f};
        if shot.request[FLASH_BYTE] != 0 { return Err(TableError::FlashFires); }
        let mut at = 0;
        while at < shot.varies.len() {
            let (start, end) = shot.varies[at];
            if start >= end || end > REQUEST_BYTES || (start <= FLASH_BYTE && FLASH_BYTE < end) { return Err(TableError::Varies); }
            at += 1;
        }
        if shot.exposure_us == 0 || shot.movement_us <= shot.exposure_us || shot.reserve_percent < 100 { return Err(TableError::Time); }
        if shot.exposure_us > shot.frame_us { return Err(TableError::LongerThanFrame); }
        // The tick that is running when the word is armed is a partial one.
        let ticks = (shot.movement_us as u64 * shot.reserve_percent as u64).div_ceil(100 * TICK_US) + 1;
        if ticks >= TICK_LIMIT { return Err(TableError::Time); }
        let mut at = 0;
        while at < shot.following.len() {
            if matches!(shot.following[at], Request18 | Request49 | Request4a | Request4f) { return Err(TableError::Following); }
            at += 1;
        }
        Ok(Self { shot, ticks: ticks as u32 })
    }

    pub const fn source(&self) -> ShotSource { self.shot.source }

    /// Ticks of 10 ms from the send to the time by which every output must be off.
    pub const fn ticks(&self) -> u32 { self.ticks }

    fn check(&self, payload: &[u8]) -> Result<(), ShotRefusal> {
        let Some((callbacks, request)) = payload.split_at_checked(4 * CALLBACKS) else { return Err(ShotRefusal::Length); };
        if request.len() != REQUEST_BYTES { return Err(ShotRefusal::Length); }
        if callbacks.chunks_exact(4).zip(self.shot.callbacks).any(|(word, present)| (word != [0; 4]) != present) {
            return Err(ShotRefusal::Callbacks);
        }
        let varies = |at: usize| self.shot.varies.iter().any(|&(start, end)| (start..end).contains(&at));
        match request.iter().zip(&self.shot.request).enumerate().position(|(at, (byte, measured))| byte != measured && !varies(at)) {
            Some(at) => Err(ShotRefusal::Request(at)),
            None => Ok(()),
        }
    }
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
        if limits.shot.following.get(sent) == Some(&operation) {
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
