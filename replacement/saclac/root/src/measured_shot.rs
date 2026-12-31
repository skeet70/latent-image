pub use xm1_saclac_peers::shot::{Measured, NextShot, ShotSource};
use xm1_saclac_peers::shot::ShotLimits;

/// Filled from the body session that measures stock's shot (issue #186, ST1): `Some(MeasuredShot { .. })`.
pub const SHOT: Option<xm1_saclac_peers::shot::MeasuredShot> = None;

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
