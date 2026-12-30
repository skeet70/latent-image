use input::{Shutter, ShutterStage};

/// What Root, or stock in its place, is told of the shutter button. It runs where the events arrive, so that no redraw
/// delays a picture.
#[derive(Clone, Copy, Debug)]
pub struct ShutterRelay {
    told: ShutterStage,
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
    /// A full press counts only after a half press that Root was told of. `blocked` keeps a half press from Root.
    pub fn event(&mut self, event: Shutter, blocked: bool) -> ShutterCommands {
        let next = match (event, self.told) {
            (Shutter::HalfPressed, ShutterStage::Released) if !blocked => ShutterStage::Half,
            (Shutter::FullPressed, ShutterStage::Half) => ShutterStage::Full,
            (Shutter::FullReleased, ShutterStage::Full) => ShutterStage::Half,
            (Shutter::HalfReleased, ShutterStage::Half) => ShutterStage::Released,
            _ => return [None, None],
        };
        self.told = next;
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
