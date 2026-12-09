use core::num::NonZeroU16;
use super::{MovieCodec, MoviePacket, MoviePackets};
use super::super::MediaError;
use crate::filesystem_runtime::SectorIo;

/// A decoded signed little-endian PCM packet, borrowing the original caller
/// storage. Media timestamps and frame boundaries stay attached to its samples.
#[derive(Debug)]
pub struct PcmPacket<'a> {
    packet: MoviePacket,
    channels: NonZeroU16,
    bytes: &'a [u8],
}
impl PcmPacket<'_> {
    pub const fn packet(&self) -> MoviePacket { self.packet }
    pub const fn channels(&self) -> NonZeroU16 { self.channels }
    pub const fn sample_rate(&self) -> u32 { self.packet.track.timescale }
    pub fn samples(&self) -> impl ExactSizeIterator<Item = i16> + DoubleEndedIterator + '_ {
        samples(self.bytes)
    }
    pub fn frames(&self) -> impl ExactSizeIterator<Item = PcmFrame<'_>> + DoubleEndedIterator + '_ {
        self.bytes.chunks_exact(usize::from(self.channels.get()) * 2).map(|bytes| PcmFrame { bytes })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PcmFrame<'a> { bytes: &'a [u8] }
impl PcmFrame<'_> {
    pub fn samples(&self) -> impl ExactSizeIterator<Item = i16> + DoubleEndedIterator + '_ {
        samples(self.bytes)
    }
}
fn samples(bytes: &[u8]) -> impl ExactSizeIterator<Item = i16> + DoubleEndedIterator + '_ {
    bytes.chunks_exact(2).map(|sample| i16::from_le_bytes([sample[0], sample[1]]))
}

impl<I: SectorIo> MoviePackets<'_, I> {
    /// The admitted sowt table binds each PCM sample frame to one media tick.
    /// An insufficient buffer does not advance the track cursor.
    pub fn next_pcm<'b>(&mut self, storage: &'b mut [u8]) -> Result<Option<PcmPacket<'b>>, MediaError> {
        let channels = NonZeroU16::new(self.pcm_channels()).expect("admitted channel count");
        let Some(packet) = self.next(MovieCodec::PcmS16Le, storage)? else { return Ok(None); };
        let bytes = &storage[..packet.size as usize];
        Ok(Some(PcmPacket { packet, channels, bytes }))
    }
}
