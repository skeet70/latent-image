use input::{Shutter, ShutterStage};

/// What Root, or stock in its place, is told of the shutter button. It runs where the events arrive, so that no redraw
/// delays a picture.
#[derive(Clone, Copy, Debug)]
pub struct ShutterRelay {
    told: ShutterStage,
}

/// What a press may do.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShutterPath {
    /// Nothing stands before the button.
    Open,
    /// A full press counts only after a half press that Root was told of.
    FromHalf,
    /// No press begins or goes further.
    Held,
}

/// Up to two shutter events for Root, in order.
pub type ShutterCommands = [Option<Shutter>; 2];

impl Default for ShutterRelay {
    fn default() -> Self {
        Self::new()
    }
}

impl ShutterRelay {
    pub const fn new() -> Self {
        Self { told: ShutterStage::Released }
    }
    /// The end of a press that Root was told of always reaches it.
    pub fn event(&mut self, event: Shutter, path: ShutterPath) -> ShutterCommands {
        let passes = match event {
            Shutter::HalfPressed => path != ShutterPath::Held && self.told == ShutterStage::Released,
            Shutter::FullPressed => path != ShutterPath::Held && self.told == ShutterStage::Half,
            Shutter::FullReleased => self.told == ShutterStage::Full,
            Shutter::HalfReleased => self.told != ShutterStage::Released,
        };
        if !passes && path != ShutterPath::Open {
            return [None, None];
        }
        self.told = match event {
            Shutter::HalfPressed | Shutter::FullReleased => ShutterStage::Half,
            Shutter::FullPressed => ShutterStage::Full,
            Shutter::HalfReleased => ShutterStage::Released,
        };
        [Some(event), None]
    }
    /// After lost events. An open half contact gives Root a half release even when none is due.
    pub fn recover(&mut self, now: ShutterStage) -> ShutterCommands {
        let full = (self.told == ShutterStage::Full && now != ShutterStage::Full).then_some(Shutter::FullReleased);
        if full.is_some() {
            self.told = ShutterStage::Half;
        }
        let half = (now == ShutterStage::Released).then_some(Shutter::HalfReleased);
        if half.is_some() {
            self.told = ShutterStage::Released;
        }
        [full, half]
    }
}
