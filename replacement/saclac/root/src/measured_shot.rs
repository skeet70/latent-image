pub use xm1_saclac_peers::shot::ShotSource;
use xm1_saclac_peers::shot::ShotLimits;

/// Filled from the body session that measures stock's shot (issue #186, ST1): `Some(match ShotLimits::new(MeasuredShot { .. })
/// { Ok(limits) => limits, Err(_) => panic!() })`.
pub const LIMITS: Option<ShotLimits> = None;
