//! Explicit nearest-sample, aspect-preserving containment policy; no stock
//! playback scaling law is inferred.
use super::SurfaceId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RasterError { Dimensions, InputLength, OutputLength }

/// Tightly packed row-major RGB8. The entire extent is admitted before a
/// surface can be acquired.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RgbRaster<'a> { width: u32, height: u32, pixels: &'a [u8] }
impl<'a> RgbRaster<'a> {
    pub fn new(width: u32, height: u32, pixels: &'a [u8]) -> Result<Self, RasterError> {
        if width == 0 || height == 0 { return Err(RasterError::Dimensions); }
        let bytes = (width as usize).checked_mul(height as usize)
            .and_then(|count| count.checked_mul(3)).ok_or(RasterError::Dimensions)?;
        if pixels.len() != bytes { return Err(RasterError::InputLength); }
        Ok(Self { width, height, pixels })
    }

    pub const fn dimensions(self) -> (u32, u32) { (self.width, self.height) }

    /// Containment rounds down, with at least one pixel per axis. An odd
    /// margin's extra pixel falls on the right or bottom.
    pub(crate) fn draw_contained(self, surface: SurfaceId, output: &mut [u8]) -> Result<(), RasterError> {
        if output.len() != surface.byte_len() { return Err(RasterError::OutputLength); }
        let (width, height) = surface.dimensions();
        let (sw, sh) = (u64::from(self.width), u64::from(self.height));
        let (dw, dh) = (width as u64, height as u64);
        let (fit_w, fit_h) = if sw * dh > sh * dw {
            (width, (sh * dw / sw).max(1) as usize)
        } else {
            ((sw * dh / sh).max(1) as usize, height)
        };
        let (left, top) = ((width - fit_w) / 2, (height - fit_h) / 2);
        let source_stride = self.width as usize * 3;
        let (step, remainder) = (sw as usize / fit_w, sw as usize % fit_w);
        for (y, row) in output.chunks_exact_mut(width * 4).enumerate() {
            if y < top || y >= top + fit_h {
                black(row);
                continue;
            }
            let (before, remaining) = row.split_at_mut(left * 4);
            let (content, after) = remaining.split_at_mut(fit_w * 4);
            black(before);
            black(after);
            let sy = ((y - top) as u64 * sh / fit_h as u64) as usize;
            let source = &self.pixels[sy * source_stride..(sy + 1) * source_stride];
            let (mut sx, mut error) = (0, 0);
            for pixel in content.chunks_exact_mut(4) {
                let offset = sx * 3;
                pixel[..3].copy_from_slice(&source[offset..offset + 3]);
                pixel[3] = 255;
                sx += step;
                error += remainder;
                if error >= fit_w {
                    error -= fit_w;
                    sx += 1;
                }
            }
        }
        Ok(())
    }
}

fn black(pixels: &mut [u8]) {
    for pixel in pixels.chunks_exact_mut(4) { pixel.copy_from_slice(&[0, 0, 0, 255]); }
}
