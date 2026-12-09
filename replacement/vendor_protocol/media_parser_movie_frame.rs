use super::MoviePacket;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MovieColourPolicy {
    /// 8-bit limited-range BT.601, nearest 2x2 chroma samples, opaque RGB8.
    Bt601Limited420Nearest,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct MovieFrameIdentity {
    pub ordinal: u32,
    pub packet: MoviePacket,
    pub dimensions: (u16, u16),
    pub colour: MovieColourPolicy,
}

/// The trusted selected software decoder's exact emitted frame and raster.
pub trait DecodedMovieRaster {
    fn identity(&self) -> MovieFrameIdentity;
    fn rgb8(&self) -> &[u8];
}
