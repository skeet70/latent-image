//! What asks for a switch-off: the switch and the auto-off timer.

use core::time::Duration;

use crate::chip::{Switch, Status};

/// Stock's row for the switch, `0x828254`, wants four equal scans.
const EQUAL_SCANS: u8 = 4;
/// Scans that still read the chip after its attention pin has gone low, `0x6a30e0`.
const READS_AFTER_ATTENTION: u8 = 8;

#[derive(Clone, Copy, Debug)]
pub struct PowerSwitch {
    settled: Switch,
    last: Switch,
    equal: u8,
    reads_left: u8,
}

impl PowerSwitch {
    pub const fn new(at_start: Status) -> Self {
        let switch = at_start.switch();
        Self { settled: switch, last: switch, equal: EQUAL_SCANS, reads_left: READS_AFTER_ATTENTION }
    }

    /// One key scan. A failed read counts as no change.
    pub fn scan<Fault>(&mut self, attention: bool, read: impl FnOnce() -> Result<Status, Fault>) -> Option<Switch> {
        let wanted = if attention {
            self.reads_left = READS_AFTER_ATTENTION;
            true
        } else if self.reads_left > 0 {
            self.reads_left -= 1;
            true
        } else {
            false
        };
        let switch = if wanted { read().map_or(self.last, Status::switch) } else { self.last };
        self.equal = if switch == self.last { (self.equal + 1).min(EQUAL_SCANS) } else { 1 };
        self.last = switch;
        if self.equal < EQUAL_SCANS || switch == self.settled {
            return None;
        }
        self.settled = switch;
        Some(switch)
    }
}

/// Stock property `0x36`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AutoOffSetting {
    AfterTwoMinutes,
    AfterFiveMinutes,
    Never,
}

impl AutoOffSetting {
    const fn limit(self) -> Option<Duration> {
        match self {
            Self::AfterTwoMinutes => Some(Duration::from_secs(120)),
            Self::AfterFiveMinutes => Some(Duration::from_secs(300)),
            Self::Never => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Activity {
    Idle,
    /// A key, a dial, or work that must not be cut: a photo being saved, a clip, a USB session.
    Busy,
}

pub struct AutoOff {
    setting: AutoOffSetting,
    quiet_since: Duration,
}

impl AutoOff {
    pub const fn new(setting: AutoOffSetting, now: Duration) -> Self {
        Self { setting, quiet_since: now }
    }

    pub fn set(&mut self, setting: AutoOffSetting, now: Duration) {
        *self = Self::new(setting, now);
    }

    pub fn due(&mut self, activity: Activity, now: Duration) -> bool {
        if activity == Activity::Busy {
            self.quiet_since = now;
        }
        self.setting.limit().is_some_and(|limit| now.saturating_sub(self.quiet_since) >= limit)
    }
}
