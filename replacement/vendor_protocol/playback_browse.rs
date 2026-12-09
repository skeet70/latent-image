//! Portable single-file media operations and mounted DCF photo traversal.
//! MovieBrowse and single-file FRAME erase retain their independent cursors.
//! DCF object identity does not choose a decoded source or model key routing.

use crate::filesystem_catalog::{Catalog, CatalogError, Entry, EntryFilter, EntryName, MediaPath, Pattern, Scan};
use crate::filesystem_file_cpu::{CloseCompletion, FileCpu, FileError, FileHandle, OpenMode, SeekFrom};
use crate::filesystem_runtime::SectorIo;
use crate::filesystem_worker::{completion::ClientStatus, FileCompletion, FileRequest, PlaybackFileService, SectorFileWorker, WorkerReply,
    PlaybackDispatchOwner, PlaybackDispatchSlot, PlaybackTicket, PlaybackPostError, PlaybackDispatchError, PlaybackReceipt};
use crate::media_parser::{self, MediaError, MediaFormat, MediaMetadata, PlaybackReadError, ReadSeek, ThumbRange};
pub use crate::playback_navigation::Direction;
#[path = "dcf_playback.rs"]
mod dcf;
pub use dcf::{DcfError, DcfObjectKey, ObjectProtection, PhotoObject, ProtectionOutcome};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoSource {
    Full,
    /// The complete declared embedded JPEG byte range, when available (RAF).
    Embedded,
    Preview,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhotoRasterIdentity {
    pub path: MediaPath,
    pub object: DcfObjectKey,
    pub source: PhotoSource,
    pub embedded: Option<ThumbRange>,
    pub dimensions: (u16, u16),
    /// Encoded raster dimensions above are independent of EXIF orientation.
    /// Absent or unreadable metadata is unavailable; zero is not an orientation.
    pub metadata_orientation: Option<u16>,
}

/// A trusted software decoder's raster and the selected member it decoded.
pub trait DecodedPhotoRaster {
    fn identity(&self) -> PhotoRasterIdentity;
    fn rgb8(&self) -> &[u8];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowseError {
    Catalog(CatalogError),
    Dcf(DcfError),
    Media(MediaError),
    EmbeddedUnavailable,
    PreviewUnavailable,
}

impl From<CatalogError> for BrowseError {
    fn from(error: CatalogError) -> Self { Self::Catalog(error) }
}
impl From<DcfError> for BrowseError {
    fn from(error: DcfError) -> Self { Self::Dcf(error) }
}

impl From<MediaError> for BrowseError {
    fn from(error: MediaError) -> Self { Self::Media(error) }
}

impl From<FileError> for BrowseError {
    fn from(error: FileError) -> Self { Self::Media(MediaError::File(error)) }
}

#[derive(Clone, Copy)]
enum BrowseKind { Photos, Movies }
impl BrowseKind {
    // The extension selects a parser, not proof of format or content.
    fn format(self, name: &EntryName) -> Option<MediaFormat> {
        match (self, name.units()) {
            (Self::Photos, [.., 46, 74 | 106, 80 | 112, 71 | 103]) => Some(MediaFormat::Jpeg),
            (Self::Photos, [.., 46, 82 | 114, 65 | 97, 70 | 102]) => Some(MediaFormat::Raf),
            (Self::Movies, [.., 46, 77 | 109, 79 | 111, 86 | 118]) => Some(MediaFormat::Movie),
            _ => None,
        }
    }
    fn next<I: SectorIo>(self, scan: &mut Scan<'_, '_, I>) -> Result<Option<Entry>, CatalogError> {
        while let Some(entry) = scan.next()? {
            if self.format(&entry.name).is_some() { return Ok(Some(entry)); }
        }
        Ok(None)
    }
}

/// One directory cursor. No metadata storage or second catalog.
struct BrowseCursor {
    directory: MediaPath,
    selected: Option<EntryName>,
    kind: BrowseKind,
}
impl BrowseCursor {
    fn open<I: SectorIo>(catalog: &mut Catalog<'_, I>, directory: MediaPath,
        initial: Option<&EntryName>, kind: BrowseKind) -> Result<Self, CatalogError> {
        let mut browse = Self { directory, selected: None, kind };
        if let Some(name) = initial {
            browse.select(catalog, name)?;
        } else {
            let mut scan = catalog.scan(&directory, Pattern::all(), EntryFilter::Files)?;
            while let Some(entry) = kind.next(&mut scan)? {
                browse.selected = Some(entry.name);
            }
        }
        Ok(browse)
    }

    fn entry<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>, name: &EntryName) -> Result<Entry, CatalogError> {
        let entry = catalog.resolve(&self.directory.join(name)?)?;
        if entry.attributes.directory() || self.kind.format(&entry.name).is_none() {
            return Err(CatalogError::NotFound);
        }
        Ok(entry)
    }

    fn current<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>) -> Result<Option<Entry>, CatalogError> {
        self.selected.as_ref().map(|name| self.entry(catalog, name)).transpose()
    }

    /// Select by file identity, for example when returning from a frame chooser.
    fn select<I: SectorIo>(&mut self, catalog: &mut Catalog<'_, I>, name: &EntryName) -> Result<Entry, CatalogError> {
        let entry = self.entry(catalog, name)?;
        self.selected = Some(entry.name);
        Ok(entry)
    }

    /// Move to the adjacent admitted entry. At either boundary return None and retain the cursor.
    /// A missing current file is an error, not a boundary.
    fn step<I: SectorIo>(&mut self, catalog: &mut Catalog<'_, I>, direction: Direction) -> Result<Option<Entry>, CatalogError> {
        let Some(selected) = self.selected else { return Ok(None); };
        let mut scan = catalog.scan(&self.directory, Pattern::all(), EntryFilter::Files)?;
        let mut previous = None;
        let adjacent = loop {
            let Some(entry) = self.kind.next(&mut scan)? else { return Err(CatalogError::NotFound); };
            if entry.name == selected {
                break match direction {
                    Direction::Previous => previous,
                    Direction::Next => self.kind.next(&mut scan)?,
                };
            }
            if direction == Direction::Previous { previous = Some(entry); }
        };
        if let Some(entry) = &adjacent { self.selected = Some(entry.name); }
        Ok(adjacent)
    }
}

/// Single-directory photo cursor. MOV files are never admitted to photo
/// selection or its protect/FRAME erase operations.
pub struct PlaybackBrowse(BrowseCursor);
impl PlaybackBrowse {
    pub fn open<I: SectorIo>(catalog: &mut Catalog<'_, I>, directory: MediaPath,
        initial: Option<&EntryName>) -> Result<Self, CatalogError> {
        BrowseCursor::open(catalog, directory, initial, BrowseKind::Photos).map(Self)
    }
    pub fn current<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>) -> Result<Option<Entry>, CatalogError> {
        self.0.current(catalog)
    }
    pub fn select<I: SectorIo>(&mut self, catalog: &mut Catalog<'_, I>, name: &EntryName) -> Result<Entry, CatalogError> {
        self.0.select(catalog, name)
    }
    pub fn step<I: SectorIo>(&mut self, catalog: &mut Catalog<'_, I>, direction: Direction) -> Result<Option<Entry>, CatalogError> {
        self.0.step(catalog, direction)
    }

    /// Confirm protection without changing the browse cursor.
    pub fn protect_current<I: SectorIo>(&self, worker: &mut SectorFileWorker<'_, I>, protected: bool) -> Result<Entry, CatalogError> {
        let entry = self.current(worker.catalog())?.ok_or(CatalogError::NotFound)?;
        worker.protect_resolved(entry, protected)
    }

    fn selected_path(&self) -> Result<MediaPath, CatalogError> {
        self.0.directory.join(self.0.selected.as_ref().ok_or(CatalogError::NotFound)?)
    }

    /// Enter the ordinary FRAME erase operation, borrowing the same worker
    /// and file table until leaving the mode.
    pub fn enter_frame_erase<'b, 'w, 'a, I: SectorIo>(&'b mut self, worker: &'w mut SectorFileWorker<'a, I>)
        -> FrameErase<'b, 'w, 'a, I> {
        FrameErase { browse: self, worker }
    }

    /// Borrow the selected frame, shared file table and catalog's sector provider until close.
    pub fn open_current<'a, I: SectorIo>(&'a self, catalog: &'a mut Catalog<'_, I>,
        files: &'a mut FileCpu) -> Result<MediaReader<'a, I>, CatalogError> {
        let entry = self.current(catalog)?.ok_or(CatalogError::NotFound)?;
        MediaReader::open(files, catalog.io(), entry).map_err(CatalogError::File)
    }

    /// Inspect the current file with the shared media parser and borrow its identity and volume.
    /// The metadata is header information, not validation of decoded image pixels.
    pub fn inspect_current<'a, I: SectorIo>(&'a self, catalog: &'a mut Catalog<'_, I>,
        files: &'a mut FileCpu, scratch: &mut [u8]) -> Result<SelectedPhoto<'a, I>, BrowseError> {
        let entry = self.current(catalog)?.ok_or(CatalogError::NotFound)?;
        let format = self.0.kind.format(&entry.name).ok_or(CatalogError::NotFound)?;
        SelectedEntry::inspect(catalog, files, entry, format, scratch).map(SelectedPhoto)
    }
}

/// Admission points in a selected read, after posting and before dispatch.
/// Close is not cancellable once a reader has been opened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhotoReadOperation { Open, Seek, Read }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConsumedPhoto {
    pub entry: Entry,
    pub information: MediaMetadata,
    pub bytes: u32,
}

/// PLAY borrows the real mounted worker and the application's retained object key.
pub struct MountedPhotoPlayback<'w, 'a, I: SectorIo> {
    worker: &'w mut SectorFileWorker<'a, I>,
    selected: &'w mut Option<DcfObjectKey>,
}
impl<'w, 'a, I: SectorIo> MountedPhotoPlayback<'w, 'a, I> {
    pub fn open(worker: &'w mut SectorFileWorker<'a, I>, selected: &'w mut Option<DcfObjectKey>) -> Result<Self, DcfError> {
        dcf::begin(worker.catalog(), selected)?;
        Ok(Self { worker, selected })
    }
    pub fn current(&mut self) -> Result<Option<PhotoObject>, DcfError> {
        dcf::current(self.worker.catalog(), *self.selected)
    }
    pub fn step(&mut self, direction: Direction) -> Result<Option<PhotoObject>, DcfError> {
        dcf::step(self.worker.catalog(), self.selected, direction)
    }
    pub fn visit_members(&mut self, visit: impl FnMut(MediaPath, &Entry, Option<MediaFormat>)) -> Result<(), DcfError> {
        dcf::visit_members(self.worker.catalog(), *self.selected, visit)
    }
    pub fn protect_current(&mut self, protected: bool, cancelled: bool) -> Result<ProtectionOutcome, DcfError> {
        dcf::protect(self.worker, *self.selected, protected, cancelled)
    }
    pub fn selected_file(&mut self, path: &MediaPath, complete: impl FnOnce(FileCompletion)) -> Result<SelectedPhotoFile<'_, 'a, I>, DcfError> {
        let path = dcf::photo_member_path(self.worker.catalog(), *self.selected, path)?;
        Ok(SelectedPhotoFile::select_path(self.worker, &path, complete))
    }
    pub fn admit_member(&mut self, path: &MediaPath) -> Result<SelectedPhotoMember<'_, 'a, I>, BrowseError> {
        let mut selection = None;
        let file = self.selected_file(path, |reply| selection = Some(reply))?;
        let entry = selected_entry(selection)?;
        let format = BrowseKind::Photos.format(&entry.name).ok_or(CatalogError::NotFound)?;
        let path = *file.selected_path().ok_or(BrowseError::Media(PlaybackReadError::UnexpectedReceipt.into()))?;
        let object = DcfObjectKey::from_photo_path(&path)?;
        Ok(SelectedPhotoMember { file, entry, path, object, format })
    }
    pub fn consume_member(&mut self, path: &MediaPath, issuer: &PlaybackDispatchOwner, source: PhotoSource,
        scratch: &mut [u8], admit: impl FnMut(PhotoReadOperation) -> bool, consume: impl FnMut(&[u8])) -> Result<ConsumedPhoto, BrowseError> {
        let path = dcf::photo_member_path(self.worker.catalog(), *self.selected, path)?;
        consume_photo_path(self.worker, &path, issuer, source, scratch, admit, consume)
    }
}

/// One admitted, read-only member of the current visit. Lending this to a
/// decoder cannot change the object cursor or protect another member.
pub struct SelectedPhotoMember<'w, 'a, I: SectorIo> {
    file: SelectedPhotoFile<'w, 'a, I>,
    entry: Entry,
    path: MediaPath,
    object: DcfObjectKey,
    format: MediaFormat,
}
impl<I: SectorIo> SelectedPhotoMember<'_, '_, I> {
    pub fn path(&self) -> &MediaPath { &self.path }
    pub fn object(&self) -> DcfObjectKey { self.object }
    pub fn format(&self) -> MediaFormat { self.format }
    pub fn bytes(&self) -> u64 { self.entry.size.0 }
    pub fn initialized_bytes(&self) -> u64 { self.entry.valid_size.0.min(self.entry.size.0) }

    pub fn read_full(mut self, issuer: &PlaybackDispatchOwner, output: &mut [u8],
        admit: impl FnMut(PhotoReadOperation) -> bool) -> Result<(), MediaError> {
        if u64::try_from(output.len()).ok() != Some(self.bytes()) { return Err(MediaError::SizeOverflow); }
        self.file.read_from_start(issuer, output, admit)
    }

    /// The allocation callback sees the checked embedded extent before any
    /// payload read; success also requires the selected reader's close.
    pub fn read_raf_embedded<B: AsMut<[u8]>, E: From<BrowseError>>(mut self,
        issuer: &PlaybackDispatchOwner, scratch: &mut [u8], admit: impl FnMut(PhotoReadOperation) -> bool,
        allocate: impl FnOnce(ThumbRange) -> Result<B, E>) -> Result<(MediaPath, ThumbRange, B), E> {
        if self.format != MediaFormat::Raf { return Err(BrowseError::EmbeddedUnavailable.into()); }
        let size = u32::try_from(self.entry.size.0).map_err(|_| BrowseError::Media(MediaError::SizeOverflow))?;
        let mut reader = ReceiptReader { file: &mut self.file, issuer, admit };
        reader.open().map_err(BrowseError::from)?;
        let result: Result<_, E> = (|| {
            let info = media_parser::metadata_from_reader(&mut reader, size, MediaFormat::Raf, scratch).map_err(BrowseError::from)?;
            let range = source_range(&self.entry, &info, PhotoSource::Embedded)?.ok_or(BrowseError::EmbeddedUnavailable)?;
            let mut buffer = allocate(range)?;
            let dest = buffer.as_mut();
            if dest.len() != range.bytes as usize { return Err(BrowseError::Media(MediaError::SizeOverflow).into()); }
            reader.seek(range.offset).map_err(BrowseError::from)?;
            reader.fill(dest).map_err(BrowseError::from)?;
            Ok((self.path, range, buffer))
        })();
        let closed = reader.close();
        let payload = result?;
        closed.map_err(BrowseError::from)?;
        Ok(payload)
    }
}

/// Explicit per-file inspection. In particular a completed capture inspects
/// its actual saved path without choosing a member of a DCF pair implicitly.
pub fn consume_photo_path<I: SectorIo>(worker: &mut SectorFileWorker<'_, I>, path: &MediaPath,
    issuer: &PlaybackDispatchOwner, source: PhotoSource, scratch: &mut [u8],
    admit: impl FnMut(PhotoReadOperation) -> bool, mut consume: impl FnMut(&[u8])) -> Result<ConsumedPhoto, BrowseError> {
    if scratch.len() < 32 { return Err(MediaError::ScratchTooSmall.into()); }
    let mut selection = None;
    let mut file = SelectedPhotoFile::select_path(worker, path, |completion| selection = Some(completion));
    let entry = selected_entry(selection)?;
    let format = BrowseKind::Photos.format(&entry.name).ok_or(CatalogError::NotFound)?;
    let size = u32::try_from(entry.size.0).map_err(|_| MediaError::SizeOverflow)?;
    let mut reader = ReceiptReader { file: &mut file, issuer, admit };
    reader.open()?;
    let result = (|| {
        let information = media_parser::metadata_from_reader(&mut reader, size, format, scratch)?;
        let range = source_range(&entry, &information, source)?;
        let (offset, bytes) = range.map_or((0, size), |range| (range.offset, range.bytes));
        reader.seek(offset)?;
        let mut consumed = 0;
        while consumed < bytes {
            let expected = scratch.len().min((bytes - consumed) as usize);
            let count = reader.read(&mut scratch[..expected])?;
            if count != expected { return Err(MediaError::Truncated.into()); }
            consume(&scratch[..count]);
            consumed += count as u32;
        }
        Ok(ConsumedPhoto { entry, information, bytes: consumed })
    })();
    let close = reader.close();
    match result {
        Err(error) => Err(error),
        Ok(photo) => { close?; Ok(photo) }
    }
}

/// One explicit read-only file selection. Object protection belongs to the
/// mounted object owner, not an arbitrary one of its image members.
pub struct SelectedPhotoFile<'w, 'a, I: SectorIo>(PlaybackFileService<'w, 'a, I>);
impl<'w, 'a, I: SectorIo> SelectedPhotoFile<'w, 'a, I> {
    fn select_path(worker: &'w mut SectorFileWorker<'a, I>, path: &MediaPath,
        complete: impl FnOnce(FileCompletion)) -> Self {
        let mut service = worker.playback();
        service.submit(FileRequest::Select(path), complete);
        Self(service)
    }
    pub fn selected_path(&self) -> Option<&MediaPath> { self.0.selected_path() }

    /// The caller sizes the buffer from the selection receipt. Success requires
    /// reading exactly that many bytes from the start and a successful close.
    fn read_from_start(&mut self, issuer: &PlaybackDispatchOwner, output: &mut [u8],
        admit: impl FnMut(PhotoReadOperation) -> bool) -> Result<(), MediaError> {
        let mut reader = ReceiptReader { file: self, issuer, admit };
        reader.open()?;
        let result = reader.fill(output);
        let close = reader.close();
        result.and(close)
    }
    pub fn dispatch_slot<'s, 'o, 'r>(&'s mut self, owner: &'o PlaybackDispatchOwner)
        -> SelectedPhotoDispatchSlot<'s, 'w, 'a, 'o, 'r, I> {
        SelectedPhotoDispatchSlot(self.0.dispatch_slot(owner))
    }
    pub fn open_read(&mut self, complete: impl FnOnce(FileCompletion)) {
        self.0.submit(FileRequest::OpenRead, complete);
    }
    pub fn read(&mut self, output: &mut [u8], complete: impl FnOnce(FileCompletion)) {
        self.0.submit(FileRequest::Read { output }, complete);
    }
    pub fn seek(&mut self, from: SeekFrom, complete: impl FnOnce(FileCompletion)) {
        self.0.submit(FileRequest::Seek(from), complete);
    }
    pub fn close(&mut self, complete: impl FnOnce(FileCompletion)) {
        self.0.submit(FileRequest::Close, complete);
    }
}

/// The cursor-bound slot accepts only commands for its selected file.
pub struct SelectedPhotoDispatchSlot<'s, 'w, 'a, 'o, 'r, I: SectorIo>(PlaybackDispatchSlot<'s, 'w, 'a, 'o, 'r, I>);
impl<'o, 'r, I: SectorIo> SelectedPhotoDispatchSlot<'_, '_, '_, 'o, 'r, I> {
    pub fn post_open_read(&mut self) -> Result<PlaybackTicket<'o>, PlaybackPostError<'r>> {
        self.0.post(FileRequest::OpenRead)
    }
    pub fn post_read(&mut self, output: &'r mut [u8]) -> Result<PlaybackTicket<'o>, PlaybackPostError<'r>> {
        self.0.post(FileRequest::Read { output })
    }
    pub fn post_seek(&mut self, from: SeekFrom) -> Result<PlaybackTicket<'o>, PlaybackPostError<'r>> {
        self.0.post(FileRequest::Seek(from))
    }
    pub fn post_close(&mut self) -> Result<PlaybackTicket<'o>, PlaybackPostError<'r>> {
        self.0.post(FileRequest::Close)
    }
    pub fn dispatch_one(&mut self, ticket: PlaybackTicket<'_>) -> Result<(), PlaybackDispatchError> {
        self.0.dispatch_one(ticket)
    }
    pub fn receive(&mut self, ticket: PlaybackTicket<'_>) -> Result<PlaybackReceipt<'r>, PlaybackDispatchError> {
        self.0.receive(ticket)
    }
    pub fn cancel(&mut self, ticket: PlaybackTicket<'_>) -> Result<FileRequest<'r>, PlaybackDispatchError> {
        self.0.cancel(ticket)
    }
}

fn selected_entry(selection: Option<FileCompletion>) -> Result<Entry, BrowseError> {
    let Some(FileCompletion::Selected(reply)) = selection else {
        return Err(MediaError::from(PlaybackReadError::UnexpectedReceipt).into());
    };
    received_value(reply, None)?.ok_or(CatalogError::NotFound.into())
}

fn received_value<T>(reply: WorkerReply<T>, read_count: Option<u32>) -> Result<T, MediaError> {
    match reply.status {
        Ok(translation) if translation.status == ClientStatus::OK => Ok(reply.value),
        status => Err(PlaybackReadError::Status { status, read_count }.into()),
    }
}

struct ReceiptReader<'s, 'w, 'a, 'o, I: SectorIo, F> {
    file: &'s mut SelectedPhotoFile<'w, 'a, I>,
    issuer: &'o PlaybackDispatchOwner,
    admit: F,
}

impl<I: SectorIo, F: FnMut(PhotoReadOperation) -> bool> ReceiptReader<'_, '_, '_, '_, I, F> {
    fn execute<'r>(&mut self, request: FileRequest<'r>, operation: Option<PhotoReadOperation>)
        -> Result<PlaybackReceipt<'r>, MediaError> {
        let mut slot = self.file.0.dispatch_slot(self.issuer);
        let ticket = slot.post(request).map_err(|_| PlaybackReadError::PostRefused)?;
        if operation.is_some_and(|operation| !(self.admit)(operation)) {
            slot.cancel(ticket).map_err(PlaybackReadError::Dispatch)?;
            return Err(PlaybackReadError::Cancelled.into());
        }
        slot.dispatch_one(ticket).map_err(PlaybackReadError::Dispatch)?;
        Ok(slot.receive(ticket).map_err(PlaybackReadError::Dispatch)?)
    }

    fn open(&mut self) -> Result<(), MediaError> {
        let receipt = self.execute(FileRequest::OpenRead, Some(PhotoReadOperation::Open))?;
        let FileCompletion::Opened(reply) = receipt.completion else {
            return Err(PlaybackReadError::UnexpectedReceipt.into());
        };
        received_value(reply, None)
    }

    fn fill(&mut self, output: &mut [u8]) -> Result<(), MediaError> {
        output.chunks_mut(4096).try_for_each(|chunk| {
            if self.read(chunk)? == chunk.len() { Ok(()) } else { Err(MediaError::Truncated) }
        })
    }

    fn close(&mut self) -> Result<(), MediaError> {
        let receipt = self.execute(FileRequest::Close, None)?;
        let FileCompletion::Closed(reply) = receipt.completion else {
            return Err(PlaybackReadError::UnexpectedReceipt.into());
        };
        received_value(reply, None)?;
        Ok(())
    }
}

impl<I: SectorIo, F: FnMut(PhotoReadOperation) -> bool> ReadSeek for ReceiptReader<'_, '_, '_, '_, I, F> {
    fn seek(&mut self, offset: u32) -> Result<(), MediaError> {
        let receipt = self.execute(FileRequest::Seek(SeekFrom::Start(u64::from(offset))), Some(PhotoReadOperation::Seek))?;
        let FileCompletion::Sought(reply) = receipt.completion else {
            return Err(PlaybackReadError::UnexpectedReceipt.into());
        };
        if received_value(reply, None)? != Some(u64::from(offset)) {
            return Err(PlaybackReadError::UnexpectedReceipt.into());
        }
        Ok(())
    }

    fn read(&mut self, output: &mut [u8]) -> Result<usize, MediaError> {
        let receipt = self.execute(FileRequest::Read { output }, Some(PhotoReadOperation::Read))?;
        let (FileCompletion::Read(reply), Some(output)) = (receipt.completion, receipt.output) else {
            return Err(PlaybackReadError::UnexpectedReceipt.into());
        };
        let count = received_value(reply, Some(reply.value))? as usize;
        if count > output.len() { return Err(PlaybackReadError::UnexpectedReceipt.into()); }
        Ok(count)
    }
}

/// Read-only view of MOV entries in the supplied directory. It owns no movie
/// decoding, playback transport, global search index, or photo mutations.
pub struct MovieBrowse(BrowseCursor);
impl MovieBrowse {
    pub fn open<I: SectorIo>(catalog: &mut Catalog<'_, I>, directory: MediaPath,
        initial: Option<&EntryName>) -> Result<Self, CatalogError> {
        BrowseCursor::open(catalog, directory, initial, BrowseKind::Movies).map(Self)
    }
    pub fn current<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>) -> Result<Option<Entry>, CatalogError> {
        self.0.current(catalog)
    }
    pub fn select<I: SectorIo>(&mut self, catalog: &mut Catalog<'_, I>, name: &EntryName) -> Result<Entry, CatalogError> {
        self.0.select(catalog, name)
    }
    pub fn step<I: SectorIo>(&mut self, catalog: &mut Catalog<'_, I>, direction: Direction) -> Result<Option<Entry>, CatalogError> {
        self.0.step(catalog, direction)
    }
    /// An extension match alone is not successful movie inspection.
    pub fn inspect_current<'a, I: SectorIo>(&'a self, catalog: &'a mut Catalog<'_, I>,
        files: &'a mut FileCpu, scratch: &mut [u8]) -> Result<SelectedMovie<'a, I>, BrowseError> {
        let entry = self.current(catalog)?.ok_or(CatalogError::NotFound)?;
        let path = self.0.directory.join(&entry.name)?;
        Ok(SelectedMovie(SelectedEntry::inspect(catalog, files, entry, MediaFormat::Movie, scratch)?, path))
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
            self.browse.0.selected = None;
        }
        Ok(reply)
    }

    /// Leaving before MENU/OK does not submit a removal.
    pub fn leave(self) {}
}

/// The inspected identity, metadata and borrowed file/sector providers.
struct SelectedEntry<'a, I: SectorIo> {
    entry: Entry,
    information: MediaMetadata,
    files: &'a mut FileCpu,
    io: &'a mut I,
}
impl<'a, I: SectorIo> SelectedEntry<'a, I> {
    fn inspect(catalog: &'a mut Catalog<'_, I>, files: &'a mut FileCpu,
        entry: Entry, format: MediaFormat, scratch: &mut [u8]) -> Result<Self, BrowseError> {
        let information = media_parser::metadata(files, catalog, entry, format, scratch)?;
        Ok(Self { entry, information, files, io: catalog.io() })
    }
    fn open_full(&mut self) -> Result<MediaReader<'_, I>, BrowseError> {
        Ok(MediaReader::open(self.files, self.io, self.entry)?)
    }
}

/// An inspected photo with access to its original or validated image ranges.
pub struct SelectedPhoto<'a, I: SectorIo>(SelectedEntry<'a, I>);

/// An inspected movie with access to its complete original file or supported packet stream.
pub struct SelectedMovie<'a, I: SectorIo>(SelectedEntry<'a, I>, MediaPath);
impl<I: SectorIo> SelectedMovie<'_, I> {
    pub fn path(&self) -> &MediaPath { &self.1 }
    pub fn entry(&self) -> &Entry { &self.0.entry }
    pub fn information(&self) -> &MediaMetadata { &self.0.information }
    pub fn open_source(&mut self) -> Result<MediaReader<'_, I>, BrowseError> {
        self.0.open_full()
    }
    pub fn open_packets(&mut self) -> Result<media_parser::movie::MoviePackets<'_, I>, BrowseError> {
        Ok(media_parser::movie::MoviePackets::open(self.0.open_full()?)?)
    }
}

fn range_end(range: ThumbRange) -> Result<u32, MediaError> {
    if range.bytes == 0 { return Err(MediaError::Malformed); }
    range.offset.checked_add(range.bytes).ok_or(MediaError::SizeOverflow)
}

fn source_range(entry: &Entry, information: &MediaMetadata, source: PhotoSource) -> Result<Option<ThumbRange>, BrowseError> {
    let range = match source {
        PhotoSource::Full => return Ok(None),
        PhotoSource::Embedded => information.embedded_image.ok_or(BrowseError::EmbeddedUnavailable)?,
        PhotoSource::Preview => information.thumbnail.ok_or(BrowseError::PreviewUnavailable)?,
    };
    let end = range_end(range)?;
    if u64::from(end) > entry.size.0.min(entry.valid_size.0) {
        return Err(MediaError::Truncated.into());
    }
    // A nested preview must fit in its declared embedded JPEG, not just in the file.
    if source == PhotoSource::Preview {
        if let Some(embedded) = information.embedded_image {
            if range.offset < embedded.offset || end > range_end(embedded)? {
                return Err(MediaError::Truncated.into());
            }
        }
    }
    Ok(Some(range))
}

impl<I: SectorIo> SelectedPhoto<'_, I> {
    pub fn entry(&self) -> &Entry { &self.0.entry }
    pub fn information(&self) -> &MediaMetadata { &self.0.information }

    /// The original file is always the full source. Embedded and preview
    /// sources are available only when their complete declared byte ranges
    /// fit in initialized file bytes. This does not validate decoded pixels.
    pub fn open_source(&mut self, source: PhotoSource) -> Result<MediaReader<'_, I>, BrowseError> {
        let range = source_range(&self.0.entry, &self.0.information, source)?;
        let mut reader = self.0.open_full()?;
        if let Some(range) = range {
            reader.files.seek(reader.io, reader.handle.unwrap(), SeekFrom::Start(u64::from(range.offset)))?;
            reader.remaining = Some(range.bytes);
        }
        Ok(reader)
    }
}

/// A read-only handle; a ranged source's EOF is the end of its validated byte range.
pub struct MediaReader<'a, I: SectorIo> {
    files: &'a mut FileCpu,
    io: &'a mut I,
    handle: Option<FileHandle>,
    remaining: Option<u32>,
}

impl<I: SectorIo> MediaReader<'_, I> {
    fn open<'a>(files: &'a mut FileCpu, io: &'a mut I, entry: Entry) -> Result<MediaReader<'a, I>, FileError> {
        let handle = files.open(io, entry, OpenMode::Read)?;
        Ok(MediaReader { files, io, handle: Some(handle), remaining: None })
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

    /// Explicit close reports flush errors; abandoning the read-only handle performs no I/O.
    pub fn close(mut self) -> Result<CloseCompletion, FileError> {
        self.files.close(self.io, self.handle.take().unwrap())
    }
}

impl<I: SectorIo> ReadSeek for MediaReader<'_, I> {
    fn seek(&mut self, offset: u32) -> Result<(), MediaError> {
        if self.remaining.is_some() { return Err(MediaError::UnsupportedFormat); }
        self.files.seek(self.io, self.handle.unwrap(), SeekFrom::Start(u64::from(offset)))?;
        Ok(())
    }
    fn read(&mut self, output: &mut [u8]) -> Result<usize, MediaError> {
        Ok(MediaReader::read(self, output)?)
    }
}

impl<I: SectorIo> Drop for MediaReader<'_, I> {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            self.files.abandon_reader(handle);
        }
    }
}
