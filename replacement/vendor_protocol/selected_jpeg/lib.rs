//! Explicit selected-file decoding in encoded order, with caller-chosen render orientation.
#![no_std]
extern crate alloc;
use alloc::vec::Vec;
use xm1_vendor_protocol::{filesystem_catalog::MediaPath, filesystem_runtime::SectorIo,
    filesystem_worker::PlaybackDispatchOwner,
    media_parser::{MediaError, MediaFormat, ThumbRange}, playback_browse::{BrowseError, DecodedPhotoRaster, DcfError, DcfObjectKey,
        MountedPhotoPlayback, PhotoReadOperation, PhotoRasterIdentity, PhotoSource, SelectedPhotoMember}};
use render_commands::{context::{GraphicsContext, OutputBatch, OutputMode, RenderOutputError}, raster::{Orientation, OrientationPolicy, RasterError, RgbRaster}};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
mod scan;

#[derive(Clone, Copy, Debug)]
pub struct Limits { pub compressed_bytes: usize, pub rgb_bytes: usize }
impl Default for Limits {
    fn default() -> Self { Self { compressed_bytes: 32 << 20, rgb_bytes: 64 << 20 } }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error { Selection(DcfError), Read(MediaError), NotJpeg, Limit, Unsupported, Malformed }

/// Packed RGB8 in encoded raster order. No display orientation, scaling or latch is implied.
#[derive(Debug)]
pub struct DecodedJpeg { identity: PhotoRasterIdentity, rgb: Vec<u8> }
impl DecodedJpeg {
    pub fn path(&self) -> &MediaPath { &self.identity.path }
    pub fn into_identity(self) -> (MediaPath, DcfObjectKey, (u16,u16)) {
        (self.identity.path, self.identity.object, self.identity.dimensions)
    }
    pub fn object(&self) -> DcfObjectKey { self.identity.object }
    pub fn dimensions(&self) -> (u16, u16) { self.identity.dimensions }
    pub fn rgb8(&self) -> &[u8] { &self.rgb }
}
impl DecodedPhotoRaster for DecodedJpeg {
    fn identity(&self) -> PhotoRasterIdentity { self.identity }
    fn rgb8(&self) -> &[u8] { &self.rgb }
}

fn buffer(len: usize) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(len).map_err(|_| Error::Limit)?;
    bytes.resize(len, 0);
    Ok(bytes)
}

/// A read-only application operation on the *current* mounted PLAY visit.
/// Only a closed, fully decoded explicit JPEG member yields a frame.
pub fn decode_selected_jpeg<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, requested: &MediaPath,
    issuer: &PlaybackDispatchOwner, limits: Limits, admit: impl FnMut(PhotoReadOperation) -> bool) -> Result<DecodedJpeg, Error> {
    let member = play.admit_member(requested).map_err(|error| match error {
        BrowseError::Dcf(error) => Error::Selection(error),
        BrowseError::Catalog(error) => Error::Selection(DcfError::Catalog(error)),
        BrowseError::Media(error) => Error::Read(error),
        BrowseError::EmbeddedUnavailable | BrowseError::PreviewUnavailable => Error::NotJpeg,
    })?;
    decode_admitted_jpeg(member, issuer, limits, admit)
}

pub fn decode_admitted_jpeg<I: SectorIo>(member: SelectedPhotoMember<'_, '_, I>,
    issuer: &PlaybackDispatchOwner, limits: Limits, admit: impl FnMut(PhotoReadOperation) -> bool) -> Result<DecodedJpeg, Error> {
    if member.format() != MediaFormat::Jpeg { return Err(Error::NotJpeg); }
    let (path, object) = (*member.path(), member.object());
    let mut encoded = compressed_buffer(member.bytes(), limits)?;
    member.read_full(issuer, &mut encoded, admit).map_err(Error::Read)?;
    decode(path, object, PhotoSource::Full, None, &encoded, limits)
}

fn compressed_buffer(len: u64, limits: Limits) -> Result<Vec<u8>, Error> {
    let len = usize::try_from(len).map_err(|_| Error::Limit)?;
    if len > limits.compressed_bytes.min(Limits::default().compressed_bytes) { return Err(Error::Limit); }
    buffer(len)
}

/// A decoded frame from a declared embedded extent, not from the original
/// file or its nested thumbnail. Keep that provenance with the raster.
#[derive(Debug)]
pub struct DecodedRafEmbedded { frame: DecodedJpeg }
impl DecodedRafEmbedded {
    pub fn frame(&self) -> &DecodedJpeg { &self.frame }
    pub fn range(&self) -> ThumbRange { self.frame.identity.embedded.expect("embedded raster identity") }
    pub fn into_identity(self) -> (MediaPath, DcfObjectKey, ThumbRange, (u16,u16)) {
        let range = self.range();
        let (path, object, dimensions) = self.frame.into_identity();
        (path, object, range, dimensions)
    }
}
impl DecodedPhotoRaster for DecodedRafEmbedded {
    fn identity(&self) -> PhotoRasterIdentity { self.frame.identity }
    fn rgb8(&self) -> &[u8] { self.frame.rgb8() }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EmbeddedError { Source(BrowseError), Jpeg(Error) }
impl From<BrowseError> for EmbeddedError {
    fn from(value: BrowseError) -> Self { Self::Source(value) }
}

pub fn decode_selected_raf_embedded<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, requested: &MediaPath,
    issuer: &PlaybackDispatchOwner, limits: Limits, admit: impl FnMut(PhotoReadOperation) -> bool) -> Result<DecodedRafEmbedded, EmbeddedError> {
    decode_admitted_raf_embedded(play.admit_member(requested)?, issuer, limits, admit)
}

pub fn decode_admitted_raf_embedded<I: SectorIo>(member: SelectedPhotoMember<'_, '_, I>,
    issuer: &PlaybackDispatchOwner, limits: Limits, admit: impl FnMut(PhotoReadOperation) -> bool) -> Result<DecodedRafEmbedded, EmbeddedError> {
    let object = member.object();
    let (path, range, encoded) = member.read_raf_embedded(issuer, &mut [0;512], admit,
        |range| compressed_buffer(range.bytes.into(), limits).map_err(EmbeddedError::Jpeg))?;
    let frame = decode(path, object, PhotoSource::Embedded, Some(range), &encoded, limits).map_err(EmbeddedError::Jpeg)?;
    Ok(DecodedRafEmbedded { frame })
}

fn decode(path: MediaPath, object: DcfObjectKey, source: PhotoSource, embedded: Option<ThumbRange>,
    encoded: &[u8], limits: Limits) -> Result<DecodedJpeg, Error> {
    let (width, height, rgb_len) = scan::complete(encoded, limits.rgb_bytes.min(Limits::default().rgb_bytes))?;
    let options = DecoderOptions::new_safe().set_use_unsafe(false).set_strict_mode(true)
        .set_max_width(width.into()).set_max_height(height.into()).jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(encoded), options);
    decoder.decode_headers().map_err(|_| Error::Malformed)?;
    if decoder.info().map(|i| (i.width, i.height)) != Some((width, height)) || decoder.output_buffer_size() != Some(rgb_len) { return Err(Error::Malformed); }
    let mut rgb = buffer(rgb_len)?;
    decoder.decode_into(&mut rgb).map_err(|_| Error::Malformed)?;
    let metadata_orientation = xm1_vendor_protocol::media_parser::parse(encoded, MediaFormat::Jpeg).ok()
        .map(|metadata| metadata.orientation).filter(|&value| value != 0);
    Ok(DecodedJpeg { identity: PhotoRasterIdentity { path, object, source, embedded, dimensions: (width,height), metadata_orientation }, rgb })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueError { Decode(Error), Embedded(EmbeddedError), Raster(RasterError), Render(RenderOutputError<RasterError>) }

/// The exact decoded member and queued output batch. A queue is not a
/// presentation receipt; the graphics context still requires its real latches.
#[derive(Debug, Eq, PartialEq)]
pub struct QueuedPhoto { identity: PhotoRasterIdentity, orientation: Orientation, batch: OutputBatch }
impl QueuedPhoto {
    pub fn path(&self) -> &MediaPath { &self.identity.path }
    pub fn object(&self) -> DcfObjectKey { self.identity.object }
    pub fn dimensions(&self) -> (u16, u16) { self.identity.dimensions }
    pub fn identity(&self) -> PhotoRasterIdentity { self.identity }
    pub fn orientation(&self) -> Orientation { self.orientation }
    pub fn rendered_dimensions(&self) -> (u32, u32) {
        self.orientation.dimensions(self.identity.dimensions.0.into(), self.identity.dimensions.1.into())
    }
    pub fn batch(&self) -> OutputBatch { self.batch }
}

/// Explicit logical software containment of a selected JPEG. Decode and close
/// the member before acquiring any drawing buffer.
pub fn queue_selected_jpeg<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, requested: &MediaPath,
    issuer: &PlaybackDispatchOwner, limits: Limits, admit: impl FnMut(PhotoReadOperation) -> bool,
    graphics: &mut GraphicsContext, mode: OutputMode, orientation: OrientationPolicy) -> Result<QueuedPhoto, QueueError> {
    graphics.require_output(mode).map_err(|error| QueueError::Render(RenderOutputError::Context(error)))?;
    let decoded = decode_selected_jpeg(play, requested, issuer, limits, admit).map_err(QueueError::Decode)?;
    queue_decoded(decoded, graphics, mode, orientation)
}

pub fn queue_selected_raf_embedded<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, requested: &MediaPath,
    issuer: &PlaybackDispatchOwner, limits: Limits, admit: impl FnMut(PhotoReadOperation) -> bool,
    graphics: &mut GraphicsContext, mode: OutputMode, orientation: OrientationPolicy) -> Result<QueuedPhoto, QueueError> {
    graphics.require_output(mode).map_err(|error| QueueError::Render(RenderOutputError::Context(error)))?;
    let decoded = decode_selected_raf_embedded(play, requested, issuer, limits, admit).map_err(QueueError::Embedded)?;
    queue_decoded(decoded, graphics, mode, orientation)
}

fn queue_decoded(decoded: impl DecodedPhotoRaster, graphics: &mut GraphicsContext, mode: OutputMode, policy: OrientationPolicy) -> Result<QueuedPhoto, QueueError> {
    let identity = decoded.identity();
    let (width, height) = identity.dimensions;
    let orientation = policy.resolve(identity.metadata_orientation).map_err(QueueError::Raster)?;
    let raster = RgbRaster::new(u32::from(width), u32::from(height), decoded.rgb8()).map_err(QueueError::Raster)?.oriented(orientation);
    let batch = graphics.render_contained_rgb(mode, raster).map_err(QueueError::Render)?;
    Ok(QueuedPhoto { identity, orientation, batch })
}
