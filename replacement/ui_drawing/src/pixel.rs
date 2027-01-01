/// An sRGB colour with straight alpha.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Colour {
    pub red: u8,
    pub green: u8,
    pub blue: u8,
    pub alpha: u8,
}

impl Colour {
    /// `0xRRGGBB`, opaque.
    pub const fn rgb(value: u32) -> Self {
        Self { red: (value >> 16) as u8, green: (value >> 8) as u8, blue: value as u8, alpha: 255 }
    }
    pub const fn with_alpha(self, alpha: u8) -> Self {
        Self { alpha, ..self }
    }
}

/// A pixel of the display plane: bytes A, B, G, R in memory, straight alpha. Both cores are little-endian.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Pixel(u32);

impl Pixel {
    /// Shows live view.
    pub const CLEAR: Self = Self(0);

    pub const fn new(colour: Colour) -> Self {
        Self((colour.red as u32) << 24 | (colour.green as u32) << 16 | (colour.blue as u32) << 8 | colour.alpha as u32)
    }
    pub const fn colour(self) -> Colour {
        Colour { red: (self.0 >> 24) as u8, green: (self.0 >> 16) as u8, blue: (self.0 >> 8) as u8, alpha: self.0 as u8 }
    }
    pub const fn is_opaque(self) -> bool {
        self.0 as u8 == 255
    }
    /// `colour` at `coverage` of `Ramp::FULL` over this pixel.
    fn under(self, colour: Colour, coverage: u32) -> Self {
        let below = self.colour();
        let source = u32::from(colour.alpha) * coverage;
        if below.alpha == 255 {
            let mix = |a: u8, b: u8| rounded_part(u32::from(a) * source + u32::from(b) * (FULL - source));
            return Self::new(Colour { red: mix(colour.red, below.red), green: mix(colour.green, below.green), blue: mix(colour.blue, below.blue), alpha: 255 });
        }
        // Both weights and their sum are in units of 1 / (255 * FULL).
        let over = source * 255;
        let under = u32::from(below.alpha) * (FULL - source);
        let total = over + under;
        if total == 0 {
            return Self::CLEAR;
        }
        let mix = |a: u8, b: u8| ((u32::from(a) * over + u32::from(b) * under + total / 2) / total) as u8;
        Self::new(Colour {
            red: mix(colour.red, below.red),
            green: mix(colour.green, below.green),
            blue: mix(colour.blue, below.blue),
            alpha: ((total + FULL / 2) / FULL) as u8,
        })
    }
}

/// An opaque colour's weight at full coverage.
const FULL: u32 = 255 * Ramp::FULL;

/// `sum / FULL`, rounded half up, for a sum of at most `255 * FULL`. The CPU has no division.
const fn rounded_part(sum: u32) -> u8 {
    const RECIPROCAL: u64 = (1 << 32) / FULL as u64 + 1;
    (((sum + FULL / 2) as u64 * RECIPROCAL) >> 32) as u8
}

/// A colour over one flat backdrop at each coverage a shape edge or glyph can have.
pub(crate) struct Ramp([Pixel; 16]);

impl Ramp {
    pub(crate) const FULL: u32 = 15;

    pub(crate) fn new(colour: Colour, backdrop: Pixel) -> Self {
        Self(core::array::from_fn(|coverage| backdrop.under(colour, coverage as u32)))
    }
    /// `coverage` up to `FULL`.
    #[inline(always)]
    pub(crate) fn at(&self, coverage: u8) -> Pixel {
        self.0[usize::from(coverage & 15)]
    }
}

pub(crate) fn flat(colour: Colour, backdrop: Pixel) -> Pixel {
    backdrop.under(colour, Ramp::FULL)
}
