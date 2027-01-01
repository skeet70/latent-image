//! Erases on exFAT cards in memory, with a fault at every write.

#[allow(dead_code)]
mod disk;

use disk::{Cut, Disk, Fault};
use std::collections::{BTreeMap, BTreeSet};
use xm1_picture_erase::chain::{uncrossed, CardFault, Damage};
use xm1_picture_erase::erase::{erase_picture, identify, DamagedChain, Failure, Partner, Refusal, Space, Volume, Workspace};
use xm1_picture_erase::filesystem_catalog::FatTimestamp;
use xm1_picture_erase::filesystem_format::{FormatControl, Layout, SectorCount};
use xm1_picture_erase::filesystem_mount::mount;
use xm1_picture_erase::filesystem_permit::Insertions;
use xm1_picture_erase::filesystem_writer::{PictureWriter, SaveError};
use xm1_picture_erase::identity::{Conditions, PictureIdentity, PictureName, ShortName, Supply};
use xm1_picture_erase::listing::list;
use xm1_picture_erase::order::{Listed, Listing, LISTED_BYTES, LISTING_BYTES};

const GOOD: Conditions = Conditions { supply: Supply::Sufficient, file_open: false, write_protected: false };
const TARGET: &str = "DSCF0002.JPG";
const BITMAP: [u32; 2] = [2, 3];
const ROOT: u32 = 6;
const DCIM: u32 = 7;
const FOLDER: [u32; 2] = [8, 9];
/// Entries of a set with a short name.
const SET: usize = 3;

#[derive(Clone, Debug)]
struct Item {
    name: &'static str,
    clusters: Vec<u32>,
    chained: bool,
    size: u64,
    attributes: u8,
}
fn item(name: &'static str, clusters: &[u32], chained: bool) -> Item {
    Item { name, clusters: clusters.to_vec(), chained, size: (clusters.len() as u64 * 512).saturating_sub(100), attributes: 0x20 }
}
fn data(item: &Item) -> Vec<u8> {
    (0..item.size.min(item.clusters.len() as u64 * 512)).map(|at| (at / 3) as u8 ^ item.name.bytes().fold(0, |sum: u8, byte| sum.rotate_left(1) ^ byte)).collect()
}

fn sum(sum: u16, byte: u8) -> u16 {
    sum.rotate_right(1).wrapping_add(byte.into())
}
fn set(item: &Item) -> Vec<u8> {
    let mut set = vec![0; SET * 32];
    (set[0], set[1], set[4]) = (0x85, 2, item.attributes);
    set[12..16].copy_from_slice(&0x5d9f_5a21u32.to_le_bytes());
    (set[32], set[33], set[35]) = (0xc0, if item.chained { 1 } else { 3 }, item.name.len() as u8);
    for at in [40, 56] {
        set[at..at + 8].copy_from_slice(&item.size.to_le_bytes());
    }
    set[52..56].copy_from_slice(&item.clusters.first().copied().unwrap_or(0).to_le_bytes());
    set[64] = 0xc1;
    for (place, unit) in set[66..].chunks_exact_mut(2).zip(item.name.encode_utf16()) {
        place.copy_from_slice(&unit.to_le_bytes());
    }
    let checksum = set.iter().enumerate().filter(|(at, _)| !matches!(at, 2 | 3)).fold(0, |total, (_, byte)| sum(total, *byte));
    set[2..4].copy_from_slice(&checksum.to_le_bytes());
    set
}

fn link_at(disk: &Disk, cluster: u32) -> usize {
    disk.fat_start as usize * 512 + cluster as usize * 4
}
fn link(disk: &Disk, cluster: u32) -> u32 {
    u32::from_le_bytes(disk.bytes[link_at(disk, cluster)..][..4].try_into().unwrap())
}
fn set_link(disk: &mut Disk, cluster: u32, value: u32) {
    let at = link_at(disk, cluster);
    disk.bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
}
fn bit(disk: &Disk, cluster: u32) -> (usize, u8) {
    (disk.cluster_at(BITMAP[0]) + (cluster as usize - 2) / 8, 1 << ((cluster - 2) % 8))
}
fn used(disk: &Disk, cluster: u32) -> bool {
    let (at, mask) = bit(disk, cluster);
    disk.bytes[at] & mask != 0
}
fn use_it(disk: &mut Disk, cluster: u32, used: bool) {
    let (at, mask) = bit(disk, cluster);
    disk.bytes[at] = disk.bytes[at] & !mask | if used { mask } else { 0 };
}
fn take(disk: &mut Disk, clusters: &[u32], chained: bool) {
    for (index, &cluster) in clusters.iter().enumerate() {
        use_it(disk, cluster, true);
        if chained {
            set_link(disk, cluster, clusters.get(index + 1).copied().unwrap_or(u32::MAX));
        }
    }
}
fn slot_at(disk: &Disk, slot: usize) -> usize {
    disk.cluster_at(FOLDER[slot / 16]) + slot % 16 * 32
}
fn put(disk: &mut Disk, slot: usize, item: &Item) {
    take(disk, &item.clusters, item.chained);
    for (cluster, bytes) in item.clusters.iter().zip(data(item).chunks(512)) {
        disk.cluster_mut(*cluster)[..bytes.len()].copy_from_slice(bytes);
    }
    for (index, entry) in set(item).chunks_exact(32).enumerate() {
        let at = slot_at(disk, slot + index);
        disk.bytes[at..at + 32].copy_from_slice(entry);
    }
}

/// `items` in `DCIM/100_FUJI`, behind `gap` entries that are not in use.
fn card_with(gap: usize, items: &[Item]) -> Disk {
    let mut disk = Disk::exfat();
    for (clusters, chained) in [(&BITMAP[..], true), (&[5], true), (&[ROOT], true), (&[DCIM], false), (&FOLDER, false)] {
        take(&mut disk, clusters, chained);
    }
    let mut volume = [[0; 32]; 2];
    for (entry, (kind, first, bytes)) in volume.iter_mut().zip([(0x81, 2u32, 625u64), (0x82, 5, 60)]) {
        entry[0] = kind;
        entry[20..24].copy_from_slice(&first.to_le_bytes());
        entry[24..].copy_from_slice(&bytes.to_le_bytes());
    }
    disk.slots(ROOT, 0, &volume);
    let folder = |name, cluster: &[u32]| Item { attributes: 0x10, size: cluster.len() as u64 * 512, ..item(name, cluster, false) };
    for (parent, slot, folder) in [(ROOT, 2, folder("DCIM", &[DCIM])), (DCIM, 0, folder("100_FUJI", &FOLDER))] {
        disk.cluster_mut(parent)[slot * 32..][..SET * 32].copy_from_slice(&set(&folder));
    }
    for slot in 0..gap {
        let at = slot_at(&disk, slot);
        disk.bytes[at] = 0x05;
    }
    for (index, item) in items.iter().enumerate() {
        put(&mut disk, gap + index * SET, item);
    }
    disk
}
/// The target between two others, in the same sectors of the folder, the table and the bitmap.
fn card(gap: usize, target: Item) -> Disk {
    card_with(gap, &others_and(target))
}
fn others_and(target: Item) -> [Item; 4] {
    [item("DSCF0001.JPG", &[30, 31, 200, 32], true), target, item("DSCF0003.RAF", &[33, 34, 35], false), item("DSCF0004.MOV", &[4200, 4201], false)]
}
fn targets() -> Vec<Item> {
    let apart: Vec<u32> = (0..300).map(|index| 1000 + 2 * index).collect();
    vec![
        item(TARGET, &[40], false),
        // Over an edge of the table's and of the bitmap's sectors.
        item(TARGET, &(4090..4110).collect::<Vec<_>>(), false),
        // As stock saves it.
        item(TARGET, &(120..136).collect::<Vec<_>>(), true),
        item(TARGET, &[60, 58, 70, 71, 4099, 72], true),
        item(TARGET, &apart, true),
        item(TARGET, &[], false),
    ]
}

/// The files of the picture folder, read by the specification alone. An error if two owners share a cluster or one is free.
fn files(disk: &Disk) -> Result<BTreeMap<String, Vec<u8>>, String> {
    let mut owned: BTreeSet<u32> = BITMAP.iter().chain(&FOLDER).copied().chain([5, ROOT, DCIM]).collect();
    let folder: Vec<u8> = (0..32).flat_map(|slot| disk.bytes[slot_at(disk, slot)..][..32].to_vec()).collect();
    let mut files = BTreeMap::new();
    for from in (0..folder.len()).step_by(32).take_while(|from| folder[*from] != 0).filter(|from| folder[*from] == 0x85) {
        let set = &folder[from..folder.len().min(from + 32 * (1 + usize::from(folder[from + 1])))];
        let checksum = set.iter().enumerate().filter(|(at, _)| !matches!(at, 2 | 3)).fold(0, |total, (_, byte)| sum(total, *byte));
        if checksum.to_le_bytes() != set[2..4] {
            continue;
        }
        let units: Vec<u16> = set[66..].chunks_exact(2).take(set[35].into()).map(|unit| u16::from_le_bytes([unit[0], unit[1]])).collect();
        let name = String::from_utf16(&units).unwrap();
        let size = u64::from_le_bytes(set[56..64].try_into().unwrap()) as usize;
        let mut cluster = u32::from_le_bytes(set[52..56].try_into().unwrap());
        let mut data = Vec::new();
        while data.len() < size {
            if !(2..disk.clusters + 2).contains(&cluster) || !used(disk, cluster) || !owned.insert(cluster) {
                return Err(format!("{name}: cluster {cluster:#x}"));
            }
            data.extend_from_slice(&disk.bytes[disk.cluster_at(cluster)..][..512]);
            cluster = if set[33] & 2 != 0 { cluster + 1 } else { link(disk, cluster) };
        }
        data.truncate(size);
        files.insert(name, data);
    }
    Ok(files)
}
/// The others are whole, and the target is whole or gone.
fn assert_whole(disk: &Disk, target: &Item, case: &str) {
    let now = files(disk).unwrap_or_else(|error| panic!("{case}: {error}"));
    for item in others_and(target.clone()) {
        match now.get(item.name) {
            Some(found) => assert!(*found == data(&item), "{case}: {} is damaged", item.name),
            None => assert!(item.name == TARGET, "{case}: {} is gone", item.name),
        }
    }
}

struct Session {
    layout: Layout,
    marks: Vec<u8>,
    workspace: Box<Workspace>,
}
impl Session {
    fn new(disk: &mut Disk) -> Self {
        let capacity = SectorCount((disk.bytes.len() / 512) as u32);
        let layout = mount(disk, capacity, &FormatControl::new()).unwrap().layout;
        Self { layout, marks: vec![0; 5002 / 8 + 1], workspace: Box::new(Workspace::new()) }
    }
    fn identify(&mut self, disk: &mut Disk, file: &str) -> Result<PictureIdentity, Refusal> {
        let name = PictureName::from_path(format!("A:\\DCIM\\100_FUJI\\{file}").as_bytes()).unwrap();
        identify(disk, &Volume { layout: &self.layout, card: Insertions(1) }, name, Partner::Refuse, &mut self.workspace)
    }
    fn erase(&mut self, disk: &mut Disk, picture: &PictureIdentity, damaged: DamagedChain) -> Result<Space, Failure> {
        let volume = Volume { layout: &self.layout, card: Insertions(1) };
        erase_picture(disk, &volume, GOOD, picture, Partner::Refuse, damaged, &mut self.marks, &mut self.workspace)
    }
}
fn erase(disk: &mut Disk, fault: Option<Fault>) -> Result<Space, Failure> {
    let mut session = Session::new(disk);
    let identity = session.identify(disk, TARGET).unwrap();
    disk.fault = fault;
    session.erase(disk, &identity, DamagedChain::Refuse)
}
fn save(disk: &mut Disk, name: &str, bytes: &[u8]) -> Result<(), SaveError> {
    let (insertions, layout) = (Insertions(disk.insertions), Session::new(disk).layout);
    let mut writer = Box::new(PictureWriter::new());
    writer.open(disk, insertions, &layout, "A:/DCIM/100_FUJI", name, None)?;
    for piece in bytes.chunks(5000) {
        writer.write(disk, piece)?;
    }
    writer.close(disk, FatTimestamp(0x5d9f_5a21))
}
fn is_uncrossed(disk: &mut Disk) -> Result<(), CardFault> {
    let layout = Session::new(disk).layout;
    uncrossed(disk, &layout, &mut vec![0; 5002 / 8 + 1], &mut Workspace::new())
}

#[test]
fn an_erase_gives_back_the_space_and_changes_nothing_else() {
    for gap in [0, 9, 10, 11] {
        for target in targets() {
            let mut disk = card(gap, target.clone());
            let mut wanted = disk.bytes.clone();
            for slot in gap + SET..gap + 2 * SET {
                wanted[slot_at(&disk, slot)] &= 0x7f;
            }
            for &cluster in &target.clusters {
                wanted[link_at(&disk, cluster)..][..4].fill(0);
                let (at, mask) = bit(&disk, cluster);
                wanted[at] &= !mask;
            }
            assert_eq!(erase(&mut disk, None), Ok(Space::Returned));
            assert!(disk.bytes == wanted, "gap {gap}, {} clusters", target.clusters.len());
        }
    }
}

#[test]
fn a_cut_at_any_write_costs_no_other_picture() {
    for gap in [0, 10, 11] {
        for target in targets() {
            let start = card(gap, target.clone());
            let mut finished = start.clone();
            erase(&mut finished, None).unwrap();
            for at in 0..finished.writes.len() {
                for cut in [Cut::Clean, Cut::LastLost] {
                    let case = format!("gap {gap}, {} clusters, write {at}, {cut:?}", target.clusters.len());
                    let mut disk = start.clone();
                    let _ = erase(&mut disk, Some(Fault::Cut { at, cut }));
                    disk.restart();
                    assert_whole(&disk, &target, &case);
                    assert_eq!(is_uncrossed(&mut disk), Ok(()), "{case}");
                    let photo = vec![0x5a; 40_000];
                    save(&mut disk, "DSCF0099.JPG", &photo).unwrap_or_else(|error| panic!("{case}: {error:?}"));
                    assert_whole(&disk, &target, &case);
                    assert!(files(&disk).unwrap()["DSCF0099.JPG"] == photo, "{case}");
                }
            }
        }
    }
}

#[test]
fn a_torn_write_overwrites_no_other_picture_afterwards() {
    for target in targets() {
        let start = card(10, target.clone());
        let mut finished = start.clone();
        erase(&mut finished, None).unwrap();
        for at in 0..finished.writes.len() {
            for cut in [Cut::HalfWritten, Cut::Garbage] {
                let mut disk = start.clone();
                let _ = erase(&mut disk, Some(Fault::Cut { at, cut }));
                disk.restart();
                let _ = save(&mut disk, "DSCF0099.JPG", &vec![0x5a; 40_000]);
                for other in others_and(target.clone()).iter().filter(|other| other.name != TARGET) {
                    for cluster in &other.clusters {
                        let area = |disk: &Disk| disk.bytes[disk.cluster_at(*cluster)..][..512].to_vec();
                        assert!(area(&disk) == area(&start), "write {at} {cut:?}: {}", other.name);
                    }
                }
            }
        }
    }
}

#[test]
fn every_fault_leaves_the_others_whole_and_only_a_damaged_sector_closes_the_card() {
    for target in targets() {
        let start = card(10, target.clone());
        let mut finished = start.clone();
        erase(&mut finished, None).unwrap();
        for at in 0..finished.writes.len() {
            for (fault, closes) in [
                (Fault::WriteError { at, arrives: true }, false),
                (Fault::WriteError { at, arrives: false }, false),
                (Fault::FlushError { at }, false),
                (Fault::WriteLost { at }, false),
                (Fault::Neighbour { at }, true),
                (Fault::Unreadable { at }, true),
            ] {
                let mut disk = start.clone();
                let result = erase(&mut disk, Some(fault));
                assert_ne!(result, Ok(Space::Returned), "{fault:?}");
                assert_eq!((disk.stop.0.stopped(), disk.writes.len()), (closes, at + 1), "{fault:?}");
                disk.restart();
                if !matches!(fault, Fault::Neighbour { .. }) {
                    assert_whole(&disk, &target, &format!("{fault:?}"));
                }
            }
        }
    }
}

fn refuses(disk: &mut Disk, damage: Damage, case: &str) {
    let mut session = Session::new(disk);
    let identity = session.identify(disk, TARGET).unwrap();
    assert_eq!(session.erase(disk, &identity, DamagedChain::Refuse), Err(Failure::Refused(Refusal::Damaged(damage))), "{case}");
    assert!(disk.writes.is_empty(), "{case}");
    let before = disk.bytes.clone();
    assert_eq!(session.erase(disk, &identity, DamagedChain::EraseNameOnly), Ok(Space::KeptDamaged), "{case}");
    assert_eq!(before.iter().zip(&disk.bytes).filter(|(old, new)| old != new).count(), SET, "{case}: only the name");
}

#[test]
fn clusters_that_are_not_the_pictures_own_are_not_given_back() {
    let end = FOLDER_END;
    let beside = |other: Item| move |disk: &mut Disk| put(disk, end, &other);
    let cases: Vec<(&str, Item, Box<dyn Fn(&mut Disk)>, Damage)> = vec![
        ("a file without a chain that runs into it", item(TARGET, &[60, 61], false), Box::new(beside(item("DSCF0009.JPG", &[58, 59, 60], false))), Damage::Shared),
        ("a file with a chain that starts in it", item(TARGET, &[60, 61], false), Box::new(beside(item("DSCF0009.JPG", &[61, 62], true))), Damage::Shared),
        ("a file with a chain that runs into it", item(TARGET, &[60, 61], false), Box::new(beside(item("DSCF0009.JPG", &[58, 59, 60], true))), Damage::Shared),
        ("its folder", item(TARGET, &[9], false), Box::new(|_| ()), Damage::Shared),
        ("the bitmap", item(TARGET, &[60, 3], true), Box::new(|_| ()), Damage::Shared),
        ("the root", item(TARGET, &[ROOT], false), Box::new(|_| ()), Damage::Shared),
        ("a chain that ends early", item(TARGET, &[60, 61, 62], true), Box::new(|disk| set_link(disk, 61, u32::MAX)), Damage::Chain),
        ("a chain that goes on", item(TARGET, &[60, 61, 62], true), Box::new(|disk| set_link(disk, 62, 63)), Damage::Chain),
        ("a circle", item(TARGET, &[60, 61, 62], true), Box::new(|disk| set_link(disk, 61, 60)), Damage::Chain),
        ("a cluster past the end of the card", item(TARGET, &[60, 61, 62], true), Box::new(|disk| set_link(disk, 61, 5002)), Damage::Chain),
        ("a free cluster", item(TARGET, &[60, 61, 62], false), Box::new(|disk| use_it(disk, 61, false)), Damage::Chain),
    ];
    for (case, target, damage, wanted) in cases {
        // What the target shares keeps its own content.
        let mut disk = card(0, item("DSCF0002.JPG", &[], false));
        let content = target.clusters.iter().map(|cluster| (*cluster, disk.bytes[disk.cluster_at(*cluster)..][..512].to_vec(), link(&disk, *cluster))).collect::<Vec<_>>();
        put(&mut disk, SET, &target);
        for (cluster, bytes, next) in content.into_iter().filter(|(cluster, ..)| *cluster < 10) {
            disk.cluster_mut(cluster).copy_from_slice(&bytes);
            if cluster == ROOT {
                set_link(&mut disk, cluster, next);
            }
        }
        damage(&mut disk);
        refuses(&mut disk, wanted, case);
    }
}
/// The first free slot behind `others_and`.
const FOLDER_END: usize = 4 * SET;

#[test]
fn a_damaged_entry_set_stops_only_the_erase_of_what_it_owns() {
    for (clusters, shares) in [([62, 63], false), ([60, 61], true)] {
        let mut disk = card(0, item(TARGET, &[60, 61], false));
        put(&mut disk, FOLDER_END, &item("DSCF0009.JPG", &clusters, false));
        let at = slot_at(&disk, FOLDER_END);
        disk.bytes[at + 2] ^= 1;
        if shares {
            refuses(&mut disk, Damage::Shared, "a damaged set");
        } else {
            assert_eq!(erase(&mut disk, None), Ok(Space::Returned));
            assert!(clusters.iter().all(|cluster| used(&disk, *cluster)));
        }
    }
}

#[test]
fn another_file_with_a_broken_chain_or_a_wrong_length_stops_no_erase() {
    let breaks: [fn(&mut Disk); 4] = [
        |disk| set_link(disk, 31, u32::MAX),
        |disk| set_link(disk, 31, 0),
        |disk| put(disk, FOLDER_END, &Item { size: 1 << 40, ..item("DSCF0009.JPG", &[70], true) }),
        |disk| put(disk, FOLDER_END, &Item { size: 1 << 40, ..item("DSCF0009.JPG", &[70], false) }),
    ];
    for (number, damage) in breaks.into_iter().enumerate() {
        let mut disk = card(0, item(TARGET, &[60, 61], true));
        damage(&mut disk);
        assert_eq!(erase(&mut disk, None), Ok(Space::Returned), "{number}");
        assert!([30, 31, 200, 32].iter().all(|cluster| used(&disk, *cluster)), "{number}");
    }
}

#[test]
fn a_chain_that_reads_differently_after_the_name_is_gone_frees_no_other_file() {
    let mut disk = card(0, item(TARGET, &[60, 61], true));
    let place = link_at(&disk, 60);
    // Cluster 32 ends the first picture.
    let result = erase(&mut disk, Some(Fault::Turned { at: 0, places: [place; 2], value: [32, 0] }));
    assert_eq!(result, Ok(Space::Kept));
    assert!(used(&disk, 32) && used(&disk, 60));
}

#[test]
fn a_list_starts_only_on_a_card_without_crossed_files() {
    let clean = card(0, item(TARGET, &[60, 61, 62], true));
    assert_eq!(is_uncrossed(&mut clean.clone()), Ok(()));
    let crossings: [fn(&mut Disk); 4] = [
        |disk| set_link(disk, 61, 31),
        |disk| put(disk, FOLDER_END, &item("DSCF0009.JPG", &[35, 36], false)),
        |disk| put(disk, FOLDER_END, &item("DSCF0009.JPG", &[3], false)),
        |disk| put(disk, FOLDER_END, &Item { size: 1000, ..item("DSCF0009.JPG", &[5001], false) }),
    ];
    for (number, crossing) in crossings.into_iter().enumerate() {
        let mut disk = clean.clone();
        crossing(&mut disk);
        assert_eq!(is_uncrossed(&mut disk), Err(CardFault::Damaged), "{number}");
    }
}

#[test]
fn what_may_not_go_is_refused_as_on_fat() {
    let refusal = |target: Item| {
        let mut disk = card(0, target);
        Session::new(&mut disk).identify(&mut disk, TARGET).err()
    };
    assert_eq!(refusal(Item { attributes: 0x21, ..item(TARGET, &[60], false) }), Some(Refusal::Protected));
    assert_eq!(refusal(Item { attributes: 0x22, ..item(TARGET, &[60], false) }), Some(Refusal::NotAPicture));
    assert_eq!(refusal(Item { size: 1 << 32, ..item(TARGET, &[60], false) }), Some(Refusal::Unsupported));
    assert_eq!(refusal(item("DSCF0005.JPG", &[60], false)), Some(Refusal::PictureChanged));
    assert_eq!(refusal(item("dscf0002.jpg", &[60], false)), None);
    let mut pair = card(0, item(TARGET, &[60], false));
    put(&mut pair, FOLDER_END, &item("DSCF0002.RAF", &[61], false));
    assert_eq!(Session::new(&mut pair).identify(&mut pair, TARGET).err(), Some(Refusal::Pair));
    let mut without_dot = card(0, item(TARGET, &[60], false));
    put(&mut without_dot, FOLDER_END, &item("DSCF0002RAF", &[61], false));
    assert_eq!(Session::new(&mut without_dot).identify(&mut without_dot, TARGET).err(), None);
    let mut twice = card(0, item(TARGET, &[60], false));
    put(&mut twice, FOLDER_END, &item(TARGET, &[61], false));
    assert_eq!(Session::new(&mut twice).identify(&mut twice, TARGET).err(), Some(Refusal::Damaged(Damage::Folder)));
}

#[test]
fn a_picture_that_changed_since_the_question_stays() {
    // Past the first cluster, whose neighbour on the card is the next one of a file without a chain.
    for (offset, stays) in [(600, true), (5000, false)] {
        let mut disk = card(0, item(TARGET, &(60..80).collect::<Vec<_>>(), false));
        let mut session = Session::new(&mut disk);
        let identity = session.identify(&mut disk, TARGET).unwrap();
        disk.cluster_mut(60 + offset / 512)[offset as usize % 512] ^= 1;
        let result = session.erase(&mut disk, &identity, DamagedChain::Refuse);
        assert_eq!(result, if stays { Err(Failure::Refused(Refusal::PictureChanged)) } else { Ok(Space::Returned) });
    }
}

#[test]
fn a_photo_saved_and_erased_leaves_the_table_and_the_bitmap_as_they_were() {
    let mut disk = card(0, item(TARGET, &[60, 62], true));
    let system = |disk: &Disk| [disk.bytes[disk.fat_start as usize * 512..disk.data_start as usize * 512].to_vec(), disk.bytes[disk.cluster_at(2)..disk.cluster_at(4)].to_vec()];
    let before = system(&disk);
    save(&mut disk, "DSCF0099.JPG", &vec![7; 50_000]).unwrap();
    assert!(system(&disk) != before);
    let mut session = Session::new(&mut disk);
    let identity = session.identify(&mut disk, "DSCF0099.JPG").unwrap();
    assert_eq!(session.erase(&mut disk, &identity, DamagedChain::Refuse), Ok(Space::Returned));
    assert!(system(&disk) == before);
    assert_eq!(files(&disk).unwrap().len(), 4);
}

#[test]
fn a_computer_gets_the_whole_sets_of_a_folder() {
    let mut disk = card_with(0, &[item("DSCF0001.JPG", &[30, 31], true), Item { attributes: 0x22, ..item("DSCF0002.JPG", &[40], false) }, item("DSCF0003.RAF", &[33, 34, 35], false)]);
    let mut session = Session::new(&mut disk);
    let mut memory = vec![0; LISTING_BYTES + 4 * LISTED_BYTES];
    list(&mut disk, &session.layout, Some(ShortName(*b"100_FUJI   ")), 9, &mut memory, &mut session.workspace).unwrap();
    let (head, rest) = memory.split_first_chunk().unwrap();
    let files: Vec<_> = rest.chunks_exact(LISTED_BYTES).take(Listing::from_bytes(head).count as usize).map(|bytes| Listed::from_bytes(bytes.try_into().unwrap())).map(|file| (file.name, file.bytes)).collect();
    assert_eq!(files, [(*b"DSCF0001.JPG", 924), (*b"DSCF0003.RAF", 1436)]);
    assert!(disk.writes.is_empty());
}
