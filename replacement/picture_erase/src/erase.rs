//! One picture. Its name goes in one sector write; only a name the card has confirmed as gone lets go of its clusters.

use crate::chain::{check, clusters_of, first_cluster, head_digest, meets, start, CardFault, Damage, Fault, Marks, ATTRIBUTES, FOLDER, LONG_NAME};
use crate::exfat;
use crate::filesystem_catalog::{Cursor, Entry, EntryLocation, FileSize, EXFAT};
use crate::filesystem_exfat_save::{Extent, OpenFolders, Run};
use crate::filesystem_file_cpu::fat_address;
use crate::filesystem_format::{Cluster, FatKind, Layout, Sector};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_tables::{self, edit_tables, entry_in_both, TableEdit, TableError, TablePages};
use crate::filesystem_permit::{forget_free_count, unnamed, Card, Cause, Compared, CountFault, Holds, Insertions, Page, Permit, Permitted, ENTRY, ERASED, SECTOR};
use crate::identity::{Conditions, Modified, PictureIdentity, PictureName, ShortName, Supply};
use crate::order::Answer;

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
    /// Its other file would stay behind.
    Pair,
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

/// The RAW of a JPEG or the JPEG of a RAW, beside the picture.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Partner {
    Refuse,
    /// The caller erases it too.
    Goes,
}

/// The card as it was mounted for this request.
#[derive(Clone, Copy)]
pub struct Volume<'a> {
    pub layout: &'a Layout,
    pub card: Insertions,
}

/// A FAT16 sector's entries. No stretch of a chain within a sector is longer: FAT12's 341 are freed in two.
const STRETCH: usize = 256;

/// Too large for Task 28's stack.
pub struct Workspace {
    /// The picture's entry.
    pub(crate) found: Found,
    other: Found,
    /// Where exFAT's entry sets are read.
    pub(crate) entry: Entry,
    pub(crate) tables: TablePages,
    pub(crate) folders: OpenFolders,
    pub(crate) compared: Compared,
    old: Page,
    pub(crate) page: Page,
    edits: [TableEdit; STRETCH],
    pub(crate) runs: [Run; STRETCH],
}
impl Workspace {
    pub const fn new() -> Self {
        Self { found: Found::new(), other: Found::new(), entry: Entry::EMPTY, tables: TablePages::new(), folders: OpenFolders::new(), compared: Compared::new(), old: [0; SECTOR], page: [0; SECTOR], edits: [TableEdit { cluster: Cluster(0), from: 0, value: 0 }; STRETCH], runs: [Run { first: Cluster(0), count: 0 }; STRETCH] }
    }
}

impl From<Failure> for Answer {
    fn from(failure: Failure) -> Self {
        match failure {
            Failure::Refused(refusal) => match refusal {
                Refusal::SupplyLow => Self::SupplyLow,
                Refusal::FileOpen => Self::FileOpen,
                Refusal::WriteProtected => Self::WriteProtected,
                Refusal::CardClosed => Self::CardClosed,
                Refusal::CardChanged | Refusal::PictureChanged => Self::Changed,
                Refusal::Protected => Self::Protected,
                Refusal::Pair => Self::Pair,
                Refusal::NotAPicture | Refusal::Unsupported | Refusal::Memory => Self::Unsupported,
                Refusal::Read => Self::ReadFailed,
                Refusal::Damaged(_) => Self::ChainDamaged,
            },
            Failure::NotErased => Self::NotErased,
            Failure::FolderDamaged => Self::FolderDamaged,
            Failure::CountDamaged => Self::TableDamaged,
            Failure::CardGone => Self::CardGone,
        }
    }
}
impl From<Result<(), CardFault>> for Answer {
    fn from(checked: Result<(), CardFault>) -> Self {
        match checked {
            Ok(()) => Self::CardSound,
            Err(CardFault::Read) => Self::ReadFailed,
            Err(CardFault::Damaged) => Self::ChainDamaged,
            Err(CardFault::TooDeep | CardFault::Memory | CardFault::Unsupported) => Self::Unsupported,
        }
    }
}
impl From<Space> for Answer {
    fn from(space: Space) -> Self {
        match space {
            Space::Returned => Self::Erased,
            Space::KeptDamaged | Space::Kept => Self::ErasedSpaceKept,
            Space::CardDamaged => Self::ErasedCardClosed,
        }
    }
}

pub(crate) const DCIM: ShortName = ShortName(*b"DCIM       ");
const BOOT_FILE: ShortName = ShortName(*b"FFBOOT  BIN");
const READ_ONLY: u8 = 0x01;
pub(crate) const HIDDEN: u8 = 0x02;
const SYSTEM: u8 = 0x04;
const LABEL: u8 = 0x08;
const LONG_ENTRIES: usize = 20;

type Slot = [u8; ENTRY];

pub(crate) struct Found {
    /// The one with the name on FAT, a set's first on exFAT.
    pub(crate) entry: Slot,
    pub(crate) at: EntryLocation,
    pub(crate) extent: Extent,
    /// The entries of the long name before it, or of the set behind it.
    pub(crate) others: [EntryLocation; LONG_ENTRIES],
    pub(crate) others_count: usize,
    /// Those before the entry the search stands at.
    run: [EntryLocation; LONG_ENTRIES],
}
impl Found {
    const fn new() -> Self {
        const NOWHERE: EntryLocation = EntryLocation { sector: Sector(0), offset: 0 };
        let extent = Extent { first: Cluster(0), bytes: 0, chained: true };
        Self { entry: [0; ENTRY], at: NOWHERE, extent, others: [NOWHERE; LONG_ENTRIES], others_count: 0, run: [NOWHERE; LONG_ENTRIES] }
    }
    fn attributes(&self, layout: &Layout) -> u8 {
        self.entry[if is_exfat(layout) { 4 } else { ATTRIBUTES }]
    }
    fn modified(&self, layout: &Layout) -> Modified {
        Modified(u32_at(&self.entry, if is_exfat(layout) { 12 } else { 22 }))
    }
    fn others(&self) -> &[EntryLocation] {
        &self.others[..self.others_count]
    }
}

fn is_exfat(layout: &Layout) -> bool {
    EXFAT && layout.kind == FatKind::ExFat
}

fn checksum(name: &[u8]) -> u8 {
    name.iter().fold(0, |sum: u8, byte| sum.rotate_right(1).wrapping_add(*byte))
}

/// Returns whether `found` holds the entry. Two entries with one name are a damaged folder.
fn find(io: &mut impl SectorIo, layout: &Layout, folder: Cursor, name: ShortName, found: &mut Found, entry: &mut Entry) -> Result<bool, Fault> {
    if is_exfat(layout) { exfat::find(io, layout, folder, name, found, entry) } else { find_short(io, layout, folder, name, found) }
}

#[inline(never)]
fn find_short(io: &mut impl SectorIo, layout: &Layout, mut folder: Cursor, name: ShortName, found: &mut Found) -> Result<bool, Fault> {
    let mut seen = false;
    let (mut long_count, mut sum) = (0, 0);
    while let Some((entry, at)) = folder.raw(io, layout)? {
        if entry[0] == 0 {
            break;
        }
        if entry[ATTRIBUTES] & 0x3f == LONG_NAME && entry[0] != ERASED {
            if entry[0] & 0x40 != 0 || entry[13] != sum {
                long_count = 0;
                sum = entry[13];
            }
            if let Some(place) = found.run.get_mut(long_count) {
                *place = at;
                long_count += 1;
            }
            continue;
        }
        if entry[..11] == name.0 && entry[ATTRIBUTES] & LABEL == 0 {
            if seen {
                return Err(Fault::Damaged(Damage::Folder));
            }
            seen = true;
            (found.entry, found.at) = (entry, at);
            found.extent = Extent { first: first_cluster(layout, &entry), bytes: u32_at(&entry, 28).into(), chained: true };
            found.others_count = if sum == checksum(&entry[..11]) { long_count } else { 0 };
            found.others = found.run;
        }
        long_count = 0;
    }
    Ok(seen)
}

pub(crate) fn entries_of(folder: Extent) -> Cursor {
    Cursor::folder(folder.first, FileSize(folder.bytes), !folder.chained)
}

pub(crate) fn folder(io: &mut impl SectorIo, layout: &Layout, parent: Cursor, name: ShortName, found: &mut Found, entry: &mut Entry) -> Result<Option<Extent>, Fault> {
    if !find(io, layout, parent, name, found, entry)? {
        return Ok(None);
    }
    if found.attributes(layout) & FOLDER == 0 || !crate::chain::valid(layout, found.extent.first) {
        return Err(Fault::Damaged(Damage::Folder));
    }
    Ok(Some(found.extent))
}

#[derive(Clone, Copy)]
struct Place {
    dcim: Extent,
    folder: Extent,
}

/// A FAT folder's first two entries.
#[inline(never)]
fn check_links(io: &mut impl SectorIo, layout: &Layout, own: Cluster, parent: Cluster) -> Result<(), Fault> {
    let mut entries = Cursor::chain(own);
    for (name, leads_to) in [(*b".          ", own), (*b"..         ", parent)] {
        let is_link = |entry: &Slot| entry[..11] == name && entry[ATTRIBUTES] & FOLDER != 0 && first_cluster(layout, entry) == leads_to;
        if !entries.raw(io, layout)?.is_some_and(|(entry, _)| is_link(&entry)) {
            return Err(Fault::Damaged(Damage::Folder));
        }
    }
    Ok(())
}

/// `workspace.found` holds the picture's entry afterwards.
#[inline(never)]
fn locate(io: &mut impl SectorIo, layout: &Layout, name: &PictureName, workspace: &mut Workspace) -> Result<Option<Place>, Fault> {
    let Workspace { found, entry, .. } = workspace;
    let Some(dcim) = folder(io, layout, Cursor::root(layout), DCIM, found, entry)? else { return Ok(None) };
    let Some(own) = folder(io, layout, entries_of(dcim), name.folder(), found, entry)? else { return Ok(None) };
    if !is_exfat(layout) {
        check_links(io, layout, own.first, dcim.first)?;
    }
    Ok(find(io, layout, entries_of(own), name.file(), found, entry)?.then_some(Place { dcim, folder: own }))
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

#[inline(never)]
fn describe(io: &mut impl SectorIo, volume: &Volume<'_>, name: PictureName, found: &Found, page: &mut Page) -> Result<PictureIdentity, Fault> {
    let layout = volume.layout;
    let head = head_digest(io, layout, found.extent, page)?;
    // `may_go` refuses a longer file.
    let size = found.extent.bytes as u32;
    Ok(PictureIdentity { card: volume.card, name, size, first: found.extent.first, modified: found.modified(layout), head })
}

/// `workspace.found` holds the picture's entry in `folder`.
#[inline(never)]
fn may_go(io: &mut impl SectorIo, layout: &Layout, folder: Cursor, name: &PictureName, partner: Partner, workspace: &mut Workspace) -> Result<(), Refusal> {
    let Workspace { found, other, entry, .. } = workspace;
    let attributes = found.attributes(layout);
    if attributes & (FOLDER | HIDDEN | SYSTEM) != 0 {
        Err(Refusal::NotAPicture)
    } else if attributes & READ_ONLY != 0 {
        Err(Refusal::Protected)
    } else if found.extent.bytes > u32::MAX.into() {
        Err(Refusal::Unsupported)
    } else {
        match name.partner() {
            Some(name) if partner == Partner::Refuse && find(io, layout, folder, name, other, entry)? => Err(Refusal::Pair),
            _ => Ok(()),
        }
    }
}

/// Of a picture that may go.
pub fn identify(io: &mut impl Card, volume: &Volume<'_>, name: PictureName, partner: Partner, workspace: &mut Workspace) -> Result<PictureIdentity, Refusal> {
    let place = locate(io, volume.layout, &name, workspace)?.ok_or(Refusal::PictureChanged)?;
    may_go(io, volume.layout, entries_of(place.folder), &name, partner, workspace)?;
    let Workspace { found, page, .. } = workspace;
    Ok(describe(io, volume, name, found, page)?)
}

/// The chain's clusters if it is whole, once everything allows the erase. Writes nothing.
///
/// Inlined, and its steps are not: none of them lies on another's frame. Task 28's stack is small.
#[inline(always)]
fn examine<'a>(
    card: &mut impl Card,
    volume: &Volume<'_>,
    conditions: Conditions,
    picture: &PictureIdentity,
    partner: Partner,
    damaged: DamagedChain,
    marks: &'a mut [u8],
    workspace: &mut Workspace,
) -> Result<Option<Marks<'a>>, Refusal> {
    let layout = volume.layout;
    admit(card, volume, conditions, picture)?;
    let place = locate(card, layout, &picture.name, workspace)?.ok_or(Refusal::PictureChanged)?;
    if !is_shown(card, volume, picture, workspace)? && !cfg!(picture_erase_control_identity_ignored) {
        return Err(Refusal::PictureChanged);
    }
    may_go(card, layout, entries_of(place.folder), &picture.name, partner, workspace)?;
    let mut marks = Marks::new(marks, layout).ok_or(Refusal::Memory)?;
    let own = if is_exfat(layout) { exfat::is_own(card, layout, &mut marks, workspace) } else { chain_is_own(card, layout, place, picture, &mut marks, workspace) };
    match own {
        Ok(()) => Ok(Some(marks)),
        Err(Fault::Damaged(_)) if damaged == DamagedChain::EraseNameOnly => Ok(None),
        Err(Fault::Read) if cfg!(picture_erase_control_read_error_is_damage) => Ok(None),
        Err(fault) => Err(fault.into()),
    }
}

/// Whether the entry in `workspace.found` is the picture's.
#[inline(never)]
fn is_shown(io: &mut impl SectorIo, volume: &Volume<'_>, picture: &PictureIdentity, workspace: &mut Workspace) -> Result<bool, Fault> {
    Ok(describe(io, volume, picture.name, &workspace.found, &mut workspace.page)? == *picture)
}

/// What became of the picture on the display.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Outcome {
    pub answer: Answer,
    /// Clusters given back.
    pub returned: u32,
}

/// Erases the picture on the display with its other file. The RAW goes first: after a cut the JPEG is still there to be seen.
pub fn erase_shown<C: Card>(
    card: &mut C,
    volume: &Volume<'_>,
    conditions: Conditions,
    shown: &PictureIdentity,
    other: Option<&PictureIdentity>,
    damaged: DamagedChain,
    marks: &mut [u8],
    workspace: &mut Workspace,
) -> Outcome {
    let returned = |picture: &PictureIdentity, space| if space == Space::Returned { clusters_of(volume.layout, picture.size) } else { 0 };
    let Some(other) = other else {
        let erased = erase_picture(card, volume, conditions, shown, Partner::Refuse, damaged, marks, workspace);
        return Outcome { answer: erased.map_or_else(Answer::from, Answer::from), returned: erased.map_or(0, |space| returned(shown, space)) };
    };
    if shown.name.with_partner() != Some(other.name) {
        return Outcome { answer: Failure::Refused(Refusal::PictureChanged).into(), returned: 0 };
    }
    let (first, second) = if other.name.is_raw() { (other, shown) } else { (shown, other) };
    if let Err(refusal) = examine(card, volume, conditions, second, Partner::Goes, damaged, marks, workspace) {
        return Outcome { answer: Failure::Refused(refusal).into(), returned: 0 };
    }
    let gone = match erase_picture(card, volume, conditions, first, Partner::Goes, damaged, marks, workspace) {
        Ok(space) => space,
        Err(failure) => return Outcome { answer: failure.into(), returned: 0 },
    };
    let mut outcome = Outcome { answer: Answer::HalfErased, returned: returned(first, gone) };
    if matches!(gone, Space::Returned | Space::KeptDamaged) {
        if let Ok(space) = erase_picture(card, volume, conditions, second, Partner::Refuse, damaged, marks, workspace) {
            outcome.returned += returned(second, space);
            outcome.answer = if space == Space::Returned { gone } else { space }.into();
        }
    }
    if outcome.answer == Answer::HalfErased && card.stop().stopped() {
        outcome.answer = Answer::HalfErasedCardClosed;
    }
    outcome
}

/// `marks` holds one bit for each cluster and two more.
pub fn erase_picture<C: Card>(
    card: &mut C,
    volume: &Volume<'_>,
    conditions: Conditions,
    picture: &PictureIdentity,
    partner: Partner,
    damaged: DamagedChain,
    marks: &mut [u8],
    workspace: &mut Workspace,
) -> Result<Space, Failure> {
    let layout = volume.layout;
    let owned = examine(card, volume, conditions, picture, partner, damaged, marks, workspace)?;
    let insertions = picture.card;
    if owned.is_some() {
        let Workspace { compared, page, .. } = &mut *workspace;
        forget_free_count(card, layout, insertions, compared, page).map_err(|fault| match fault {
            CountFault::Read => Failure::Refused(Refusal::Read),
            CountFault::NotWritten => Failure::NotErased,
            CountFault::CardGone => Failure::CardGone,
            CountFault::Damaged => Failure::CountDamaged,
        })?;
    }
    if let (true, Some(marks)) = (cfg!(picture_erase_control_chain_first), &owned) {
        free_space(card, layout, picture, insertions, marks, workspace);
    }
    let name = erase_name(card, layout, insertions, workspace)?;
    if name == Name::Unconfirmed && !cfg!(picture_erase_control_unconfirmed_name_frees) {
        return Ok(Space::Kept);
    }
    match erase_other_entries(card, layout, insertions, workspace) {
        Holds::New => {}
        Holds::Other => return Ok(close(card, Cause::Folder)),
        Holds::Old | Holds::NewUnconfirmed | Holds::Gone => return Ok(Space::Kept),
    }
    let Some(marks) = owned else { return Ok(Space::KeptDamaged) };
    Ok(free_space(card, layout, picture, insertions, &marks, workspace))
}

fn close(card: &mut impl Card, cause: Cause) -> Space {
    card.stop().set(cause);
    Space::CardDamaged
}

fn admit(card: &mut impl Card, volume: &Volume<'_>, conditions: Conditions, picture: &PictureIdentity) -> Result<(), Refusal> {
    let layout = volume.layout;
    let refusal = if layout.kind == FatKind::ExFat && !EXFAT || usize::from(layout.sector_bytes) != SECTOR {
        Refusal::Unsupported
    } else if card.stop().stopped() {
        Refusal::CardClosed
    } else if conditions.write_protected {
        Refusal::WriteProtected
    } else if conditions.file_open {
        Refusal::FileOpen
    } else if conditions.supply == Supply::Low {
        Refusal::SupplyLow
    } else if volume.card != picture.card || card.insertions() != picture.card {
        Refusal::CardChanged
    } else {
        return Ok(());
    };
    Err(refusal)
}

/// On FAT.
#[inline(never)]
fn chain_is_own(
    io: &mut impl SectorIo,
    layout: &Layout,
    place: Place,
    picture: &PictureIdentity,
    marks: &mut Marks<'_>,
    workspace: &mut Workspace,
) -> Result<(), Fault> {
    check(io, layout, picture.first, picture.size, marks, &mut workspace.tables)?;
    if another_starts_inside(io, layout, place, workspace.found.at, marks)? && !cfg!(picture_erase_control_shared_ignored) {
        return Err(Fault::Damaged(Damage::Shared));
    }
    let Workspace { other, entry, .. } = workspace;
    let boot_file = find(io, layout, Cursor::root(layout), BOOT_FILE, other, entry)?.then_some(other.extent.first).filter(|first| first.0 != 0);
    let root = (layout.kind == FatKind::Fat32).then_some(layout.root);
    for first in [Some(place.dcim.first), Some(place.folder.first), boot_file, root].into_iter().flatten() {
        if meets(io, layout, first, marks)? && !cfg!(picture_erase_control_shared_ignored) {
            return Err(Fault::Damaged(Damage::Shared));
        }
    }
    Ok(())
}

/// Whether another entry of `DCIM` or of one of its folders starts at a mark.
#[inline(never)]
fn another_starts_inside(io: &mut impl SectorIo, layout: &Layout, place: Place, own: EntryLocation, marks: &Marks<'_>) -> Result<bool, Fault> {
    let mut folders = entries_of(place.dcim);
    while let Some(folder) = next_start(io, layout, &mut folders)? {
        if folder.first.0 == 0 {
            continue;
        }
        if marks.has(folder.first) {
            return Ok(true);
        }
        if !folder.is_folder {
            continue;
        }
        let mut files = Cursor::chain(folder.first);
        while let Some(file) = next_start(io, layout, &mut files)? {
            if file.at != own && marks.has(file.first) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

struct Start {
    /// 0: none.
    first: Cluster,
    at: EntryLocation,
    is_folder: bool,
}
/// Apart from the walk, which keeps two folders: an entry's copies need more stack than both.
#[inline(never)]
fn next_start(io: &mut impl SectorIo, layout: &Layout, folder: &mut Cursor) -> Result<Option<Start>, Fault> {
    let Some((entry, at)) = folder.raw(io, layout)?.filter(|(entry, _)| entry[0] != 0) else { return Ok(None) };
    Ok(Some(Start { first: start(layout, &entry).unwrap_or(Cluster(0)), at, is_folder: entry[ATTRIBUTES] & FOLDER != 0 }))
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
fn erase_name(card: &mut impl Card, layout: &Layout, insertions: Insertions, workspace: &mut Workspace) -> Result<Name, Failure> {
    let Workspace { found, compared, old, page, .. } = workspace;
    let sector = found.at.sector;
    card.read(sector, old).map_err(|_| Refusal::Read)?;
    card.read(sector, page).map_err(|_| Refusal::Read)?;
    let at = usize::from(found.at.offset);
    if old != page || page[at..at + ENTRY] != found.entry {
        return Err(Refusal::Read.into());
    }
    let entries = found.others().iter().filter(|other| other.sector == sector).fold(entry_bit(&found.at), |bits, other| bits | entry_bit(other));
    match write_names(card, layout, sector, entries, insertions, compared, page) {
        Holds::New => Ok(Name::Gone),
        Holds::NewUnconfirmed => Ok(Name::Unconfirmed),
        Holds::Old => Err(Failure::NotErased),
        Holds::Gone => Err(Failure::CardGone),
        Holds::Other => {
            card.stop().set(Cause::Folder);
            Err(Failure::FolderDamaged)
        }
    }
}

/// The other entries, where they lie in other sectors than the first one gone.
fn erase_other_entries(card: &mut impl Card, layout: &Layout, insertions: Insertions, workspace: &mut Workspace) -> Holds {
    let Workspace { found, compared, page, .. } = workspace;
    let mut left = found.others();
    while let Some(first) = left.first() {
        let count = left.iter().take_while(|other| other.sector == first.sector).count();
        let (here, rest) = left.split_at(count);
        left = rest;
        if first.sector == found.at.sector {
            continue;
        }
        if card.read(first.sector, page).is_err() {
            return Holds::Old;
        }
        let entries = here.iter().fold(0, |bits, other| bits | entry_bit(other));
        match write_names(card, layout, first.sector, entries, insertions, compared, page) {
            Holds::New => {}
            other => return other,
        }
    }
    Holds::New
}

/// `page` holds the sector.
fn write_names(card: &mut impl Card, layout: &Layout, sector: Sector, entries: u16, insertions: Insertions, compared: &mut Compared, page: &mut Page) -> Holds {
    for entry in (0..SECTOR / ENTRY).filter(|entry| entries >> entry & 1 != 0) {
        page[entry * ENTRY] = unnamed(layout, page[entry * ENTRY]);
    }
    let mut permitted = Permitted::new(card, layout, Permit::Names { sector, entries }, insertions, compared);
    // What the sector holds afterwards decides.
    let _ = permitted.write(sector, page);
    permitted.holds(page)
}

fn free_space(card: &mut impl Card, layout: &Layout, picture: &PictureIdentity, insertions: Insertions, marks: &Marks<'_>, workspace: &mut Workspace) -> Space {
    if is_exfat(layout) { exfat::free(card, layout, insertions, marks, workspace) } else { free_chain(card, layout, picture, insertions, marks, workspace) }
}

/// Frees the chain from its start, one unbroken stretch within a table sector at a time, so that a cut leaves the rest of
/// it whole: a cluster still taken never leads to a free one that a new file could take. Stops at a cluster without a mark.
fn free_chain(card: &mut impl Card, layout: &Layout, picture: &PictureIdentity, insertions: Insertions, marks: &Marks<'_>, workspace: &mut Workspace) -> Space {
    let mut left = clusters_of(layout, picture.size);
    let mut cluster = picture.first;
    while left > 0 {
        let Some(sector) = table_sector(layout, cluster) else { return Space::Kept };
        let mut count = 0;
        while count < STRETCH && left > 0 && (count == 0 || sector.alone() && table_sector(layout, cluster) == Some(sector)) {
            if !marks.has(cluster) {
                return Space::Kept;
            }
            let Ok(next) = entry_in_both(card, layout, cluster, &mut workspace.tables) else { return Space::Kept };
            workspace.edits[count] = TableEdit { cluster, from: next, value: 0 };
            cluster = Cluster(next);
            count += 1;
            left -= 1;
        }
        let edits = &workspace.edits[..count];
        let mut permitted = Permitted::new(card, layout, Permit::Table(edits), insertions, &mut workspace.compared);
        match edit_tables(&mut permitted, layout, edits, &mut workspace.tables) {
            // Entries that another card holds free already are not written.
            Ok(()) if card.insertions() == insertions => {}
            Ok(()) => return Space::Kept,
            Err(TableError::Write { holds: filesystem_tables::Holds::Neither, .. }) if card.insertions() == insertions => return close(card, Cause::Table),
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
