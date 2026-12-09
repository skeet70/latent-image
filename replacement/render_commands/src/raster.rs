//! Explicit nearest-sample, aspect-preserving containment policy; no stock
//! playback scaling law is inferred.
use super::SurfaceId;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RasterError { Dimensions, InputLength, OutputLength, OrientationUnavailable }

/// EXIF orientation describes the logical view of an encoded raster.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u16)]
pub enum Orientation {
    Normal = 1, MirrorHorizontal, Rotate180, MirrorVertical,
    Transpose, Rotate90, Transverse, Rotate270,
}
impl Orientation {
    pub fn from_exif(value: u16) -> Result<Self, RasterError> {
        use Orientation::*;
        match value {
            1 => Ok(Normal), 2 => Ok(MirrorHorizontal), 3 => Ok(Rotate180), 4 => Ok(MirrorVertical),
            5 => Ok(Transpose), 6 => Ok(Rotate90), 7 => Ok(Transverse), 8 => Ok(Rotate270),
            _ => Err(RasterError::OrientationUnavailable),
        }
    }
    pub const fn dimensions(self, width: u32, height: u32) -> (u32, u32) {
        match self {
            Self::Transpose | Self::Rotate90 | Self::Transverse | Self::Rotate270 => (height, width),
            _ => (width, height),
        }
    }
    fn encoded_coordinate(self, x: usize, y: usize, w: usize, h: usize) -> (usize, usize) {
        match self {
            Self::Normal => (x, y),
            Self::MirrorHorizontal => (w - 1 - x, y),
            Self::Rotate180 => (w - 1 - x, h - 1 - y),
            Self::MirrorVertical => (x, h - 1 - y),
            Self::Transpose => (y, x),
            Self::Rotate90 => (y, h - 1 - x),
            Self::Transverse => (w - 1 - y, h - 1 - x),
            Self::Rotate270 => (w - 1 - y, x),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OrientationPolicy { Encoded, Metadata }
impl OrientationPolicy {
    /// Explicit metadata mode refuses missing, unreadable or invalid orientation.
    pub fn resolve(self, metadata: Option<u16>) -> Result<Orientation, RasterError> {
        match self {
            Self::Encoded => Ok(Orientation::Normal),
            Self::Metadata => Orientation::from_exif(metadata.ok_or(RasterError::OrientationUnavailable)?),
        }
    }
}

/// Tightly packed row-major RGB8. The entire extent is admitted before a
/// surface can be acquired.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RgbRaster<'a> { width: u32, height: u32, pixels: &'a [u8], orientation: Orientation }
impl<'a> RgbRaster<'a> {
    pub fn new(width: u32, height: u32, pixels: &'a [u8]) -> Result<Self, RasterError> {
        if width == 0 || height == 0 { return Err(RasterError::Dimensions); }
        let bytes = (width as usize).checked_mul(height as usize)
            .and_then(|count| count.checked_mul(3)).ok_or(RasterError::Dimensions)?;
        if pixels.len() != bytes { return Err(RasterError::InputLength); }
        Ok(Self { width, height, pixels, orientation: Orientation::Normal })
    }

    pub fn oriented(mut self, orientation: Orientation) -> Self {
        self.orientation = orientation;
        self
    }
    pub const fn dimensions(self) -> (u32, u32) { self.orientation.dimensions(self.width, self.height) }

    /// Containment rounds down, with at least one pixel per axis. An odd
    /// margin's extra pixel falls on the right or bottom.
    pub(crate) fn draw_contained(self, surface: SurfaceId, output: &mut [u8]) -> Result<(), RasterError> {
        if output.len() != surface.byte_len() { return Err(RasterError::OutputLength); }
        let (width, height) = surface.dimensions();
        let (sw, sh) = self.dimensions();
        let (sw, sh) = (u64::from(sw), u64::from(sh));
        let (dw, dh) = (width as u64, height as u64);
        let (fit_w, fit_h) = if sw * dh > sh * dw {
            (width, (sh * dw / sw).max(1) as usize)
        } else {
            ((sw * dh / sh).max(1) as usize, height)
        };
        let (left, top) = ((width - fit_w) / 2, (height - fit_h) / 2);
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
            let (mut sx, mut error) = (0, 0);
            for pixel in content.chunks_exact_mut(4) {
                let (ex, ey) = self.orientation.encoded_coordinate(sx, sy, self.width as usize, self.height as usize);
                let offset = (ey * self.width as usize + ex) * 3;
                pixel[..3].copy_from_slice(&self.pixels[offset..offset + 3]);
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
