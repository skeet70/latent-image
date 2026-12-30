//! The sizes and rates of stock's table `0x11da460` that have sound.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Full,
    Hd,
    Vga,
}

/// `Sixty` and `Thirty` are 59.94 and 29.97 pictures a second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rate {
    Sixty,
    Thirty,
    TwentyFour,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    size: Size,
    rate: Rate,
}

pub const SOUND_RATE: u32 = 48_000;
/// Two channels of 16 bits.
pub const SOUND_FRAME_BYTES: u32 = 4;

impl Size {
    pub const fn width(self) -> u16 {
        match self {
            Self::Full => 1920,
            Self::Hd => 1280,
            Self::Vga => 640,
        }
    }

    pub const fn height(self) -> u16 {
        match self {
            Self::Full => 1080,
            Self::Hd => 720,
            Self::Vga => 480,
        }
    }

    /// The engine codes whole blocks of 16 lines.
    pub const fn coded_height(self) -> u16 {
        self.height().next_multiple_of(16)
    }
}

impl Rate {
    pub const fn pictures(self) -> u32 {
        match self {
            Self::Sixty => 60,
            Self::Thirty => 30,
            Self::TwentyFour => 24,
        }
    }

    pub const fn time_scale(self) -> u32 {
        match self {
            Self::Sixty => 60_000,
            Self::Thirty | Self::TwentyFour => 30_000,
        }
    }

    pub const fn picture_time(self) -> u32 {
        match self {
            Self::Sixty | Self::Thirty => 1001,
            Self::TwentyFour => 1250,
        }
    }

    /// Sound frames while [`Self::pictures`] pictures are taken.
    pub const fn sound_frames(self) -> u32 {
        match self {
            Self::Sixty | Self::Thirty => SOUND_RATE * 1001 / 1000,
            Self::TwentyFour => SOUND_RATE,
        }
    }

    pub const fn sound_bytes(self) -> u32 {
        self.sound_frames() * SOUND_FRAME_BYTES
    }
}

impl Format {
    /// Stock has 640 x 480 only at 30 pictures.
    pub const fn new(size: Size, rate: Rate) -> Option<Self> {
        match (size, rate) {
            (Size::Vga, Rate::Sixty | Rate::TwentyFour) => None,
            _ => Some(Self { size, rate }),
        }
    }

    pub const fn size(self) -> Size {
        self.size
    }

    pub const fn rate(self) -> Rate {
        self.rate
    }
}
