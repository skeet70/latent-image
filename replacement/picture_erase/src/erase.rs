//! One picture. Its name goes in one sector write; only a name the card has confirmed as gone lets go of its clusters.

use crate::chain::{check, clusters_of, first_cluster, head_digest, meets, Damage, Fault, Marks, ATTRIBUTES, FOLDER, LONG_NAME};
use crate::filesystem_catalog::{Cursor, EntryLocation};
use crate::filesystem_file_cpu::fat_address;
use crate::filesystem_format::{Cluster, FatKind, FormatControl, Layout, Sector, SectorCount};
use crate::filesystem_mount::{MountError, Mounted};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_tables::{self, edit_tables, entry_in_both, TableEdit, TableError, TablePages};
use crate::permit::{Card, Holds, Page, Permit, Permitted, ENTRY, ERASED, HINT, SECTOR};
use crate::picture::{CardIdentity, Conditions, Insertions, Modified, PictureIdentity, PictureName, ShortName, Supply};

/// Nothing was written.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Refusal {
    SupplyLow,
    FileOpen,
    WriteProtected,
    /// An earlier fault closed the card until the next start.
    CardClosed,
    /// Another card, or another volume on it.
    CardChanged,
    /// The file is not the one shown, or is gone.
    PictureChanged,
    Protected,
    /// A folder, or a hidden or system file.
    NotAPicture,
    Unsupported,
    /// The marks do not fit the volume.
    Memory,
    Read,
    Damaged(Damage),
}
impl From<Fault> for Refusal {
    fn from(fault: Fault) -> Self {
        match fault {
            Fault::Read => Self::Read,
            Fault::Damaged(damage) => Self::Damaged(damage),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Failure {
    Refused(Refusal),
    /// The card did not take the write. The picture is whole.
    NotErased,
    /// The folder's sector holds something else now. The card is closed.
    FolderDamaged,
    /// The picture is whole. The sector of the free count holds something else now, and the card is closed.
    CountDamaged,
    /// The card was taken out around the write, and nobody can say what it holds.
    CardGone,
}
impl<T: Into<Refusal>> From<T> for Failure {
    fn from(refusal: T) -> Self {
        Self::Refused(refusal.into())
    }
}

/// The picture is gone.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Space {
    Returned,
    /// The chain was damaged and stays as it is.
    KeptDamaged,
    /// The card reported an error, or did not take a write.
    Kept,
    /// A sector of the tables or of the folder holds something else now. The card is closed.
    CardDamaged,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DamagedChain {
    Refuse,
    /// The user has agreed to it in a second question.
    EraseNameOnly,
}

/// The volume the player reads from, and the card it is on.
#[derive(Clone, Copy)]
pub struct Volume<'a> {
    pub mounted: &'a Mounted,
    pub capacity: SectorCount,
    pub card: CardIdentity,
}

/// A FAT16 sector's entries. No stretch of a chain within a sector is longer: FAT12's 341 are freed in two.
const STRETCH: usize = 256;

/// Too large for Task 28's stack.
pub struct Workspace {
    tables: TablePages,
    old: Page,
    page: Page,
    edits: [TableEdit; STRETCH],
}
impl Workspace {
    pub const fn new() -> Self {
        Self { tables: TablePages::new(), old: [0; SECTOR], page: [0; SECTOR], edits: [TableEdit { cluster: Cluster(0), value: 0 }; STRETCH] }
    }
}

const DCIM: ShortName = ShortName(*b"DCIM       ");
const BOOT_FILE: ShortName = ShortName(*b"FFBOOT  BIN");
const READ_ONLY: u8 = 0x01;
const HIDDEN: u8 = 0x02;
const SYSTEM: u8 = 0x04;
const LABEL: u8 = 0x08;
const LONG_ENTRIES: usize = 20;

type Slot = [u8; ENTRY];

struct Found {
    entry: Slot,
    at: EntryLocation,
    /// The entries of the long name before it.
    long: [EntryLocation; LONG_ENTRIES],
    long_count: usize,
}

fn checksum(name: &[u8]) -> u8 {
    name.iter().fold(0, |sum: u8, byte| sum.rotate_right(1).wrapping_add(*byte))
}

/// Two entries with one name are a damaged folder.
fn find(io: &mut impl SectorIo, layout: &Layout, mut folder: Cursor, name: ShortName) -> Result<Option<Found>, Fault> {
    const NOWHERE: EntryLocation = EntryLocation { sector: Sector(0), offset: 0 };
    let mut found = None;
    let (mut long, mut long_count, mut sum) = ([NOWHERE; LONG_ENTRIES], 0, 0);
    while let Some((entry, at)) = folder.raw(io, layout)? {
        if entry[0] == 0 {
            break;
        }
        if entry[ATTRIBUTES] & 0x3f == LONG_NAME && entry[0] != ERASED {
            if entry[0] & 0x40 != 0 || entry[13] != sum {
                long_count = 0;
                sum = entry[13];
            }
            if let Some(place) = long.get_mut(long_count) {
                *place = at;
                long_count += 1;
            }
            continue;
        }
        if entry[..11] == name.0 && entry[ATTRIBUTES] & LABEL == 0 {
            let owns = sum == checksum(&entry[..11]);
            if found.replace(Found { entry, at, long, long_count: if owns { long_count } else { 0 } }).is_some() {
                return Err(Fault::Damaged(Damage::Folder));
            }
        }
        long_count = 0;
    }
    Ok(found)
}

fn folder(io: &mut impl SectorIo, layout: &Layout, parent: Cursor, name: ShortName) -> Result<Option<Cluster>, Fault> {
    let Some(found) = find(io, layout, parent, name)? else { return Ok(None) };
    let first = first_cluster(layout, &found.entry);
    if found.entry[ATTRIBUTES] & FOLDER == 0 || !crate::chain::valid(layout, first) {
        return Err(Fault::Damaged(Damage::Folder));
    }
    Ok(Some(first))
}

struct Place {
    dcim: Cluster,
    folder: Cluster,
    found: Found,
}

fn locate(io: &mut impl SectorIo, layout: &Layout, name: &PictureName) -> Result<Option<Place>, Fault> {
    let Some(dcim) = folder(io, layout, Cursor::root(layout), DCIM)? else { return Ok(None) };
    let Some(own) = folder(io, layout, Cursor::chain(dcim), name.folder())? else { return Ok(None) };
    let mut entries = Cursor::chain(own);
    for (name, leads_to) in [(*b".          ", own), (*b"..         ", dcim)] {
        let is_link = |entry: &Slot| entry[..11] == name && entry[ATTRIBUTES] & FOLDER != 0 && first_cluster(layout, entry) == leads_to;
        if !entries.raw(io, layout)?.is_some_and(|(entry, _)| is_link(&entry)) {
            return Err(Fault::Damaged(Damage::Folder));
        }
    }
    Ok(find(io, layout, Cursor::chain(own), name.file())?.map(|found| Place { dcim, folder: own, found }))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

fn describe(io: &mut impl SectorIo, volume: &Volume<'_>, name: PictureName, entry: &Slot, page: &mut Page) -> Result<PictureIdentity, Fault> {
    let layout = &volume.mounted.layout;
    let (first, size) = (first_cluster(layout, entry), u32_at(entry, 28));
    let head = head_digest(io, layout, first, size, page)?;
    Ok(PictureIdentity { card: volume.card, name, size, first, modified: Modified(u32_at(entry, 22)), head })
}

/// The identity of a picture that is not on the screen, for a list.
pub fn identify(io: &mut impl Card, volume: &Volume<'_>, name: PictureName, workspace: &mut Workspace) -> Result<PictureIdentity, Refusal> {
    let place = locate(io, &volume.mounted.layout, &name)?.ok_or(Refusal::PictureChanged)?;
    Ok(describe(io, volume, name, &place.found.entry, &mut workspace.page)?)
}

/// `others` are the first clusters of all other pictures on the card. `marks` holds one bit for each cluster and two more.
pub fn erase_picture<C: Card>(
    card: &mut C,
    volume: &Volume<'_>,
    conditions: Conditions,
    picture: &PictureIdentity,
    others: impl IntoIterator<Item = Cluster>,
    damaged: DamagedChain,
    marks: &mut [u8],
    workspace: &mut Workspace,
) -> Result<Space, Failure> {
    let layout = &volume.mounted.layout;
    admit(card, volume, conditions, picture)?;
    let place = locate(card, layout, &picture.name)?.ok_or(Refusal::PictureChanged)?;
    let shown = describe(card, volume, picture.name, &place.found.entry, &mut workspace.page)? == *picture;
    if !shown && !cfg!(picture_erase_control_identity_ignored) {
        return Err(Refusal::PictureChanged.into());
    }
    let attributes = place.found.entry[ATTRIBUTES];
    if attributes & (FOLDER | HIDDEN | SYSTEM) != 0 {
        return Err(Refusal::NotAPicture.into());
    }
    if attributes & READ_ONLY != 0 {
        return Err(Refusal::Protected.into());
    }
    let mut marks = Marks::new(marks, layout).ok_or(Refusal::Memory)?;
    let whole = match chain_is_own(card, layout, &place, picture, others, &mut marks, workspace) {
        Ok(()) => true,
        Err(Fault::Damaged(_)) if damaged == DamagedChain::EraseNameOnly => false,
        Err(Fault::Read) if cfg!(picture_erase_control_read_error_is_damage) => false,
        Err(fault) => return Err(fault.into()),
    };
    let insertions = picture.card.insertions;
    if whole {
        forget_free_count(card, layout, insertions, workspace)?;
    }
    if cfg!(picture_erase_control_chain_first) {
        free_chain(card, layout, picture, insertions, workspace);
    }
    let name = erase_name(card, layout, &place.found, insertions, workspace)?;
    if name == Name::Unconfirmed && !cfg!(picture_erase_control_unconfirmed_name_frees) {
        return Ok(Space::Kept);
    }
    match erase_long_name(card, layout, &place.found, insertions, workspace) {
        Holds::New => {}
        Holds::Other => return Ok(close(card)),
        Holds::Old | Holds::NewUnconfirmed | Holds::Gone => return Ok(Space::Kept),
    }
    if !whole {
        return Ok(Space::KeptDamaged);
    }
    Ok(free_chain(card, layout, picture, insertions, workspace))
}

fn close(card: &mut impl Card) -> Space {
    card.stop().set();
    Space::CardDamaged
}

fn admit(card: &mut impl Card, volume: &Volume<'_>, conditions: Conditions, picture: &PictureIdentity) -> Result<(), Refusal> {
    let layout = &volume.mounted.layout;
    let refusal = if layout.kind == FatKind::ExFat || usize::from(layout.sector_bytes) != SECTOR {
        Refusal::Unsupported
    } else if card.stop().stopped() {
        Refusal::CardClosed
    } else if conditions.write_protected {
        Refusal::WriteProtected
    } else if conditions.file_open {
        Refusal::FileOpen
    } else if conditions.supply == Supply::Low {
        Refusal::SupplyLow
    } else if volume.card != picture.card || card.insertions() != picture.card.insertions {
        Refusal::CardChanged
    } else {
        return volume.mounted.confirm(card, volume.capacity, &FormatControl::new()).map_err(|error| match error {
            MountError::Io(_) => Refusal::Read,
            _ => Refusal::CardChanged,
        });
    };
    Err(refusal)
}

fn chain_is_own(
    io: &mut impl SectorIo,
    layout: &Layout,
    place: &Place,
    picture: &PictureIdentity,
    others: impl IntoIterator<Item = Cluster>,
    marks: &mut Marks<'_>,
    workspace: &mut Workspace,
) -> Result<(), Fault> {
    check(io, layout, picture.first, picture.size, marks, &mut workspace.tables)?;
    if others.into_iter().any(|other| marks.has(other)) {
        return Err(Fault::Damaged(Damage::Shared));
    }
    let boot_file = find(io, layout, Cursor::root(layout), BOOT_FILE)?.map(|found| first_cluster(layout, &found.entry)).filter(|first| first.0 != 0);
    let root = (layout.kind == FatKind::Fat32).then_some(layout.root);
    for first in [Some(place.dcim), Some(place.folder), boot_file, root].into_iter().flatten() {
        if meets(io, layout, first, marks)? && !cfg!(picture_erase_control_shared_ignored) {
            return Err(Fault::Damaged(Damage::Shared));
        }
    }
    Ok(())
}

/// Sets FAT32's free count and next free cluster to "unknown" in both information sectors. A place that does not carry the
/// marks of such a sector is left alone.
fn forget_free_count(card: &mut impl Card, layout: &Layout, insertions: Insertions, workspace: &mut Workspace) -> Result<(), Failure> {
    if layout.kind != FatKind::Fat32 {
        return Ok(());
    }
    let Workspace { old, page, .. } = workspace;
    card.read(layout.partition, page).map_err(|_| Refusal::Read)?;
    let (information, copy) = (u16::from_le_bytes([page[48], page[49]]), u16::from_le_bytes([page[50], page[51]]));
    let reserved = |sector: u16| (sector != 0 && sector != copy && sector < layout.reserved_sectors).then_some(sector);
    let second = information.checked_add(copy).filter(|_| copy != 0);
    for sector in [Some(information), second].into_iter().flatten().filter_map(reserved) {
        let sector = Sector(layout.partition.0 + u32::from(sector));
        card.read(sector, page).map_err(|_| Refusal::Read)?;
        let marked = u32_at(page, 0) == 0x4161_5252 && u32_at(page, 484) == 0x6141_7272 && u32_at(page, 508) == 0xaa55_0000;
        if !marked || page[HINT] == [0xff; 8] {
            continue;
        }
        page[HINT].fill(0xff);
        let mut permitted = Permitted::new(card, layout, Permit::Hint { sector }, insertions, old);
        let _ = permitted.write(sector, page);
        match permitted.holds(page) {
            Holds::New => {}
            Holds::Gone => return Err(Failure::CardGone),
            Holds::NewUnconfirmed | Holds::Old => return Err(Failure::NotErased),
            Holds::Other => {
                card.stop().set();
                return Err(Failure::CountDamaged);
            }
        }
    }
    Ok(())
}

#[derive(Eq, PartialEq)]
enum Name {
    Gone,
    /// The card reported an error and may bring the name back.
    Unconfirmed,
}

fn entry_bit(at: &EntryLocation) -> u16 {
    1 << (usize::from(at.offset) / ENTRY)
}

/// The point of no return.
fn erase_name(card: &mut impl Card, layout: &Layout, found: &Found, insertions: Insertions, workspace: &mut Workspace) -> Result<Name, Failure> {
    let Workspace { old, page, .. } = workspace;
    let sector = found.at.sector;
    card.read(sector, old).map_err(|_| Refusal::Read)?;
    card.read(sector, page).map_err(|_| Refusal::Read)?;
    let at = usize::from(found.at.offset);
    if old != page || page[at..at + ENTRY] != found.entry {
        return Err(Refusal::Read.into());
    }
    let entries = found.long[..found.long_count].iter().filter(|long| long.sector == sector).fold(entry_bit(&found.at), |bits, long| bits | entry_bit(long));
    match write_names(card, layout, sector, entries, insertions, old, page) {
        Holds::New => Ok(Name::Gone),
        Holds::NewUnconfirmed => Ok(Name::Unconfirmed),
        Holds::Old => Err(Failure::NotErased),
        Holds::Gone => Err(Failure::CardGone),
        Holds::Other => {
            card.stop().set();
            Err(Failure::FolderDamaged)
        }
    }
}

/// The long name's entries in sectors before the name's own.
fn erase_long_name(card: &mut impl Card, layout: &Layout, found: &Found, insertions: Insertions, workspace: &mut Workspace) -> Holds {
    let Workspace { old, page, .. } = workspace;
    let mut left = &found.long[..found.long_count];
    while let Some(first) = left.first() {
        let count = left.iter().take_while(|long| long.sector == first.sector).count();
        let (here, rest) = left.split_at(count);
        left = rest;
        if first.sector == found.at.sector {
            continue;
        }
        if card.read(first.sector, page).is_err() {
            return Holds::Old;
        }
        let entries = here.iter().fold(0, |bits, long| bits | entry_bit(long));
        match write_names(card, layout, first.sector, entries, insertions, old, page) {
            Holds::New => {}
            other => return other,
        }
    }
    Holds::New
}

/// `page` holds the sector.
fn write_names(card: &mut impl Card, layout: &Layout, sector: Sector, entries: u16, insertions: Insertions, old: &mut Page, page: &mut Page) -> Holds {
    for entry in (0..SECTOR / ENTRY).filter(|entry| entries >> entry & 1 != 0) {
        page[entry * ENTRY] = ERASED;
    }
    let mut permitted = Permitted::new(card, layout, Permit::Names { sector, entries }, insertions, old);
    // What the sector holds afterwards decides.
    let _ = permitted.write(sector, page);
    permitted.holds(page)
}

/// Frees the chain from its start, one unbroken stretch within a table sector at a time, so that a cut leaves the rest of
/// it whole: a cluster still taken never leads to a free one that a new file could take.
fn free_chain(card: &mut impl Card, layout: &Layout, picture: &PictureIdentity, insertions: Insertions, workspace: &mut Workspace) -> Space {
    let mut left = clusters_of(layout, picture.size);
    let mut cluster = picture.first;
    while left > 0 {
        let Some(sector) = table_sector(layout, cluster) else { return Space::Kept };
        let mut count = 0;
        while count < STRETCH && left > 0 && (count == 0 || sector.alone() && table_sector(layout, cluster) == Some(sector)) {
            workspace.edits[count] = TableEdit { cluster, value: 0 };
            count += 1;
            left -= 1;
            if left > 0 {
                match entry_in_both(card, layout, cluster, &mut workspace.tables) {
                    Ok(next) => cluster = Cluster(next),
                    Err(_) => return Space::Kept,
                }
            }
        }
        let edits = &workspace.edits[..count];
        let mut permitted = Permitted::new(card, layout, Permit::Free(edits), insertions, &mut workspace.old);
        match edit_tables(&mut permitted, layout, edits, &mut workspace.tables) {
            // Entries that another card holds free already are not written.
            Ok(()) if card.insertions() == insertions => {}
            Ok(()) => return Space::Kept,
            Err(TableError::Write { holds: filesystem_tables::Holds::Neither, .. }) if card.insertions() == insertions => return close(card),
            Err(_) => return Space::Kept,
        }
    }
    Space::Returned
}

/// Where an entry lies within a table. Only on FAT12 its last byte can lie in the next sector.
#[derive(Clone, Copy, Eq, PartialEq)]
struct TableSector {
    first: u64,
    last: u64,
}
impl TableSector {
    fn alone(self) -> bool {
        self.first == self.last
    }
}
fn table_sector(layout: &Layout, cluster: Cluster) -> Option<TableSector> {
    let (address, width) = fat_address(layout, cluster).ok()?;
    let bytes = SECTOR as u64;
    Some(TableSector { first: address / bytes, last: (address + width as u64 - 1) / bytes })
}
