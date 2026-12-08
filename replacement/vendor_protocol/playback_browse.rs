//! Portable single-directory JPEG browsing. The caller supplies a catalog directory and may
//! choose an initial frame; otherwise the final frame in catalog traversal order is selected.
//! The queue-4 consumer and source workspace classify and prepare requests for the retained
//! dispatcher; they do not identify a catalog directory or photo, or publish completion of
//! a protection write. Those joins, key events and stock DCF ordering are not established here.

use crate::filesystem_catalog::{Catalog, CatalogError, Entry, EntryFilter, EntryName, MediaPath, Pattern};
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
}
