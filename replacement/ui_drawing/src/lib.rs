//! Drawing for the owned UI: a screen is a `DisplayList`, and a `Renderer` paints what changed since the buffer's last
//! frame. Painting never reads the display buffer, which the CPU sees uncached.
#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

mod damage;
mod font;
mod geometry;
mod label;
mod list;
mod pixel;
mod raster;
mod renderer;
mod surface;

pub use damage::Damage;
pub use font::{Face, FaceData, Glyph, SUBPIXELS};
pub use geometry::{Point, Radius, Rect};
pub use label::{Label, Short};
pub use list::{Align, Command, DisplayList, Samples, Stroke, CAPACITY};
pub use pixel::{Colour, Pixel};
pub use renderer::Renderer;
pub use surface::{BufferIndex, Surface, PANEL_HEIGHT, PANEL_PIXELS, PANEL_WIDTH};
