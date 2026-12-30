//! Entries for the native suite: one mounts, one finds a file and reads its start.

use crate::camera::{StockVolume, Volume};
use crate::filesystem_card::{CardSectors, Page};
use crate::filesystem_catalog::{Catalog, CatalogError, Drive, Entry, MediaPath};
use crate::filesystem_file_cpu::{FileCancellation, FileReader};
use crate::filesystem_format::{Cluster, FatKind, FormatControl, FormatError, SectorCount};
use crate::filesystem_mount::{mount, MountError, Mounted};
use core::mem::MaybeUninit;

/// `Cases.hs` compares these words with stock's volume record.
#[repr(C)]
pub struct MountWords {
    kind: u32,
    partition: u32,
    cluster_sectors: u32,
    fat_start: u32,
    fat_sectors: u32,
    data_start: u32,
    root: u32,
    root_entries: u32,
    clusters: u32,
    bitmap_first: u32,
    bitmap_bytes: u32,
}

/// `Cases.hs` compares these words with stock's directory entry and its read.
#[repr(C)]
pub struct FileWords {
    first_cluster: u32,
    size: u32,
    attributes: u32,
    read: u32,
}

/// What a caller on Task 28 keeps in static memory: the task's stack has 3,072 bytes.
pub struct Session {
    page: Page,
    path: MediaPath,
    entry: Entry,
    reader: FileReader,
}
static NEW_SESSION: Session = Session { page: Page::new(), path: MediaPath::root(Drive::A), entry: Entry::EMPTY, reader: FileReader::new() };

#[repr(C)]
pub struct Request {
    volume: u32,
    capacity: u32,
    path: *const u8,
    path_bytes: u32,
    buffer: *mut u8,
    buffer_bytes: u32,
}

const UNREADABLE: u32 = 1;
const REFUSED: u32 = 2;
const MISSING: u32 = 3;

fn mounted(request: &Request, page: &mut Page) -> Result<Mounted, u32> {
    let capacity = SectorCount(request.capacity);
    let mut io = CardSectors::new(StockVolume(Volume(request.volume)), capacity, page);
    let mut found = mount(&mut io, capacity, &FormatControl::new()).map_err(|error| match error {
        MountError::Io(FormatError::Device(_)) => UNREADABLE,
        _ => REFUSED,
    })?;
    if cfg!(card_reader_control_partition_ignored) {
        found.layout.data_start.0 -= found.layout.partition.0;
    }
    Ok(found)
}

#[no_mangle]
pub extern "C" fn card_reader_probe_mount(request: &Request, page: &mut Page, words: &mut MountWords) -> u32 {
    let Mounted { layout, bitmap, .. } = match mounted(request, page) {
        Ok(found) => found,
        Err(status) => return status,
    };
    *words = MountWords {
        kind: match layout.kind {
            FatKind::Fat12 => 0,
            FatKind::Fat16 => 1,
            FatKind::Fat32 => 2,
            FatKind::ExFat => 3,
        },
        partition: layout.partition.0,
        cluster_sectors: layout.cluster_sectors.into(),
        fat_start: layout.fat_start.0,
        fat_sectors: layout.fat_sectors.0,
        data_start: layout.data_start.0,
        root: layout.root.0,
        root_entries: layout.root_entries.into(),
        clusters: layout.clusters,
        bitmap_first: bitmap.map_or(0, |bitmap| bitmap.bitmap_first.0),
        bitmap_bytes: bitmap.map_or(0, |bitmap| bitmap.bitmap_bytes as u32),
    };
    0
}

#[no_mangle]
pub extern "C" fn card_reader_probe_file(request: &Request, session: &mut MaybeUninit<Session>, words: &mut FileWords) -> u32 {
    // SAFETY: the copy makes the session a valid one.
    let session = unsafe {
        core::ptr::copy_nonoverlapping(&NEW_SESSION, session.as_mut_ptr(), 1);
        session.assume_init_mut()
    };
    match file(request, session, words) {
        Ok(()) => 0,
        Err(status) => status,
    }
}

fn file(request: &Request, session: &mut Session, words: &mut FileWords) -> Result<(), u32> {
    let Session { page, path: sought, entry, reader } = session;
    let layout = mounted(request, page)?.layout;
    // SAFETY: the suite maps both spans.
    let (path, buffer) = unsafe {
        (core::slice::from_raw_parts(request.path, request.path_bytes as usize), core::slice::from_raw_parts_mut(request.buffer, request.buffer_bytes as usize))
    };
    core::str::from_utf8(path).ok().and_then(|path| sought.set(path).ok()).ok_or(REFUSED)?;
    let mut io = CardSectors::new(StockVolume(Volume(request.volume)), SectorCount(request.capacity), page);
    Catalog::new(&mut io, layout, Drive::A).and_then(|mut catalog| catalog.resolve_into(sought, entry)).map_err(|error| match error {
        CatalogError::NotFound => MISSING,
        CatalogError::Io(FormatError::Device(_)) => UNREADABLE,
        _ => REFUSED,
    })?;
    if cfg!(card_reader_control_valid_length_ignored) {
        entry.valid_size = entry.size;
    }
    if cfg!(card_reader_control_contiguous_ignored) {
        entry.contiguous = false;
    }
    if cfg!(card_reader_control_chain_ignored) {
        entry.contiguous = true;
    }
    let Cluster(first_cluster) = entry.first_cluster;
    *words = FileWords { first_cluster, size: entry.size.0 as u32, attributes: entry.attributes.raw().into(), read: 0 };
    let read = reader.open(&layout, entry).and_then(|()| reader.read(&mut io, buffer, &FileCancellation::new()));
    words.read = read.map_err(|_| UNREADABLE)? as u32;
    Ok(())
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: the undefined instruction does not return.
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
