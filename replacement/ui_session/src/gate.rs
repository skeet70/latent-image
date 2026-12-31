use input::{InputKind, Key, KeyChange, KeySet};
use ui_control::{ShutterPath, ShutterRelay};

/// Whose screen is on the display, as stock's application task has to know it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Screens {
    #[default]
    Stock,
    /// The owned shooting screens. `shoots` says whether a press may begin or go further.
    Ours { shoots: bool },
    /// The owned marks over the player's pictures. Stock leaves playback on PLAY and on a half press.
    Playback,
    /// Nothing reaches stock but the end of a running press: until the camera is switched off, or while pictures are erased.
    Locked,
}

impl Screens {
    pub const fn word(self) -> u32 {
        match self {
            Self::Stock => 0,
            Self::Ours { shoots: true } => 1,
            Self::Ours { shoots: false } => 2,
            Self::Playback => 3,
            Self::Locked => 4,
        }
    }
    pub const fn from_word(word: u32) -> Self {
        match word {
            1 => Self::Ours { shoots: true },
            2 => Self::Ours { shoots: false },
            3 => Self::Playback,
            4 => Self::Locked,
            _ => Self::Stock,
        }
    }
}

/// Who gets an event.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Route {
    pub stock: bool,
    pub interface: bool,
}

/// Divides the controls between stock and the interface, in the task that receives them.
#[derive(Default)]
pub struct Gate {
    /// Pressed while the owned screens were up. The repeats and the release follow the press.
    ours: KeySet,
    shutter: ShutterRelay,
}

impl Gate {
    pub const fn new() -> Self {
        Self { ours: KeySet::EMPTY, shutter: ShutterRelay::new() }
    }

    pub fn route(&mut self, input: InputKind, screens: Screens) -> Route {
        match input {
            InputKind::Shutter(shutter) => {
                let path = match screens {
                    Screens::Stock | Screens::Playback => ShutterPath::Open,
                    Screens::Ours { shoots: true } => ShutterPath::FromHalf,
                    Screens::Ours { shoots: false } | Screens::Locked => ShutterPath::Held,
                };
                Route { stock: self.shutter.event(shutter, path) != [None, None], interface: path != ShutterPath::Open }
            }
            InputKind::Key(key, change) => self.key(key, change, screens),
            InputKind::Turn { .. } => Route { stock: screens == Screens::Stock, interface: screens != Screens::Stock },
            InputKind::Mode(_) | InputKind::Flash(_) => Route { stock: screens != Screens::Locked, interface: true },
            InputKind::Lost => Route { stock: true, interface: true },
        }
    }

    fn key(&mut self, key: Key, change: KeyChange, screens: Screens) -> Route {
        if change == KeyChange::Pressed {
            let stock = screens == Screens::Stock || (screens == Screens::Playback && key == Key::Play);
            self.ours = if stock { self.ours.without(key) } else { self.ours.with(key) };
        }
        let ours = self.ours.contains(key);
        if change == KeyChange::Released {
            self.ours = self.ours.without(key);
        }
        Route { stock: !ours, interface: ours }
    }
}
