pub use xm1_saclac_peers::shot::{Measured, NextShot, ShotSource};
use xm1_saclac_interface::ImgDcOperation;
use xm1_saclac_peers::shot::{MeasuredShot, ShotLimits};

/// Filled from the body session that measures stock's shot (issue #186, ST1): `Some(MeasuredShot { .. })`.
pub const SHOT: Option<xm1_saclac_peers::shot::MeasuredShot> = Some(MeasuredShot {
    source: ShotSource::Emulator,
    callbacks: [true; 6],
    request: [48, 34, 193, 85, 108, 6, 108, 6, 172, 9, 172, 9, 0, 30, 0, 0, 48, 34, 193, 85, 0, 0, 0, 0, 0, 0, 0, 0, 0, 30, 0, 0, 0, 0, 0, 0, 88, 2, 88, 2, 0, 0, 88, 2, 0, 0, 0, 0, 0, 0, 0, 0, 16, 0, 0, 0, 8, 0, 0, 0, 2, 0, 3, 0, 45, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 240, 102, 89, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 239, 3, 0, 0, 100, 0, 16, 0, 0, 0, 0, 0, 0, 0, 0, 0, 88, 2, 88, 2, 0, 0, 88, 2, 0, 0, 6, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 1, 1, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 1, 0, 0],
    varies: &[(0, 147), (148, 152)], frame_us: 100_000, exposure_us: 100_000, movement_us: 1_300_000, drive_us: 300_000, reserve_percent: 150,
    following: &[ImgDcOperation::Request4e, ImgDcOperation::Request13, ImgDcOperation::Request26],
});

pub const SOURCE: Option<ShotSource> = match SHOT { Some(shot) => Some(shot.source), None => None };

const TABLE: ShotLimits = match SHOT {
    Some(shot) => match ShotLimits::new(shot) { Ok(limits) => limits, Err(_) => panic!() },
    None => ShotLimits::NONE,
};
/// Whether the fault path's limit for one run of a drive suits this shot.
pub const fn allows_drive_limit(ticks: u32) -> bool { SHOT.is_none() || TABLE.allows_drive_limit(ticks) }

#[allow(unsafe_code)]
#[no_mangle]
static XM1_ROOT_SHOT_TABLE: ShotLimits = TABLE;

/// Hides the values from the compiler: two images with different tables have the same code.
pub fn limits() -> Option<&'static ShotLimits> { SHOT.is_some().then(|| core::hint::black_box(&XM1_ROOT_SHOT_TABLE)) }

#[cfg(test)]
#[path = "measured_shot_tests.rs"]
mod tests;
