/// Pen positions are in 1 / `SUBPIXELS` of a pixel.
pub const SUBPIXELS: i32 = 16;

/// A glyph's bitmap and pen advance.
#[derive(Debug, Eq, PartialEq)]
pub struct Glyph {
    pub code: u16,
    /// From the pen to the bitmap's left column.
    pub left: i8,
    /// From the baseline up to the bitmap's top row.
    pub top: i8,
    pub width: u8,
    pub height: u8,
    /// In 1 / `SUBPIXELS` pixel.
    pub advance: u16,
    /// Of the bitmap in the face's coverage.
    pub offset: u32,
}

/// A typeface at one size, made by `//replacement/ui_font`.
#[derive(Debug)]
pub struct FaceData {
    /// The highest and lowest glyph rows, above and below the baseline.
    pub ascent: u8,
    pub descent: u8,
    /// How far a glyph reaches left of its pen or right of its advance.
    pub overhang: u8,
    /// In ascending code order.
    pub glyphs: &'static [Glyph],
    /// Two pixels a byte, the left one in the low half; each row starts a byte.
    pub coverage: &'static [u8],
}

#[derive(Clone, Copy, Debug)]
pub struct Face(pub &'static FaceData);

impl PartialEq for Face {
    fn eq(&self, other: &Self) -> bool {
        core::ptr::eq(self.0, other.0)
    }
}
impl Eq for Face {}

impl Face {
    pub(crate) fn glyph(self, character: char) -> Option<&'static Glyph> {
        let code = u16::try_from(u32::from(character)).ok()?;
        self.0.glyphs.binary_search_by_key(&code, |glyph| glyph.code).ok().map(|index| &self.0.glyphs[index])
    }
    /// Whether the face draws every character of `text`.
    pub fn covers(self, text: &str) -> bool {
        text.chars().all(|character| self.glyph(character).is_some())
    }
    /// The width of `text` in pixels, rounded up. A character the face lacks has none.
    pub fn width(self, text: &str) -> i16 {
        let advance: i32 = text.chars().filter_map(|character| self.glyph(character)).map(|glyph| i32::from(glyph.advance)).sum();
        ((advance + SUBPIXELS - 1) / SUBPIXELS) as i16
    }
}
