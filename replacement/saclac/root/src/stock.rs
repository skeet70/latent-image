#![allow(unsafe_code)]

//! The root's stock boundary: X-M1 1.50 entries and memory the bound modules reach that no merged
//! module owns. Entries are entered and memory read through the shared layer's `Machine`.

pub mod acquisition;
pub mod shot;
pub mod callbacks;
pub(crate) mod drops;

/// `replacement/saclac/root_image/switch_off.rs`, in the separate image only.
#[cfg(all(target_arch = "arm", xm1_root_placed))]
pub(crate) fn before_post(operation: u16) {
    unsafe extern "C" { safe fn xm1_root_before_post(operation: u16); }
    xm1_root_before_post(operation);
}
#[cfg(not(all(target_arch = "arm", xm1_root_placed)))]
pub(crate) fn before_post(_: u16) {}

/// Tells the task that takes the picture what a full press would find; without a measurement that there is none.
#[cfg(all(target_arch = "arm", xm1_root_placed))]
pub(crate) fn publish_next_shot(measured: Option<xm1_saclac_peers::shot::Measured>) {
    use xm1_saclac_peers::shot::{next_shot, NextShot};
    unsafe extern "C" { safe fn xm1_root_publish_next_shot(next: NextShot, flash_mode: u8, level: i16); }
    match measured {
        Some(measured) => xm1_root_publish_next_shot(next_shot(crate::measured_shot::limits(), measured), measured.flash.0, measured.level.0),
        None => xm1_root_publish_next_shot(NextShot::NotMeasured, 0, 0),
    }
}
#[cfg(not(all(target_arch = "arm", xm1_root_placed)))]
pub(crate) fn publish_next_shot(_: Option<xm1_saclac_peers::shot::Measured>) {}

#[cfg(all(target_arch = "arm", xm1_root_placed))]
pub(crate) struct Shutter;
#[cfg(all(target_arch = "arm", xm1_root_placed))]
impl xm1_saclac_peers::shot::ShotState for Shutter {
    fn armed(&self) -> bool {
        unsafe extern "C" { safe fn xm1_root_shutter_armed() -> bool; }
        xm1_root_shutter_armed()
    }
    fn arm(&self, ticks: u32) {
        unsafe extern "C" { safe fn xm1_root_arm_shutter(ticks: u32); }
        xm1_root_arm_shutter(ticks);
    }
    fn disarm(&self) {
        unsafe extern "C" { safe fn xm1_root_disarm_shutter(); }
        xm1_root_disarm_shutter();
    }
    fn commands(&self) -> xm1_saclac_peers::shot::DriveCommands {
        const MOTOR_A: *const u32 = 0x016f_864c as *const u32;
        const DRIVE_B: *const u32 = 0x016f_8648 as *const u32;
        unsafe { xm1_saclac_peers::shot::DriveCommands { motor_a: MOTOR_A.read_volatile(), drive_b: DRIVE_B.read_volatile() } }
    }
    fn run_ticks_left(&self) -> u32 {
        unsafe extern "C" { safe fn xm1_root_run_ticks_left() -> u32; }
        xm1_root_run_ticks_left()
    }
    fn wait_tick(&self) {
        unsafe extern "C" { safe fn xm1_root_task_delay(ticks: u32) -> i32; }
        xm1_root_task_delay(1);
    }
    fn count_hold(&self) {
        unsafe extern "C" { safe fn xm1_root_count_hold(); }
        xm1_root_count_hold();
    }
    fn keep_refusal(&self, word: u32) {
        unsafe extern "C" { safe fn xm1_root_keep_shot_refusal(word: u32); }
        xm1_root_keep_shot_refusal(word);
    }
    fn sent(&self) -> Option<usize> { usize::from(SENT.load(Relaxed)).checked_sub(1) }
    fn set_sent(&self, sent: usize) { SENT.store(sent as u8 + 1, Relaxed); }
}
/// One more than the messages sent after the last shot's 0x3f49; 0 before the first shot.
#[cfg(all(target_arch = "arm", xm1_root_placed))]
static SENT: core::sync::atomic::AtomicU8 = core::sync::atomic::AtomicU8::new(0);
#[cfg(all(target_arch = "arm", xm1_root_placed))]
use core::sync::atomic::Ordering::Relaxed;
pub(crate) mod capture_moves;
pub mod statistics;
mod commands;
mod shot_native;
pub mod composition;
mod round_callbacks;
pub mod completion_areas;
pub mod stages;
pub mod geometry;
mod geometry_services;
mod geometry_radial;
mod geometry_numeric;

/// Lens control's resource index (0x76d9c8).
pub const RESOURCE_INDEX: u32 = 0x76_d9c8;
/// The configuration lookup selection the bring-up applies the resource index to (0x740b18).
pub const SELECT_LOOKUP: u32 = 0x74_0b18;
/// saclac's fault reaction (0xf46c20).
pub const FAULT: u32 = 0xf4_6c20;
/// The word the live drive's callback records from Lens34, read by the reply at 0xf14f14.
pub const LIVE_DRIVE_RESULT: u32 = 0x95_4dbc;
/// The live intake's cancel/command origin (efe668 -> f238c0), read by f238e0.
pub const LIVE_DRIVE_ORIGIN: u32 = 0x16b_5b14;
/// Waiting bits, deferred count and lens-stop byte published by the S1 router.
pub const S1_PROGRESS: u32 = 0x169_d508;
/// The word the S1 drive's callback 0xf28e94 stores (0xf28eb8), read by the reply at 0xf28f94.
pub const S1_DRIVE_REPORT: u32 = 0x16b_750c;
/// The word 0x742a6c stores a lens request's callback in before it requests.
pub const LENS_REQUEST_CALLBACK: u32 = 0x96_bd04;
/// Current receipt's status word at 169d370+10 (f2e65c), not a stored command parameter.
pub const CURRENT_COMPLETION_STATUS: u32 = 0x169_d380;
/// Calc's frame-header source at 16cd228+14 (f176d0..f176e0).
pub const CALC_FRAME_HEADER_SOURCE: u32 = 0x16c_d23c;
/// Root rendezvous waiter task words: lens at +0 and adjustment at +4 (f47288..f472f4).
pub const RENDEZVOUS_WAITERS: u32 = 0x16c_2214;
/// Subject selection registers task at16a049c+8 before eeccc0 (f157e0..f157fc).
pub const SUBJECT_SELECTION_WAITER: u32 = 0x16a_04a4;
pub const START_SUBJECT_SELECTION: u32 = 0xee_ccc0;
pub const END_SUBJECT_SELECTION: u32 = 0xee_cddc;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ControlDistance(pub(crate) i16);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ControlDistanceLimit(pub i32);

/// Retained control-distance limit primitive (0x1005700).
pub fn control_distance_limit(machine: &impl xm1_saclac_shared::stock::Machine) -> ControlDistanceLimit {
    ControlDistanceLimit(machine.enter(0x100_5700, &[]) as i32)
}

#[cfg(saclac_qualification)]
pub mod qualification;
