/// The dial's position with the scene chosen there, for the next picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Followed,
    /// Adv., and two scenes. Stock takes these pictures on ways of their own.
    LeftOut,
}

impl Mode {
    /// `number` is word 0 of the picture settings. With `shake_reduction` stock takes the picture as mode 25, whatever the number.
    pub const fn of_next_picture(number: u32, shake_reduction: bool) -> Self {
        if shake_reduction || matches!(number, 25 | 26 | 29..=32) { Self::LeftOut } else { Self::Followed }
    }
}
