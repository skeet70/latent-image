/// A panel position in pixels.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Point {
    pub x: i16,
    pub y: i16,
}

/// Half-open; empty when a side is not positive.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub left: i16,
    pub top: i16,
    pub right: i16,
    pub bottom: i16,
}

impl Rect {
    pub const PANEL: Self = Self::new(0, 0, super::PANEL_WIDTH as i16, super::PANEL_HEIGHT as i16);

    pub const fn new(left: i16, top: i16, width: i16, height: i16) -> Self {
        Self { left, top, right: left + width, bottom: top + height }
    }
    pub const fn width(self) -> i16 {
        self.right - self.left
    }
    pub const fn height(self) -> i16 {
        self.bottom - self.top
    }
    pub const fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }
    pub fn intersect(self, other: Self) -> Self {
        Self {
            left: self.left.max(other.left),
            top: self.top.max(other.top),
            right: self.right.min(other.right),
            bottom: self.bottom.min(other.bottom),
        }
    }
    pub fn union(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
    pub const fn contains(self, other: Self) -> bool {
        self.left <= other.left && self.top <= other.top && other.right <= self.right && other.bottom <= self.bottom
    }
    /// Moves every side outwards by `by`, or inwards when it is negative.
    pub const fn grown(self, by: i16) -> Self {
        Self { left: self.left - by, top: self.top - by, right: self.right + by, bottom: self.bottom + by }
    }
    pub(crate) fn area(self) -> i32 {
        if self.is_empty() { 0 } else { i32::from(self.width()) * i32::from(self.height()) }
    }
}

/// A corner radius in pixels, at most `Radius::MAX`.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Radius(u8);

impl Radius {
    pub const MAX: usize = 16;
    pub const SQUARE: Self = Self(0);

    pub const fn new(pixels: u8) -> Self {
        assert!(pixels as usize <= Self::MAX);
        Self(pixels)
    }
    pub const fn pixels(self) -> i16 {
        self.0 as i16
    }
}
