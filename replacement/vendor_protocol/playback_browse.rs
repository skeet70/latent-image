//! Portable single-directory JPG/RAF file browsing. The caller supplies a catalog directory
//! and may choose an initial full filename; otherwise the final photo in catalog traversal
//! order is selected. Same-stem JPG and RAF entries remain distinct.
//! The queue-4 consumer and source workspace classify and prepare requests for the retained
//! dispatcher; they do not identify a catalog directory or photo, or publish completion of
//! a protection write. Those joins, key events and stock DCF ordering are not established here.

use crate::filesystem_catalog::{Catalog, CatalogError, Entry, EntryFilter, EntryName, MediaPath, Pattern, Scan};
use crate::filesystem_file_cpu::{CloseCompletion, FileCpu, FileError, FileHandle, OpenMode, SeekFrom};
use crate::filesystem_runtime::SectorIo;
use crate::filesystem_worker::{completion::ClientStatus, SectorFileWorker, WorkerReply};
use crate::media_parser::{self, MediaError, MediaFormat, MediaMetadata, ThumbRange};
pub use crate::playback_navigation::Direction;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoSource {
    Full,
    /// The complete declared embedded JPEG byte range, when available (RAF).
    Embedded,
    Preview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoError {
    Catalog(CatalogError),
    Media(MediaError),
    EmbeddedUnavailable,
    PreviewUnavailable,
}

impl From<CatalogError> for PhotoError {
    fn from(error: CatalogError) -> Self { Self::Catalog(error) }
}

impl From<MediaError> for PhotoError {
    fn from(error: MediaError) -> Self { Self::Media(error) }
}

impl From<FileError> for PhotoError {
    fn from(error: FileError) -> Self { Self::Media(MediaError::File(error)) }
}

// The extension chooses the metadata parser, not a proof of format or content.
fn photo_format(name: &EntryName) -> Option<MediaFormat> {
    match name.units() {
        [.., 46, 74 | 106, 80 | 112, 71 | 103] => Some(MediaFormat::Jpeg),
        [.., 46, 82 | 114, 65 | 97, 70 | 102] => Some(MediaFormat::Raf),
        _ => None,
    }
}

fn next_photo<I: SectorIo>(scan: &mut Scan<'_, '_, I>) -> Result<Option<Entry>, CatalogError> {
    while let Some(entry) = scan.next()? {
        if photo_format(&entry.name).is_some() { return Ok(Some(entry)); }
    }
    Ok(None)
}

/// The cursor owns only the selected name, never file metadata or a second catalog.
pub struct PlaybackBrowse {
    directory: MediaPath,
    selected: Option<EntryName>,
}

impl PlaybackBrowse {
    pub fn open<I: SectorIo>(catalog: &mut Catalog<'_, I>, directory: MediaPath,
        initial: Option<&EntryName>) -> Result<Self, CatalogError> {
        let mut browse = Self { directory, selected: None };
        if let Some(name) = initial {
            browse.select(catalog, name)?;
        } else {
            let mut scan = catalog.scan(&directory, Pattern::all(), EntryFilter::Files)?;
            while let Some(entry) = next_photo(&mut scan)? {
                browse.selected = Some(entry.name);
            }
        }
        Ok(browse)
    }

    fn image<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>, name: &EntryName) -> Result<Entry, CatalogError> {
        let entry = catalog.resolve(&self.directory.join(name)?)?;
        if entry.attributes.directory() || photo_format(&entry.name).is_none() {
            return Err(CatalogError::NotFound);
        }
        Ok(entry)
    }

    pub fn current<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>) -> Result<Option<Entry>, CatalogError> {
        self.selected.as_ref().map(|name| self.image(catalog, name)).transpose()
    }

    /// Select by file identity, for example when returning from a frame chooser.
    pub fn select<I: SectorIo>(&mut self, catalog: &mut Catalog<'_, I>, name: &EntryName) -> Result<Entry, CatalogError> {
        let entry = self.image(catalog, name)?;
        self.selected = Some(entry.name);
        Ok(entry)
    }

    /// Move to the adjacent photo. At either catalog boundary return None and retain the cursor.
    /// A missing current file is an error, not a boundary.
    pub fn step<I: SectorIo>(&mut self, catalog: &mut Catalog<'_, I>, direction: Direction) -> Result<Option<Entry>, CatalogError> {
        let Some(selected) = self.selected else { return Ok(None); };
        let mut scan = catalog.scan(&self.directory, Pattern::all(), EntryFilter::Files)?;
        let mut previous = None;
        let adjacent = loop {
            let Some(entry) = next_photo(&mut scan)? else { return Err(CatalogError::NotFound); };
            if entry.name == selected {
                break match direction {
                    Direction::Previous => previous,
                    Direction::Next => next_photo(&mut scan)?,
                };
            }
            if direction == Direction::Previous { previous = Some(entry); }
        };
        if let Some(entry) = &adjacent { self.selected = Some(entry.name); }
        Ok(adjacent)
    }

    /// Confirm protection without changing the browse cursor.
    pub fn protect_current<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>, protected: bool) -> Result<Entry, CatalogError> {
        catalog.set_file_protection(&self.selected_path()?, protected)
    }

    fn selected_path(&self) -> Result<MediaPath, CatalogError> {
        self.directory.join(self.selected.as_ref().ok_or(CatalogError::NotFound)?)
    }

    /// Enter the ordinary FRAME erase operation, borrowing the same worker
    /// and file table until leaving the mode.
    pub fn enter_frame_erase<'b, 'w, 'a, I: SectorIo>(&'b mut self, worker: &'w mut SectorFileWorker<'a, I>)
        -> FrameErase<'b, 'w, 'a, I> {
        FrameErase { browse: self, worker }
    }

    /// Borrow the selected frame, shared file table and catalog's sector provider until close.
    pub fn open_current<'a, I: SectorIo>(&'a self, catalog: &'a mut Catalog<'_, I>,
        files: &'a mut FileCpu) -> Result<PhotoReader<'a, I>, CatalogError> {
        let entry = self.current(catalog)?.ok_or(CatalogError::NotFound)?;
        PhotoReader::open(files, catalog.io(), entry).map_err(CatalogError::File)
    }

    /// Inspect the current file with the shared media parser and borrow its identity and volume.
    /// The metadata is header information, not validation of decoded image pixels.
    pub fn inspect_current<'a, I: SectorIo>(&'a self, catalog: &'a mut Catalog<'_, I>,
        files: &'a mut FileCpu, scratch: &mut [u8]) -> Result<SelectedPhoto<'a, I>, PhotoError> {
        let entry = self.current(catalog)?.ok_or(CatalogError::NotFound)?;
        let format = photo_format(&entry.name).ok_or(CatalogError::NotFound)?;
        let information = media_parser::metadata(files, catalog, entry, format, scratch)?;
        Ok(SelectedPhoto { entry, information, files, io: catalog.io() })
    }
}

/// Portable single-file FRAME erase, not the retained image-remove service.
/// Its catalog entry flags, audit/rebuild and request callback machinery are
/// not modeled here.
pub struct FrameErase<'b, 'w, 'a, I: SectorIo> {
    browse: &'b mut PlaybackBrowse,
    worker: &'w mut SectorFileWorker<'a, I>,
}

impl<I: SectorIo> FrameErase<'_, '_, '_, I> {
    pub fn current(&mut self) -> Result<Option<Entry>, CatalogError> {
        self.browse.current(self.worker.catalog())
    }

    pub fn select(&mut self, name: &EntryName) -> Result<Entry, CatalogError> {
        self.browse.select(self.worker.catalog(), name)
    }

    pub fn step(&mut self, direction: Direction) -> Result<Option<Entry>, CatalogError> {
        self.browse.step(self.worker.catalog(), direction)
    }

    /// MENU/OK submits one removal. Worker return value and translated
    /// service result remain distinct. No automatic survivor is selected.
    pub fn confirm(&mut self) -> Result<WorkerReply<u32>, CatalogError> {
        let path = self.browse.selected_path()?;
        let reply = self.worker.delete_path(&path);
        if matches!(reply.status, Ok(translation) if translation.status == ClientStatus::OK) {
            self.browse.selected = None;
        }
        Ok(reply)
    }

    /// Leaving before MENU/OK does not submit a removal.
    pub fn leave(self) {}
}

/// Metadata and source selection remain attached to the same catalog entry and volume.
pub struct SelectedPhoto<'a, I: SectorIo> {
    entry: Entry,
    information: MediaMetadata,
    files: &'a mut FileCpu,
    io: &'a mut I,
}

fn range_end(range: ThumbRange) -> Result<u32, MediaError> {
    if range.bytes == 0 { return Err(MediaError::Malformed); }
    range.offset.checked_add(range.bytes).ok_or(MediaError::SizeOverflow)
}

impl<I: SectorIo> SelectedPhoto<'_, I> {
    pub fn entry(&self) -> &Entry { &self.entry }
    pub fn information(&self) -> &MediaMetadata { &self.information }

    /// The original file is always the full source. Embedded and preview
    /// sources are available only when their complete declared byte ranges
    /// fit in initialized file bytes. This does not validate decoded pixels.
    pub fn open_source(&mut self, source: PhotoSource) -> Result<PhotoReader<'_, I>, PhotoError> {
        let range = match source {
            PhotoSource::Full => None,
            PhotoSource::Embedded => Some(self.information.embedded_image.ok_or(PhotoError::EmbeddedUnavailable)?),
            PhotoSource::Preview => Some(self.information.thumbnail.ok_or(PhotoError::PreviewUnavailable)?),
        };
        if let Some(range) = range {
            let end = range_end(range)?;
            if u64::from(end) > self.entry.size.0.min(self.entry.valid_size.0) {
                return Err(MediaError::Truncated.into());
            }
            // The RAF parser deliberately accepts partial input and publishes
            // declared ranges. A nested thumbnail must also fit inside the
            // embedded JPEG declaration, even if that declaration is partial.
            if source == PhotoSource::Preview {
                if let Some(embedded) = self.information.embedded_image {
                    if range.offset < embedded.offset || end > range_end(embedded)? {
                        return Err(MediaError::Truncated.into());
                    }
                }
            }
        }
        let mut reader = PhotoReader::open(self.files, self.io, self.entry)?;
        if let Some(range) = range {
            reader.files.seek(reader.io, reader.handle.unwrap(), SeekFrom::Start(u64::from(range.offset)))?;
            reader.remaining = Some(range.bytes);
        }
        Ok(reader)
    }
}

/// A read-only handle; a ranged source's EOF is the end of its validated byte range.
pub struct PhotoReader<'a, I: SectorIo> {
    files: &'a mut FileCpu,
    io: &'a mut I,
    handle: Option<FileHandle>,
    remaining: Option<u32>,
}

impl<I: SectorIo> PhotoReader<'_, I> {
    fn open<'a>(files: &'a mut FileCpu, io: &'a mut I, entry: Entry) -> Result<PhotoReader<'a, I>, FileError> {
        let handle = files.open(io, entry, OpenMode::Read)?;
        Ok(PhotoReader { files, io, handle: Some(handle), remaining: None })
    }

    pub fn metadata(&self) -> Result<&Entry, FileError> {
        self.files.metadata(self.handle.unwrap())
    }

    /// Only bytes returned by a successful read are valid. EOF is `FileError::EndOfFile`.
    pub fn read(&mut self, output: &mut [u8]) -> Result<usize, FileError> {
        let count = self.remaining.map_or(output.len(), |bytes| output.len().min(bytes as usize));
        if count == 0 && !output.is_empty() { return Err(FileError::EndOfFile); }
        let read = self.files.read(self.io, self.handle.unwrap(), &mut output[..count])?;
        if let Some(remaining) = &mut self.remaining { *remaining -= read as u32; }
        Ok(read)
    }

    /// Explicit close reports flush errors; dropping an abandoned reader also releases its handle.
    pub fn close(mut self) -> Result<CloseCompletion, FileError> {
        self.files.close(self.io, self.handle.take().unwrap())
    }
}

impl<I: SectorIo> Drop for PhotoReader<'_, I> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = self.files.close(self.io, handle);
        }
    }
}
