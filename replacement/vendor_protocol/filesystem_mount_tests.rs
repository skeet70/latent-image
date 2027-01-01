use super::{mount, MountError, Mounted, VolumeSerial};
use crate::filesystem_card::{CardSectors, CardTransfer, Page};
use crate::filesystem_card_fixture::{Card, CardKind, DAMAGED, DELETED, LONG_NAME, LONG_NAME_SHORT, SECTOR, SERIAL};
use crate::filesystem_catalog::{Catalog, CatalogError, CreateKind, Drive, EntryFilter, EntryName, MediaPath, Pattern};
use crate::filesystem_file_cpu::{ExfatAllocation, FileCpu, OpenMode, SeekFrom};
use crate::filesystem_format::{Cluster, FatKind, FormatControl, FormatError, Sector, SectorCount};
use crate::filesystem_runtime::HostVolume;

struct Medium<'a> {
    bytes: &'a [u8],
    broken: Option<Sector>,
}
impl CardTransfer for Medium<'_> {
    fn transfer(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        let count = (output.len() / SECTOR) as u32;
        if self.broken.is_some_and(|broken| (first.0..first.0 + count).contains(&broken.0)) {
            return Err(FormatError::Device(0x18));
        }
        let at = first.0 as usize * SECTOR;
        output.copy_from_slice(&self.bytes[at..at + output.len()]);
        Ok(())
    }
}

fn mounted(card: &Card) -> Result<Mounted, MountError> {
    mounted_with(card, card.capacity, None)
}
fn mounted_with(card: &Card, capacity: u32, broken: Option<Sector>) -> Result<Mounted, MountError> {
    let mut page = Page::new();
    let mut io = CardSectors::new(Medium { bytes: &card.bytes, broken }, SectorCount(capacity), &mut page);
    mount(&mut io, SectorCount(capacity), &FormatControl::new())
}
fn path(text: &str) -> MediaPath {
    MediaPath::parse(text).unwrap()
}
fn drive() -> Drive {
    Drive::parse(b'A').unwrap()
}

#[test]
fn every_kind_mounts_with_the_geometry_of_its_boot_sector() {
    for kind in CardKind::ALL {
        for partition in [0, 64, 0x1_2340] {
            if partition > 64 && kind == CardKind::Fat32 {
                continue;
            }
            let card = Card::new(kind, partition);
            let geometry = card.geometry;
            let Mounted { layout, bitmap, serial } = mounted(&card).unwrap();
            assert_eq!(serial, VolumeSerial(SERIAL));
            assert_eq!(layout.kind, match kind {
                CardKind::Fat12 => FatKind::Fat12,
                CardKind::Fat16 => FatKind::Fat16,
                CardKind::Fat32 => FatKind::Fat32,
                CardKind::ExFat => FatKind::ExFat,
            });
            let found = [
                layout.partition.0, layout.volume_sectors.0, u32::from(layout.cluster_sectors), layout.fat_start.0,
                layout.fat_sectors.0, layout.data_start.0, layout.root.0, u32::from(layout.root_entries), layout.clusters,
            ];
            assert_eq!(found, [
                geometry.partition, geometry.volume_sectors, geometry.cluster_sectors, geometry.fat_start,
                geometry.fat_sectors, geometry.data_start, geometry.root, geometry.root_entries, geometry.clusters,
            ], "{kind:?} at {partition}");
            assert_eq!(bitmap, geometry.bitmap.map(|(first, bitmap_bytes)| ExfatAllocation { bitmap_first: Cluster(first), bitmap_bytes }));
        }
    }
}

#[test]
fn files_read_back_through_every_transfer_size() {
    for kind in CardKind::ALL {
        let card = Card::new(kind, 64);
        let Mounted { layout, bitmap, .. } = mounted(&card).unwrap();
        let mut page = Page::new();
        let mut io = CardSectors::new(Medium { bytes: &card.bytes, broken: None }, SectorCount(card.capacity), &mut page);
        let mut files = FileCpu::new(layout, bitmap).unwrap();
        for file in &card.files {
            let entry = Catalog::new(&mut io, &layout, drive()).unwrap().resolve(&path(file.path)).unwrap();
            assert_eq!((entry.first_cluster.0, entry.size.0, entry.valid_size.0, entry.contiguous),
                (file.first_cluster, u64::from(file.size), u64::from(file.valid), file.contiguous), "{kind:?} {}", file.path);
            for size in [1, 100, 512, 700, 1024, 1536, 8192] {
                let handle = files.open(&mut io, entry, OpenMode::Read).unwrap();
                let mut data: Vec<u8> = Vec::new();
                while data.len() < file.data.len() {
                    let mut part = vec![0x5a; size];
                    let count = files.read(&mut io, handle, &mut part).unwrap();
                    data.extend(&part[..count]);
                }
                assert!(data == file.data, "{kind:?} {} in {size}", file.path);
                files.seek(&mut io, handle, SeekFrom::Start(u64::from(file.size) - 260)).unwrap();
                let mut tail = [0; 260];
                assert_eq!(files.read(&mut io, handle, &mut tail).unwrap(), 260);
                assert_eq!(tail, file.data[file.data.len() - 260..]);
                files.close(&mut io, handle).unwrap();
            }
        }
    }
}

#[test]
fn a_directory_lists_its_files_and_counts_a_damaged_set() {
    for kind in CardKind::ALL {
        let card = Card::new(kind, 64);
        let layout = mounted(&card).unwrap().layout;
        let mut page = Page::new();
        let mut io = CardSectors::new(Medium { bytes: &card.bytes, broken: None }, SectorCount(card.capacity), &mut page);
        let mut catalog = Catalog::new(&mut io, &layout, drive()).unwrap();
        let mut scan = catalog.scan(&MediaPath::root(drive()), Pattern::all(), EntryFilter::All).unwrap();
        let mut names = Vec::new();
        while let Some(entry) = scan.next().unwrap() {
            names.push(String::from_utf16(entry.name.units()).unwrap());
        }
        assert_eq!(names, ["CONTIG.BIN", "FRAG.BIN", &LONG_NAME[3..], "VALID.BIN", "STALE.BIN", "DCIM"], "{kind:?}");
        assert_eq!(scan.damaged(), u32::from(kind == CardKind::ExFat));
        for missing in [DELETED, DAMAGED] {
            assert_eq!(catalog.resolve(&path(missing)).unwrap_err(), CatalogError::NotFound);
        }
    }
}

#[test]
fn a_damaged_set_stops_a_create_in_its_directory() {
    let mut card = Card::new(CardKind::ExFat, 64);
    let layout = mounted(&card).unwrap().layout;
    let before = card.bytes.clone();
    let mut io = HostVolume::adopt(&mut card.bytes, SECTOR as u16).unwrap();
    let mut catalog = Catalog::new(&mut io, &layout, drive()).unwrap();
    let created = catalog.create(&MediaPath::root(drive()), EntryName::parse("DAMAGED.BIN").unwrap(), CreateKind::File);
    assert_eq!(created.unwrap_err(), CatalogError::CorruptEntry);
    assert!(card.bytes == before);
}

#[test]
fn a_create_never_takes_a_name_the_card_already_holds() {
    for kind in CardKind::ALL {
        let mut spellings = vec!["CONTIG.BIN", "contig.bin", "Contig.Bin", &LONG_NAME[3..]];
        match kind {
            // The dotless i, which the up-case table maps to I.
            CardKind::ExFat => spellings.push("cont\u{131}g.bin"),
            _ => spellings.push(LONG_NAME_SHORT),
        }
        for name in spellings {
            let mut card = Card::new(kind, 64);
            card.forget_damaged();
            let layout = mounted(&card).unwrap().layout;
            let before = card.bytes.clone();
            let mut io = HostVolume::adopt(&mut card.bytes, SECTOR as u16).unwrap();
            let mut catalog = Catalog::new(&mut io, &layout, drive()).unwrap();
            let created = catalog.create(&MediaPath::root(drive()), EntryName::parse(name).unwrap(), CreateKind::File);
            assert_eq!(created.unwrap_err(), CatalogError::AlreadyExists, "{kind:?} {name}");
            assert!(card.bytes == before, "{kind:?} {name}");
        }
    }
}

#[test]
fn the_first_partition_with_a_volume_is_used() {
    for kind in CardKind::ALL {
        let mut card = Card::new(kind, 64);
        let entry: [u8; 16] = card.bytes[446..462].try_into().unwrap();
        card.bytes[446..462].fill(0);
        // An entry behind the card's end, and one whose first sector has no signature.
        card.bytes[470..474].copy_from_slice(&u32::MAX.to_le_bytes());
        card.bytes[486..490].copy_from_slice(&7u32.to_le_bytes());
        card.bytes[494..510].copy_from_slice(&entry);
        assert_eq!(mounted(&card).unwrap().layout.partition, Sector(64), "{kind:?}");
    }
}

#[test]
fn a_boot_sector_that_contradicts_itself_is_refused() {
    type Damage = fn(&mut [u8]);
    let fat: [(Damage, MountError); 9] = [
        (|boot| boot[511] = 0, MountError::Unformatted),
        (|boot| boot[13] = 0, MountError::Unformatted),
        (|boot| boot[13] = 3, MountError::Unformatted),
        (|boot| boot[14..16].fill(0), MountError::Unformatted),
        (|boot| boot[16] = 0, MountError::Unformatted),
        (|boot| boot[16] = 1, MountError::Unsupported),
        (|boot| boot[11..13].copy_from_slice(&2048u16.to_le_bytes()), MountError::Unsupported),
        (|boot| { boot[19..21].fill(0); boot[32..36].copy_from_slice(&10u32.to_le_bytes()) }, MountError::Inconsistent),
        (|boot| { boot[19..21].fill(0); boot[32..36].fill(0xff) }, MountError::Inconsistent),
    ];
    for kind in [CardKind::Fat12, CardKind::Fat16, CardKind::Fat32] {
        for (index, (damage, expected)) in fat.iter().enumerate() {
            let mut card = Card::new(kind, 64);
            damage(card.boot());
            assert_eq!(mounted(&card), Err(*expected), "{kind:?} {index}");
        }
    }
    let exfat: [(Damage, MountError); 9] = [
        (|boot| boot[108] = 12, MountError::Unsupported),
        (|boot| boot[109] = 16, MountError::Unsupported),
        (|boot| boot[110] = 2, MountError::Unsupported),
        (|boot| boot[76] = 1, MountError::Unsupported),
        (|boot| boot[72..80].fill(0), MountError::Inconsistent),
        (|boot| boot[92..96].fill(0xff), MountError::Inconsistent),
        (|boot| boot[92..96].fill(0), MountError::Inconsistent),
        (|boot| boot[96] = 1, MountError::Inconsistent),
        (|boot| boot[84..88].copy_from_slice(&2u32.to_le_bytes()), MountError::Inconsistent),
    ];
    for (index, (damage, expected)) in exfat.iter().enumerate() {
        let mut card = Card::new(CardKind::ExFat, 64);
        damage(card.boot());
        assert_eq!(mounted(&card), Err(*expected), "exFAT {index}");
    }
}

fn confirmed(before: &Mounted, card: &Card) -> Result<(), MountError> {
    let mut page = Page::new();
    let capacity = SectorCount(card.capacity);
    let mut io = CardSectors::new(Medium { bytes: &card.bytes, broken: None }, capacity, &mut page);
    before.confirm(&mut io, capacity, &FormatControl::new())
}

#[test]
fn a_new_layout_is_noticed_while_the_old_directory_still_names_the_file() {
    for old in CardKind::ALL {
        for new in CardKind::ALL {
            let mut card = Card::new(old, 64);
            let before = mounted(&card).unwrap();
            assert_eq!(confirmed(&before, &card), Ok(()));
            let old_file = {
                let mut io = HostVolume::adopt(&mut card.bytes, SECTOR as u16).unwrap();
                Catalog::new(&mut io, &before.layout, drive()).unwrap().resolve(&path("A:/FRAG.BIN")).unwrap()
            };
            card.reformat(new, 2048);
            let mut io = HostVolume::adopt(&mut card.bytes, SECTOR as u16).unwrap();
            let left = Catalog::new(&mut io, &before.layout, drive()).unwrap().resolve(&path("A:/FRAG.BIN")).unwrap();
            assert_eq!(left, old_file, "{old:?} to {new:?}");
            assert_eq!(confirmed(&before, &card), Err(MountError::Changed), "{old:?} to {new:?}");
            let layout = mounted(&card).unwrap().layout;
            let mut io = HostVolume::adopt(&mut card.bytes, SECTOR as u16).unwrap();
            assert_eq!(Catalog::new(&mut io, &layout, drive()).unwrap().resolve(&path("A:/FRAG.BIN")), Err(CatalogError::NotFound));
        }
    }
}

#[test]
fn a_format_with_the_same_layout_is_noticed() {
    for kind in CardKind::ALL {
        let mut card = Card::new(kind, 64);
        let before = mounted(&card).unwrap();
        card.reformat(kind, 64);
        assert_eq!(confirmed(&before, &card), Err(MountError::Changed), "{kind:?}");
    }
}

#[test]
fn a_volume_larger_than_its_card_is_refused() {
    for kind in CardKind::ALL {
        let card = Card::new(kind, 64);
        let end = card.geometry.partition + card.geometry.volume_sectors;
        assert_eq!(mounted_with(&card, end - 1, None), Err(MountError::Inconsistent), "{kind:?}");
        assert!(mounted_with(&card, end, None).is_ok(), "{kind:?}");
    }
}

#[test]
fn a_failed_sector_is_an_error_and_not_an_unformatted_card() {
    for kind in CardKind::ALL {
        let card = Card::new(kind, 64);
        for sector in [0, 64] {
            assert_eq!(mounted_with(&card, card.capacity, Some(Sector(sector))), Err(MountError::Io(FormatError::Device(0x18))), "{kind:?} {sector}");
        }
    }
}

#[test]
fn a_bitmap_search_ends_on_a_looping_root() {
    let mut card = Card::new(CardKind::ExFat, 64);
    card.link(8, 2);
    let root = card.geometry.data_start;
    // The bitmap's entry becomes a deleted one, so the search follows the whole chain.
    for sector in root..root + 2 {
        for entry in card.sector(sector).chunks_exact_mut(32) {
            entry[0] = 0x05;
        }
    }
    for sector in root + 12..root + 14 {
        for entry in card.sector(sector).chunks_exact_mut(32) {
            entry[0] = 0x05;
        }
    }
    assert_eq!(mounted(&card), Err(MountError::Io(FormatError::Scan)));
}

#[test]
fn the_card_source_refuses_writes_and_sectors_behind_the_card() {
    use crate::filesystem_sector::SectorIo;
    let card = Card::new(CardKind::ExFat, 64);
    let mut page = Page::new();
    let mut io = CardSectors::new(Medium { bytes: &card.bytes, broken: None }, SectorCount(70), &mut page);
    assert_eq!(io.write(Sector(0), &[0; SECTOR]), Err(FormatError::WriteProtected));
    let mut two = [0; 2 * SECTOR];
    assert_eq!(io.read_run(Sector(69), &mut two), Err(FormatError::InvalidGeometry));
    assert_eq!(io.read_bytes(Sector(70), 0, &mut [0; 4]), Err(FormatError::InvalidGeometry));
    io.read_run(Sector(68), &mut two).unwrap();
    assert_eq!(two, card.bytes[68 * SECTOR..70 * SECTOR]);
}

#[test]
fn a_failed_read_does_not_leave_its_sector_held() {
    use crate::filesystem_sector::SectorIo;
    struct Once<'a>(Medium<'a>);
    impl CardTransfer for Once<'_> {
        fn transfer(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
            output.fill(0x99);
            let result = self.0.transfer(first, output);
            self.0.broken = None;
            result
        }
    }
    let card = Card::new(CardKind::Fat16, 64);
    let mut page = Page::new();
    let mut io = CardSectors::new(Once(Medium { bytes: &card.bytes, broken: Some(Sector(64)) }), SectorCount(card.capacity), &mut page);
    let mut signature = [0; 2];
    assert_eq!(io.read_bytes(Sector(64), 510, &mut signature), Err(FormatError::Device(0x18)));
    io.read_bytes(Sector(64), 510, &mut signature).unwrap();
    assert_eq!(signature, [0x55, 0xaa]);
}
