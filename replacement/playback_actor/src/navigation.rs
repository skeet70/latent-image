//! The two single-image navigation directions understood by machine 61.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Previous,
    Next,
}

impl Direction {
    pub const fn from_selection(selection: u32) -> Option<Self> {
        match selection {
            1 => Some(Self::Next),
            u32::MAX => Some(Self::Previous),
            _ => None,
        }
    }
}
