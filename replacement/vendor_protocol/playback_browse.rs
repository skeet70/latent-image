//! Portable single-directory JPEG browsing. The caller supplies a catalog directory and may
//! choose an initial frame; otherwise the final frame in catalog traversal order is selected.
//! The queue-4 consumer and source workspace classify and prepare requests for the retained
//! dispatcher; they do not identify a catalog directory or photo, or publish completion of
//! a protection write. Those joins, key events and stock DCF ordering are not established here.

use crate::filesystem_catalog::{Catalog, CatalogError, Entry, EntryFilter, EntryName, MediaPath, Pattern};
use crate::filesystem_file_cpu::{CloseCompletion, FileCpu, FileError, FileHandle, OpenMode};
use crate::filesystem_runtime::SectorIo;
pub use crate::playback_navigation::Direction;

/// The cursor owns only the selected name, never file metadata or a second catalog.
pub struct PlaybackBrowse {
    directory: MediaPath,
    images: Pattern,
    selected: Option<EntryName>,
}

impl PlaybackBrowse {
    pub fn open<I: SectorIo>(catalog: &mut Catalog<'_, I>, directory: MediaPath,
        initial: Option<&EntryName>) -> Result<Self, CatalogError> {
        let mut browse = Self { directory, images: Pattern::parse("*.jpg")?, selected: None };
        if let Some(name) = initial {
            browse.select(catalog, name)?;
        } else {
            let mut scan = catalog.scan(&directory, browse.images, EntryFilter::Files)?;
            while let Some(entry) = scan.next()? {
                browse.selected = Some(entry.name);
            }
        }
        Ok(browse)
    }

    fn image<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>, name: &EntryName) -> Result<Entry, CatalogError> {
        let entry = catalog.resolve(&self.directory.join(name)?)?;
        if entry.attributes.directory() || !self.images.matches(&entry.name) {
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
        let mut scan = catalog.scan(&self.directory, self.images, EntryFilter::Files)?;
        let mut previous = None;
        let adjacent = loop {
            let Some(entry) = scan.next()? else { return Err(CatalogError::NotFound); };
            if entry.name == selected {
                break match direction {
                    Direction::Previous => previous,
                    Direction::Next => scan.next()?,
                };
            }
            if direction == Direction::Previous { previous = Some(entry); }
        };
        if let Some(entry) = &adjacent { self.selected = Some(entry.name); }
        Ok(adjacent)
    }

    /// Confirm protection without changing the browse cursor.
    pub fn protect_current<I: SectorIo>(&self, catalog: &mut Catalog<'_, I>, protected: bool) -> Result<Entry, CatalogError> {
        let name = self.selected.as_ref().ok_or(CatalogError::NotFound)?;
        catalog.set_file_protection(&self.directory.join(name)?, protected)
    }

    /// Borrow the selected frame, shared file table and catalog's sector provider until close.
    pub fn open_current<'a, I: SectorIo>(&'a self, catalog: &'a mut Catalog<'_, I>,
        files: &'a mut FileCpu) -> Result<PhotoReader<'a, I>, CatalogError> {
        let entry = self.current(catalog)?.ok_or(CatalogError::NotFound)?;
        let io = catalog.io();
        let handle = files.open(io, entry, OpenMode::Read).map_err(CatalogError::File)?;
        Ok(PhotoReader { files, io, handle: Some(handle) })
    }
}

/// The selected frame's read-only handle. Navigation resumes after the reader is closed.
pub struct PhotoReader<'a, I: SectorIo> {
    files: &'a mut FileCpu,
    io: &'a mut I,
    handle: Option<FileHandle>,
}

impl<I: SectorIo> PhotoReader<'_, I> {
    pub fn metadata(&self) -> Result<&Entry, FileError> {
        self.files.metadata(self.handle.unwrap())
    }

    /// Only bytes returned by a successful read are valid. EOF is `FileError::EndOfFile`.
    pub fn read(&mut self, output: &mut [u8]) -> Result<usize, FileError> {
        self.files.read(self.io, self.handle.unwrap(), output)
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
