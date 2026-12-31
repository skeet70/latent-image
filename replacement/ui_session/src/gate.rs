use input::{InputKind, Key, KeyChange, KeySet};
use ui_control::ShutterRelay;

/// What stock's application task has to know of the interface.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Screens {
    /// The owned screens are on the display.
    pub up: bool,
    /// A half press may begin.
    pub shoots: bool,
    /// The mode dial and the flash are held back too, until the camera is switched off.
    pub locked: bool,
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
                let told = self.shutter.event(shutter, screens.up && !screens.shoots) != [None, None];
                Route { stock: told || !screens.up, interface: screens.up }
            }
            InputKind::Key(key, change) => self.key(key, change, screens),
            InputKind::Turn { .. } => Route { stock: !screens.up, interface: screens.up },
            InputKind::Mode(_) | InputKind::Flash(_) => Route { stock: !screens.locked, interface: true },
            InputKind::Lost => Route { stock: true, interface: true },
        }
    }

    fn key(&mut self, key: Key, change: KeyChange, screens: Screens) -> Route {
        if change == KeyChange::Pressed {
            self.ours = if screens.up { self.ours.with(key) } else { self.ours.without(key) };
        }
        let ours = self.ours.contains(key);
        if change == KeyChange::Released {
            self.ours = self.ours.without(key);
        }
        Route { stock: !ours, interface: ours }
    }
}
