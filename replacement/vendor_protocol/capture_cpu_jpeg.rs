//! Scalar software JPEG producer for ordinary configured captures. The caller
//! supplies already prepared exact-size RGB8 pixels; no resize, sensor, ISP or
//! stock quantization policy is inferred. Uses jpeg-encoder 0.6.1 (MIT OR
//! Apache-2.0) AND IJG, pinned in build-support/jpeg-encoder-source.nix.
//! This software is based in part on the work of the Independent JPEG Group.

use super::{CodecResult, DevelopReply, Finalization, HeaderRequest, OrdinaryDevelopPort, OutputRequest,
    PartRange, PrimaryRequest, Scatter, Stage, Submission};
use jpeg_encoder::{ColorType, Encoder, EncodingError, JfifWrite, SamplingFactor};
use xm1_vendor_protocol::media_parser::{self, MediaFormat};

/// Explicit capture metadata, independent of the pixel source and settings.
/// NoMetadata emits no EXIF; there is no implicit clock or exposure default.
#[derive(Clone, Copy)]
pub enum CaptureMetadata {
    NoMetadata,
    Recorded(RecordedMetadata),
}

#[derive(Clone, Copy)]
pub struct RecordedMetadata {
    date: [u8; 19],
    orientation: u16,
    exposure: media_parser::ExifExposure,
}

impl RecordedMetadata {
    /// DateTimeOriginal in EXIF civil-time format (no timezone inference).
    /// Only positive exposure fractions and positive SHORT ISO are admitted.
    pub fn checked(date: &str, orientation: u16, exposure: media_parser::ExifExposure) -> Option<Self> {
        let date: [u8; 19] = date.as_bytes().try_into().ok()?;
        if !(1..=8).contains(&orientation) || !date.iter().enumerate().all(|(i, b)| match i {
            4 | 7 | 13 | 16 => *b == b':',
            10 => *b == b' ',
            _ => b.is_ascii_digit(),
        }) { return None; }
        let pair = |i: usize| u16::from(date[i] - b'0') * 10 + u16::from(date[i+1] - b'0');
        let year = pair(0) * 100 + pair(2);
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let days = match pair(5) {
            1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
            4 | 6 | 9 | 11 => 30,
            2 => if leap { 29 } else { 28 },
            _ => return None,
        };
        if year == 0 || !(1..=days).contains(&pair(8)) || pair(11) > 23 ||
            pair(14) > 59 || pair(17) > 59 || exposure.iso == Some(0) ||
            [exposure.exposure_time, exposure.f_number].into_iter().flatten()
                .any(|v| v.numerator == 0 || v.denominator == 0) { return None; }
        Some(Self { date, orientation, exposure })
    }

    // Maximum extent: TIFF header + 2-entry IFD0 + 4-entry ExifIFD +
    // 20-byte date + two unsigned rationals, plus six-byte EXIF signature.
    fn app1(self, bytes: &mut [u8; 134]) -> &[u8] {
        fn entry(dst: &mut [u8], tag: u16, kind: u16, count: u32, value: u32) {
            dst[..2].copy_from_slice(&tag.to_le_bytes());
            dst[2..4].copy_from_slice(&kind.to_le_bytes());
            dst[4..8].copy_from_slice(&count.to_le_bytes());
            dst[8..12].copy_from_slice(&value.to_le_bytes());
        }
        bytes[..6].copy_from_slice(b"Exif\0\0");
        let tiff = &mut bytes[6..];
        tiff[..8].copy_from_slice(b"II\x2a\0\x08\0\0\0");
        tiff[8] = 2;
        entry(&mut tiff[10..22], 0x0112, 3, 1, u32::from(self.orientation));
        entry(&mut tiff[22..34], 0x8769, 4, 1, 38);
        let count = 1 + usize::from(self.exposure.exposure_time.is_some()) +
            usize::from(self.exposure.f_number.is_some()) + usize::from(self.exposure.iso.is_some());
        tiff[38] = count as u8;
        let mut cursor = 40;
        let mut data = cursor + count * 12 + 4;
        for (tag, rational) in [(0x829a, self.exposure.exposure_time), (0x829d, self.exposure.f_number)] {
            if let Some(value) = rational {
                entry(&mut tiff[cursor..cursor+12], tag, 5, 1, data as u32);
                tiff[data..data+4].copy_from_slice(&value.numerator.to_le_bytes());
                tiff[data+4..data+8].copy_from_slice(&value.denominator.to_le_bytes());
                cursor += 12;
                data += 8;
            }
        }
        if let Some(iso) = self.exposure.iso {
            entry(&mut tiff[cursor..cursor+12], 0x8827, 3, 1, u32::from(iso));
            cursor += 12;
        }
        entry(&mut tiff[cursor..cursor+12], 0x9003, 2, 20, data as u32);
        tiff[data..data+19].copy_from_slice(&self.date);
        &bytes[..6+data+20]
    }
}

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

struct BoundedJfif<'a> { remaining: &'a mut [u8] }
impl JfifWrite for BoundedJfif<'_> {
    fn write_all(&mut self, bytes: &[u8]) -> Result<(), EncodingError> {
        if bytes.len() > self.remaining.len() { return Err(EncodingError::Write(Default::default())); }
        let (write, rest) = core::mem::take(&mut self.remaining).split_at_mut(bytes.len());
        write.copy_from_slice(bytes);
        self.remaining = rest;
        Ok(())
    }
}

/// Write directly into the admitted slot with no encoded-vector allocation.
/// Software profile: F=90, N=75, identical explicitly selected 4:2:0 sampling.
fn encode(source: Rgb8<'_>, storage: &mut [u8], quality: u8, metadata: CaptureMetadata) -> Option<u32> {
    let capacity = storage.len().min(u32::MAX as usize);
    let mut writer = BoundedJfif { remaining: &mut storage[..capacity] };
    let mut encoder = Encoder::new(&mut writer, quality);
    encoder.set_sampling_factor(SamplingFactor::F_2_2);
    if let CaptureMetadata::Recorded(record) = metadata {
        encoder.add_app_segment(1, record.app1(&mut [0; 134])).ok()?;
    }
    encoder.encode(source.pixels, source.width, source.height, ColorType::Rgb).ok()?;
    let written = capacity - writer.remaining.len();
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
    metadata: CaptureMetadata,
    reply: Option<DevelopReply<'owner, 'data>>,
    rejected: bool,
}
impl<'owner, 'data, 'source, K> CpuJpegProducer<'owner, 'data, 'source, K> {
    pub fn new(identity: K, source: Rgb8<'source>, metadata: CaptureMetadata) -> Self {
        Self { identity, source, metadata, reply: None, rejected: false }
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
        let result = encode(self.source, request.storage(), quality, self.metadata).map_or(CodecResult::Failed, CodecResult::Produced);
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

    #[test]
    fn bounded_jfif_write_refusal_does_not_consume_or_mutate_the_remaining_extent() {
        let mut bytes = [0xa5; 8];
        let mut writer = BoundedJfif { remaining: &mut bytes[1..7] };
        writer.write_all(&[1,2,3]).unwrap();
        assert!(matches!(writer.write_all(&[4,5,6,7]), Err(EncodingError::Write(_))));
        assert_eq!(writer.remaining, [0xa5;3]);
        writer.write_all(&[4,5,6]).unwrap();
        assert!(writer.remaining.is_empty());
        assert_eq!(bytes, [0xa5,1,2,3,4,5,6,0xa5]);
    }
}

#[cfg(test)]
mod metadata_tests {
    use super::*;
    use media_parser::{ExifExposure, ExifRational};

    #[test]
    fn capture_metadata_admission_and_actual_encoded_readback() {
        let empty = ExifExposure::default();
        let date = "2024:02:29 23:59:59";
        for invalid in ["2023:02:29 23:59:59", "2024:02:30 23:59:59",
            "2024:02:29 24:00:00", "2024-02-29 23:59:59", "0000:01:01 00:00:00"] {
            assert!(RecordedMetadata::checked(invalid, 1, empty).is_none());
        }
        assert!(RecordedMetadata::checked(date, 0, empty).is_none());
        assert!(RecordedMetadata::checked(date, 9, empty).is_none());
        assert!(RecordedMetadata::checked(date, 1, ExifExposure { iso: Some(0), ..empty }).is_none());
        for invalid in [ExifRational { numerator: 0, denominator: 1 }, ExifRational { numerator: 1, denominator: 0 }] {
            assert!(RecordedMetadata::checked(date, 1, ExifExposure { exposure_time: Some(invalid), ..empty }).is_none());
            assert!(RecordedMetadata::checked(date, 1, ExifExposure { f_number: Some(invalid), ..empty }).is_none());
        }
        let pixels = [42; 18];
        let rgb = Rgb8::checked(&pixels, 3, 2).unwrap();
        let mut storage = [0xa5; 4096];
        let n = encode(rgb, &mut storage, 75, CaptureMetadata::NoMetadata).unwrap() as usize;
        let plain = media_parser::parse(&storage[..n], MediaFormat::Jpeg).unwrap();
        assert_eq!(plain.orientation, 0);
        assert_eq!(plain.exif_dates, Default::default());
        assert_eq!(plain.exif_exposure, empty);
        assert!(!storage[..n].windows(6).any(|w| w == b"Exif\0\0"));
        let exposure = ExifExposure { exposure_time: Some(ExifRational { numerator: 2, denominator: 250 }), ..empty };
        let record = CaptureMetadata::Recorded(RecordedMetadata::checked(date, 6, exposure).unwrap());
        let n = encode(rgb, &mut storage, 75, record).unwrap() as usize;
        let parsed = media_parser::parse(&storage[..n], MediaFormat::Jpeg).unwrap();
        assert_eq!(parsed.orientation, 6);
        assert_eq!(parsed.exif_dates.original.unwrap().as_str(), date);
        assert_eq!(parsed.exif_exposure, exposure);
        assert!(encode(rgb, &mut storage[..n-1], 75, record).is_none());
    }
}
