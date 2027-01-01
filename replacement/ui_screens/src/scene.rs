/// What SR+ took the picture for. `+ PORTRAIT` is with a person in it.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecognizedScene {
    Portrait,
    BacklitPortrait,
    Landscape,
    LandscapePortrait,
    Night,
    NightPortrait,
    Beach,
    BeachPortrait,
    Snow,
    SnowPortrait,
    Sunset,
    SunsetPortrait,
    Sky,
    SkyPortrait,
    Greenery,
    GreeneryPortrait,
    SkyAndGreenery,
    SkyAndGreeneryPortrait,
    Macro,
}

impl RecognizedScene {
    /// Stock's code for the picture's development, at `0x9168dc`; its table `0xdcd8dc` says for the picture's file what each
    /// stands for. `None` while SR+ works as AUTO.
    pub(crate) const fn from_code(code: u32) -> Option<Self> {
        Some(match code {
            0x05 => Self::Portrait,
            0x07 => Self::BacklitPortrait,
            0x08 => Self::Landscape,
            0x30 | 0x31 => Self::LandscapePortrait,
            0x0c | 0x0d => Self::Night,
            0x32 | 0x33 => Self::NightPortrait,
            0x10 => Self::Beach,
            0x34 | 0x35 => Self::BeachPortrait,
            0x11 => Self::Snow,
            0x36 | 0x37 => Self::SnowPortrait,
            0x13 => Self::Sunset,
            0x38 | 0x39 => Self::SunsetPortrait,
            0x40 => Self::Sky,
            0x41 | 0x42 => Self::SkyPortrait,
            0x43 => Self::Greenery,
            0x44 | 0x45 => Self::GreeneryPortrait,
            0x46 => Self::SkyAndGreenery,
            0x47 | 0x48 => Self::SkyAndGreeneryPortrait,
            0x49 => Self::Macro,
            _ => return None,
        })
    }
    pub(crate) const fn words(self) -> &'static str {
        match self {
            Self::Portrait => "PORTRAIT",
            Self::BacklitPortrait => "BACKLIT PORTRAIT",
            Self::Landscape => "LANDSCAPE",
            Self::LandscapePortrait => "LANDSCAPE + PORTRAIT",
            Self::Night => "NIGHT",
            Self::NightPortrait => "NIGHT + PORTRAIT",
            Self::Beach => "BEACH",
            Self::BeachPortrait => "BEACH + PORTRAIT",
            Self::Snow => "SNOW",
            Self::SnowPortrait => "SNOW + PORTRAIT",
            Self::Sunset => "SUNSET",
            Self::SunsetPortrait => "SUNSET + PORTRAIT",
            Self::Sky => "SKY",
            Self::SkyPortrait => "SKY + PORTRAIT",
            Self::Greenery => "GREENERY",
            Self::GreeneryPortrait => "GREENERY + PORTRAIT",
            Self::SkyAndGreenery => "SKY + GREENERY",
            Self::SkyAndGreeneryPortrait => "SKY + GREENERY + PORTRAIT",
            Self::Macro => "MACRO",
        }
    }
}
