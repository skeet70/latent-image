use super::*;
use crate::filesystem_card_fixture::{Card, CardKind, SECTOR};
use crate::filesystem_catalog::{cluster_sector, Catalog, CatalogError, CreateKind, Drive, EntryName, MediaPath};
use crate::filesystem_file_cpu::{FileCpu, FileError, OpenMode};
use crate::filesystem_format::{FormatControl, FormatError, SectorCount};
use crate::filesystem_mount::mount;
use crate::filesystem_permit::{self as permit, CardStop, Insertions};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Control {
    None,
    /// Table 2 is never compared.
    TableOneOnly,
    /// Only the edited entries are compared.
    EditedEntries,
    /// A picture's name is written before its chain.
    NameFirst,
    /// A name the card reports as written is not read back.
    NameUnread,
}
std::thread_local! {
    static CONTROL: Cell<Control> = const { Cell::new(Control::None) };
}
pub(crate) fn control() -> Control { CONTROL.get() }
pub(super) fn control_accepts(io: &mut impl SectorIo, layout: &Layout, edits: &[TableEdit]) -> bool {
    let mut value = |copy, cluster| {
        let place = Place::of(layout, cluster).unwrap();
        let mut bytes = [0; SECTOR];
        io.read(sector(layout, copy, place.page(layout)), &mut bytes).unwrap();
        let mut encoded = [0; 4];
        for (index, at) in place.within(layout, place.page(layout)) { encoded[index] = bytes[at]; }
        u32::from_le_bytes(encoded) >> place.shift & place.mask
    };
    control() == Control::EditedEntries && edits.iter().all(|edit| value(TableCopy::First, edit.cluster) == value(TableCopy::Second, edit.cluster))
}
pub(crate) fn with<T>(control: Control, run: impl FnOnce() -> T) -> T {
    CONTROL.set(control);
    let result = run();
    CONTROL.set(Control::None);
    result
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Half { Front, Back }
#[derive(Clone, Copy, Debug)]
pub(crate) enum Fault {
    /// The supply ends before the write.
    Cut,
    /// The supply ends in the write: one half of the sector is new, and the other holds the byte.
    Torn { damaged: Half, byte: u8 },
    /// Reported as good, never on the card.
    Lost,
    /// On the card, reported as failed.
    Misreported,
    /// Reported as failed, and not on the card.
    Refused,
    /// Reported as good, with 32 other bytes of the sector wrong.
    Neighbour,
}

impl Fault {
    pub(crate) fn all() -> impl Iterator<Item = Self> {
        let torn = [Half::Front, Half::Back].into_iter().flat_map(|damaged| [0, 0xff, 0x55].map(|byte| Self::Torn { damaged, byte }));
        [Self::Cut, Self::Lost, Self::Misreported, Self::Refused].into_iter().chain(torn)
    }
}

#[derive(Clone, Copy)]
enum FaultSite { Write(usize), Sector(Sector) }

pub(crate) struct Medium<'a> {
    pub(crate) bytes: &'a mut [u8],
    pub(crate) writes: usize,
    fault: Option<(FaultSite, Fault)>,
    pub(crate) dead: bool,
    pub(crate) reads: usize,
    pub(crate) stop: CardStop,
    pub(crate) insertions: u32,
}
impl permit::Card for Medium<'_> {
    fn insertions(&self) -> Insertions { Insertions(self.insertions) }
    fn stop(&mut self) -> &mut CardStop { &mut self.stop }
}
impl<'a> Medium<'a> {
    pub(crate) fn new(bytes: &'a mut [u8], fault: Option<(usize, Fault)>) -> Self {
        let fault = fault.map(|(number, fault)| (FaultSite::Write(number), fault));
        Self { bytes, writes: 0, fault, dead: false, reads: 0, stop: CardStop::new(), insertions: 1 }
    }

    pub(crate) fn with_sector_fault(bytes: &'a mut [u8], sector: Sector, fault: Fault) -> Self {
        Self { fault: Some((FaultSite::Sector(sector), fault)), ..Self::new(bytes, None) }
    }
}
impl SectorIo for Medium<'_> {
    fn sector_bytes(&self) -> u16 { SECTOR as u16 }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.reads += 1;
        if self.dead { return Err(FormatError::Device(1)); }
        let at = sector.0 as usize * SECTOR;
        // The end of the volume is left out of the bytes.
        output.copy_from_slice(self.bytes.get(at..at + output.len()).ok_or(FormatError::Device(2))?);
        Ok(())
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> {
        if self.dead { return Err(FormatError::Device(1)); }
        let at = sector.0 as usize * SECTOR;
        let target = self.bytes.get_mut(at..at + bytes.len()).ok_or(FormatError::Device(2))?;
        let fault = self.fault.and_then(|(site, fault)| {
            match site {
                FaultSite::Write(number) if number == self.writes => Some(fault),
                FaultSite::Sector(lba) if lba == sector => Some(fault),
                _ => None,
            }
        });
        self.writes += 1;
        match fault {
            None => target.copy_from_slice(bytes),
            Some(Fault::Cut) => self.dead = true,
            Some(Fault::Torn { damaged, byte }) => {
                target.copy_from_slice(bytes);
                match damaged { Half::Front => &mut target[..bytes.len() / 2], Half::Back => &mut target[bytes.len() / 2..] }.fill(byte);
                self.dead = true;
            }
            Some(Fault::Lost | Fault::Refused) => {}
            Some(Fault::Misreported) => target.copy_from_slice(bytes),
            Some(Fault::Neighbour) => {
                let changed = target.iter().zip(bytes).position(|(old, new)| old != new).unwrap_or(0) / 32;
                target.copy_from_slice(bytes);
                for byte in &mut target[(changed ^ 1) * 32..][..32] { *byte ^= 0x55; }
            }
        }
        match fault {
            None | Some(Fault::Lost | Fault::Neighbour) => Ok(()),
            Some(_) => Err(FormatError::Device(1)),
        }
    }
    fn flush(&mut self) -> Result<(), FormatError> { if self.dead { Err(FormatError::Device(1)) } else { Ok(()) } }
}

pub(crate) const KINDS: [CardKind; 3] = [CardKind::Fat12, CardKind::Fat16, CardKind::Fat32];
const PHOTO: [u8; 6 * SECTOR + 7] = [0x5a; 6 * SECTOR + 7];

/// The fixture with room for photos past the first table sector.
pub(crate) fn card(kind: CardKind) -> (Vec<u8>, Layout) { card_at(kind, 128) }
pub(crate) fn card_at(kind: CardKind, partition: u32) -> (Vec<u8>, Layout) {
    let Card { mut bytes, capacity, .. } = Card::new(kind, partition);
    bytes.resize(bytes.len() + 800 * SECTOR, 0);
    let capacity = SectorCount(capacity);
    let layout = mount(&mut Medium::new(&mut bytes, None), capacity, &FormatControl::new()).unwrap().layout;
    (bytes, layout)
}

/// Creates a file in the fixture's picture folder and writes it.
fn save(io: &mut Medium<'_>, layout: Layout, name: &str) -> Result<(), FileError> {
    let parent = MediaPath::parse("A:/DCIM/100_FUJI").unwrap();
    let entry = Catalog::new(io, &layout, Drive::A).unwrap().create(&parent, EntryName::parse(name).unwrap(), CreateKind::File)
        .map_err(|error| if let CatalogError::File(error) = error { error } else { FileError::Metadata })?;
    let mut files = FileCpu::new(layout, None)?;
    let file = files.open(io, entry, OpenMode::Write)?;
    let error = files.write(io, file, &PHOTO).error;
    let closed = files.close(io, file);
    error.map_or(closed.map(|_| ()), Err)
}

pub(crate) fn entry(card: &[u8], layout: &Layout, copy: TableCopy, cluster: u32) -> u32 {
    let place = Place::of(layout, Cluster(cluster)).unwrap();
    let at = sector(layout, copy, 0).0 as usize * SECTOR + place.at as usize;
    let mut encoded = [0; 4];
    encoded[..place.width].copy_from_slice(&card[at..at + place.width]);
    u32::from_le_bytes(encoded) >> place.shift & place.mask
}

/// Changes one table alone.
pub(crate) fn set_entry(card: &mut [u8], layout: &Layout, copy: TableCopy, cluster: u32, value: u32) {
    let place = Place::of(layout, Cluster(cluster)).unwrap();
    for page in place.page(layout)..=place.last_page(layout) {
        let at = sector(layout, copy, page).0 as usize * SECTOR;
        place.put(layout, page, &mut card[at..at + SECTOR], value);
    }
}

/// The entries of every chain in use, and the data of its clusters.
#[derive(Clone)]
pub(crate) struct Kept { entries: Vec<(u32, u32)>, data: Vec<(usize, Vec<u8>)> }
impl Kept {
    pub(crate) fn without(&self, cluster: u32) -> Self {
        let mut kept = self.clone();
        kept.entries.retain(|(entry, _)| *entry != cluster);
        kept
    }
    pub(crate) fn without_data(&self, layout: &Layout, cluster: u32) -> Self {
        let mut kept = self.clone();
        kept.data.retain(|(at, _)| *at != cluster_sector(layout, Cluster(cluster)).unwrap().0 as usize * SECTOR);
        kept
    }
}
pub(crate) fn kept(card: &[u8], layout: &Layout) -> Kept {
    let entries: Vec<_> = (2..layout.clusters + 2).map(|cluster| (cluster, entry(card, layout, TableCopy::First, cluster))).filter(|(_, value)| *value != 0).collect();
    let bytes = usize::from(layout.cluster_sectors) * SECTOR;
    let folder = folder_clusters(card, layout);
    let data = entries.iter().filter(|(cluster, _)| !folder.contains(cluster)).map(|(cluster, _)| {
        let at = cluster_sector(layout, Cluster(*cluster)).unwrap().0 as usize * SECTOR;
        (at, card[at..at + bytes].to_vec())
    }).collect();
    Kept { entries, data }
}
/// The picture folder's own clusters, which a save changes.
pub(crate) fn folder_clusters(card: &[u8], layout: &Layout) -> Vec<u32> {
    let mut copy = card.to_vec();
    let mut io = Medium::new(&mut copy, None);
    let folder = Catalog::new(&mut io, layout, Drive::A).unwrap().resolve(&MediaPath::parse("A:/DCIM/100_FUJI").unwrap()).unwrap();
    let mut chain = vec![folder.first_cluster.0];
    while let Some(next) = crate::filesystem_catalog::next_cluster(&mut io, layout, Cluster(*chain.last().unwrap())).unwrap() { chain.push(next.0); }
    chain
}

/// Which other picture lost data, or lost its chain in both tables.
pub(crate) fn lost(card: &[u8], layout: &Layout, kept: &Kept) -> Option<String> {
    let data = kept.data.iter().find(|(at, bytes)| card[*at..*at + bytes.len()] != bytes[..]).map(|(at, _)| format!("data at {at:#x}"));
    let intact = |copy| kept.entries.iter().all(|(cluster, value)| entry(card, layout, copy, *cluster) == *value);
    data.or_else(|| (!intact(TableCopy::First) && !intact(TableCopy::Second)).then(|| "both tables".into()))
}

/// Every fault at every write of a save, then another save on what is left.
fn losses() -> Vec<String> {
    let mut found = Vec::new();
    for kind in KINDS {
        let (start, layout) = card(kind);
        // The folder grows by a cluster in neither save.
        let kept = kept(&start, &layout);
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        save(&mut io, layout, "DSCF0102.JPG").unwrap();
        let writes = io.writes;
        // Four clusters and their chain in two tables, the data and the name.
        assert!(writes >= 4 * 4 + 4 + 1, "{kind:?}: {writes}");
        for fault in Fault::all() {
            for number in 0..writes {
                let mut card = start.clone();
                let _ = save(&mut Medium::new(&mut card, Some((number, fault))), layout, "DSCF0102.JPG");
                for next in ["DSCF0103.JPG", "DSCF0104.JPG"] { let _ = save(&mut Medium::new(&mut card, None), layout, next); }
                if let Some(what) = lost(&card, &layout, &kept) { found.push(format!("{kind:?} {fault:?} at write {number}: {what}")); }
            }
        }
    }
    found
}

#[test]
fn no_fault_in_a_save_costs_another_picture_after_the_next_two() {
    assert_eq!(losses(), Vec::<String>::new());
}

#[test]
fn an_allocator_that_reads_table_one_alone_loses_pictures() {
    let found = with(Control::TableOneOnly, losses);
    for kind in ["Fat12", "Fat16", "Fat32"] { assert!(found.iter().any(|loss| loss.starts_with(kind) && loss.contains("data at")), "{kind}: {found:?}"); }
}

pub(crate) fn free_clusters(card: &[u8], layout: &Layout) -> Vec<u32> {
    (2..layout.clusters + 2).filter(|cluster| entry(card, layout, TableCopy::First, *cluster) == 0).collect()
}

#[test]
fn a_damaged_table_sector_closes_its_clusters_and_the_save_goes_elsewhere_or_says_why() {
    for kind in KINDS {
        let (mut card, layout) = card(kind);
        let free = free_clusters(&card, &layout);
        let page = |cluster| Place::of(&layout, Cluster(cluster)).unwrap().page(&layout);
        // The last byte of the sector belongs to no file.
        let damage = |card: &mut [u8], page: u32| card[(sector(&layout, TableCopy::First, page).0 as usize + 1) * SECTOR - 1] ^= 0xff;
        damage(&mut card, page(free[0]));
        let before = card.clone();
        let result = save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG");
        let elsewhere = free.iter().any(|cluster| page(*cluster) != page(free[0]));
        assert_eq!(result, if elsewhere { Ok(()) } else { Err(FileError::Table(TableError::CopiesDiffer)) }, "{kind:?}");
        for copy in [TableCopy::First, TableCopy::Second] {
            let at = sector(&layout, copy, page(free[0])).0 as usize * SECTOR;
            assert_eq!(card[at..at + SECTOR], before[at..at + SECTOR], "{kind:?} {copy:?}");
        }
    }
}

#[test]
fn table_two_is_written_only_after_table_one_reads_as_intended() {
    for kind in KINDS {
        for (fault, reported, holds) in [
            (Fault::Lost, false, Holds::Before), (Fault::Misreported, true, Holds::Intended), (Fault::Torn { damaged: Half::Back, byte: 0x55 }, true, Holds::Neither),
        ] {
            let (mut card, layout) = card(kind);
            let free = free_clusters(&card, &layout)[0];
            let second = |card: &[u8]| { let at = sector(&layout, TableCopy::Second, 0).0 as usize * SECTOR; card[at..at + layout.fat_sectors.0 as usize * SECTOR].to_vec() };
            let before = second(&card);
            let result = edit_tables(&mut Medium::new(&mut card, Some((0, fault))), &layout, &[TableEdit { cluster: Cluster(free), from: 0, value: 7 }], &mut TablePages::new());
            assert_eq!(result, Err(TableError::Write { copy: TableCopy::First, reported, holds }), "{kind:?} {fault:?}");
            assert_eq!(second(&card), before, "{kind:?} {fault:?}");
        }
    }
}

#[test]
fn edits_of_one_sector_change_only_their_entries_in_both_tables() {
    for kind in KINDS {
        let (mut card, layout) = card(kind);
        let all = |card: &[u8], copy| (2..layout.clusters + 2).map(|cluster| entry(card, &layout, copy, cluster)).collect::<Vec<_>>();
        let free = free_clusters(&card, &layout);
        let mut expected = all(&card, TableCopy::First);
        let edits = [TableEdit { cluster: Cluster(free[0]), from: 0, value: 0x123 }, TableEdit { cluster: Cluster(free[1]), from: 0, value: 0x456 }];
        for edit in edits { expected[edit.cluster.0 as usize - 2] = edit.value; }
        let mut io = Medium::new(&mut card, None);
        edit_tables(&mut io, &layout, &edits, &mut TablePages::new()).unwrap();
        assert_eq!(io.writes, 2, "{kind:?}");
        assert_eq!((all(&card, TableCopy::First), all(&card, TableCopy::Second)), (expected.clone(), expected), "{kind:?}");
        let refused = edit_tables(&mut Medium::new(&mut card, None), &layout, &[TableEdit { cluster: Cluster(layout.clusters + 2), from: 0, value: 0 }], &mut TablePages::new());
        assert_eq!(refused, Err(TableError::InvalidCluster), "{kind:?}");
    }
}

/// Both copies of a table's first sector.
fn first_sectors(card: &[u8], layout: &Layout) -> Vec<u8> {
    [TableCopy::First, TableCopy::Second].into_iter().flat_map(|copy| {
        let at = sector(layout, copy, 0).0 as usize * SECTOR;
        card[at..at + SECTOR].to_vec()
    }).collect()
}

/// Which ways to close a table sector do not keep it as it is.
fn written_although_closed() -> Vec<String> {
    let mut found = Vec::new();
    for kind in KINDS {
        let (start, layout) = card(kind);
        let free = free_clusters(&start, &layout);
        let used = (2..).find(|cluster| !free.contains(cluster)).unwrap();
        let differing = |cluster: u32| {
            let mut card = start.clone();
            let place = Place::of(&layout, Cluster(cluster)).unwrap();
            let at = sector(&layout, TableCopy::First, 0).0 as usize * SECTOR;
            place.put(&layout, 0, &mut card[at..at + SECTOR], entry(&start, &layout, TableCopy::First, cluster) ^ 1);
            card
        };
        let mut cut = start.clone();
        let table_two = (0..).find(|number| {
            cut = start.clone();
            let _ = save(&mut Medium::new(&mut cut, Some((*number, Fault::Cut))), layout, "DSCF0102.JPG");
            first_sectors(&cut, &layout)[..SECTOR] != first_sectors(&cut, &layout)[SECTOR..]
        });
        assert!(table_two.is_some());
        for (what, mut card) in [("a cut between the tables", cut), ("another file's entry", differing(used)), ("a free entry", differing(free[0]))] {
            let before = first_sectors(&card, &layout);
            let _ = save(&mut Medium::new(&mut card, None), layout, "DSCF0103.JPG");
            let clean = [TableEdit { cluster: Cluster(free[9]), from: 0, value: 0x123 }];
            let _ = edit_tables(&mut Medium::new(&mut card, None), &layout, &clean, &mut TablePages::new());
            if first_sectors(&card, &layout) != before { found.push(format!("{kind:?}: {what}")); }
        }
    }
    found
}

#[test]
fn any_difference_closes_the_whole_sector() {
    assert_eq!(written_although_closed(), Vec::<String>::new());
}

#[test]
fn comparing_the_edited_entries_alone_writes_closed_sectors() {
    assert_eq!(with(Control::EditedEntries, written_although_closed).len(), 9);
}

/// Table 2 reads with one bit wrong after table 1 was written.
struct WrongLater<'a> { medium: Medium<'a>, second: Sector }
impl SectorIo for WrongLater<'_> {
    fn sector_bytes(&self) -> u16 { SECTOR as u16 }
    fn read(&mut self, sector: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        self.medium.read(sector, output)?;
        if sector == self.second && self.medium.writes == 1 { output[SECTOR - 1] ^= 1; }
        Ok(())
    }
    fn write(&mut self, sector: Sector, bytes: &[u8]) -> Result<(), FormatError> { self.medium.write(sector, bytes) }
    fn flush(&mut self) -> Result<(), FormatError> { self.medium.flush() }
}

#[test]
fn a_wrong_read_of_table_two_does_not_reach_the_card() {
    let (mut card, layout) = card(CardKind::Fat32);
    let edit = [TableEdit { cluster: Cluster(free_clusters(&card, &layout)[0]), from: 0, value: 7 }];
    let before = first_sectors(&card, &layout)[SECTOR..].to_vec();
    let mut io = WrongLater { medium: Medium::new(&mut card, None), second: sector(&layout, TableCopy::Second, 0) };
    assert_eq!(edit_tables(&mut io, &layout, &edit, &mut TablePages::new()), Err(TableError::Read(TableCopy::Second)));
    assert_eq!(first_sectors(&card, &layout)[SECTOR..], before);
}

#[test]
fn an_entry_that_changed_in_between_is_left_alone() {
    for kind in KINDS {
        let (start, layout) = card(kind);
        let free = free_clusters(&start, &layout);
        let used = (2..).find(|cluster| !free.contains(cluster)).unwrap();
        let mut card = start.clone();
        let edits = [free[0], used].map(|cluster| TableEdit { cluster: Cluster(cluster), from: 0, value: 9 });
        assert_eq!(edit_tables(&mut Medium::new(&mut card, None), &layout, &edits, &mut TablePages::new()), Err(TableError::Changed), "{kind:?}");
        assert!(card == start, "{kind:?}");
    }
}

#[test]
fn a_computers_marks_in_entry_one_close_no_sector_and_each_table_keeps_its_own() {
    for (kind, at, marks) in [(CardKind::Fat16, 3, 0xc0u8), (CardKind::Fat32, 7, 0x0c)] {
        let (start, layout) = card(kind);
        let cluster = free_clusters(&start, &layout)[0];
        let edit = [TableEdit { cluster: Cluster(cluster), from: 0, value: 9 }];
        let first = sector(&layout, TableCopy::First, 0).0 as usize * SECTOR;
        for mark in (0..8).map(|bit| 1u8 << bit) {
            let mut card = start.clone();
            card[first + at] ^= mark;
            let before = first_sectors(&card, &layout);
            let result = edit_tables(&mut Medium::new(&mut card, None), &layout, &edit, &mut TablePages::new());
            if mark & marks == 0 {
                assert_eq!(result, Err(TableError::CopiesDiffer), "{kind:?} {mark:#x}");
                assert_eq!(first_sectors(&card, &layout), before);
                continue;
            }
            assert_eq!(result, Ok(()), "{kind:?} {mark:#x}");
            let after = first_sectors(&card, &layout);
            assert_eq!([after[at], after[SECTOR + at]], [before[at], before[SECTOR + at]]);
            assert_eq!([TableCopy::First, TableCopy::Second].map(|copy| entry(&card, &layout, copy, cluster)), [9; 2]);
            set_entry(&mut card, &layout, TableCopy::First, cluster + 1, 3);
            let next = [TableEdit { cluster: Cluster(cluster), from: 9, value: 8 }];
            assert_eq!(edit_tables(&mut Medium::new(&mut card, None), &layout, &next, &mut TablePages::new()), Err(TableError::CopiesDiffer));
        }
    }
}
