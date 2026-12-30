/// The keys a screen receives. The shutter and the dials are separate.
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
    SubDial,
}

/// What holding a key does on every screen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Hold {
    SunlightMode,
    /// The hold is consumed without effect, and the release does not count as a press.
    Nothing,
}

impl Key {
    /// `None` for a key whose hold is its press.
    pub const fn hold(self) -> Option<Hold> {
        match self {
            Self::Q => Some(Hold::SunlightMode),
            Self::MenuOk | Self::Fn | Self::DispBack => Some(Hold::Nothing),
            Self::Up | Self::Down | Self::Left | Self::Right | Self::Play | Self::SubDial => None,
        }
    }
}
