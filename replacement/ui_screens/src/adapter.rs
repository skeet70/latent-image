//! The corrections stock keeps for each of six lenses without contacts.

use crate::stored::Change;
use settings_table::{self as table, PropertyId, StoredCode};
use ui_drawing::{Label, Short};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AdapterLens {
    #[default]
    One,
    Two,
    Three,
    Four,
    Five,
    Six,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Millimeters.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FocalLength(u16);

/// What the lens in use says about its focal length.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LensLength {
    /// Lenses 1 to 4 have one each.
    Fixed(FocalLength),
    Chosen(FocalLength),
}

pub(crate) const DISTORTION: [PropertyId; 6] = [
    table::adapter_lens_1_distortion::ID, table::adapter_lens_2_distortion::ID, table::adapter_lens_3_distortion::ID,
    table::adapter_lens_4_distortion::ID, table::adapter_lens_5_distortion::ID, table::adapter_lens_6_distortion::ID,
];
pub(crate) const ILLUMINATION: [PropertyId; 6] = [
    table::adapter_lens_1_peripheral_illumination::ID, table::adapter_lens_2_peripheral_illumination::ID,
    table::adapter_lens_3_peripheral_illumination::ID, table::adapter_lens_4_peripheral_illumination::ID,
    table::adapter_lens_5_peripheral_illumination::ID, table::adapter_lens_6_peripheral_illumination::ID,
];
const FIRST_SHADING: PropertyId = table::adapter_lens_1_corner_1_shading_a::ID;

impl AdapterLens {
    const ALL: [Self; 6] = [Self::One, Self::Two, Self::Three, Self::Four, Self::Five, Self::Six];

    pub(crate) fn read(get: impl Fn(PropertyId) -> StoredCode) -> Self {
        Self::ALL.get(usize::from(get(table::adapter_lens::ID).0)).copied().unwrap_or_default()
    }
    /// Red and blue.
    pub(crate) const fn shading(self, corner: Corner) -> [PropertyId; 2] {
        let red = FIRST_SHADING.0 + 2 * (Corner::ALL.len() as u16 * self as u16 + corner as u16);
        [PropertyId(red), PropertyId(red + 1)]
    }
    pub fn length(self, get: impl Fn(PropertyId) -> StoredCode) -> LensLength {
        let chosen = |property| LensLength::Chosen(FocalLength::new(get(property).0));
        match self {
            Self::One => LensLength::Fixed(FocalLength(21)),
            Self::Two => LensLength::Fixed(FocalLength(24)),
            Self::Three => LensLength::Fixed(FocalLength(28)),
            Self::Four => LensLength::Fixed(FocalLength(35)),
            Self::Five => chosen(table::adapter_lens_5_focal_length::ID),
            Self::Six => chosen(table::adapter_lens_6_focal_length::ID),
        }
    }
    /// `None` for a lens whose length is fixed.
    pub fn set_length(self, FocalLength(length): FocalLength) -> Option<Change> {
        let property = match self {
            Self::Five => table::adapter_lens_5_focal_length::ID,
            Self::Six => table::adapter_lens_6_focal_length::ID,
            _ => return None,
        };
        Some(Change { property, code: StoredCode(length) })
    }
}

impl Corner {
    pub const ALL: [Self; 4] = [Self::TopLeft, Self::TopRight, Self::BottomLeft, Self::BottomRight];

    /// The corner whose shading a property holds, for any lens.
    pub fn of(property: PropertyId) -> Option<Self> {
        let within = property.0.checked_sub(FIRST_SHADING.0)?;
        (usize::from(within) < 2 * Self::ALL.len() * AdapterLens::ALL.len()).then(|| Self::ALL[usize::from(within / 2) % Self::ALL.len()])
    }
}

impl FocalLength {
    const SHORTEST: u16 = 1;
    const LONGEST: u16 = 999;

    pub const fn new(length: u16) -> Self {
        Self(if length < Self::SHORTEST { Self::SHORTEST } else if length > Self::LONGEST { Self::LONGEST } else { length })
    }
    pub fn moved(self, steps: i16) -> Self {
        Self::new(self.0.saturating_add_signed(steps))
    }
    pub(crate) fn words(self) -> Label {
        Short::default().number(self.0.into()).text(" mm").into()
    }
}
