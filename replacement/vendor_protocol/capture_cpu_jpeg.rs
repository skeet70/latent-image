//! Scalar software JPEG producer for ordinary configured captures. The caller
//! supplies already prepared exact-size RGB8 pixels; no resize, sensor, ISP or
//! stock quantization policy is inferred. Uses jpeg-encoder 0.6.1 (MIT OR
//! Apache-2.0) AND IJG, pinned in build-support/jpeg-encoder-source.nix.
//! This software is based in part on the work of the Independent JPEG Group.

use super::{CodecResult, DevelopReply, Finalization, HeaderRequest, OrdinaryDevelopPort, OutputRequest,
    PartRange, PrimaryRequest, Scatter, Stage, Submission};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};
use xm1_vendor_protocol::media_parser::{self, MediaFormat};

/// An immutable, tightly packed row-major RGB8 extent. Trailing bytes,
/// padding and zero/oversized dimensions are not part of this input contract.
#[derive(Clone, Copy)]
pub struct Rgb8<'a> { pixels: &'a [u8], width: u16, height: u16 }
impl<'a> Rgb8<'a> {
    pub fn checked(pixels: &'a [u8], width: u32, height: u32) -> Option<Self> {
        let (width, height) = (u16::try_from(width).ok()?, u16::try_from(height).ok()?);
        let bytes = usize::from(width).checked_mul(usize::from(height))?.checked_mul(3)?;
        (width != 0 && height != 0 && pixels.len() == bytes).then_some(Self { pixels, width, height })
    }
    fn dimensions(self) -> (u32, u32) { (u32::from(self.width), u32::from(self.height)) }
}

/// End of the actual first SOS marker segment in an ordinary single-scan
/// baseline JPEG. Skip length-bearing marker payloads, not raw byte search;
/// a false FF DA inside APP or COM is not the scan boundary. This is extent
/// layout, not entropy validation or a general JPEG parser.
pub fn scan_start(jpeg: &[u8]) -> Option<usize> {
    if !jpeg.starts_with(&[0xff, 0xd8]) || !jpeg.ends_with(&[0xff, 0xd9]) { return None; }
    let mut cursor = 2;
    loop {
        if *jpeg.get(cursor)? != 0xff { return None; }
        while *jpeg.get(cursor)? == 0xff { cursor += 1; }
        let marker = *jpeg.get(cursor)?;
        if matches!(marker, 0 | 1 | 0xd0..=0xd9) { return None; }
        cursor += 1;
        let size = usize::from(u16::from_be_bytes(jpeg.get(cursor..cursor.checked_add(2)?)?.try_into().ok()?));
        if size < 2 { return None; }
        cursor = cursor.checked_add(size)?;
        if cursor >= jpeg.len() - 2 { return None; }
        if marker == 0xda { return Some(cursor); }
    }
}

/// The produced header is an exact copy of the original encoded prefix; the
/// remaining primary ranges are the scan and original EOI. No concatenation
/// of independently generated raw stage fragments is inferred.
pub fn scatter(primary: &[u8], header: &[u8]) -> Option<Scatter> {
    let scan = scan_start(primary)?;
    if header != &primary[..scan] { return None; }
    let eoi = primary.len() - 2;
    Some(Scatter { header: PartRange { stage: Stage::Header, offset: 0, bytes: u32::try_from(scan).ok()? },
        scan: PartRange { stage: Stage::Primary, offset: u32::try_from(scan).ok()?, bytes: u32::try_from(eoi - scan).ok()? },
        final_part: PartRange { stage: Stage::Primary, offset: u32::try_from(eoi).ok()?, bytes: 2 } })
}

/// The pinned scalar library writes baseline JFIF directly into the admitted
/// slice (std::io::Write for &mut [u8]); no encoded-vector allocation or copy.
/// Software profile: F=90, N=75, identical explicitly selected 4:2:0 sampling.
fn encode(source: Rgb8<'_>, storage: &mut [u8], quality: u8) -> Option<u32> {
    let capacity = storage.len().min(u32::MAX as usize);
    let mut remaining = &mut storage[..capacity];
    let mut encoder = Encoder::new(&mut remaining, quality);
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    encoder.encode(source.pixels, source.width, source.height, ColorType::Rgb).ok()?;
    let written = capacity - remaining.len();
    let jpeg = &storage[..written];
    scan_start(jpeg)?;
    let metadata = media_parser::parse(jpeg, MediaFormat::Jpeg).ok()?;
    ((metadata.image_width, metadata.image_height) == source.dimensions()).then_some(u32::try_from(written).ok()?)
}

/// Synchronous CPU codec with separately consumed, genuine operation-specific
/// stage receipts. Acceptance owns the original writable request until receive;
/// rejection of a received reply retains it in the producer, not the capture.
/// Logical cancellation before a pending delivery does not prove handback.
pub struct CpuJpegProducer<'owner, 'data, 'source, K> {
    identity: K,
    source: Rgb8<'source>,
    reply: Option<DevelopReply<'owner, 'data>>,
    rejected: bool,
}
impl<'owner, 'data, 'source, K> CpuJpegProducer<'owner, 'data, 'source, K> {
    pub fn new(identity: K, source: Rgb8<'source>) -> Self {
        Self { identity, source, reply: None, rejected: false }
    }
}
impl<'owner, 'data, K: PartialEq> OrdinaryDevelopPort<'owner, 'data, K> for CpuJpegProducer<'owner, 'data, '_, K> {
    fn submit_primary(&mut self, identity: &K, mut request: PrimaryRequest<'owner, 'data>) -> Submission<PrimaryRequest<'owner, 'data>> {
        if identity != &self.identity || self.reply.is_some() { return Submission::Refused(request); }
        let OutputRequest::Configured(output) = request.output() else { return Submission::Refused(request); };
        if output.dimensions() != self.source.dimensions() { return Submission::Refused(request); }
        let quality = match output.input().output.quality.0 {
            0 => 75, 1 => 90, _ => return Submission::Refused(request),
        };
        let result = encode(self.source, request.storage(), quality).map_or(CodecResult::Failed, CodecResult::Produced);
        self.reply = Some(request.complete(result));
        Submission::Accepted
    }
    fn submit_header(&mut self, identity: &K, mut request: HeaderRequest<'owner, 'data>) -> Submission<HeaderRequest<'owner, 'data>> {
        if identity != &self.identity || self.reply.is_some() { return Submission::Refused(request); }
        let (primary, storage) = request.buffers();
        let result = match scan_start(primary) {
            Some(scan) if scan <= storage.len() => {
                storage[..scan].copy_from_slice(&primary[..scan]);
                CodecResult::Produced(scan as u32)
            }
            _ => CodecResult::Failed,
        };
        self.reply = Some(request.complete(result));
        Submission::Accepted
    }
    fn receive(&mut self) -> Option<DevelopReply<'owner, 'data>> {
        if self.rejected { None } else { self.reply.take() }
    }
    fn reject(&mut self, reply: DevelopReply<'owner, 'data>) {
        // The consumer can reject only the reply it just took from `receive`.
        assert!(self.reply.is_none());
        self.reply = Some(reply);
        self.rejected = true;
    }
    fn finalize(&mut self, identity: &K, primary: &[u8], header: &[u8]) -> Finalization {
        if identity != &self.identity || self.reply.is_some() { return Finalization::Failed; }
        scatter(primary, header).map_or(Finalization::Failed, Finalization::Complete)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_extent_skips_marker_payload_and_requires_entropy_and_eoi() {
        // Structural marker fixture, not a decodable image: fake SOS inside
        // APP1 plus real length-bearing SOS, one entropy byte and EOI.
        let jpeg = [0xff,0xd8, 0xff,0xe1,0,6,0x71,0xff,0xda,0x72,
            0xff,0xda,0,4,0x73,0x74, 0x75, 0xff,0xd9];
        assert_eq!(scan_start(&jpeg), Some(16));
        let split = scatter(&jpeg, &jpeg[..16]).unwrap();
        assert_eq!((split.header.offset, split.header.bytes, split.scan.offset, split.scan.bytes,
            split.final_part.offset, split.final_part.bytes), (0,16,16,1,17,2));
        assert!(scatter(&jpeg, &jpeg[..15]).is_none());
        assert!(scan_start(&jpeg[..18]).is_none());
        let mut malformed = jpeg;
        malformed[5] = 0xff; // APP payload length outside image
        assert!(scan_start(&malformed).is_none());
        let no_entropy = [0xff,0xd8,0xff,0xda,0,2,0xff,0xd9];
        assert!(scan_start(&no_entropy).is_none());
    }

    #[test]
    fn rgb_requires_exact_tightly_packed_extent() {
        let rgb = [7; 18];
        assert!(Rgb8::checked(&rgb, 3, 2).is_some());
        assert!(Rgb8::checked(&rgb[..17], 3, 2).is_none());
        assert!(Rgb8::checked(&rgb, 2, 2).is_none());
        assert!(Rgb8::checked(&[], 0, 1).is_none());
        assert!(Rgb8::checked(&rgb, 65536, 1).is_none());
    }
}
