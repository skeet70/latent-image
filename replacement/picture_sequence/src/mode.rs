/// The dial's position with the scene chosen there, for the next picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Followed,
    /// The scenes and Adv. Stock takes the pictures of Adv. and of two scenes on ways of their own.
    LeftOut,
}

impl Mode {
    /// For a full press. The dial's Portrait, Landscape, Sport and SP positions give the scenes' numbers (stock's `0x776ff4`).
    pub const fn at_press(number: u32, shake_reduction: bool) -> Self {
        if matches!(number, 5 | 6 | 8..=24) { Self::LeftOut } else { Self::of_next_picture(number, shake_reduction) }
    }

    /// `number` is word 0 of the picture settings. With `shake_reduction` stock takes the picture as mode 25, whatever the number.
    pub const fn of_next_picture(number: u32, shake_reduction: bool) -> Self {
        if shake_reduction || matches!(number, 25 | 26 | 29..=32) { Self::LeftOut } else { Self::Followed }
    }
}
