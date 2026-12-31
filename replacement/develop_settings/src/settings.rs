//! The picture settings with the values the menus offer.

/// The seven films the owner's camera lists. Stock's own menu lists all but the two PRO Neg.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilmSimulation { Provia, Velvia, Astia, ProNegStandard, ProNegHigh, Monochrome, Sepia }
impl FilmSimulation {
    pub const ALL: [Self; 7] = [Self::Provia, Self::Velvia, Self::Astia, Self::ProNegStandard, Self::ProNegHigh, Self::Monochrome, Self::Sepia];
}

/// The scale of highlight and shadow tone, colour, sharpness and noise reduction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step { Minus2, Minus1, Zero, Plus1, Plus2 }
impl Step {
    pub const ALL: [Self; 5] = [Self::Minus2, Self::Minus1, Self::Zero, Self::Plus1, Self::Plus2];
    const fn rising(self) -> u32 { self as u32 }
    const fn falling(self) -> u32 { 4 - self as u32 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HighlightTone(pub Step);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShadowTone(pub Step);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color(pub Step);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sharpness(pub Step);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NoiseReduction(pub Step);

/// The range a picture is developed for. The menu's AUTO is decided with the exposure.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DynamicRange { Percent100, Percent200, Percent400 }
impl DynamicRange {
    pub const ALL: [Self; 3] = [Self::Percent100, Self::Percent200, Self::Percent400];
}

/// The ISO menu's values.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IsoSetting {
    /// Any of the menu's three limits.
    Auto,
    /// Stock develops it for a dynamic range of 100 % whatever is set.
    Low100,
    Iso200, Iso250, Iso320, Iso400, Iso500, Iso640, Iso800, Iso1000, Iso1250, Iso1600, Iso2000, Iso2500, Iso3200, Iso4000, Iso5000, Iso6400,
    High12800, High25600,
}
impl IsoSetting {
    pub const ALL: [Self; 20] = [Self::Auto, Self::Low100, Self::Iso200, Self::Iso250, Self::Iso320, Self::Iso400, Self::Iso500, Self::Iso640, Self::Iso800, Self::Iso1000, Self::Iso1250,
        Self::Iso1600, Self::Iso2000, Self::Iso2500, Self::Iso3200, Self::Iso4000, Self::Iso5000, Self::Iso6400, Self::High12800, Self::High25600];
    pub(crate) const fn index(self) -> u32 { match self { Self::Auto => 0, Self::High12800 => 20, Self::High25600 => 21, fixed => fixed as u32 + 1 } }
}

/// The settings of one developed picture. A film or dynamic range bracket develops one exposure with several.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PictureSettings {
    pub film: FilmSimulation,
    pub dynamic_range: DynamicRange,
    pub highlight: HighlightTone,
    pub shadow: ShadowTone,
    pub color: Color,
    pub sharpness: Sharpness,
    pub noise_reduction: NoiseReduction,
}

/// The indices the coefficient tables are kept under.
impl PictureSettings {
    pub(crate) const fn film_index(&self) -> u32 {
        match self.film {
            FilmSimulation::Provia => 0,
            FilmSimulation::Monochrome => 2,
            FilmSimulation::Sepia => 3,
            FilmSimulation::Velvia => 4,
            FilmSimulation::Astia => 5,
            FilmSimulation::ProNegStandard => 6,
            FilmSimulation::ProNegHigh => 7,
        }
    }
    pub(crate) const fn range_index(&self) -> u32 { self.dynamic_range as u32 }
    pub(crate) const fn highlight_index(&self) -> u32 { self.highlight.0.falling() }
    pub(crate) const fn shadow_index(&self) -> u32 { self.shadow.0.falling() }
    pub(crate) const fn color_index(&self) -> u32 { self.color.0.falling() }
    pub(crate) const fn sharpness_index(&self) -> u32 { self.sharpness.0.falling() }
    pub(crate) const fn noise_reduction_index(&self) -> u32 { self.noise_reduction.0.rising() }
}
