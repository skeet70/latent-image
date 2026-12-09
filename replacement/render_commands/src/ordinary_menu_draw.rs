//! Software drawing for ordinary text-only menus on logical RGBA surfaces. Font, language,
//! baseline, palette and scratch are explicit caller resources; no physical
//! display or stock text-layout policy is implied.
use super::{Colour, DrawCommand, DrawList, FontId, PanelPoint, PanelRect, TextRef,
    context::{DrawBackend, SurfaceFrame},
    font_core::{CoverageEncoding, FontEngine, FontError, GlyphId, GlyphMask, WritingMode},
    resources::{CatalogSet, LanguageId, ResourceError, TextVariant}};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DrawError {
    Surface, Extent, MissingOpaqueBase, UnsupportedCommand, UnsupportedText,
    WrongFont, Palette, Geometry, Resource(ResourceError), Font(FontError),
}

/// Execute the ordinary menu producer's text/fill/clip vocabulary on an
/// opaque logical RGBA surface. Each list supplies the base and coordinates
/// for its member; unsupported text shaping and imagery are refused.
pub struct OrdinaryMenuDraw<'data, 'font, 'work, 'op> {
    catalog: &'op CatalogSet<'data>, language: LanguageId, variant: TextVariant,
    font_id: FontId, font: &'op mut FontEngine<'font, 'work>, baseline: u16,
    palette: &'op [[u8; 3]], text: &'op mut [u8],
}
impl<'data, 'font, 'work, 'op> OrdinaryMenuDraw<'data, 'font, 'work, 'op> {
    pub fn new(catalog: &'op CatalogSet<'data>, language: LanguageId, variant: TextVariant,
        font_id: FontId, font: &'op mut FontEngine<'font, 'work>, baseline: u16,
        palette: &'op [[u8; 3]], text: &'op mut [u8]) -> Self {
        Self { catalog, language, variant, font_id, font, baseline, palette, text }
    }

    fn ink(&self, colour: Colour) -> Result<Ink, DrawError> {
        Ok(Ink { rgb: *self.palette.get(colour.palette.0 as usize).ok_or(DrawError::Palette)?, alpha: colour.alpha.0 })
    }
}

impl DrawBackend for OrdinaryMenuDraw<'_, '_, '_, '_> {
    type Error = DrawError;
    fn draw(&mut self, member: SurfaceFrame, list: DrawList<'_>, pixels: &mut [u8]) -> Result<(), DrawError> {
        if list.surface() != member.surface { return Err(DrawError::Surface); }
        if pixels.len() != member.surface.byte_len() { return Err(DrawError::Extent); }
        let (width, height) = member.surface.dimensions();
        let full = Rect { left: 0, top: 0, right: width, bottom: height };
        // Blending assumes every destination starts opaque.
        let [DrawCommand::ResetClip, DrawCommand::Fill { rect, colour }, rest @ ..] = list.commands()
            else { return Err(DrawError::MissingOpaqueBase); };
        if Rect::from(*rect) != full || colour.alpha.0 != 255 { return Err(DrawError::MissingOpaqueBase); }
        let base = self.ink(*colour)?;
        for pixel in pixels.chunks_exact_mut(4) { pixel.copy_from_slice(&[base.rgb[0], base.rgb[1], base.rgb[2], 255]); }
        let mut clip = full;
        for command in rest {
            match *command {
                DrawCommand::ResetClip => clip = full,
                DrawCommand::Clip(rect) => clip = Rect::from(rect).within(full)?,
                DrawCommand::Fill { rect, colour } => {
                    let ink = self.ink(colour)?;
                    let clipped = clip.intersect(Rect::from(rect).within(full)?);
                    for y in clipped.top..clipped.bottom {
                        for pixel in pixels[(y * width + clipped.left)*4..(y * width + clipped.right)*4].chunks_exact_mut(4) {
                            blend(pixel, ink.rgb, ink.alpha);
                        }
                    }
                }
                DrawCommand::Text { origin, text, font, colour } => {
                    if PanelPoint::new_for(member.surface, origin.x(), origin.y()).is_none() { return Err(DrawError::Geometry); }
                    if self.font_id != font || self.font.config().writing != WritingMode::Horizontal { return Err(DrawError::WrongFont); }
                    let ink = self.ink(colour)?;
                    let text = match text {
                        TextRef::Catalog(id) => self.catalog.text(self.language, id, self.variant, self.text).map_err(DrawError::Resource)?,
                        TextRef::Inline(value) => value,
                        TextRef::Custom(_) => return Err(DrawError::UnsupportedText),
                    };
                    draw_text(pixels, width, clip, origin, self.baseline, text, self.font, ink)?;
                }
                _ => return Err(DrawError::UnsupportedCommand),
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy)]
struct Ink { rgb: [u8; 3], alpha: u8 }
#[derive(Clone, Copy, Eq, PartialEq)]
struct Rect { left: usize, top: usize, right: usize, bottom: usize }
impl From<PanelRect> for Rect {
    fn from(rect: PanelRect) -> Self {
        let left = usize::from(rect.origin().x()); let top = usize::from(rect.origin().y());
        Self { left, top, right: left + usize::from(rect.width()), bottom: top + usize::from(rect.height()) }
    }
}
impl Rect {
    fn within(self, full: Self) -> Result<Self, DrawError> {
        (self.right <= full.right && self.bottom <= full.bottom).then_some(self).ok_or(DrawError::Geometry)
    }
    fn intersect(self, other: Self) -> Self {
        let right = self.right.min(other.right); let bottom = self.bottom.min(other.bottom);
        Self { left: self.left.max(other.left).min(right), top: self.top.max(other.top).min(bottom), right, bottom }
    }
}

fn blend(pixel: &mut [u8], rgb: [u8; 3], alpha: u8) {
    if alpha == 255 { pixel[..3].copy_from_slice(&rgb); }
    else if alpha != 0 {
        let alpha = u16::from(alpha);
        for (dest, source) in pixel[..3].iter_mut().zip(rgb) {
            *dest = ((u16::from(source)*alpha + u16::from(*dest)*(255-alpha) + 127)/255) as u8;
        }
    }
}

fn draw_text(pixels: &mut [u8], width: usize, clip: Rect, origin: PanelPoint, baseline: u16,
    text: &str, font: &mut FontEngine<'_, '_>, ink: Ink) -> Result<(), DrawError> {
    if !text.bytes().all(|value| (b' '..=b'~').contains(&value)) { return Err(DrawError::UnsupportedText); }
    let mut pen = i64::from(origin.x());
    let baseline = i64::from(origin.y()) + i64::from(baseline);
    for code in text.bytes() {
        let glyph = font.glyph_mask(GlyphId::new(u32::from(code))).map_err(DrawError::Font)?;
        let metrics = glyph.metrics();
        if metrics.advance_y.get() != 0 { return Err(DrawError::WrongFont); }
        let left = pen.checked_add(i64::from(metrics.bearing_x.get())).ok_or(DrawError::Geometry)?;
        let top = baseline + i64::from(metrics.bearing_y.get());
        paint_glyph(pixels, width, clip, left, top, &glyph, ink)?;
        pen = pen.checked_add(i64::from(metrics.advance_x.get())).ok_or(DrawError::Geometry)?;
    }
    Ok(())
}

fn paint_glyph(pixels: &mut [u8], width: usize, clip: Rect, left: i64, top: i64,
    glyph: &GlyphMask<'_>, ink: Ink) -> Result<(), DrawError> {
    let right = left.checked_add(i64::from(glyph.width().get())).ok_or(DrawError::Geometry)?;
    let bottom = top + i64::from(glyph.height().get());
    for y in top.max(clip.top as i64)..bottom.min(clip.bottom as i64) {
        let row = (y-top) as usize * glyph.stride().get();
        for x in left.max(clip.left as i64)..right.min(clip.right as i64) {
            let sx = (x-left) as usize;
            let coverage = match glyph.encoding() {
                CoverageEncoding::PackedMsb1 => ((glyph.pixels()[row+sx/8] >> (7-sx%8)) & 1) * 255,
                CoverageEncoding::Gray4 => glyph.pixels()[row+sx] * 17,
                CoverageEncoding::Gray8 => glyph.pixels()[row+sx],
            };
            let alpha = ((u16::from(coverage)*u16::from(ink.alpha)+127)/255) as u8;
            let offset = (y as usize * width + x as usize)*4;
            blend(&mut pixels[offset..offset+4], ink.rgb, alpha);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "ordinary_menu_draw_tests.rs"]
mod tests;
