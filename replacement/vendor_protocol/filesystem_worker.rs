//! Ordinary file-service operations on the owned sector-backed file engine.
//! This worker delivers values and translations independently, without a second tag map.

use crate::filesystem_catalog::{Catalog, CatalogError, CreateKind, Entry, EntryLocation, EntryName, MediaPath};
use crate::filesystem_file_cpu::{FileCpu, FileError, FileHandle, FileStat, OpenMode, SeekFrom};
use crate::filesystem_runtime::SectorIo;
use core::{cell::Cell, ptr};

// The file-service callbacks and this worker use the very same translation source.
#[path = "../file_service/src/completion.rs"]
pub mod completion;
use completion::{translate, RawStatus, Translation};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkerReply<T> {
    pub value: T,
    /// Catalog errors without an established raw filesystem status remain distinguishable.
    pub status: Result<Translation, CatalogError>,
}

impl<T> WorkerReply<T> {
    fn raw(value: T, raw: u32) -> Self {
        Self { value, status: Ok(translate(RawStatus(raw))) }
    }

    fn file_error(value: T, error: FileError) -> Self {
        Self::raw(value, error.status())
    }

    fn catalog_error(value: T, error: CatalogError) -> Self {
        match error {
            CatalogError::File(error) => Self::file_error(value, error),
            CatalogError::Io(error) => Self::file_error(value, FileError::Device(error)),
            _ => Self { value, status: Err(error) },
        }
    }
}

/// The selected directory record within one exclusively borrowed playback service.
/// It cannot escape the selection owner or be applied to a different mount.
struct FileSelection {
    path: MediaPath,
    location: EntryLocation,
}

/// Ordinary mounted file-service requests, independent of guest message addresses,
/// stock catalog indices, callback words and the retained tag map.
#[derive(Debug)]
pub enum FileRequest<'r> {
    Select(&'r MediaPath),
    OpenRead,
    Read { output: &'r mut [u8] },
    Close,
    Protect { protected: bool, cancelled: bool },
}

#[derive(Debug, PartialEq, Eq)]
pub enum FileCompletion {
    Selected(WorkerReply<Option<Entry>>),
    Opened(WorkerReply<()>),
    Read(WorkerReply<u32>),
    Closed(WorkerReply<u32>),
    Protected(WorkerReply<Option<Entry>>),
}

/// Stable issuer for portable playback operations. A ticket borrows its
/// issuer, so moving a service or slot cannot recycle the ticket's identity.
/// Reusing this issuer across visits continues the same nonwrapping serial.
#[derive(Debug)]
pub struct PlaybackDispatchOwner { serial: Cell<u64> }
impl PlaybackDispatchOwner {
    pub const fn new() -> Self { Self { serial: Cell::new(0) } }

    fn issue(&self) -> Option<PlaybackTicket<'_>> {
        let serial = self.serial.get().checked_add(1)?;
        self.serial.set(serial);
        Some(PlaybackTicket { owner: self, serial })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct PlaybackTicket<'o> { owner: &'o PlaybackDispatchOwner, serial: u64 }
impl PlaybackTicket<'_> {
    fn matches(self, other: PlaybackTicket<'_>) -> bool {
        ptr::eq(self.owner, other.owner) && self.serial == other.serial
    }
}

#[derive(Debug)]
pub enum PlaybackPostError<'r> {
    Busy(FileRequest<'r>),
    Exhausted(FileRequest<'r>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackDispatchError { Empty, WrongOperation, PendingDispatch, TooLate }

/// A dispatched worker reply and, for a read, its original exclusive buffer.
/// An executed command is not returned as though it were retryable.
#[derive(Debug)]
pub struct PlaybackReceipt<'r> {
    pub completion: FileCompletion,
    pub output: Option<&'r mut [u8]>,
}

struct PostedFileRequest<'o, 'r> {
    ticket: PlaybackTicket<'o>,
    request: FileRequest<'r>,
    completion: Option<FileCompletion>,
}

/// Exactly one posted request or undelivered result. This exclusive borrow
/// prevents a second slot, immediate operation, or cursor navigation on the
/// selected service until the slot is dropped.
/// Dropping this slot discards an unreceived result or unsubmitted command,
/// ending only its safe host borrow. Already-dispatched operations remain
/// effective; no receipt, undo or retry occurs on drop.
pub struct PlaybackDispatchSlot<'s, 'w, 'a, 'o, 'r, I: SectorIo> {
    service: &'s mut PlaybackFileService<'w, 'a, I>,
    owner: &'o PlaybackDispatchOwner,
    posted: Option<PostedFileRequest<'o, 'r>>,
}

impl<'o, 'r, I: SectorIo> PlaybackDispatchSlot<'_, '_, '_, 'o, 'r, I> {
    pub fn post(&mut self, request: FileRequest<'r>) -> Result<PlaybackTicket<'o>, PlaybackPostError<'r>> {
        if self.posted.is_some() { return Err(PlaybackPostError::Busy(request)); }
        let Some(ticket) = self.owner.issue() else { return Err(PlaybackPostError::Exhausted(request)); };
        self.posted = Some(PostedFileRequest { ticket, request, completion: None });
        Ok(ticket)
    }

    fn check(&self, ticket: PlaybackTicket<'_>) -> Result<&PostedFileRequest<'o, 'r>, PlaybackDispatchError> {
        let posted = self.posted.as_ref().ok_or(PlaybackDispatchError::Empty)?;
        if !posted.ticket.matches(ticket) { return Err(PlaybackDispatchError::WrongOperation); }
        Ok(posted)
    }

    pub fn dispatch_one(&mut self, ticket: PlaybackTicket<'_>) -> Result<(), PlaybackDispatchError> {
        if self.check(ticket)?.completion.is_some() { return Err(PlaybackDispatchError::TooLate); }
        let posted = self.posted.as_mut().unwrap();
        posted.completion = Some(self.service.execute(&mut posted.request));
        Ok(())
    }

    pub fn receive(&mut self, ticket: PlaybackTicket<'_>) -> Result<PlaybackReceipt<'r>, PlaybackDispatchError> {
        if self.check(ticket)?.completion.is_none() { return Err(PlaybackDispatchError::PendingDispatch); }
        let posted = self.posted.take().unwrap();
        let output = match posted.request {
            FileRequest::Read { output } => Some(output),
            _ => None,
        };
        Ok(PlaybackReceipt { completion: posted.completion.unwrap(), output })
    }

    /// Cancellation is admitted only before dispatch. A worker result already
    /// produced must be received as-is; cancellation cannot undo or repeat it.
    pub fn cancel(&mut self, ticket: PlaybackTicket<'_>) -> Result<FileRequest<'r>, PlaybackDispatchError> {
        if self.check(ticket)?.completion.is_some() { return Err(PlaybackDispatchError::TooLate); }
        Ok(self.posted.take().unwrap().request)
    }
}

/// Owns one selected file for the duration of a mounted playback session.
/// Selection is explicit; neither a default file nor stock ordering is assumed.
/// The exclusive borrow excludes erase, creation and remount while selection
/// is live. A new session has no selection or reader; its private read handle
/// never crosses the portable dispatch boundary.
/// A stream blocks reselection until explicit close, which retires it even if
/// completion reports a flush failure. Dropping the service abandons only its
/// reader without I/O or a close completion.
pub struct PlaybackFileService<'w, 'a, I: SectorIo> {
    worker: &'w mut SectorFileWorker<'a, I>,
    selected: Option<FileSelection>,
    reader: Option<FileHandle>,
}

pub struct SectorFileWorker<'a, I: SectorIo> {
    catalog: Catalog<'a, I>,
    files: FileCpu,
    outstanding_numbered_save: bool,
}

impl<'a, I: SectorIo> SectorFileWorker<'a, I> {
    pub fn new(mut catalog: Catalog<'a, I>) -> Result<Self, CatalogError> {
        let files = FileCpu::new(catalog.layout(), catalog.allocation_bitmap()?)
            .map_err(CatalogError::File)?;
        Ok(Self { catalog, files, outstanding_numbered_save: false })
    }

    /// A prepared numbered save returned with an unretired registration or
    /// handle. A new facade over this mounted worker must not allocate again.
    pub fn has_outstanding_numbered_save(&self) -> bool {
        self.outstanding_numbered_save
    }

    /// Preserve unresolved save ownership for the life of this mounted worker.
    /// No release or recovery law is established, so there is no clear operation.
    pub fn retain_outstanding_numbered_save(&mut self) {
        self.outstanding_numbered_save = true;
    }

    pub fn catalog(&mut self) -> &mut Catalog<'a, I> {
        &mut self.catalog
    }

    /// Borrow the catalog and the worker's existing handle table together for playback.
    pub fn file_context(&mut self) -> (&mut Catalog<'a, I>, &mut FileCpu) {
        (&mut self.catalog, &mut self.files)
    }

    pub fn stat(&self, handle: FileHandle) -> Result<FileStat, FileError> {
        self.files.stat(handle)
    }

    pub fn playback(&mut self) -> PlaybackFileService<'_, 'a, I> {
        PlaybackFileService { worker: self, selected: None, reader: None }
    }

    fn read(&mut self, handle: FileHandle, output: &mut [u8]) -> WorkerReply<u32> {
        match self.files.read(self.catalog.io(), handle, output) {
            Ok(count) => WorkerReply::raw(count as u32, 0),
            Err(error) => WorkerReply::file_error(0, error),
        }
    }

    pub fn open(&mut self, path: &str, mode: OpenMode) -> WorkerReply<Option<FileHandle>> {
        match MediaPath::parse(path).and_then(|path| self.open_file(&path, mode, false)) {
            Ok(handle) => WorkerReply::raw(Some(handle), 0),
            Err(error) => WorkerReply::catalog_error(None, error),
        }
    }

    /// Numbered saves must not overwrite an existing file, even if a cached selection
    /// became occupied after allocation.
    pub fn create_exclusive(&mut self, path: &MediaPath) -> WorkerReply<Option<FileHandle>> {
        match self.open_file(path, OpenMode::Write, true) {
            Ok(handle) => WorkerReply::raw(Some(handle), 0),
            Err(error) => WorkerReply::catalog_error(None, error),
        }
    }

    fn open_file(&mut self, path: &MediaPath, mode: OpenMode, exclusive: bool) -> Result<FileHandle, CatalogError> {
        let entry = match self.catalog.resolve(path) {
            Ok(_) if exclusive => return Err(CatalogError::AlreadyExists),
            Ok(entry) => entry,
            Err(CatalogError::NotFound) if mode == OpenMode::Write => {
                let (parent, name) = path.split_name()?;
                // Refuse an exhausted file table before creating any directory records.
                self.files.available_slot().map_err(CatalogError::File)?;
                self.prepare_directory(&parent)?;
                self.catalog.create(&parent, name, CreateKind::File)?
            }
            Err(error) => return Err(error),
        };
        self.files.open(self.catalog.io(), entry, mode).map_err(CatalogError::File)
    }

    // The service creates a missing numbered directory for a writable open. Restrict
    // directory creation to the DCF parent of the supplied filename; the DCIM root must exist.
    fn prepare_directory(&mut self, parent: &MediaPath) -> Result<(), CatalogError> {
        if parent.units().is_empty() { return Ok(()); }
        match self.catalog.resolve(parent) {
            Ok(_) => Ok(()),
            Err(CatalogError::NotFound) => {
                let (dcim, name) = parent.split_name()?;
                if !is_dcim(&dcim) || !numbered_directory(&name) {
                    return Err(CatalogError::NotFound);
                }
                self.catalog.create(&dcim, name, CreateKind::Directory)?;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    pub fn write(&mut self, handle: FileHandle, bytes: &[u8]) -> WorkerReply<u32> {
        let outcome = self.files.write(self.catalog.io(), handle, bytes);
        // FileCpu limits file positions and sizes to u32, including partial writes.
        let count = outcome.bytes as u32;
        match outcome.error {
            Some(error) => WorkerReply::file_error(count, error),
            None => WorkerReply::raw(count, 0),
        }
    }

    pub fn seek_end(&mut self, handle: FileHandle) -> WorkerReply<u32> {
        match self.files.seek(self.catalog.io(), handle, SeekFrom::End(0)) {
            Ok(_) => WorkerReply::raw(0, 0),
            Err(error) => WorkerReply::file_error(0, error),
        }
    }

    pub fn close(&mut self, handle: FileHandle) -> WorkerReply<u32> {
        match self.files.close(self.catalog.io(), handle) {
            Ok(completion) => WorkerReply::raw(0, completion.status),
            Err(error) => WorkerReply::file_error(0, error),
        }
    }

    /// Ordinary file deletion; do not delete an entry still held by the file CPU.
    pub fn delete(&mut self, path: &str) -> WorkerReply<u32> {
        match MediaPath::parse(path) {
            Ok(path) => self.delete_path(&path),
            Err(error) => WorkerReply::catalog_error(0, error),
        }
    }

    pub(crate) fn delete_path(&mut self, path: &MediaPath) -> WorkerReply<u32> {
        let result = (|| {
            let entry = self.catalog.resolve(path)?;
            if entry.attributes.directory() { return Err(CatalogError::InvalidPath); }
            if self.files.is_open(&entry) { return Err(CatalogError::FileInUse); }
            self.catalog.delete_entry(entry)
        })();
        match result {
            Ok(()) => WorkerReply::raw(0, 0),
            // The path workers establish raw 17 for a protected file's removal.
            Err(CatalogError::ReadOnly) => WorkerReply::file_error(0, FileError::ReadOnly),
            Err(error) => WorkerReply::catalog_error(0, error),
        }
    }
}

impl<'w, 'a, I: SectorIo> PlaybackFileService<'w, 'a, I> {
    pub fn selected_path(&self) -> Option<&MediaPath> {
        self.selected.as_ref().map(|file| &file.path)
    }

    pub fn dispatch_slot<'s, 'o, 'r>(&'s mut self, owner: &'o PlaybackDispatchOwner)
        -> PlaybackDispatchSlot<'s, 'w, 'a, 'o, 'r, I> {
        PlaybackDispatchSlot { service: self, owner, posted: None }
    }

    /// Immediate consumer of the same mounted operation as the posted slot.
    /// Neither interface models stock queue scheduling or guest callbacks.
    pub fn submit(&mut self, mut request: FileRequest<'_>, complete: impl FnOnce(FileCompletion)) {
        complete(self.execute(&mut request));
    }

    fn execute(&mut self, request: &mut FileRequest<'_>) -> FileCompletion {
        match request {
            FileRequest::Select(path) => FileCompletion::Selected(self.select_file(path)),
            FileRequest::OpenRead => FileCompletion::Opened(self.open_selected()),
            FileRequest::Read { output } => FileCompletion::Read(self.read_selected(output)),
            FileRequest::Close => FileCompletion::Closed(self.close_read()),
            FileRequest::Protect { protected, cancelled } =>
                FileCompletion::Protected(self.protect_selected(*protected, *cancelled)),
        }
    }

    fn select_file(&mut self, path: &MediaPath) -> WorkerReply<Option<Entry>> {
        // A selected stream must close explicitly before changing selection.
        if self.reader.is_some() { return WorkerReply::catalog_error(None, CatalogError::FileInUse); }
        self.selected = None;
        let result = (|| {
            let entry = self.worker.catalog.resolve(path)?;
            if entry.attributes.directory() { return Err(CatalogError::InvalidPath); }
            let (parent, _) = path.split_name()?;
            self.selected = Some(FileSelection { path: parent.join(&entry.name)?, location: entry.location });
            Ok(entry)
        })();
        match result {
            Ok(entry) => WorkerReply::raw(Some(entry), 0),
            Err(error) => WorkerReply::catalog_error(None, error),
        }
    }

    fn selected_entry(&mut self) -> Result<Entry, CatalogError> {
        let file = self.selected.as_ref().ok_or(CatalogError::NotFound)?;
        let entry = self.worker.catalog.resolve(&file.path)?;
        if entry.location != file.location || entry.attributes.directory() {
            return Err(CatalogError::NotFound);
        }
        Ok(entry)
    }

    fn open_selected(&mut self) -> WorkerReply<()> {
        if self.reader.is_some() { return WorkerReply::catalog_error((), CatalogError::FileInUse); }
        match self.selected_entry().and_then(|entry| self.worker.files.open(self.worker.catalog.io(), entry, OpenMode::Read).map_err(CatalogError::File)) {
            Ok(handle) => {
                self.reader = Some(handle);
                WorkerReply::raw((), 0)
            }
            Err(error) => WorkerReply::catalog_error((), error),
        }
    }

    fn read_selected(&mut self, output: &mut [u8]) -> WorkerReply<u32> {
        match self.reader {
            Some(handle) => self.worker.read(handle, output),
            None => WorkerReply::file_error(0, FileError::InvalidHandle),
        }
    }

    fn close_read(&mut self) -> WorkerReply<u32> {
        match self.reader.take() {
            Some(handle) => self.worker.close(handle),
            None => WorkerReply::file_error(0, FileError::InvalidHandle),
        }
    }

    fn protect_selected(&mut self, protected: bool, cancelled: bool) -> WorkerReply<Option<Entry>> {
        if cancelled {
            return WorkerReply::file_error(None, FileError::Cancelled);
        }
        let result = (|| {
            let entry = self.selected_entry()?;
            // A dirty write handle could otherwise commit its stale attributes
            // over the completed protection change once this session ends.
            if self.worker.files.has_writer(&entry) { return Err(CatalogError::FileInUse); }
            self.worker.catalog.protect_entry(entry, protected)
        })();
        match result {
            Ok(entry) => WorkerReply::raw(Some(entry), 0),
            Err(error) => WorkerReply::catalog_error(None, error),
        }
    }
}

impl<I: SectorIo> Drop for PlaybackFileService<'_, '_, I> {
    fn drop(&mut self) {
        if let Some(handle) = self.reader.take() {
            self.worker.files.abandon_reader(handle);
        }
    }
}

fn is_dcim(path: &MediaPath) -> bool {
    matches!(path.units(), [68 | 100, 67 | 99, 73 | 105, 77 | 109])
}

fn numbered_directory(name: &EntryName) -> bool {
    let mut bytes = [0; 8];
    name.ascii(&mut bytes) == Ok(8)
        && matches!(bytes[0], b'1'..=b'9')
        && bytes[1..3].iter().all(u8::is_ascii_digit)
}

// Release is deliberately absent: the separate retained release request is not a
// flush/close, and the portable file engine has no established equivalent.
