//! A JPEG longer than the decoder's input buffer, split as stock does at `0x0123d584` and `0x0123d660`.

/// From `0x45fc9c00` to the preview's buffer, as stock's `0x0123c194` gives it.
const INPUT_BUFFER_BYTES: u32 = 0x007b_7000;

/// The decoder's request kind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum PieceKind {
    Whole = 0,
    MoreFollows = 1,
    Last = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub offset: u32,
    pub bytes: u32,
    pub kind: PieceKind,
}

impl Piece {
    pub fn first(file_bytes: u32) -> Self {
        if file_bytes <= INPUT_BUFFER_BYTES {
            Self { offset: 0, bytes: file_bytes, kind: PieceKind::Whole }
        } else {
            Self { offset: 0, bytes: INPUT_BUFFER_BYTES, kind: PieceKind::MoreFollows }
        }
    }

    pub fn next(self, file_bytes: u32) -> Option<Self> {
        let offset = self.offset + self.bytes;
        let left = file_bytes.checked_sub(offset).filter(|&left| left != 0)?;
        Some(if left <= INPUT_BUFFER_BYTES {
            Self { offset, bytes: left, kind: PieceKind::Last }
        } else {
            Self { offset, bytes: INPUT_BUFFER_BYTES, kind: PieceKind::MoreFollows }
        })
    }
}
