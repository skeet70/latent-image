//! Explicit selected-file playback in encoded raster order, not display orientation.
use xm1_vendor_protocol::{filesystem_catalog::MediaPath, filesystem_runtime::SectorIo,
    filesystem_worker::{completion::ClientStatus, FileCompletion, PlaybackDispatchOwner},
    media_parser::{MediaError, PlaybackReadError, ThumbRange}, playback_browse::{BrowseError, DcfError, DcfObjectKey, MountedPhotoPlayback, PhotoReadOperation}};
use render_commands::{context::{GraphicsContext, OutputBatch, OutputMode, RenderOutputError}, raster::{RasterError, RgbRaster}};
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
pub struct DecodedJpeg { path: MediaPath, object: DcfObjectKey, width: u16, height: u16, rgb: Vec<u8> }
impl DecodedJpeg {
    pub fn path(&self) -> &MediaPath { &self.path }
    pub fn into_identity(self) -> (MediaPath, DcfObjectKey, (u16,u16)) { (self.path, self.object, (self.width, self.height)) }
    pub fn object(&self) -> DcfObjectKey { self.object }
    pub fn dimensions(&self) -> (u16, u16) { (self.width, self.height) }
    pub fn rgb8(&self) -> &[u8] { &self.rgb }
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
    let mut selected = None;
    let mut file = play.selected_file(requested, |receipt| selected = Some(receipt)).map_err(Error::Selection)?;
    let Some(FileCompletion::Selected(reply)) = selected else { return Err(Error::Read(PlaybackReadError::UnexpectedReceipt.into())); };
    if !matches!(reply.status, Ok(reply) if reply.status == ClientStatus::OK) {
        return Err(Error::Read(PlaybackReadError::Status { status: reply.status, read_count: None }.into()));
    }
    let entry = reply.value.ok_or(Error::Selection(DcfError::NotPhotoMember))?;
    if !matches!(entry.name.units(), [.., 46, 74 | 106, 80 | 112, 71 | 103]) { return Err(Error::NotJpeg); }
    let path = *file.selected_path().ok_or(Error::Read(PlaybackReadError::UnexpectedReceipt.into()))?;
    let object = DcfObjectKey::from_photo_path(&path).map_err(Error::Selection)?;
    let mut encoded = compressed_buffer(entry.size.0, limits)?;
    file.read_from_start(issuer, &mut encoded, admit).map_err(Error::Read)?;
    decode(path, object, &encoded, limits)
}

fn compressed_buffer(len: u64, limits: Limits) -> Result<Vec<u8>, Error> {
    let len = usize::try_from(len).map_err(|_| Error::Limit)?;
    if len > limits.compressed_bytes.min(Limits::default().compressed_bytes) { return Err(Error::Limit); }
    buffer(len)
}

/// A decoded frame from a declared embedded extent, not from the original
/// file or its nested thumbnail. Keep that provenance with the raster.
#[derive(Debug)]
pub struct DecodedRafEmbedded { frame: DecodedJpeg, range: ThumbRange }
impl DecodedRafEmbedded {
    pub fn frame(&self) -> &DecodedJpeg { &self.frame }
    pub fn range(&self) -> ThumbRange { self.range }
    pub fn into_identity(self) -> (MediaPath, DcfObjectKey, ThumbRange, (u16,u16)) {
        let (path, object, dimensions) = self.frame.into_identity();
        (path, object, self.range, dimensions)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EmbeddedError { Source(BrowseError), Jpeg(Error) }
impl From<BrowseError> for EmbeddedError {
    fn from(value: BrowseError) -> Self { Self::Source(value) }
}

pub fn decode_selected_raf_embedded<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, requested: &MediaPath,
    issuer: &PlaybackDispatchOwner, limits: Limits, admit: impl FnMut(PhotoReadOperation) -> bool) -> Result<DecodedRafEmbedded, EmbeddedError> {
    let (path, range, encoded) = play.read_raf_embedded(requested, issuer, &mut [0;512], admit,
        |range| compressed_buffer(range.bytes.into(), limits).map_err(EmbeddedError::Jpeg))?;
    let object = DcfObjectKey::from_photo_path(&path).map_err(BrowseError::from)?;
    let frame = decode(path, object, &encoded, limits).map_err(EmbeddedError::Jpeg)?;
    Ok(DecodedRafEmbedded { frame, range })
}

fn decode(path: MediaPath, object: DcfObjectKey, encoded: &[u8], limits: Limits) -> Result<DecodedJpeg, Error> {
    let (width, height, rgb_len) = scan::complete(encoded, limits.rgb_bytes.min(Limits::default().rgb_bytes))?;
    let options = DecoderOptions::new_safe().set_use_unsafe(false).set_strict_mode(true)
        .set_max_width(width.into()).set_max_height(height.into()).jpeg_set_out_colorspace(ColorSpace::RGB);
    let mut decoder = zune_jpeg::JpegDecoder::new_with_options(ZCursor::new(encoded), options);
    decoder.decode_headers().map_err(|_| Error::Malformed)?;
    if decoder.info().map(|i| (i.width, i.height)) != Some((width, height)) || decoder.output_buffer_size() != Some(rgb_len) { return Err(Error::Malformed); }
    let mut rgb = buffer(rgb_len)?;
    decoder.decode_into(&mut rgb).map_err(|_| Error::Malformed)?;
    Ok(DecodedJpeg { path, object, width, height, rgb })
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueueError { Decode(Error), Raster(RasterError), Render(RenderOutputError<RasterError>) }

/// The exact decoded member and queued output batch. A queue is not a
/// presentation receipt; the graphics context still requires its real latches.
#[derive(Debug, Eq, PartialEq)]
pub struct QueuedPhoto { path: MediaPath, object: DcfObjectKey, dimensions: (u16, u16), batch: OutputBatch }
impl QueuedPhoto {
    pub fn path(&self) -> &MediaPath { &self.path }
    pub fn object(&self) -> DcfObjectKey { self.object }
    pub fn dimensions(&self) -> (u16, u16) { self.dimensions }
    pub fn batch(&self) -> OutputBatch { self.batch }
}

/// Explicit logical software containment of a selected JPEG. Decode and close
/// the member before acquiring any drawing buffer.
pub fn queue_selected_jpeg<I: SectorIo>(play: &mut MountedPhotoPlayback<'_, '_, I>, requested: &MediaPath,
    issuer: &PlaybackDispatchOwner, limits: Limits, admit: impl FnMut(PhotoReadOperation) -> bool,
    graphics: &mut GraphicsContext, mode: OutputMode) -> Result<QueuedPhoto, QueueError> {
    graphics.require_output(mode).map_err(|error| QueueError::Render(RenderOutputError::Context(error)))?;
    let decoded = decode_selected_jpeg(play, requested, issuer, limits, admit).map_err(QueueError::Decode)?;
    let (width, height) = decoded.dimensions();
    let raster = RgbRaster::new(u32::from(width), u32::from(height), decoded.rgb8()).map_err(QueueError::Raster)?;
    let batch = graphics.render_contained_rgb(mode, raster).map_err(QueueError::Render)?;
    let (path, object, dimensions) = decoded.into_identity();
    Ok(QueuedPhoto { path, object, dimensions, batch })
}
