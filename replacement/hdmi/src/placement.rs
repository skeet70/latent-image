//! The canvas of each output and the place of the interface's plane on it.

use crate::Format;

/// The interface's plane on every output.
pub const PLANE: Size = Size { width: 720, height: 480 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub width: u16,
    pub height: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Point {
    pub x: u16,
    pub y: u16,
}

/// The plane setter's code for one direction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Scale {
    Same = 0,
    Double = 1,
}

impl Scale {
    const fn times(self, length: u16) -> u16 {
        match self {
            Self::Same => length,
            Self::Double => 2 * length,
        }
    }
}

/// Canvas columns for each of the signal's, in 4096ths.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HorizontalStep(pub u16);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Canvas {
    pub size: Size,
    pub horizontal_step: HorizontalStep,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub origin: Point,
    pub shown: Size,
    pub scale: Scale,
}

impl Format {
    /// Stock's canvas for 480 lines is 640 wide with step `0xe33` (`0x6cbb88`) and would cut the plane.
    pub const fn canvas(self) -> Canvas {
        let size = match self {
            Self::Interlaced1080At60 | Self::Interlaced1080At50 => Size { width: 1920, height: 1080 },
            Self::Progressive480 => PLANE,
        };
        Canvas { size, horizontal_step: HorizontalStep(4096) }
    }

    pub const fn plane(self) -> Placement {
        let scale = match self {
            Self::Interlaced1080At60 | Self::Interlaced1080At50 => Scale::Double,
            Self::Progressive480 => Scale::Same,
        };
        let shown = Size { width: scale.times(PLANE.width), height: scale.times(PLANE.height) };
        let canvas = self.canvas().size;
        let origin = Point { x: (canvas.width - shown.width) / 2, y: (canvas.height - shown.height) / 2 };
        Placement { origin, shown, scale }
    }
}
