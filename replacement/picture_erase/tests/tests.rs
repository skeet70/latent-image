//! Erases on cards in memory, with a fault at every write.

mod disk;

use xm1_picture_erase::chain::{uncrossed, CardFault, Damage};
use disk::{entry, Cut, Disk, Fault, File, BOOT_FILE_CLUSTERS, PARTITION};
use xm1_picture_erase::erase::{erase_picture, erase_shown, identify, DamagedChain, Outcome, Partner, Failure, Refusal, Space, Volume, Workspace};
use xm1_picture_erase::filesystem_file_cpu::allocate_cluster;
use xm1_picture_erase::filesystem_format::{Cluster, FatKind, FormatControl, Sector, SectorCount};
use xm1_picture_erase::filesystem_sector::SectorIo;
use xm1_picture_erase::filesystem_tables::TableEdit;
use xm1_picture_erase::filesystem_permit::{Compared, Insertions, Permit, Permitted};
use xm1_picture_erase::filesystem_catalog::FatTimestamp;
use xm1_picture_erase::filesystem_writer::{PictureWriter, SaveError};
use xm1_picture_erase::filesystem_mount::{mount, Mounted};
use xm1_picture_erase::listing::list;
use xm1_picture_erase::order::{Answer, Listed, Listing, LISTED_BYTES, LISTING_BYTES};
use xm1_picture_erase::identity::{Conditions, PictureIdentity, PictureName, ShortName, Supply};

const KINDS: [FatKind; 3] = [FatKind::Fat12, FatKind::Fat16, FatKind::Fat32];
const GOOD: Conditions = Conditions { supply: Supply::Sufficient, file_open: false, write_protected: false };
const FOLDER: ShortName = ShortName(*b"100_FUJI   ");
const TARGET: [u8; 11] = *b"DSCF0002JPG";

fn picture(name: &[u8; 11], clusters: &[u32], time: u32) -> File {
    File { name: *name, long: None, attributes: 0x20, clusters: clusters.to_vec(), size: (clusters.len() as u32 * 512).saturating_sub(100), time }
}
fn name(file: &[u8; 11]) -> PictureName {
    PictureName::new(FOLDER, ShortName(*file)).unwrap()
}

/// The first cluster whose entry starts in the second sector of a table. On FAT12 the entry before it lies in both.
fn edge(kind: FatKind) -> u32 {
    match kind {
        FatKind::Fat12 => 342,
        FatKind::Fat16 => 256,
        _ => 128,
    }
}
fn shapes(kind: FatKind) -> Vec<Vec<u32>> {
    let edge = edge(kind);
    vec![
        vec![40],
        vec![60, 58, 70, 71],
        (edge - 6..edge + 6).collect(),
        // Leaves the first sector and comes back to it.
        vec![40, 41, edge + 3, 42, 43],
        vec![edge - 1, 44],
    ]
}
/// Pictures around the one to erase, with entries in the same sectors of folder and tables.
fn disk(kind: FatKind, target: File) -> Disk {
    let edge = edge(kind);
    Disk::new(kind, 0, &[
        picture(b"DSCF0001JPG", &[30, 31, edge + 20, 32], 0x5822_1111),
        target,
        picture(b"DSCF0003RAF", &[33, edge + 21, edge + 22], 0x5822_2222),
        picture(b"DSCF0004MOV", &[34], 0x5822_3333),
    ])
}

struct Session {
    mounted: Mounted,
    marks: Vec<u8>,
    workspace: Box<Workspace>,
}
impl Session {
    fn new(disk: &mut Disk) -> Self {
        let capacity = SectorCount((disk.bytes.len() / 512) as u32);
        let mounted = mount(disk, capacity, &FormatControl::new()).unwrap();
        Self { mounted, marks: vec![0; 66_002 / 8 + 1], workspace: Box::new(Workspace::new()) }
    }
    fn volume(&self) -> Volume<'_> {
        Volume { layout: &self.mounted.layout, card: Insertions(1) }
    }
    fn identify(&mut self, disk: &mut Disk, file: &[u8; 11]) -> Result<PictureIdentity, Refusal> {
        self.identify_with(disk, file, Partner::Refuse)
    }
    fn identify_with(&mut self, disk: &mut Disk, file: &[u8; 11], partner: Partner) -> Result<PictureIdentity, Refusal> {
        let mut workspace = std::mem::replace(&mut self.workspace, Box::new(Workspace::new()));
        let identity = identify(disk, &self.volume(), name(file), partner, &mut workspace);
        self.workspace = workspace;
        identity
    }
    fn erase_with(&mut self, disk: &mut Disk, picture: &PictureIdentity, conditions: Conditions, damaged: DamagedChain) -> Result<Space, Failure> {
        let volume = Volume { layout: &self.mounted.layout, card: Insertions(1) };
        erase_picture(disk, &volume, conditions, picture, Partner::Refuse, damaged, &mut self.marks, &mut self.workspace)
    }
    fn erase(&mut self, disk: &mut Disk, picture: &PictureIdentity) -> Result<Space, Failure> {
        self.erase_with(disk, picture, GOOD, DamagedChain::Refuse)
    }
}
/// Mounts, takes the target's identity, sets the fault and erases.
fn erase(disk: &mut Disk, fault: Option<Fault>) -> Result<Space, Failure> {
    let mut session = Session::new(disk);
    let identity = session.identify(disk, &TARGET).unwrap();
    disk.fault = fault;
    session.erase(disk, &identity)
}

fn named(disk: &Disk, file: &File) -> bool {
    let first = file.clusters.first().copied().unwrap_or(0);
    let wanted = entry(&file.name, file.attributes, first, file.size, file.time);
    disk.folder_entries().contains(&wanted) || file.name == *b"FFBOOT  BIN"
}
fn whole(disk: &Disk, table: u32, file: &File) -> bool {
    let taken = file.clusters.iter().all(|cluster| disk.get(table, *cluster) != 0);
    taken && disk.read_file(table, file.clusters.first().copied().unwrap_or(0), file.size).as_ref() == Some(&file.data())
}
fn others(disk: &Disk) -> Vec<File> {
    disk.files.iter().filter(|file| file.name != TARGET).cloned().collect()
}
/// By the camera's own reading: every named file is whole. The target may be gone, but not named without its data.
fn assert_all_whole(disk: &Disk, case: &str) {
    for file in others(disk) {
        assert!(named(disk, &file), "{case}: a name is gone");
        assert!(whole(disk, 0, &file), "{case}: {:?} is damaged", std::str::from_utf8(&file.name));
    }
    let target = disk.files.iter().find(|file| file.name == TARGET).unwrap();
    assert!(!named(disk, target) || whole(disk, 0, target), "{case}: a name without its picture");
}

const PHOTO: [u8; 11] = *b"DSCF0099JPG";

/// Saves a photo of `clusters` clusters as the camera does.
fn save_photo(disk: &mut Disk, clusters: usize) -> Result<File, SaveError> {
    let insertions = Insertions(disk.insertions);
    let layout = Session::new(disk).mounted.layout;
    let mut photo = picture(&PHOTO, &vec![0; clusters], 0x5830_0000);
    let mut writer = Box::new(PictureWriter::new());
    writer.open(disk, insertions, &layout, "A:/DCIM/100_FUJI", "DSCF0099.JPG", None)?;
    for piece in photo.data().chunks(5000) {
        writer.write(disk, piece)?;
    }
    writer.close(disk, FatTimestamp(photo.time))?;
    let entries = disk.folder_entries();
    let saved = entries.iter().find(|entry| entry[..11] == PHOTO).unwrap();
    let mut cluster = u32::from(u16::from_le_bytes([saved[26], saved[27]])) | u32::from(u16::from_le_bytes([saved[20], saved[21]])) << 16;
    for place in &mut photo.clusters {
        *place = cluster;
        cluster = disk.get(0, cluster);
    }
    Ok(photo)
}

/// A writer that takes every cluster table 1 calls free.
fn save_by_table_1(disk: &mut Disk, clusters: usize) {
    let chain: Vec<u32> = (2..disk.clusters + 2).filter(|cluster| disk.get(0, *cluster) == 0).take(clusters).collect();
    disk.chain(&chain);
    for cluster in chain {
        disk.cluster_mut(cluster).fill(0x33);
    }
}

fn changed(before: &[u8], after: &[u8]) -> Vec<usize> {
    before.chunks(512).zip(after.chunks(512)).enumerate()
        .filter(|(_, (before, after))| before != after)
        .flat_map(|(sector, (before, after))| (0..512).filter(move |at| before[*at] != after[*at]).map(move |at| sector * 512 + at))
        .collect()
}

#[test]
fn an_erase_gives_back_the_space_and_changes_nothing_else() {
    for kind in KINDS {
        for (index, clusters) in shapes(kind).into_iter().chain([vec![]]).enumerate() {
            let mut disk = disk(kind, picture(&TARGET, &clusters, 0x5822_4444));
            let before = disk.clone();
            assert_eq!(erase(&mut disk, None), Ok(Space::Returned), "{kind:?} {index}");
            assert_all_whole(&disk, "finished");
            let mut wanted = before.clone();
            for cluster in &clusters {
                wanted.set_both(*cluster, 0);
            }
            if kind == FatKind::Fat32 {
                for information in [1, 7] {
                    wanted.sector_mut(PARTITION + information)[488..496].fill(0xff);
                }
            }
            // The upper four bits of a FAT32 entry stay, and `set_both` writes the same ones.
            let slot = 3;
            let mut gone = entry(&TARGET, 0x20, clusters.first().copied().unwrap_or(0), before.files[2].size, 0x5822_4444);
            gone[0] = 0xe5;
            wanted.folder_slot(slot, &gone);
            assert_eq!(changed(&wanted.bytes, &disk.bytes), [0usize; 0], "{kind:?} {index}");
        }
    }
}

#[test]
fn a_volume_may_start_anywhere() {
    for start in [0, 63, 127, 128] {
        for kind in KINDS {
            let mut disk = Disk::starting_at(start, kind, 0, &[picture(b"DSCF0001JPG", &[30, 31], 1), picture(&TARGET, &[40, 41, 50], 2)]);
            let before = disk.clone();
            assert_eq!(erase(&mut disk, None), Ok(Space::Returned), "{start} {kind:?}");
            assert_all_whole(&disk, "erased");
            let saved = save_photo(&mut disk, 3).unwrap();
            assert_all_whole(&disk, "saved");
            assert!(whole(&disk, 0, &saved), "{start} {kind:?}");
            assert_eq!(disk.bytes[..start as usize * 512], before.bytes[..start as usize * 512]);
        }
    }
}

#[test]
fn a_long_erase_writes_each_table_sector_once() {
    let clusters: Vec<u32> = (200..991).collect();
    let mut disk = Disk::new(FatKind::Fat32, 0, &[picture(&TARGET, &clusters, 1)]);
    assert_eq!(erase(&mut disk, None), Ok(Space::Returned));
    assert_eq!(disk.writes.len(), 2 + 1 + 2 * 7);
}

#[test]
fn a_cut_at_any_write_costs_no_other_picture() {
    for kind in KINDS {
        for clusters in shapes(kind) {
            let start = disk(kind, picture(&TARGET, &clusters, 0x5822_4444));
            let mut finished = start.clone();
            erase(&mut finished, None).unwrap();
            for at in 0..finished.writes.len() {
                for cut in [Cut::Clean, Cut::LastLost] {
                    let case = format!("{kind:?} {clusters:?} write {at} {cut:?}");
                    let mut disk = start.clone();
                    let _ = erase(&mut disk, Some(Fault::Cut { at, cut }));
                    disk.restart();
                    assert_all_whole(&disk, &case);
                    Session::new(&mut disk);
                    // One photo into the freed space, and one that takes all space there is in the first sectors.
                    for size in [clusters.len(), 400] {
                        let mut disk = disk.clone();
                        let photo = save_photo(&mut disk, size).unwrap_or_else(|error| panic!("{case}: {error:?}"));
                        assert_all_whole(&disk, &case);
                        assert!(whole(&disk, 0, &photo), "{case}: the new photo");
                        // Half of a FAT12 entry over a sector's edge leads anywhere, and nobody owns it.
                        let straddling = edge(kind) - 1;
                        let half = kind == FatKind::Fat12 && clusters.contains(&straddling) && ![0, start.get(0, straddling)].contains(&disk.get(0, straddling));
                        assert!(half || is_uncrossed(&mut disk) == Ok(()), "{case}");
                    }
                }
            }
        }
    }
}

#[test]
fn a_torn_write_harms_only_what_shares_its_sector_and_never_both_tables() {
    for kind in KINDS {
        for clusters in shapes(kind) {
            let start = disk(kind, picture(&TARGET, &clusters, 0x5822_4444));
            let mut finished = start.clone();
            erase(&mut finished, None).unwrap();
            for (at, &sector) in finished.writes.iter().enumerate() {
                for cut in [Cut::HalfWritten, Cut::Garbage] {
                    let case = format!("{kind:?} {clusters:?} write {at} {cut:?}");
                    let mut disk = start.clone();
                    let _ = erase(&mut disk, Some(Fault::Cut { at, cut }));
                    disk.restart();
                    let in_table = |table: u32| (start.fat_start + table * start.fat_sectors..start.fat_start + (table + 1) * start.fat_sectors).contains(&sector);
                    let folder = !in_table(0) && !in_table(1) && sector >= start.root_start;
                    let good = u32::from(in_table(0));
                    let check = |disk: &Disk| for file in others(disk) {
                        assert!(whole(disk, good, &file), "{case}: {:?} lost its data", std::str::from_utf8(&file.name));
                        assert!(folder || named(disk, &file), "{case}: a name is gone");
                    };
                    check(&disk);
                    if !folder {
                        // The first sector of a table holds the chains of `DCIM` and the folder.
                        let folder_chain = cut == Cut::Garbage && [0, start.fat_sectors].contains(&(sector.wrapping_sub(start.fat_start)));
                        assert_eq!(save_photo(&mut disk, 400).err(), folder_chain.then_some(SaveError::NeedsCheck), "{case}");
                        check(&disk);
                    }
                }
            }
        }
    }
}

/// The camera's own allocator after a torn write in either table.
#[test]
fn the_allocator_gives_out_no_cluster_of_a_picture_after_a_torn_write() {
    for kind in KINDS {
        let start = disk(kind, picture(&TARGET, &[40, 41], 1));
        let mut finished = start.clone();
        erase(&mut finished, None).unwrap();
        let tables = start.fat_start..start.fat_start + 2 * start.fat_sectors;
        for at in (0..finished.writes.len()).filter(|at| tables.contains(&finished.writes[*at])) {
            let mut disk = start.clone();
            let _ = erase(&mut disk, Some(Fault::Cut { at, cut: Cut::Garbage }));
            disk.restart();
            let layout = Session::new(&mut disk).mounted.layout;
            let owned: Vec<u32> = others(&disk).into_iter().flat_map(|file| file.clusters).collect();
            for _ in 0..10 {
                let cluster = allocate_cluster(&mut disk, &layout, None, None).unwrap();
                assert!(!owned.contains(&cluster.0), "{kind:?} write {at}: {cluster:?}");
            }
        }
    }
}

fn table_sectors(disk: &Disk, index: u32) -> [Vec<u8>; 2] {
    [0, 1].map(|table| disk.sector(disk.fat_start + table * disk.fat_sectors + index).to_vec())
}

#[test]
fn a_sector_left_with_different_copies_stays_as_it_is() {
    for kind in KINDS {
        let mut disk = disk(kind, picture(&TARGET, &[60], 1));
        let between_the_tables = if kind == FatKind::Fat32 { 4 } else { 2 };
        let _ = erase(&mut disk, Some(Fault::Cut { at: between_the_tables, cut: Cut::Clean }));
        disk.restart();
        let closed = table_sectors(&disk, 0);
        assert_ne!(closed[0], closed[1]);
        let layout = Session::new(&mut disk).mounted.layout;
        let taken = allocate_cluster(&mut disk, &layout, None, None).unwrap();
        assert!(taken.0 >= edge(kind), "{kind:?}: {taken:?}");
        let mut session = Session::new(&mut disk);
        let identity = session.identify(&mut disk, b"DSCF0004MOV").unwrap();
        assert_eq!(session.erase(&mut disk, &identity), Err(Failure::Refused(Refusal::Damaged(Damage::TablesDiffer))));
        assert_eq!(session.erase_with(&mut disk, &identity, GOOD, DamagedChain::EraseNameOnly), Ok(Space::KeptDamaged));
        assert_eq!(table_sectors(&disk, 0), closed, "{kind:?}");
    }
}

#[test]
fn a_difference_in_any_entry_closes_the_sector() {
    for kind in KINDS {
        for (entry, value) in [(34, 0), (100, 77)] {
            let mut disk = disk(kind, picture(&TARGET, &[60], 1));
            disk.set(1, entry, value);
            assert_eq!(refused(&mut disk, |_| {}, GOOD), Refusal::Damaged(Damage::TablesDiffer), "{kind:?} {entry}");
        }
    }
}

#[test]
fn a_second_cut_leaves_the_good_copy_of_a_damaged_table_sector() {
    for kind in KINDS {
        let mut damaged = disk(kind, picture(&TARGET, &[edge(kind) + 40], 1));
        let good = table_sectors(&damaged, 0)[1].clone();
        // The entry of DSCF0004 is the one that still agrees.
        for cluster in (30..34).chain(35..64) {
            damaged.set(0, cluster, 0);
        }
        for at in 0..8 {
            for cut in [Cut::Clean, Cut::HalfWritten, Cut::Garbage, Cut::LastLost] {
                let mut disk = damaged.clone();
                let mut session = Session::new(&mut disk);
                let identity = session.identify(&mut disk, b"DSCF0004MOV").unwrap();
                disk.fault = Some(Fault::Cut { at, cut });
                let _ = session.erase_with(&mut disk, &identity, GOOD, DamagedChain::EraseNameOnly);
                assert_eq!(table_sectors(&disk, 0)[1], good, "{kind:?} write {at} {cut:?}");
            }
        }
    }
}

/// The volumes of `cards_for_a_computers_check`, after `computer-check.sh` had them repaired.
#[test]
#[ignore = "reads files from PICTURE_ERASE_CARDS"]
fn repaired_cards_are_open_again() {
    let folder = std::path::PathBuf::from(std::env::var_os("PICTURE_ERASE_CARDS").unwrap());
    for kind in KINDS {
        for at in 2.. {
            let Ok(volume) = std::fs::read(folder.join(format!("{kind:?}-{at}"))) else {
                assert!(at > 4);
                break;
            };
            let mut disk = disk(kind, picture(&TARGET, &shapes(kind)[3], 1));
            disk.bytes[PARTITION as usize * 512..].copy_from_slice(&volume);
            let mut session = Session::new(&mut disk);
            let identity = session.identify(&mut disk, b"DSCF0001JPG").unwrap();
            assert_eq!(session.erase(&mut disk, &identity), Ok(Space::Returned), "{kind:?} {at}");
        }
    }
}

/// Writes the volumes for `computer-check.sh`: each erase cut before every write, and finished. `crossed` holds a damaged one.
#[test]
#[ignore = "writes files into PICTURE_ERASE_CARDS"]
fn cards_for_a_computers_check() {
    let folder = std::path::PathBuf::from(std::env::var_os("PICTURE_ERASE_CARDS").unwrap());
    for kind in KINDS {
        let write = |name: String, disk: &Disk| std::fs::write(folder.join(name), &disk.bytes[PARTITION as usize * 512..]).unwrap();
        let start = disk(kind, picture(&TARGET, &shapes(kind)[3], 1));
        let mut finished = start.clone();
        erase(&mut finished, None).unwrap();
        for at in 0..=finished.writes.len() {
            let mut disk = start.clone();
            let _ = erase(&mut disk, Some(Fault::Cut { at, cut: Cut::Clean }));
            write(format!("{kind:?}-{at}"), &disk);
        }
        let mut crossed = start.clone();
        crossed.set_both(42, 32);
        write(format!("crossed-{kind:?}"), &crossed);
    }
}

/// The control for the rule the photo's writer has to keep.
#[test]
fn a_writer_that_asks_table_1_alone_would_overwrite_a_picture_after_a_torn_write() {
    let clusters = shapes(FatKind::Fat32).swap_remove(0);
    let start = disk(FatKind::Fat32, picture(&TARGET, &clusters, 1));
    let mut disk = start.clone();
    let table_1 = 3;
    let _ = erase(&mut disk, Some(Fault::Cut { at: table_1, cut: Cut::Garbage }));
    assert_eq!(disk.writes[table_1], start.fat_start);
    disk.restart();
    save_by_table_1(&mut disk, 400);
    assert!(others(&disk).iter().any(|file| !whole(&disk, 1, file)));
}

#[test]
fn the_folder_sector_decides_what_an_erase_answers() {
    let kind = FatKind::Fat16;
    let start = disk(kind, picture(&TARGET, &[60, 58, 70], 1));
    let run = |fault| {
        let mut disk = start.clone();
        let result = erase(&mut disk, Some(fault));
        (result, disk)
    };
    let (result, disk) = run(Fault::WriteLost { at: 0 });
    assert_eq!((result, disk.bytes == start.bytes, disk.stop.0.stopped()), (Err(Failure::NotErased), true, false));
    let (result, disk) = run(Fault::WriteError { at: 0, arrives: false });
    assert_eq!((result, disk.bytes == start.bytes, disk.stop.0.stopped()), (Err(Failure::NotErased), true, false));
    // The card may bring the name back: its chain stays.
    for fault in [Fault::WriteError { at: 0, arrives: true }, Fault::FlushError { at: 0 }] {
        let (result, disk) = run(fault);
        assert_eq!((result, disk.writes.len(), disk.stop.0.stopped()), (Ok(Space::Kept), 1, false));
    }
    for fault in [Fault::Neighbour { at: 0 }, Fault::Unreadable { at: 0 }] {
        let (result, disk) = run(fault);
        assert_eq!((result, disk.writes.len(), disk.stop.0.stopped()), (Err(Failure::FolderDamaged), 1, true));
        assert!([60, 58, 70].iter().all(|cluster| disk.get(0, *cluster) != 0));
    }
}

#[test]
fn a_table_sector_that_fails_ends_the_erase_and_only_a_damaged_one_closes_the_card() {
    let start = disk(FatKind::Fat16, picture(&TARGET, &[60, 58, 70], 1));
    for at in [1, 2] {
        for (fault, space, closed) in [
            (Fault::WriteLost { at }, Space::Kept, false),
            (Fault::WriteError { at, arrives: false }, Space::Kept, false),
            (Fault::WriteError { at, arrives: true }, Space::Kept, false),
            (Fault::FlushError { at }, Space::Kept, false),
            (Fault::Neighbour { at }, Space::CardDamaged, true),
            (Fault::Unreadable { at }, Space::CardDamaged, true),
        ] {
            let mut disk = start.clone();
            assert_eq!(erase(&mut disk, Some(fault)), Ok(space), "{fault:?}");
            assert_eq!((disk.writes.len(), disk.stop.0.stopped()), (at + 1, closed), "{fault:?}");
        }
    }
}

#[test]
fn a_free_count_that_fails_leaves_the_picture_and_only_a_damaged_one_closes_the_card() {
    let start = disk(FatKind::Fat32, picture(&TARGET, &[60, 58, 70], 1));
    for at in [0, 1] {
        for (fault, failure, closed) in [
            (Fault::WriteLost { at }, Failure::NotErased, false),
            (Fault::WriteError { at, arrives: false }, Failure::NotErased, false),
            (Fault::WriteError { at, arrives: true }, Failure::NotErased, false),
            (Fault::FlushError { at }, Failure::NotErased, false),
            (Fault::Neighbour { at }, Failure::CountDamaged, true),
            (Fault::Unreadable { at }, Failure::CountDamaged, true),
        ] {
            let mut disk = start.clone();
            assert_eq!(erase(&mut disk, Some(fault)), Err(failure), "{fault:?}");
            assert_eq!((disk.writes.len(), disk.stop.0.stopped()), (at + 1, closed), "{fault:?}");
            assert!(disk.files.iter().all(|file| named(&disk, file) && whole(&disk, 0, file)), "{fault:?}");
        }
    }
}

/// Whether the sector may be written with `change` made to it.
fn permitted(disk: &Disk, permit: Permit<'_>, sector: Sector, change: impl Fn(&mut [u8])) -> bool {
    let mut disk = disk.clone();
    let layout = Session::new(&mut disk).mounted.layout;
    let mut page = disk.sector(sector.0).to_vec();
    change(&mut page);
    let result = Permitted::new(&mut disk, &layout, permit, Insertions(1), &mut Compared::new()).write(sector, &page);
    assert_eq!(result.is_ok(), !disk.writes.is_empty());
    result.is_ok()
}
#[test]
fn the_permit_refuses_a_wrong_sector_byte_or_bit() {
    let card = disk(FatKind::Fat32, picture(&TARGET, &[60], 1));
    let folder = Sector(card.data_start + 2);
    let names = Permit::Names { sector: folder, entries: 1 << 3 };
    assert!(permitted(&card, names, folder, |page| page[96] = 0xe5));
    assert!(!permitted(&card, names, Sector(folder.0 + 1), |page| page[96] = 0xe5));
    assert!(!permitted(&card, names, folder, |page| page[96] = 0));
    assert!(!permitted(&card, names, folder, |page| page[64] = 0xe5));
    assert!(!permitted(&card, names, folder, |page| { page[96] = 0xe5; page[97] ^= 1 }));

    let count = Sector(PARTITION + 1);
    let hint = Permit::Hint { sector: count };
    assert!(permitted(&card, hint, count, |page| page[488..496].fill(0xff)));
    assert!(!permitted(&card, hint, Sector(PARTITION + 7), |page| page[488..496].fill(0xff)));
    assert!(!permitted(&card, hint, count, |page| page[488..496].fill(0)));
    assert!(!permitted(&card, hint, count, |page| page[487..496].fill(0xff)));

    for kind in KINDS {
        let mut card = disk(kind, picture(&TARGET, &[60], 1));
        if kind == FatKind::Fat32 {
            // The upper four bits belong to no entry.
            card.sector_mut(card.fat_start)[60 * 4 + 3] |= 0xa0;
        }
        let edits = [TableEdit { cluster: Cluster(60), from: card.get(0, 60), value: 0 }];
        let free = Permit::Table(&edits);
        let (at, own): (usize, &[u8]) = match kind {
            FatKind::Fat12 => (90, &[0xff, 0x0f]),
            FatKind::Fat16 => (120, &[0xff, 0xff]),
            _ => (240, &[0xff, 0xff, 0xff, 0x0f]),
        };
        let clear = |page: &mut [u8]| for (byte, own) in page[at..].iter_mut().zip(own) { *byte &= !own };
        for table in [card.fat_start, card.fat_start + card.fat_sectors] {
            assert!(permitted(&card, free, Sector(table), clear), "{kind:?}");
            assert!(!permitted(&card, free, Sector(table + 1), |page| page[at] ^= 1), "{kind:?}");
            for bit in 0..8 {
                for byte in at - 1..at + own.len() + 1 {
                    let wrong = |page: &mut [u8]| { clear(page); page[byte] ^= 1 << bit };
                    assert!(!permitted(&card, free, Sector(table), wrong), "{kind:?} byte {byte} bit {bit}");
                }
            }
        }
        for outside in [PARTITION, 64, card.data_start, card.fat_start + 2 * card.fat_sectors] {
            assert!(!permitted(&card, free, Sector(outside), |page| page[0] ^= 1), "{kind:?} sector {outside}");
        }
    }
}

#[test]
fn a_photo_saved_and_erased_leaves_every_other_file_and_all_the_space() {
    for kind in KINDS {
        let mut disk = disk(kind, picture(&TARGET, &[60], 1));
        let taken = |disk: &Disk| (2..disk.clusters + 2).filter(|cluster| disk.get(0, *cluster) != 0 || disk.get(1, *cluster) != 0).collect::<Vec<_>>();
        let before = taken(&disk);
        let photo = save_photo(&mut disk, 300).unwrap();
        assert!(whole(&disk, 0, &photo) && whole(&disk, 1, &photo), "{kind:?}");
        let mut session = Session::new(&mut disk);
        let identity = session.identify(&mut disk, &PHOTO).unwrap();
        assert_eq!(session.erase(&mut disk, &identity), Ok(Space::Returned), "{kind:?}");
        assert_eq!(taken(&disk), before, "{kind:?}");
        assert_all_whole(&disk, "saved and erased");
        assert!(disk.folder_entries().iter().all(|entry| entry[..11] != PHOTO), "{kind:?}");
    }
}

#[test]
fn a_card_stopped_by_an_erase_takes_no_photo() {
    let mut disk = disk(FatKind::Fat32, picture(&TARGET, &[60, 61], 1));
    let first_table_write = 3;
    assert_eq!(erase(&mut disk, Some(Fault::Neighbour { at: first_table_write })), Ok(Space::CardDamaged));
    let (bytes, writes) = (disk.bytes.clone(), disk.writes.len());
    assert_eq!(save_photo(&mut disk, 3).err(), Some(SaveError::Stopped));
    assert!(disk.bytes == bytes && disk.writes.len() == writes);
}

#[test]
fn a_card_stopped_by_a_photo_loses_no_picture_to_an_erase() {
    let start = disk(FatKind::Fat16, picture(&TARGET, &[60, 61], 1));
    let mut finished = start.clone();
    save_photo(&mut finished, 3).unwrap();
    let tables = start.fat_start..start.fat_start + 2 * start.fat_sectors;
    let first_table_write = finished.writes.iter().position(|sector| tables.contains(sector)).unwrap();
    let mut disk = start.clone();
    disk.fault = Some(Fault::Neighbour { at: first_table_write });
    assert!(save_photo(&mut disk, 3).is_err());
    let bytes = disk.bytes.clone();
    let mut session = Session::new(&mut disk);
    let identity = session.identify(&mut disk, b"DSCF0004MOV").unwrap();
    assert_eq!(session.erase(&mut disk, &identity), Err(Failure::Refused(Refusal::CardClosed)));
    assert!(disk.bytes == bytes);
}

#[test]
fn a_closed_card_takes_no_other_erase() {
    let mut disk = disk(FatKind::Fat16, picture(&TARGET, &[60], 1));
    let mut session = Session::new(&mut disk);
    let identities = [TARGET, *b"DSCF0004MOV"].map(|file| session.identify(&mut disk, &file).unwrap());
    disk.fault = Some(Fault::Neighbour { at: 0 });
    assert_eq!(session.erase(&mut disk, &identities[0]), Err(Failure::FolderDamaged));
    assert_eq!(session.erase(&mut disk, &identities[1]), Err(Failure::Refused(Refusal::CardClosed)));
}

fn refused(disk: &mut Disk, edit: impl Fn(&mut PictureIdentity), conditions: Conditions) -> Refusal {
    let mut session = Session::new(disk);
    let mut identity = session.identify(disk, &TARGET).unwrap();
    edit(&mut identity);
    let before = disk.bytes.clone();
    let result = session.erase_with(disk, &identity, conditions, DamagedChain::Refuse);
    assert!(disk.writes.is_empty() && disk.bytes == before);
    match result {
        Err(Failure::Refused(refusal)) => refusal,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_picture_that_is_not_the_one_shown_stays() {
    let mut disk = disk(FatKind::Fat16, picture(&TARGET, &[60, 61], 1));
    for edit in [
        |identity: &mut PictureIdentity| identity.size += 1,
        |identity: &mut PictureIdentity| identity.first.0 += 1,
        |identity: &mut PictureIdentity| identity.modified.0 += 1,
        |identity: &mut PictureIdentity| identity.head.0 ^= 1,
        |identity: &mut PictureIdentity| identity.name = name(b"DSCF0003JPG"),
        |identity: &mut PictureIdentity| identity.name = name(b"_SCF0002JPG"),
        |identity: &mut PictureIdentity| identity.name = PictureName::new(ShortName(*b"100OLYMP   "), ShortName(TARGET)).unwrap(),
    ] {
        assert_eq!(refused(&mut disk, edit, GOOD), Refusal::PictureChanged);
    }
    assert_eq!(refused(&mut disk, |identity| identity.card.0 += 1, GOOD), Refusal::CardChanged);
}

#[test]
fn pictures_that_share_the_number_stay() {
    let same = |name: &[u8; 11], cluster| picture(name, &[cluster], 1);
    let mut disk = Disk::new(FatKind::Fat16, 0, &[same(b"_SCF0002JPG", 60), same(b"DSCF0002MOV", 61), same(&TARGET, 62)]);
    // A second folder with a picture of the same name, size and time.
    let twin = same(&TARGET, 71);
    disk.chain(&[70]);
    disk.chain(&[71]);
    disk.slots(70, 0, &[entry(b".          ", 0x10, 70, 0, 0), entry(b"..         ", 0x10, 3, 0, 0), entry(&twin.name, 0x20, 71, twin.size, 1)]);
    disk.cluster_mut(71)[..twin.size as usize].copy_from_slice(&twin.data());
    disk.slots(3, 3, &[entry(b"100OLYMP   ", 0x10, 70, 0, 0)]);
    let before = disk.clone();

    assert_eq!(erase(&mut disk, None), Ok(Space::Returned));

    let mut wanted = before;
    wanted.set_both(62, 0);
    let mut gone = entry(&TARGET, 0x20, 62, twin.size, 1);
    gone[0] = 0xe5;
    wanted.folder_slot(4, &gone);
    assert!(wanted.bytes == disk.bytes);
}

/// Same names, sizes, places and times: only the content differs.
#[test]
fn a_twin_on_another_card_stays() {
    let mut shown = disk(FatKind::Fat32, picture(&TARGET, &[60, 61], 1));
    let mut twin = shown.clone();
    twin.cluster_mut(60)[4] ^= 1;
    let mut session = Session::new(&mut shown);
    let identity = session.identify(&mut shown, &TARGET).unwrap();
    assert_eq!(session.erase(&mut twin, &identity), Err(Failure::Refused(Refusal::PictureChanged)));
    twin.insertions += 1;
    assert_eq!(session.erase(&mut twin, &identity), Err(Failure::Refused(Refusal::CardChanged)));
}

#[test]
fn a_card_put_in_during_the_erase_is_never_written() {
    for kind in KINDS {
        let start = disk(kind, picture(&TARGET, &shapes(kind)[2], 1));
        let mut finished = start.clone();
        erase(&mut finished, None).unwrap();
        for at in 0..finished.writes.len() {
            let other = disk(kind, picture(&TARGET, &[50], 2));
            let mut disk = start.clone();
            disk.other_card = Some(other.bytes.clone());
            let result = erase(&mut disk, Some(Fault::Swapped { at }));
            assert!(disk.bytes == other.bytes, "{kind:?} write {at}");
            assert!(!disk.stop.0.stopped() && disk.writes.len() == at + 1, "{kind:?} write {at}: {result:?}");
            assert_ne!(result, Ok(Space::Returned), "{kind:?} write {at}");
        }
    }
}

#[test]
fn conditions_are_checked_first() {
    let mut disk = disk(FatKind::Fat16, picture(&TARGET, &[60], 1));
    assert_eq!(refused(&mut disk, |_| {}, Conditions { supply: Supply::Low, ..GOOD }), Refusal::SupplyLow);
    assert_eq!(refused(&mut disk, |_| {}, Conditions { file_open: true, ..GOOD }), Refusal::FileOpen);
    assert_eq!(refused(&mut disk, |_| {}, Conditions { write_protected: true, ..GOOD }), Refusal::WriteProtected);
    let allowed = [0, 1, 2, 3, 4, 5, 10, u32::MAX].map(|level| Supply::from_level(level) == Supply::Sufficient);
    assert_eq!(allowed, [true, true, false, false, true, false, false, false]);
}

#[test]
fn protected_and_foreign_entries_stay() {
    for (attributes, refusal) in [(0x21, Refusal::Protected), (0x22, Refusal::NotAPicture), (0x24, Refusal::NotAPicture), (0x10, Refusal::NotAPicture)] {
        let mut before = disk(FatKind::Fat16, picture(&TARGET, &[60], 1));
        let mut session = Session::new(&mut before);
        let identity = session.identify(&mut before, &TARGET).unwrap();
        let mut disk = disk(FatKind::Fat16, File { attributes, ..picture(&TARGET, &[60], 1) });
        assert_eq!(session.identify(&mut disk, &TARGET), Err(refusal), "{attributes:#x}");
        assert_eq!(session.erase(&mut disk, &identity), Err(Failure::Refused(refusal)), "{attributes:#x}");
        assert!(disk.writes.is_empty());
    }
}

#[test]
fn neither_file_of_a_raw_and_jpeg_pair_goes_alone() {
    for kind in KINDS {
        let mut disk = Disk::new(kind, 0, &[picture(b"DSCF0002JPG", &[60], 1), picture(b"DSCF0002RAF", &[61], 1), picture(b"DSCF0003RAF", &[62], 1)]);
        let mut session = Session::new(&mut disk);
        for file in [b"DSCF0002JPG", b"DSCF0002RAF"] {
            assert_eq!(session.identify(&mut disk, file), Err(Refusal::Pair));
        }
        let alone = session.identify(&mut disk, b"DSCF0003RAF").unwrap();
        // The partner came after the question.
        let slot = disk.free_folder_slot();
        disk.folder_slot(slot, &entry(b"DSCF0003JPG", 0x20, 0, 0, 1));
        assert_eq!(session.erase(&mut disk, &alone), Err(Failure::Refused(Refusal::Pair)));
        assert!(disk.writes.is_empty());

        // Together, the RAW first.
        let raw = session.identify_with(&mut disk, b"DSCF0002RAF", Partner::Goes).unwrap();
        let jpeg = session.identify_with(&mut disk, b"DSCF0002JPG", Partner::Goes).unwrap();
        let volume = Volume { layout: &session.mounted.layout, card: Insertions(1) };
        assert_eq!(erase_picture(&mut disk, &volume, GOOD, &raw, Partner::Goes, DamagedChain::Refuse, &mut session.marks, &mut session.workspace), Ok(Space::Returned));
        assert_eq!(session.erase(&mut disk, &jpeg), Ok(Space::Returned));
        assert!([60, 61].iter().all(|&cluster| disk.get(0, cluster) == 0) && disk.get(0, 62) != 0);
    }
}

const JPEG: [u8; 11] = *b"DSCF0002JPG";
const RAW: [u8; 11] = *b"DSCF0002RAF";

fn pair(kind: FatKind) -> Disk {
    Disk::new(kind, 0, &[picture(b"DSCF0001JPG", &[59], 1), picture(&JPEG, &[60, 61], 1), picture(&RAW, &[62, 63, 64], 1), picture(b"DSCF0003JPG", &[65], 1)])
}
/// Damages the chain after the question, then erases what the JPEG on the display stands for.
fn erase_pair(disk: &mut Disk, damage: Option<u32>, damaged: DamagedChain, fault: Option<Fault>) -> Outcome {
    if let Some(cluster) = damage {
        disk.set_both(cluster, 0);
    }
    let mut session = Session::new(disk);
    let shown = session.identify_with(disk, &JPEG, Partner::Goes).unwrap();
    let other = session.identify_with(disk, &RAW, Partner::Goes).unwrap();
    disk.fault = fault;
    let volume = Volume { layout: &session.mounted.layout, card: Insertions(1) };
    erase_shown(disk, &volume, GOOD, &shown, Some(&other), damaged, &mut session.marks, &mut session.workspace)
}
fn has(disk: &Disk, name: &[u8; 11]) -> bool {
    disk.folder_entries().iter().any(|entry| entry[..11] == *name)
}

#[test]
fn a_damaged_file_of_a_pair_is_said_before_the_first_write() {
    for (cluster, returned) in [(61, 3), (63, 2)] {
        let mut disk = pair(FatKind::Fat16);
        assert_eq!(erase_pair(&mut disk, Some(cluster), DamagedChain::Refuse, None), Outcome { answer: Answer::ChainDamaged, returned: 0 });
        assert!(disk.writes.is_empty());

        let outcome = erase_pair(&mut disk, None, DamagedChain::EraseNameOnly, None);
        assert_eq!(outcome, Outcome { answer: Answer::ErasedSpaceKept, returned }, "{cluster}");
        assert!(!has(&disk, &JPEG) && !has(&disk, &RAW) && has(&disk, b"DSCF0001JPG") && has(&disk, b"DSCF0003JPG"));
    }
}

#[test]
fn only_the_pictures_own_other_file_goes_with_it() {
    let mut disk = pair(FatKind::Fat16);
    let mut session = Session::new(&mut disk);
    let shown = session.identify_with(&mut disk, b"DSCF0001JPG", Partner::Goes).unwrap();
    let other = session.identify_with(&mut disk, &RAW, Partner::Goes).unwrap();
    let volume = Volume { layout: &session.mounted.layout, card: Insertions(1) };
    let outcome = erase_shown(&mut disk, &volume, GOOD, &shown, Some(&other), DamagedChain::Refuse, &mut session.marks, &mut session.workspace);
    assert_eq!((outcome, disk.writes.len()), (Outcome { answer: Answer::Changed, returned: 0 }, 0));
}

#[test]
fn a_chain_that_reads_differently_after_the_name_is_gone_frees_no_other_picture() {
    let mut disk = pair(FatKind::Fat16);
    let links = [0, 1].map(|table| (disk.fat_start + table * disk.fat_sectors) as usize * 512 + 60 * 2);
    let mut session = Session::new(&mut disk);
    let jpeg = session.identify_with(&mut disk, &JPEG, Partner::Goes).unwrap();
    // Cluster 59 is the first picture.
    disk.fault = Some(Fault::Turned { at: 0, places: links, value: [59, 0] });
    let volume = Volume { layout: &session.mounted.layout, card: Insertions(1) };
    let result = erase_picture(&mut disk, &volume, GOOD, &jpeg, Partner::Goes, DamagedChain::Refuse, &mut session.marks, &mut session.workspace);
    assert_eq!(result, Ok(Space::Kept));
    assert_ne!(disk.get(0, 59), 0);
}

#[test]
fn a_cut_leaves_the_jpeg_of_a_pair_until_the_raw_is_gone() {
    for kind in KINDS {
        let mut finished = pair(kind);
        assert_eq!(erase_pair(&mut finished, None, DamagedChain::Refuse, None), Outcome { answer: Answer::Erased, returned: 5 });
        assert!([60, 61, 62, 63, 64].iter().all(|&cluster| finished.get(0, cluster) == 0));
        for at in 0..finished.writes.len() {
            let mut disk = pair(kind);
            let files = disk.files.clone();
            erase_pair(&mut disk, None, DamagedChain::Refuse, Some(Fault::Cut { at, cut: Cut::Clean }));
            disk.restart();
            for file in files.iter().filter(|file| has(&disk, &file.name)) {
                assert!(whole(&disk, 0, file), "{kind:?} write {at}");
            }
            assert!(has(&disk, &JPEG) || !has(&disk, &RAW), "{kind:?} write {at}");
        }
    }
}

#[test]
fn the_jpeg_stays_when_the_card_does_not_confirm_that_the_raw_is_gone() {
    // FAT16 has no free count, so the RAW's name is the first write.
    let mut disk = pair(FatKind::Fat16);
    let jpeg = disk.files.iter().find(|file| file.name == JPEG).unwrap().clone();
    let outcome = erase_pair(&mut disk, None, DamagedChain::Refuse, Some(Fault::WriteError { at: 0, arrives: true }));
    assert_eq!(outcome, Outcome { answer: Answer::HalfErased, returned: 0 });
    assert!(!has(&disk, &RAW) && has(&disk, &JPEG) && whole(&disk, 0, &jpeg));
    assert_eq!(disk.writes.len(), 1);
}

#[test]
fn half_a_pair_is_said_and_a_closed_card_too() {
    let mut finished = pair(FatKind::Fat16);
    erase_pair(&mut finished, None, DamagedChain::Refuse, None);
    let answers: Vec<Answer> = (0..finished.writes.len())
        .map(|at| {
            let mut disk = pair(FatKind::Fat16);
            let outcome = erase_pair(&mut disk, None, DamagedChain::Refuse, Some(Fault::Neighbour { at }));
            assert!(outcome.answer != Answer::HalfErased || has(&disk, &JPEG) && !has(&disk, &RAW), "write {at}: {outcome:?}");
            assert!(outcome.answer != Answer::HalfErased || !disk.stop.0.stopped(), "write {at}: {outcome:?}");
            outcome.answer
        })
        .collect();
    assert!(answers.contains(&Answer::HalfErasedCardClosed));
}

#[test]
fn only_dcf_pictures_have_a_name() {
    let named = |folder: &[u8; 11], file: &[u8; 11]| PictureName::new(ShortName(*folder), ShortName(*file)).is_some();
    assert!(named(b"100_FUJI   ", b"DSCF9999JPG") && named(b"999ABCDE   ", b"_ABC0001RAF"));
    for (folder, file) in [
        (b"099_FUJI   ", b"DSCF0001JPG"),
        (b"100_FUJ    ", b"DSCF0001JPG"),
        (b"MISC       ", b"DSCF0001JPG"),
        (b"100_FUJI   ", b"DSCF0000JPG"),
        (b"100_FUJI   ", b"DSCF00A1JPG"),
        (b"100_FUJI   ", b"DSCF0001TXT"),
        (b"100_FUJI   ", b"FFBOOT  BIN"),
    ] {
        assert!(!named(folder, file));
    }
}

/// Damages the card in memory after it was built.
#[test]
fn a_path_names_a_picture_only_in_a_folder_of_dcim() {
    let named = |path: &[u8]| PictureName::from_path(path);
    let whole = Some(PictureName::new(FOLDER, ShortName(TARGET)).unwrap());
    let mut padded = [0; 48];
    padded[..29].copy_from_slice(b"A:\\DCIM\\100_FUJI\\DSCF0002.JPG");
    assert_eq!(named(&padded), whole);
    assert_eq!(named(b"a:\\dcim\\100_fuji\\dscf0002.jpg"), whole);
    for other in [
        &b"A:\\DCIM\\100_FUJI"[..], b"A:\\DCIM\\DSCF0002.JPG", b"A:\\100_FUJI\\DSCF0002.JPG", b"A:\\DCIM\\100_FUJI\\X\\DSCF0002.JPG",
        b"A:\\DCIM\\100_FUJI\\*.JPG", b"A:\\DCIM\\100_FUJI\\DSCF00020.JPG", b"A:\\DCIM\\100_FUJI\\DSCF0002.JPG.JPG", b"", b"A",
    ] {
        assert_eq!(named(other), None, "{}", String::from_utf8_lossy(other));
    }
}

#[test]
fn an_identity_goes_through_the_order_unchanged() {
    let mut disk = disk(FatKind::Fat32, picture(&TARGET, &[60, 61], 1));
    let identity = Session::new(&mut disk).identify(&mut disk, &TARGET).unwrap();
    assert_eq!(PictureIdentity::from_order(&identity.into()), Some(identity));
}

fn damaged_card(damage: impl Fn(&mut Disk)) -> Disk {
    let mut disk = disk(FatKind::Fat32, picture(&TARGET, &[60, 61, 62], 1));
    damage(&mut disk);
    disk
}
#[test]
fn a_chain_that_is_not_the_pictures_own_frees_nothing() {
    let end = 0x0fff_ffff;
    let cases: [(&str, fn(&mut Disk), Damage); 11] = [
        ("too long", |disk| disk.chain(&[60, 61, 62, 63]), Damage::Chain),
        ("too short", |disk| disk.chain(&[60, 61]), Damage::Chain),
        ("circle", |disk| disk.set_both(61, 60), Damage::Chain),
        ("free cluster", |disk| disk.set_both(61, 0), Damage::Chain),
        ("bad cluster", |disk| disk.set_both(61, 0x0fff_fff7), Damage::Chain),
        ("outside", |disk| disk.set_both(61, 70_000), Damage::Chain),
        ("tables differ", |disk| disk.set(1, 61, 63), Damage::TablesDiffer),
        ("boot file", |disk| disk.chain(&[60, BOOT_FILE_CLUSTERS[0], BOOT_FILE_CLUSTERS[1]]), Damage::Shared),
        ("its folder", |disk| disk.chain(&[60, 4, 5]), Damage::Shared),
        ("root", |disk| disk.chain(&[60, 61, 2]), Damage::Shared),
        ("another picture", |disk| disk.chain(&[60, 61, 34]), Damage::Shared),
    ];
    for (case, damage, wanted) in cases {
        let _ = end;
        let mut disk = damaged_card(damage);
        assert_eq!(refused(&mut disk, |_| {}, GOOD), Refusal::Damaged(wanted), "{case}");
        let before = disk.clone();
        let mut session = Session::new(&mut disk);
        let identity = session.identify(&mut disk, &TARGET).unwrap();
        assert_eq!(session.erase_with(&mut disk, &identity, GOOD, DamagedChain::EraseNameOnly), Ok(Space::KeptDamaged), "{case}");
        assert_eq!((disk.writes.len(), changed(&before.bytes, &disk.bytes).len()), (1, 1), "{case}: only the name's first byte");
    }
}

#[test]
fn a_read_error_is_not_a_damaged_chain() {
    let clean = disk(FatKind::Fat16, picture(&TARGET, &[60, 300], 1));
    for table in [clean.fat_start + 1, clean.fat_start + clean.fat_sectors + 1] {
        let mut disk = clean.clone();
        let mut session = Session::new(&mut disk);
        let identity = session.identify(&mut disk, &TARGET);
        disk.fault = Some(Fault::ReadError { sector: table });
        let result = session.erase_with(&mut disk, &identity.unwrap(), GOOD, DamagedChain::EraseNameOnly);
        assert_eq!((result, disk.writes.len()), (Err(Failure::Refused(Refusal::Read)), 0));
    }
}

#[test]
fn a_folder_that_contradicts_itself_is_not_written() {
    let gone = |disk: &mut Disk| disk.folder_slot(1, &entry(b"..         ", 0x10, 9, 0, 0));
    let twice = |disk: &mut Disk| disk.folder_slot(20, &entry(&TARGET, 0x20, 60, 1436, 1));
    for damage in [gone as fn(&mut Disk), twice] {
        let mut disk = disk(FatKind::Fat16, picture(&TARGET, &[60, 61, 62], 1));
        let mut session = Session::new(&mut disk);
        let identity = session.identify(&mut disk, &TARGET).unwrap();
        for slot in 6..20 {
            disk.folder_slot(slot, &{ let mut gone = entry(b"GONE    JPG", 0x20, 0, 0, 0); gone[0] = 0xe5; gone });
        }
        damage(&mut disk);
        assert_eq!(session.erase(&mut disk, &identity), Err(Failure::Refused(Refusal::Damaged(Damage::Folder))));
        assert!(disk.writes.is_empty());
    }
}

#[test]
fn a_long_name_goes_with_its_entry_across_sectors() {
    for gap in [0, 9, 10, 11, 12, 13] {
        let long = File { long: Some("A picture with a longer name.jpg"), ..picture(&TARGET, &[60], 1) };
        let mut disk = Disk::new(FatKind::Fat16, gap, &[long, picture(b"DSCF0003JPG", &[61], 1)]);
        let before = disk.clone();
        assert_eq!(erase(&mut disk, None), Ok(Space::Returned));
        assert_all_whole(&disk, "long name");
        let marked = changed(&before.bytes, &disk.bytes).into_iter().filter(|at| disk.bytes[*at] == 0xe5).count();
        assert_eq!(marked, 4, "gap {gap}");
    }
}

#[test]
fn an_information_sector_without_its_marks_stays() {
    let mut disk = disk(FatKind::Fat32, picture(&TARGET, &[60], 1));
    disk.sector_mut(PARTITION + 1)[484] = 0;
    // The copy's place falls on the copy of the boot sector.
    disk.sector_mut(PARTITION)[48] = 6;
    let before = disk.clone();
    assert_eq!(erase(&mut disk, None), Ok(Space::Returned));
    assert!((0..32).all(|sector| disk.sector(PARTITION + sector) == before.sector(PARTITION + sector)));
}

fn is_uncrossed(disk: &mut Disk) -> Result<(), CardFault> {
    let layout = Session::new(disk).mounted.layout;
    uncrossed(disk, &layout, &mut vec![0; 66_002 / 8 + 1], &mut Workspace::new())
}
#[test]
fn a_list_starts_only_on_a_card_without_crossed_chains() {
    for kind in KINDS {
        let mut clean = disk(kind, picture(&TARGET, &[60, 61, 62], 1));
        assert_eq!(is_uncrossed(&mut clean), Ok(()), "{kind:?}");
        for crossing in [
            |disk: &mut Disk| disk.set_both(62, 31),
            |disk: &mut Disk| disk.set_both(62, 34),
            |disk: &mut Disk| disk.set_both(62, 4),
            |disk: &mut Disk| disk.folder_slot(disk.free_folder_slot(), &entry(b"DSCF0050JPG", 0x20, 60, 10, 0)),
        ] {
            let mut disk = clean.clone();
            crossing(&mut disk);
            assert_eq!(is_uncrossed(&mut disk), Err(CardFault::Damaged), "{kind:?}");
        }
        let layout = Session::new(&mut clean).mounted.layout;
        assert_eq!(uncrossed(&mut clean, &layout, &mut [0; 8], &mut Workspace::new()), Err(CardFault::Memory));
    }
}

fn listed(disk: &mut Disk, within: Option<&[u8; 11]>, room: usize) -> Result<(Listing, Vec<Listed>), Refusal> {
    let mut session = Session::new(disk);
    let mut memory = vec![0xee; LISTING_BYTES + room * LISTED_BYTES];
    list(disk, &session.mounted.layout, within.map(|name| ShortName(*name)), 77, &mut memory, &mut session.workspace)?;
    let (head, rest) = memory.split_first_chunk().unwrap();
    let listing = Listing::from_bytes(head);
    Ok((listing, rest.chunks_exact(LISTED_BYTES).take(listing.count as usize).map(|bytes| Listed::from_bytes(bytes.try_into().unwrap())).collect()))
}

#[test]
fn a_computer_gets_every_picture_with_its_size_and_time() {
    for kind in KINDS {
        let mut disk = disk(kind, File { attributes: 0x21, ..picture(&TARGET, &[40, 41], 0x5822_4444) });
        let before = disk.bytes.clone();
        let (listing, folders) = listed(&mut disk, None, 1).unwrap();
        assert_eq!((listing.clusters, listing.cluster_bytes, listing.free), (disk.clusters, disk.cluster_sectors * 512, 77));
        assert_eq!(folders.iter().map(|entry| (entry.name, entry.folder)).collect::<Vec<_>>(), [(*b"100_FUJI\0\0\0\0", true)]);
        let (_, files) = listed(&mut disk, Some(b"100_FUJI   "), 4).unwrap();
        let wanted = [(*b"DSCF0001.JPG", 1948, 0x5822_1111), (*b"DSCF0002.JPG", 924, 0x5822_4444), (*b"DSCF0003.RAF", 1436, 0x5822_2222), (*b"DSCF0004.MOV", 412, 0x5822_3333)];
        assert_eq!(files.iter().map(|file| (file.name, file.bytes, file.written)).collect::<Vec<_>>(), wanted);
        assert!(files.iter().all(|file| !file.folder));
        assert!(disk.bytes == before && disk.writes.is_empty());
    }
}

#[test]
fn a_list_that_is_not_whole_is_an_error() {
    let mut disk = disk(FatKind::Fat32, picture(&TARGET, &[40], 0));
    assert_eq!(listed(&mut disk, Some(b"100_FUJI   "), 3), Err(Refusal::Memory));
    assert_eq!(listed(&mut disk, Some(b"101_FUJI   "), 9), Err(Refusal::PictureChanged));
    let mut session = Session::new(&mut disk);
    disk.fault = Some(Fault::ReadError { sector: disk.data_start + (4 - 2) * disk.cluster_sectors });
    let mut memory = [0; 400];
    assert_eq!(list(&mut disk, &session.mounted.layout, Some(FOLDER), 0, &mut memory, &mut session.workspace), Err(Refusal::Read));
}
