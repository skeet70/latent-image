use input::{Key, Tick};

/// Two seconds, stock's time where its setting is 0.
pub const HOLD_TICKS: u32 = 200;

/// Keys whose hold is something else than their press. They act on release.
pub(crate) const fn has_hold(key: Key) -> bool {
    matches!(key, Key::MenuOk | Key::DispBack | Key::Q | Key::Fn)
}

/// The key with a hold that went down last.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Holding {
    Nothing,
    Down { key: Key, since: Tick },
}

impl Holding {
    pub(crate) fn press(&mut self, key: Key, at: Tick) {
        *self = Self::Down { key, since: at };
    }
    /// Whether this release ends a press of `key` that was shorter than a hold.
    pub(crate) fn release(&mut self, key: Key, at: Tick) -> bool {
        match *self {
            Self::Down { key: down, since } if down == key => {
                *self = Self::Nothing;
                at.since(since) < HOLD_TICKS
            }
            _ => false,
        }
    }
    /// The key that has been down for the time of a hold, once.
    pub(crate) fn expired(&mut self, now: Tick) -> Option<Key> {
        match *self {
            Self::Down { key, since } if now.since(since) >= HOLD_TICKS => {
                *self = Self::Nothing;
                Some(key)
            }
            _ => None,
        }
    }
    pub(crate) fn ticks_left(&self, now: Tick) -> Option<u32> {
        match *self {
            Self::Down { since, .. } => Some(HOLD_TICKS.saturating_sub(now.since(since))),
            Self::Nothing => None,
        }
    }
}
