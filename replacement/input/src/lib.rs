//! Events and state of the camera's keys, dials and shutter button, from the driver to the interface.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

use core::num::NonZeroU8;

/// The kernel tick, 10 ms, counted from start.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tick(pub u32);

impl Tick {
    /// Ticks from `earlier` to this one, across a wrap of the counter.
    pub const fn since(self, earlier: Self) -> u32 {
        self.0.wrapping_sub(earlier.0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InputEvent {
    pub at: Tick,
    pub kind: InputKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InputKind {
    Key(Key, KeyChange),
    Shutter(Shutter),
    Turn { dial: Dial, direction: Direction, steps: NonZeroU8 },
    Mode(ModePosition),
    Flash(FlashLever),
    /// Events were dropped; the snapshot is the state.
    Lost,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    MenuOk,
    DispBack,
    Q,
    Fn,
    Play,
    Movie,
    /// The sub-dial, pushed.
    SubDial,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeyChange {
    Pressed,
    /// Arrows only: after 600 ms, then every 200 ms.
    Repeated,
    Released,
}

/// Always in the order half, full, full released, half released.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Shutter {
    HalfPressed,
    FullPressed,
    FullReleased,
    HalfReleased,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Dial {
    Main,
    Sub,
}

/// Which turn of the hand gives which is not known yet.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Direction {
    Left,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModePosition {
    Program,
    Aperture,
    Shutter,
    Manual,
    Custom,
    Auto,
    SrAuto,
    Advanced,
    Scene,
    Portrait,
    Landscape,
    Sport,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlashLever {
    Raised,
    Lowered,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutterStage {
    Released,
    Half,
    Full,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Snapshot {
    /// The keys that are down.
    pub keys: KeySet,
    pub shutter: ShutterStage,
    /// `None` until the dial has read the same for 200 ms.
    pub mode: Option<ModePosition>,
    pub flash: FlashLever,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct KeySet(u16);

impl KeySet {
    pub const EMPTY: Self = Self(0);
    const ALL: [Key; 11] = [Key::Up, Key::Down, Key::Left, Key::Right, Key::MenuOk, Key::DispBack, Key::Q, Key::Fn, Key::Play, Key::Movie, Key::SubDial];

    pub const fn contains(self, key: Key) -> bool {
        self.0 & 1 << key as u16 != 0
    }
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
    pub const fn with(self, key: Key) -> Self {
        Self(self.0 | 1 << key as u16)
    }
    pub const fn without(self, key: Key) -> Self {
        Self(self.0 & !(1 << key as u16))
    }
    pub fn iter(self) -> impl Iterator<Item = Key> {
        Self::ALL.into_iter().filter(move |key| self.contains(*key))
    }
}
