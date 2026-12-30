use crate::{Pixel, Rect};

pub const PANEL_WIDTH: usize = 720;
pub const PANEL_HEIGHT: usize = 480;
pub const PANEL_PIXELS: usize = PANEL_WIDTH * PANEL_HEIGHT;

/// One of the display plane's two buffers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BufferIndex {
    First,
    Second,
}

/// The pixels of one display buffer.
pub struct Surface<'a>(&'a mut [Pixel; PANEL_PIXELS]);

impl<'a> Surface<'a> {
    pub fn new(pixels: &'a mut [Pixel; PANEL_PIXELS]) -> Self {
        Self(pixels)
    }
    /// The pixels of row `y` in `[left, right)`, cut to the panel.
    #[inline(always)]
    pub(crate) fn span(&mut self, y: i16, left: i16, right: i16) -> &mut [Pixel] {
        let start = left.max(0) as usize;
        let end = right.clamp(0, PANEL_WIDTH as i16) as usize;
        let row = y as usize * PANEL_WIDTH;
        self.0.get_mut(row + start..row + end).unwrap_or(&mut [])
    }
    pub(crate) fn fill(&mut self, rect: Rect, pixel: Pixel) {
        for y in rect.top..rect.bottom {
            let span = self.span(y, rect.left, rect.right);
            let mut blocks = span.chunks_exact_mut(8);
            for block in &mut blocks {
                block.copy_from_slice(&[pixel; 8]);
            }
            blocks.into_remainder().fill(pixel);
        }
    }
}
