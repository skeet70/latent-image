//! DCF object identity and photo traversal (JEITA CP-3461B §§2.1, 2.3,
//! 4.2 and 4.3.2). An eight-character extensionless basename is admitted
//! as an opaque host-policy member; only JPG/RAF admit photo parsing.
use super::BrowseKind;
use crate::{filesystem_catalog::{Catalog, CatalogError, Entry, EntryFilter, EntryName, MediaPath, Pattern},
    filesystem_runtime::SectorIo, filesystem_worker::SectorFileWorker, media_parser::MediaFormat,
    playback_navigation::Direction};

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct DcfObjectKey { directory: u16, file: u16 }
impl DcfObjectKey {
    pub fn new(directory: u16, file: u16) -> Option<Self> {
        ((100..=999).contains(&directory) && (1..=9999).contains(&file)).then_some(Self { directory, file })
    }
    pub const fn directory(self) -> u16 { self.directory }
    pub const fn file(self) -> u16 { self.file }
    pub fn from_photo_path(path: &MediaPath) -> Result<Self, DcfError> {
        let (directory, name) = path.split_name()?;
        let (dcim, folder) = directory.split_name()?;
        if !matches!(dcim.units(), [68 | 100, 67 | 99, 73 | 105, 77 | 109])
            || BrowseKind::Photos.format(&name).is_none() { return Err(DcfError::InvalidIdentity); }
        let (_, directory) = folder_name(&folder).ok_or(DcfError::InvalidIdentity)?;
        Self::new(directory, file_number(&name).ok_or(DcfError::InvalidIdentity)?).ok_or(DcfError::InvalidIdentity)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DcfError {
    Catalog(CatalogError), InvalidIdentity, AmbiguousDirectory(u16),
    AmbiguousObject(DcfObjectKey), NotPhotoMember,
}
impl From<CatalogError> for DcfError { fn from(error: CatalogError) -> Self { Self::Catalog(error) } }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ObjectProtection { Writable, ReadOnly, Mixed }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PhotoObject {
    pub key: DcfObjectKey,
    pub directory: MediaPath,
    pub members: u32,
    pub readable_members: u32,
    pub protection: ObjectProtection,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProtectionOutcome {
    Cancelled,
    Complete { confirmed: u32, protection: ObjectProtection },
    /// A failing per-file write/flush is not a rollback. The failing member
    /// might already have changed; inspect the fresh catalog state separately.
    Partial { confirmed: u32, failed: Option<MediaPath>, error: CatalogError,
        current: Result<ObjectProtection, DcfError> },
}

fn allowed(unit: u16) -> bool { matches!(unit, 48..=57 | 65..=90 | 95 | 97..=122) }
fn decimal(units: &[u16]) -> Option<u16> {
    units.iter().try_fold(0, |value, &unit| (48..=57).contains(&unit).then(|| value * 10 + unit - 48))
}
fn folder_name(name: &EntryName) -> Option<([u8; 8], u16)> {
    let mut bytes = [0; 8];
    if name.ascii(&mut bytes) != Ok(bytes.len()) || !name.units()[3..].iter().all(|&unit| allowed(unit)) { return None; }
    let directory = decimal(&name.units()[..3])?;
    (100..=999).contains(&directory).then_some((bytes, directory))
}
fn file_number(name: &EntryName) -> Option<u16> {
    let units = name.units();
    if units.len() < 8 || !units[..4].iter().all(|&unit| allowed(unit)) { return None; }
    // DCF extensions are exactly three identifying characters.
    if units.len() != 8 && (units.len() != 12 || units[8] != u16::from(b'.') || !units[9..].iter().all(|&unit| allowed(unit))) { return None; }
    let file = decimal(&units[4..8])?;
    (file != 0).then_some(file)
}

struct Folders { dcim: MediaPath, names: [[u8; 8]; 900] }
impl Folders {
    fn load<I: SectorIo>(catalog: &mut Catalog<'_, I>) -> Result<Self, DcfError> {
        let root = MediaPath::root(catalog.current_drive());
        let dcim = {
            let mut dcim = None;
            let mut scan = catalog.scan(&root, Pattern::all(), EntryFilter::All)?;
            while let Some(entry) = scan.next()? {
                if matches!(entry.name.units(), [68 | 100, 67 | 99, 73 | 105, 77 | 109]) {
                    if dcim.is_some() || !entry.attributes.directory() { return Err(DcfError::InvalidIdentity); }
                    dcim = Some(root.join(&entry.name)?);
                }
            }
            dcim.ok_or(CatalogError::NotFound)?
        };
        let mut names = [[0; 8]; 900];
        let mut scan = catalog.scan(&dcim, Pattern::all(), EntryFilter::Directories)?;
        while let Some(entry) = scan.next()? {
            let Some((name, directory)) = folder_name(&entry.name) else { continue; };
            let slot = &mut names[usize::from(directory - 100)];
            if slot[0] != 0 { return Err(DcfError::AmbiguousDirectory(directory)); }
            *slot = name;
        }
        Ok(Self { dcim, names })
    }
    fn path(&self, directory: u16) -> Option<MediaPath> {
        let bytes = &self.names[usize::from(directory - 100)];
        if bytes[0] == 0 { return None; }
        Some(self.dcim.join(&EntryName::parse(core::str::from_utf8(bytes).unwrap()).unwrap()).unwrap())
    }
}

fn member_number(entry: &Entry) -> Option<u16> {
    (!entry.attributes.directory()).then(|| file_number(&entry.name)).flatten()
}

/// A case-fold-colliding path in a corrupt directory is ambiguous.
fn summarize<I: SectorIo>(catalog: &mut Catalog<'_, I>, directory: MediaPath, key: DcfObjectKey,
    mut visit: impl FnMut(MediaPath, &Entry, Option<MediaFormat>) -> Result<(), DcfError>) -> Result<PhotoObject, DcfError> {
    let mut scan = catalog.scan(&directory, Pattern::all(), EntryFilter::Files)?;
    let (mut members, mut readable, mut readonly, mut jpeg, mut thumbnail) = (0, 0, 0, false, false);
    while let Some(entry) = scan.next()? {
        if member_number(&entry) != Some(key.file) { continue; }
        let path = directory.join(&entry.name)?;
        if scan.resolve(&path)?.location != entry.location { return Err(DcfError::AmbiguousObject(key)); }
        let format = BrowseKind::Photos.format(&entry.name);
        if format == Some(MediaFormat::Jpeg) {
            if jpeg || thumbnail { return Err(DcfError::AmbiguousObject(key)); }
            jpeg = true;
        }
        if matches!(entry.name.units(), [.., 46, 84 | 116, 72 | 104, 77 | 109]) {
            if jpeg || thumbnail { return Err(DcfError::AmbiguousObject(key)); }
            thumbnail = true;
        }
        members += 1;
        readable += u32::from(format.is_some());
        readonly += u32::from(entry.attributes.readonly());
        visit(path, &entry, format)?;
    }
    if readable == 0 { return Err(CatalogError::NotFound.into()); }
    let protection = match readonly {
        0 => ObjectProtection::Writable,
        count if count == members => ObjectProtection::ReadOnly,
        _ => ObjectProtection::Mixed,
    };
    Ok(PhotoObject { key, directory, members, readable_members: readable, protection })
}

fn object<I: SectorIo>(catalog: &mut Catalog<'_, I>, folders: &Folders, key: DcfObjectKey,
    visit: impl FnMut(MediaPath, &Entry, Option<MediaFormat>) -> Result<(), DcfError>) -> Result<PhotoObject, DcfError> {
    summarize(catalog, folders.path(key.directory).ok_or(CatalogError::NotFound)?, key, visit)
}
const fn no_visit(_: MediaPath, _: &Entry, _: Option<MediaFormat>) -> Result<(), DcfError> { Ok(()) }

fn adjacent<I: SectorIo>(catalog: &mut Catalog<'_, I>, folders: &Folders, anchor: Option<DcfObjectKey>,
    direction: Direction) -> Result<Option<PhotoObject>, DcfError> {
    for offset in 0..900 {
        let directory = match direction { Direction::Previous => 999 - offset, Direction::Next => 100 + offset };
        if anchor.is_some_and(|key| match direction { Direction::Previous => directory > key.directory, Direction::Next => directory < key.directory }) { continue; }
        let Some(path) = folders.path(directory) else { continue; };
        let mut candidate = None;
        {
            let mut scan = catalog.scan(&path, Pattern::all(), EntryFilter::Files)?;
            while let Some(entry) = scan.next()? {
                if BrowseKind::Photos.format(&entry.name).is_none() { continue; }
                let Some(file) = member_number(&entry) else { continue; };
                let key = DcfObjectKey { directory, file };
                let eligible = anchor.is_none_or(|anchor| match direction { Direction::Previous => key < anchor, Direction::Next => key > anchor });
                if eligible && candidate.is_none_or(|other| match direction { Direction::Previous => key > other, Direction::Next => key < other }) {
                    candidate = Some(key);
                }
            }
        }
        if let Some(key) = candidate { return summarize(catalog, path, key, no_visit).map(Some); }
    }
    Ok(None)
}

pub(super) fn begin<I: SectorIo>(catalog: &mut Catalog<'_, I>, selected: &mut Option<DcfObjectKey>) -> Result<(), DcfError> {
    let folders = Folders::load(catalog)?;
    match *selected {
        Some(key) => { object(catalog, &folders, key, no_visit)?; }
        None => { *selected = adjacent(catalog, &folders, None, Direction::Previous)?.map(|object| object.key); }
    }
    Ok(())
}
pub(super) fn current<I: SectorIo>(catalog: &mut Catalog<'_, I>, selected: Option<DcfObjectKey>) -> Result<Option<PhotoObject>, DcfError> {
    let Some(key) = selected else { return Ok(None); };
    let folders = Folders::load(catalog)?;
    object(catalog, &folders, key, no_visit).map(Some)
}
pub(super) fn step<I: SectorIo>(catalog: &mut Catalog<'_, I>, selected: &mut Option<DcfObjectKey>, direction: Direction) -> Result<Option<PhotoObject>, DcfError> {
    let Some(key) = *selected else { return Ok(None); };
    let folders = Folders::load(catalog)?;
    object(catalog, &folders, key, no_visit)?;
    let next = adjacent(catalog, &folders, Some(key), direction)?;
    if let Some(object) = next { *selected = Some(object.key); }
    Ok(next)
}

pub(super) fn visit_members<I: SectorIo>(catalog: &mut Catalog<'_, I>, selected: Option<DcfObjectKey>,
    mut visit: impl FnMut(MediaPath, &Entry, Option<MediaFormat>)) -> Result<(), DcfError> {
    let key = selected.ok_or(CatalogError::NotFound)?;
    let folders = Folders::load(catalog)?;
    object(catalog, &folders, key, |path, entry, format| { visit(path, entry, format); Ok(()) })?;
    Ok(())
}
pub(super) fn photo_member_path<I: SectorIo>(catalog: &mut Catalog<'_, I>, selected: Option<DcfObjectKey>, requested: &MediaPath) -> Result<MediaPath, DcfError> {
    let mut found = None;
    visit_members(catalog, selected, |path, _, format| {
        if format.is_some() && path.equivalent(requested) { found = Some(path); }
    })?;
    found.ok_or(DcfError::NotPhotoMember)
}

pub(super) fn protect<I: SectorIo>(worker: &mut SectorFileWorker<'_, I>, selected: Option<DcfObjectKey>,
    protected: bool, cancelled: bool) -> Result<ProtectionOutcome, DcfError> {
    if cancelled { return Ok(ProtectionOutcome::Cancelled); }
    let key = selected.ok_or(CatalogError::NotFound)?;
    let (catalog, files) = worker.file_context();
    let folders = Folders::load(catalog)?;
    let object = object(catalog, &folders, key, |_, entry, _| {
        // Open writers may publish cached flags.
        if files.has_writer(entry) { return Err(CatalogError::FileInUse.into()); }
        Ok(())
    })?;
    let mut confirmed = 0;
    let failure = {
        let mut scan = catalog.scan(&object.directory, Pattern::all(), EntryFilter::Files)?;
        loop {
            let entry = match scan.next() {
                Ok(Some(entry)) => entry,
                Ok(None) => break (confirmed != object.members).then_some((None, CatalogError::CorruptEntry)),
                Err(error) => break Some((None, error)),
            };
            if member_number(&entry) != Some(key.file) { continue; }
            // Attribute-only writes preserve the exclusive worker's scan.
            if let Err(error) = scan.protect_entry(entry, protected) {
                break Some((Some(object.directory.join(&entry.name)?), error));
            }
            confirmed += 1;
        }
    };
    if let Some((failed, error)) = failure {
        let current = current(catalog, Some(key)).and_then(|object| Ok(object.ok_or(CatalogError::NotFound)?.protection));
        return Ok(ProtectionOutcome::Partial { confirmed, failed, error, current });
    }
    Ok(ProtectionOutcome::Complete { confirmed, protection: if protected { ObjectProtection::ReadOnly } else { ObjectProtection::Writable } })
}
