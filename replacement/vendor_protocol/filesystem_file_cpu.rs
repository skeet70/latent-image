//! Sector-backed file lifetime and data operations for X-M1 1.50.
//! Source pin: 55436fc85c0560dd252b0410af6f2427fe198cd3.

use crate::filesystem_catalog::{self, Entry};
use crate::filesystem_format::{Cluster, FatKind, FormatError, Layout, Sector};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_tables::{edit_tables, end_of_chain, entry_in_both, read_equal, TableEdit, TableError, TablePages};
use core::num::NonZeroU32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileHandle(NonZeroU32);
impl FileHandle {
    pub const fn from_raw(raw: u32) -> Option<Self> {
        match NonZeroU32::new(raw) { Some(value) => Some(Self(value)), None => None }
    }
    pub const fn raw(self) -> u32 { self.0.get() }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenMode { Read, Write, Append }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeekFrom { Start(u64), Current(i64), End(i64) }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FileError {
    InvalidHandle, TooManyOpenFiles, ReadOnly, WrongMode, EmptyTransfer,
    EndOfFile, InvalidSeek, Cancelled, NoSpace, Read, Write, Chain,
    Metadata, Flush, InvalidGeometry, Device(FormatError),
    /// `CopiesDiffer`: the card needs a check on a computer.
    Table(TableError),
}
impl FileError {
    pub const fn status(self) -> u32 {
        match self {
            Self::InvalidHandle => 13, Self::TooManyOpenFiles => 3,
            Self::ReadOnly => 17, Self::WrongMode => 36, Self::EmptyTransfer => 35,
            Self::EndOfFile => 37, Self::InvalidSeek => 31, Self::Cancelled => 22,
            Self::NoSpace => 32, Self::Read => 15, Self::Write => 16,
            Self::Chain => 38, Self::Metadata => 12, Self::Flush => 39,
            Self::InvalidGeometry => 19, Self::Device(error) => error.status(),
            Self::Table(TableError::CopiesDiffer) => 40, Self::Table(_) => 38,
        }
    }
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CloseCompletion { pub handle: FileHandle, pub status: u32 }
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CloseOptions {
    pub final_size: Option<u64>,
    pub modified: Option<crate::filesystem_catalog::FatTimestamp>,
}
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FileStat { pub bytes: u64, pub position: u64, pub first_cluster: Cluster, pub mode: OpenMode }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct WriteOutcome { pub bytes: usize, pub error: Option<FileError> }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExfatAllocation { pub bitmap_first: Cluster, pub bitmap_bytes: u64 }

pub struct FileCancellation(core::sync::atomic::AtomicBool);
impl Default for FileCancellation { fn default() -> Self { Self::new() } }
impl FileCancellation {
    pub const fn new() -> Self { Self(core::sync::atomic::AtomicBool::new(false)) }
    pub fn cancel(&self) { self.0.store(true, core::sync::atomic::Ordering::Release); }
    fn checkpoint(&self) -> Result<(), FileError> {
        if self.0.load(core::sync::atomic::Ordering::Acquire) { Err(FileError::Cancelled) } else { Ok(()) }
    }
}

fn validate(layout: &Layout, io: &impl SectorIo) -> Result<(), FileError> {
    if !matches!(layout.sector_bytes, 512 | 2048) || layout.sector_bytes != io.sector_bytes()
        || layout.cluster_sectors == 0 || layout.clusters == 0 || layout.clusters > u32::MAX - 2 {
        return Err(FileError::InvalidGeometry);
    }
    Ok(())
}
fn valid_cluster(layout: &Layout, cluster: Cluster) -> bool {
    cluster.0 >= 2 && cluster.0 - 2 < layout.clusters
}
pub(crate) fn fat_address(layout: &Layout, cluster: Cluster) -> Result<(u64, usize), FileError> {
    if !valid_cluster(layout, cluster) { return Err(FileError::Chain); }
    Ok(match layout.kind {
        FatKind::Fat12 => (u64::from(cluster.0) * 3 / 2, 2),
        FatKind::Fat16 => (u64::from(cluster.0) * 2, 2),
        FatKind::Fat32 | FatKind::ExFat => (u64::from(cluster.0) * 4, 4),
    })
}
struct SectorCache { sector: Option<Sector>, bytes: [u8; 2048] }
impl SectorCache {
    fn new() -> Self { Self { sector: None, bytes: [0; 2048] } }
    fn byte(&mut self, io: &mut impl SectorIo, layout: &Layout, sector: Sector, offset: usize) -> Result<u8, FileError> {
        if self.sector != Some(sector) {
            io.read(sector, &mut self.bytes[..usize::from(layout.sector_bytes)]).map_err(|_| FileError::Chain)?;
            self.sector = Some(sector);
        }
        Ok(self.bytes[offset])
    }
}
fn fat_raw(io: &mut impl SectorIo, layout: &Layout, cluster: Cluster, cache: &mut SectorCache) -> Result<u32, FileError> {
    let (address, width) = fat_address(layout, cluster)?;
    let mut encoded = [0; 4];
    let bytes = u64::from(layout.sector_bytes);
    for (index, byte) in encoded[..width].iter_mut().enumerate() {
        let at = address + index as u64;
        let page = u32::try_from(at / bytes).map_err(|_| FileError::Chain)?;
        if page >= layout.fat_sectors.0 { return Err(FileError::Chain); }
        let sector = Sector(layout.fat_start.0.checked_add(page).ok_or(FileError::Chain)?);
        *byte = cache.byte(io, layout, sector, (at % bytes) as usize)?;
    }
    let value = u32::from_le_bytes(encoded);
    Ok(match layout.kind {
        FatKind::Fat12 if cluster.0 & 1 != 0 => (value >> 4) & 0xfff,
        FatKind::Fat12 => value & 0xfff,
        FatKind::Fat32 => value & 0x0fff_ffff,
        _ => value,
    })
}

pub fn set_fat_entry(io: &mut impl SectorIo, layout: &Layout, cluster: Cluster, value: u32) -> Result<(), FileError> {
    validate(layout, io)?;
    let mut pages = TablePages::new();
    let from = entry_in_both(io, layout, cluster, &mut pages).map_err(FileError::Table)?;
    edit_tables(io, layout, &[TableEdit { cluster, from, value }], &mut pages).map_err(FileError::Table)
}
fn chain_at(io: &mut impl SectorIo, layout: &Layout, first: Cluster, index: u64, contiguous: bool) -> Result<Cluster, FileError> {
    if index >= u64::from(layout.clusters) || !valid_cluster(layout, first) { return Err(FileError::Chain); }
    if contiguous {
        let cluster = Cluster(first.0.checked_add(index as u32).ok_or(FileError::Chain)?);
        return if valid_cluster(layout, cluster) { Ok(cluster) } else { Err(FileError::Chain) };
    }
    let mut cluster = first;
    for _ in 0..index {
        cluster = filesystem_catalog::next_cluster(io, layout, cluster).map_err(|_| FileError::Chain)?.ok_or(FileError::Chain)?;
    }
    Ok(cluster)
}
fn bitmap_address(io: &mut impl SectorIo, layout: &Layout, bitmap: ExfatAllocation, cluster: Cluster) -> Result<(Sector, usize, u8), FileError> {
    if !valid_cluster(layout, cluster) { return Err(FileError::Chain); }
    let bit = u64::from(cluster.0 - 2);
    let offset = bit / 8;
    if offset >= bitmap.bitmap_bytes { return Err(FileError::Chain); }
    let cluster_bytes = u64::from(layout.sector_bytes) * u64::from(layout.cluster_sectors);
    let page_cluster = chain_at(io, layout, bitmap.bitmap_first, offset / cluster_bytes, false)?;
    let start = filesystem_catalog::cluster_sector(layout, page_cluster).map_err(|_| FileError::Chain)?;
    let sector = start.0.checked_add(((offset % cluster_bytes) / u64::from(layout.sector_bytes)) as u32).ok_or(FileError::Chain)?;
    Ok((Sector(sector), (offset % u64::from(layout.sector_bytes)) as usize, 1 << (bit % 8)))
}
struct AllocationScan {
    cache: SectorCache,
    bitmap_cluster: Option<(u64, Cluster)>,
    pages: TablePages,
    /// The table sector compared last, and whether it may be written.
    compared: Option<(u32, bool)>,
    /// Why the volume has fewer free clusters than table 1 says.
    closed: Option<TableError>,
}
impl AllocationScan {
    fn new() -> Self { Self { cache: SectorCache::new(), bitmap_cluster: None, pages: TablePages::new(), compared: None, closed: None } }
    fn no_space(&self) -> FileError { self.closed.map_or(FileError::NoSpace, FileError::Table) }
    /// Whether both copies of the table sectors that hold the entry are equal.
    fn open(&mut self, io: &mut impl SectorIo, layout: &Layout, cluster: Cluster) -> Result<bool, FileError> {
        let (address, width) = fat_address(layout, cluster)?;
        let page = |at: u64| (at / u64::from(layout.sector_bytes)) as u32;
        for page in page(address)..=page(address + width as u64 - 1) {
            if self.compared.is_none_or(|(compared, _)| compared != page) {
                let result = read_equal(io, layout, page, &mut self.pages);
                self.closed = self.closed.or(result.err());
                self.compared = Some((page, result.is_ok()));
            }
            if self.compared == Some((page, false)) { return Ok(false); }
        }
        Ok(true)
    }
    fn occupied(&mut self, io: &mut impl SectorIo, layout: &Layout, bitmap: Option<ExfatAllocation>, cluster: Cluster) -> Result<bool, FileError> {
        if layout.kind != FatKind::ExFat {
            return Ok(fat_raw(io, layout, cluster, &mut self.cache)? != 0 || !self.open(io, layout, cluster)?);
        }
        let bitmap = bitmap.ok_or(FileError::InvalidGeometry)?;
        let bit = u64::from(cluster.0 - 2);
        let offset = bit / 8;
        if offset >= bitmap.bitmap_bytes { return Err(FileError::Chain); }
        let cluster_bytes = u64::from(layout.sector_bytes) * u64::from(layout.cluster_sectors);
        let target = offset / cluster_bytes;
        let (prior, first) = match self.bitmap_cluster {
            Some((index, first)) if index <= target => (index, first),
            _ => (0, bitmap.bitmap_first),
        };
        let current = chain_at(io, layout, first, target - prior, false)?;
        self.bitmap_cluster = Some((target, current));
        let first_sector = filesystem_catalog::cluster_sector(layout, current).map_err(|_| FileError::Chain)?;
        let page = (offset % cluster_bytes) / u64::from(layout.sector_bytes);
        let sector = Sector(first_sector.0.checked_add(page as u32).ok_or(FileError::Chain)?);
        let byte = self.cache.byte(io, layout, sector, (offset % u64::from(layout.sector_bytes)) as usize)?;
        Ok(byte & (1 << (bit % 8)) != 0)
    }
}
fn bitmap_set(io: &mut impl SectorIo, layout: &Layout, bitmap: ExfatAllocation, cluster: Cluster, allocated: bool) -> Result<(), FileError> {
    let (sector, offset, mask) = bitmap_address(io, layout, bitmap, cluster)?;
    let mut cache = [0; 2048];
    let bytes = usize::from(layout.sector_bytes);
    io.read(sector, &mut cache[..bytes]).map_err(|_| FileError::Chain)?;
    if allocated { cache[offset] |= mask; } else { cache[offset] &= !mask; }
    io.write(sector, &cache[..bytes]).map_err(|_| FileError::Chain)
}

pub fn allocate_cluster(io: &mut impl SectorIo, layout: &Layout, bitmap: Option<ExfatAllocation>, after: Option<Cluster>) -> Result<Cluster, FileError> {
    validate(layout, io)?;
    if let Some(previous) = after { entry_in_both(io, layout, previous, &mut TablePages::new()).map_err(FileError::Table)?; }
    let mut scan = AllocationScan::new();
    for index in 0..layout.clusters {
        let candidate = Cluster(2 + index);
        let allocated = scan.occupied(io, layout, bitmap, candidate)?;
        if allocated { continue; }
        let zero = [0; 2048];
        let start = filesystem_catalog::cluster_sector(layout, candidate).map_err(|_| FileError::Chain)?;
        for page in 0..u32::from(layout.cluster_sectors) {
            io.write(Sector(start.0.checked_add(page).ok_or(FileError::Chain)?), &zero[..usize::from(layout.sector_bytes)]).map_err(|_| FileError::Write)?;
        }
        io.flush().map_err(|_| FileError::Flush)?;
        set_fat_entry(io, layout, candidate, end_of_chain(layout))?;
        if layout.kind == FatKind::ExFat { bitmap_set(io, layout, bitmap.ok_or(FileError::InvalidGeometry)?, candidate, true)?; }
        if let Some(previous) = after { set_fat_entry(io, layout, previous, candidate.0)?; }
        return Ok(candidate);
    }
    Err(scan.no_space())
}

/// Entries freed with one write of a table sector.
const RELEASE_BATCH: usize = 32;

pub fn release_chain(io: &mut impl SectorIo, layout: &Layout, bitmap: Option<ExfatAllocation>, first: Cluster, bytes: u64, contiguous: bool) -> Result<(), FileError> {
    validate(layout, io)?;
    if first.0 == 0 { return Ok(()); }
    let cluster_bytes = u64::from(layout.sector_bytes) * u64::from(layout.cluster_sectors);
    let count = bytes / cluster_bytes + u64::from(bytes % cluster_bytes != 0);
    let page = |cluster| fat_address(layout, cluster).map(|(address, _)| address / u64::from(layout.sector_bytes));
    let mut pages = TablePages::new();
    let mut batch = [TableEdit { cluster: Cluster(0), from: 0, value: 0 }; RELEASE_BATCH];
    let mut held = 0;
    let mut cluster = first;
    for index in 0..layout.clusters {
        if !valid_cluster(layout, cluster) { return Err(FileError::Chain); }
        let next = if contiguous {
            if u64::from(index) + 1 >= count { None } else { Some(Cluster(cluster.0.checked_add(1).ok_or(FileError::Chain)?)) }
        } else { filesystem_catalog::next_cluster(io, layout, cluster).map_err(|_| FileError::Chain)? };
        batch[held] = TableEdit { cluster, from: entry_in_both(io, layout, cluster, &mut pages).map_err(FileError::Table)?, value: 0 };
        held += 1;
        let stays = match next { Some(next) => held < RELEASE_BATCH && page(next)? == page(cluster)?, None => false };
        if !stays {
            edit_tables(io, layout, &batch[..held], &mut pages).map_err(FileError::Table)?;
            if layout.kind == FatKind::ExFat {
                for edit in &batch[..held] { bitmap_set(io, layout, bitmap.ok_or(FileError::InvalidGeometry)?, edit.cluster, false)?; }
            }
            held = 0;
        }
        match next { Some(value) => cluster = value, None => return Ok(()) }
    }
    Err(FileError::Chain)
}

struct OpenFile {
    handle: FileHandle,
    entry: Entry,
    mode: OpenMode,
    position: u64,
    allocated_bytes: u64,
    pending: bool,
    dirty: bool,
    cluster: Option<(u64, Cluster)>,
}

/// Reads one file at a time without a handle table.
pub struct FileReader { layout: Option<Layout>, file: OpenFile }
impl Default for FileReader { fn default() -> Self { Self::new() } }
impl FileReader {
    pub const fn new() -> Self {
        Self { layout: None, file: OpenFile { handle: FileHandle(NonZeroU32::MIN), entry: Entry::EMPTY, mode: OpenMode::Read,
            position: 0, allocated_bytes: 0, pending: false, dirty: false, cluster: None } }
    }
    pub fn open(&mut self, layout: &Layout, entry: &Entry) -> Result<(), FileError> {
        self.layout = None;
        check_entry(layout, entry)?;
        self.file.entry = *entry;
        self.file.position = 0;
        self.file.cluster = None;
        self.layout = Some(*layout);
        Ok(())
    }
    pub fn seek(&mut self, io: &mut impl SectorIo, from: SeekFrom) -> Result<u64, FileError> {
        let layout = self.layout.as_ref().ok_or(FileError::InvalidHandle)?;
        validate(layout, io)?;
        seek_file(io, layout, &mut self.file, from)
    }
    pub fn read(&mut self, io: &mut impl SectorIo, output: &mut [u8], cancellation: &FileCancellation) -> Result<usize, FileError> {
        let layout = self.layout.as_ref().ok_or(FileError::InvalidHandle)?;
        validate(layout, io)?;
        if output.is_empty() { return Err(FileError::EmptyTransfer); }
        read_file(io, layout, &mut self.file, output, cancellation)
    }
}

fn check_entry(layout: &Layout, entry: &Entry) -> Result<(), FileError> {
    if entry.attributes.directory() { return Err(FileError::WrongMode); }
    if entry.size.0 > u64::from(u32::MAX) { return Err(FileError::NoSpace); }
    if entry.valid_size.0 > entry.size.0 { return Err(FileError::Chain); }
    if entry.size.0 != 0 && !valid_cluster(layout, entry.first_cluster) { return Err(FileError::Chain); }
    Ok(())
}
fn seek_file(io: &mut impl SectorIo, layout: &Layout, file: &mut OpenFile, from: SeekFrom) -> Result<u64, FileError> {
    let end = file.entry.size.0;
    let target = match from {
        SeekFrom::Start(position) => Some(position),
        SeekFrom::Current(delta) => file.position.checked_add_signed(delta),
        SeekFrom::End(delta) if delta <= 0 => end.checked_add_signed(delta),
        SeekFrom::End(_) => None,
    }.filter(|position| *position <= end).ok_or(FileError::InvalidSeek)?;
    if target < end {
        file_cluster(io, layout, file, target)?;
    }
    file.position = target;
    Ok(target)
}
fn read_file(io: &mut impl SectorIo, layout: &Layout, file: &mut OpenFile, output: &mut [u8], cancellation: &FileCancellation) -> Result<usize, FileError> {
    if file.mode == OpenMode::Write { return Err(FileError::WrongMode); }
    if file.pending { return Err(FileError::Cancelled); }
    if file.position >= file.entry.size.0 { return Err(FileError::EndOfFile); }
    let requested = output.len().min((file.entry.size.0 - file.position) as usize);
    let original = file.position;
    if let Err(error) = read_data(io, layout, file, &mut output[..requested], cancellation) {
        file.position = original;
        file.cluster = None;
        return Err(error);
    }
    Ok(requested)
}

/// Bounds the time to a cancellation.
const RUN_SECTORS: u64 = 128;

pub struct FileCpu {
    layout: Layout,
    bitmap: Option<ExfatAllocation>,
    files: [Option<OpenFile>; 16],
    generation: u32,
    write_state: crate::filesystem_format::WriteState,
}
impl FileCpu {
    pub fn new(layout: Layout, bitmap: Option<ExfatAllocation>) -> Result<Self, FileError> {
        if !matches!(layout.sector_bytes, 512 | 2048) || layout.cluster_sectors == 0
            || layout.clusters == 0 || (layout.kind == FatKind::ExFat && bitmap.is_none()) {
            return Err(FileError::InvalidGeometry);
        }
        Ok(Self { layout, bitmap, files: core::array::from_fn(|_| None), generation: 0,
            write_state: crate::filesystem_format::WriteState(0) })
    }
    pub fn set_write_state(&mut self, state: crate::filesystem_format::WriteState) { self.write_state = state; }
    fn slot(&self, handle: FileHandle) -> Result<usize, FileError> {
        self.files.iter().position(|file| file.as_ref().is_some_and(|file| file.handle == handle)).ok_or(FileError::InvalidHandle)
    }
    pub fn open(&mut self, io: &mut impl SectorIo, mut entry: Entry, mode: OpenMode) -> Result<FileHandle, FileError> {
        validate(&self.layout, io)?;
        if self.write_state.0 & 1 != 0 { return Err(FileError::Device(FormatError::Device(1))); }
        if mode != OpenMode::Read && !entry.attributes.directory() && (entry.attributes.readonly() || self.write_state.0 & 0x10 != 0) {
            return Err(FileError::ReadOnly);
        }
        check_entry(&self.layout, &entry)?;
        let slot = self.files.iter().position(Option::is_none).ok_or(FileError::TooManyOpenFiles)?;
        if self.files.iter().flatten().any(|file| file.entry.location == entry.location
            && (file.mode != OpenMode::Read || mode != OpenMode::Read)) {
            return Err(FileError::WrongMode);
        }
        if mode == OpenMode::Write {
            release_chain(io, &self.layout, self.bitmap, entry.first_cluster, entry.size.0, entry.contiguous)?;
            entry.first_cluster = Cluster(0);
            entry.size.0 = 0;
            entry.valid_size.0 = 0;
            entry.contiguous = false;
            entry.attributes.0 |= 0x20;
            filesystem_catalog::commit_file(io, &self.layout, &entry).map_err(|_| FileError::Metadata)?;
        }
        let handle = loop {
            self.generation = self.generation.wrapping_add(1);
            if let Some(handle) = FileHandle::from_raw(self.generation) {
                if self.files.iter().flatten().all(|file| file.handle != handle) { break handle; }
            }
        };
        let cluster_bytes = u64::from(self.layout.sector_bytes) * u64::from(self.layout.cluster_sectors);
        let allocated_bytes = entry.size.0.div_ceil(cluster_bytes) * cluster_bytes;
        self.files[slot] = Some(OpenFile { handle, entry, mode,
            position: if mode == OpenMode::Append { entry.size.0 } else { 0 },
            allocated_bytes, pending: false, dirty: mode == OpenMode::Write,
            cluster: None });
        Ok(handle)
    }
    pub fn stat(&self, handle: FileHandle) -> Result<FileStat, FileError> {
        let file = self.files[self.slot(handle)?].as_ref().ok_or(FileError::InvalidHandle)?;
        Ok(FileStat { bytes: file.entry.size.0, position: file.position, first_cluster: file.entry.first_cluster, mode: file.mode })
    }
    pub fn metadata(&self, handle: FileHandle) -> Result<&Entry, FileError> {
        let file = self.files[self.slot(handle)?].as_ref().ok_or(FileError::InvalidHandle)?;
        Ok(&file.entry)
    }
    pub fn cancel(&mut self, handle: FileHandle) -> Result<(), FileError> {
        let slot = self.slot(handle)?;
        self.files[slot].as_mut().ok_or(FileError::InvalidHandle)?.pending = true;
        Ok(())
    }
    pub fn seek(&mut self, io: &mut impl SectorIo, handle: FileHandle, from: SeekFrom) -> Result<u64, FileError> {
        validate(&self.layout, io)?;
        let slot = self.slot(handle)?;
        let file = self.files[slot].as_mut().ok_or(FileError::InvalidHandle)?;
        seek_file(io, &self.layout, file, from)
    }
    pub fn read(&mut self, io: &mut impl SectorIo, handle: FileHandle, output: &mut [u8]) -> Result<usize, FileError> {
        self.read_controlled(io, handle, output, &FileCancellation::new())
    }
    pub fn read_controlled(&mut self, io: &mut impl SectorIo, handle: FileHandle, output: &mut [u8], cancellation: &FileCancellation) -> Result<usize, FileError> {
        validate(&self.layout, io)?;
        if output.is_empty() { return Err(FileError::EmptyTransfer); }
        let slot = self.slot(handle)?;
        let file = self.files[slot].as_mut().ok_or(FileError::InvalidHandle)?;
        read_file(io, &self.layout, file, output, cancellation)
    }
    pub fn write(&mut self, io: &mut impl SectorIo, handle: FileHandle, input: &[u8]) -> WriteOutcome {
        self.write_controlled(io, handle, input, &FileCancellation::new())
    }
    pub fn write_controlled(&mut self, io: &mut impl SectorIo, handle: FileHandle, input: &[u8], cancellation: &FileCancellation) -> WriteOutcome {
        let mut outcome = WriteOutcome { bytes: 0, error: None };
        let result = (|| {
            validate(&self.layout, io)?;
            if input.is_empty() { return Err(FileError::EmptyTransfer); }
            let slot = self.slot(handle)?;
            let file = self.files[slot].as_mut().ok_or(FileError::InvalidHandle)?;
            if file.mode == OpenMode::Read { return Err(FileError::WrongMode); }
            if self.write_state.0 & 0x11 != 0 { return Err(FileError::ReadOnly); }
            if file.pending { return Err(FileError::Cancelled); }
            cancellation.checkpoint()?;
            let end = file.position.checked_add(input.len() as u64).filter(|end| *end <= u64::from(u32::MAX)).ok_or(FileError::NoSpace)?;
            let cluster_bytes = u64::from(self.layout.sector_bytes) * u64::from(self.layout.cluster_sectors);
            let needed = end.div_ceil(cluster_bytes).saturating_sub(file.allocated_bytes / cluster_bytes);
            if needed != 0 {
                let mut free = 0;
                let mut scan = AllocationScan::new();
                for index in 0..self.layout.clusters {
                    cancellation.checkpoint()?;
                    let cluster = Cluster(index + 2);
                    let used = scan.occupied(io, &self.layout, self.bitmap, cluster)?;
                    if !used { free += 1; if free == needed { break; } }
                }
                if free < needed { return Err(scan.no_space()); }
            }
            write_data(io, &self.layout, self.bitmap, file, input, &mut outcome.bytes, cancellation)
        })();
        outcome.error = result.err();
        outcome
    }
    pub fn flush(&mut self, io: &mut impl SectorIo, handle: FileHandle) -> Result<(), FileError> {
        validate(&self.layout, io)?;
        let slot = self.slot(handle)?;
        let file = self.files[slot].as_mut().ok_or(FileError::InvalidHandle)?;
        io.flush().map_err(|_| FileError::Flush)?;
        if file.dirty {
            filesystem_catalog::commit_file(io, &self.layout, &file.entry).map_err(|_| FileError::Metadata)?;
            io.flush().map_err(|_| FileError::Flush)?;
            file.dirty = false;
        }
        Ok(())
    }
    pub fn close(&mut self, io: &mut impl SectorIo, handle: FileHandle) -> Result<CloseCompletion, FileError> {
        self.close_with_options(io, handle, CloseOptions::default())
    }
    pub fn close_with_options(&mut self, io: &mut impl SectorIo, handle: FileHandle, options: CloseOptions) -> Result<CloseCompletion, FileError> {
        let slot = self.slot(handle)?;
        let mut file = self.files[slot].take().ok_or(FileError::InvalidHandle)?;
        validate(&self.layout, io)?;
        io.flush().map_err(|_| FileError::Flush)?;
        if let Some(bytes) = options.final_size {
            if file.mode == OpenMode::Read || bytes > file.entry.size.0 { return Err(FileError::InvalidSeek); }
            truncate_file(io, &self.layout, self.bitmap, &mut file, bytes)?;
        }
        if let Some(timestamp) = options.modified {
            if file.mode != OpenMode::Read { file.entry.modified = timestamp; file.dirty = true; }
        }
        if file.dirty {
            filesystem_catalog::commit_file(io, &self.layout, &file.entry).map_err(|_| FileError::Metadata)?;
            io.flush().map_err(|_| FileError::Flush)?;
        }
        Ok(CloseCompletion { handle, status: 0 })
    }
}

fn file_cluster(io: &mut impl SectorIo, layout: &Layout, file: &mut OpenFile, position: u64) -> Result<Cluster, FileError> {
    let cluster_bytes = u64::from(layout.sector_bytes) * u64::from(layout.cluster_sectors);
    let target = position / cluster_bytes;
    let (index, first) = match file.cluster {
        Some((index, cluster)) if index <= target => (index, cluster),
        _ => (0, file.entry.first_cluster),
    };
    let cluster = chain_at(io, layout, first, target - index, file.entry.contiguous)?;
    file.cluster = Some((target, cluster));
    Ok(cluster)
}
fn data_sector(io: &mut impl SectorIo, layout: &Layout, file: &mut OpenFile) -> Result<Sector, FileError> {
    let position = file.position;
    let cluster = file_cluster(io, layout, file, position)?;
    let first = filesystem_catalog::cluster_sector(layout, cluster).map_err(|_| FileError::Chain)?;
    let page = (file.position / u64::from(layout.sector_bytes)) % u64::from(layout.cluster_sectors);
    Ok(Sector(first.0.checked_add(page as u32).ok_or(FileError::Chain)?))
}
fn read_data(io: &mut impl SectorIo, layout: &Layout, file: &mut OpenFile, output: &mut [u8], cancellation: &FileCancellation) -> Result<(), FileError> {
    let bytes = usize::from(layout.sector_bytes);
    let mut done = 0;
    while done < output.len() {
        if file.pending { return Err(FileError::Cancelled); }
        cancellation.checkpoint()?;
        if file.position >= file.entry.valid_size.0 {
            output[done..].fill(0);
            file.position += (output.len() - done) as u64;
            return Ok(());
        }
        let sector = data_sector(io, layout, file).map_err(|_| FileError::Read)?;
        let offset = (file.position % bytes as u64) as usize;
        let wanted = ((output.len() - done) as u64).min(file.entry.valid_size.0 - file.position);
        let page = file.position / bytes as u64 % u64::from(layout.cluster_sectors);
        let run = (wanted / bytes as u64).min(u64::from(layout.cluster_sectors) - page).min(RUN_SECTORS) as usize;
        let count = if offset == 0 && run != 0 { run * bytes } else { (bytes - offset).min(wanted as usize) };
        let part = &mut output[done..done + count];
        if offset == 0 && run != 0 { io.read_run(sector, part) } else { io.read_bytes(sector, offset, part) }.map_err(|_| FileError::Read)?;
        file.position += count as u64;
        done += count;
    }
    Ok(())
}
fn extend_file(io: &mut impl SectorIo, layout: &Layout, bitmap: Option<ExfatAllocation>, file: &mut OpenFile) -> Result<(), FileError> {
    let cluster_bytes = u64::from(layout.sector_bytes) * u64::from(layout.cluster_sectors);
    let count = file.allocated_bytes / cluster_bytes;
    if file.entry.contiguous && count != 0 {
        for index in 0..count {
            let cluster = Cluster(file.entry.first_cluster.0.checked_add(index as u32).ok_or(FileError::Chain)?);
            let next = if index + 1 == count { end_of_chain(layout) } else { cluster.0 + 1 };
            set_fat_entry(io, layout, cluster, next)?;
        }
        file.entry.contiguous = false;
        file.dirty = true;
    }
    let previous = if count == 0 { None } else {
        let position = file.allocated_bytes - 1;
        Some(file_cluster(io, layout, file, position)?)
    };
    let cluster = allocate_cluster(io, layout, bitmap, previous)?;
    if count == 0 { file.entry.first_cluster = cluster; }
    file.allocated_bytes += cluster_bytes;
    file.cluster = Some((count, cluster));
    file.dirty = true;
    Ok(())
}
fn write_data(io: &mut impl SectorIo, layout: &Layout, bitmap: Option<ExfatAllocation>, file: &mut OpenFile, input: &[u8], done: &mut usize, cancellation: &FileCancellation) -> Result<(), FileError> {
    let bytes = usize::from(layout.sector_bytes);
    initialize_gap(io, layout, file, cancellation)?;
    while *done < input.len() {
        if file.pending { return Err(FileError::Cancelled); }
        cancellation.checkpoint()?;
        if file.position == file.allocated_bytes { extend_file(io, layout, bitmap, file)?; }
        let sector = data_sector(io, layout, file)?;
        let offset = (file.position % bytes as u64) as usize;
        let count = (bytes - offset).min(input.len() - *done);
        if offset == 0 && count == bytes {
            io.write(sector, &input[*done..*done + count]).map_err(|_| FileError::Write)?;
        } else {
            let mut buffer = [0; 2048];
            io.read(sector, &mut buffer[..bytes]).map_err(|_| FileError::Write)?;
            buffer[offset..offset + count].copy_from_slice(&input[*done..*done + count]);
            io.write(sector, &buffer[..bytes]).map_err(|_| FileError::Write)?;
        }
        file.position += count as u64;
        file.entry.size.0 = file.entry.size.0.max(file.position);
        file.entry.valid_size.0 = file.entry.valid_size.0.max(file.position);
        file.entry.attributes.0 |= 0x20;
        file.dirty = true;
        *done += count;
    }
    Ok(())
}

fn truncate_file(io: &mut impl SectorIo, layout: &Layout, bitmap: Option<ExfatAllocation>, file: &mut OpenFile, bytes: u64) -> Result<(), FileError> {
    let cluster_bytes = u64::from(layout.sector_bytes) * u64::from(layout.cluster_sectors);
    let keep = bytes.div_ceil(cluster_bytes);
    let allocated = file.allocated_bytes / cluster_bytes;
    if keep < allocated {
        if keep == 0 {
            release_chain(io, layout, bitmap, file.entry.first_cluster, file.allocated_bytes, file.entry.contiguous)?;
            file.entry.first_cluster = Cluster(0);
        } else {
            let last = chain_at(io, layout, file.entry.first_cluster, keep - 1, file.entry.contiguous)?;
            let tail = chain_at(io, layout, file.entry.first_cluster, keep, file.entry.contiguous)?;
            if !file.entry.contiguous { set_fat_entry(io, layout, last, end_of_chain(layout))?; }
            release_chain(io, layout, bitmap, tail, (allocated - keep) * cluster_bytes, file.entry.contiguous)?;
        }
        file.allocated_bytes = keep * cluster_bytes;
    }
    file.entry.size.0 = bytes;
    file.entry.valid_size.0 = file.entry.valid_size.0.min(bytes);
    file.dirty = true;
    Ok(())
}

fn initialize_gap(io: &mut impl SectorIo, layout: &Layout, file: &mut OpenFile, cancellation: &FileCancellation) -> Result<(), FileError> {
    let target = file.position;
    let bytes = usize::from(layout.sector_bytes);
    let result = (|| {
        while file.entry.valid_size.0 < target {
            cancellation.checkpoint()?;
            file.position = file.entry.valid_size.0;
            let sector = data_sector(io, layout, file)?;
            let offset = (file.position % bytes as u64) as usize;
            let count = (bytes - offset).min((target - file.position) as usize);
            let mut buffer = [0; 2048];
            if offset != 0 { io.read(sector, &mut buffer[..bytes]).map_err(|_| FileError::Write)?; }
            buffer[offset..offset + count].fill(0);
            io.write(sector, &buffer[..bytes]).map_err(|_| FileError::Write)?;
            file.entry.valid_size.0 += count as u64;
            file.dirty = true;
        }
        Ok(())
    })();
    file.position = target;
    result
}

#[cfg(test)]
#[path = "filesystem_file_cpu_tests.rs"]
mod tests;
