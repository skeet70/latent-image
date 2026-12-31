use super::*;

struct Slots<'a>(core::slice::Iter<'a, Slot>);
impl Folder for Slots<'_> {
    fn next(&mut self) -> Result<Option<Slot>, Failure> {
        Ok(self.0.next().copied())
    }
}

fn fat_slot(first: u8, name: &str) -> Slot {
    let mut units: Vec<u16> = name.encode_utf16().chain([0]).collect();
    units.resize(13, 0xffff);
    let mut slot = [0; 32];
    slot[0] = first;
    slot[11] = 0x0f;
    for (unit, at) in units.iter().zip([1, 3, 5, 7, 9, 14, 16, 18, 20, 22, 24, 28, 30]) {
        slot[at..at + 2].copy_from_slice(&unit.to_le_bytes());
    }
    slot
}

fn exfat_set(name: &str, live: u8) -> [Slot; 3] {
    let units: Vec<u16> = name.encode_utf16().collect();
    let mut set = [[0; 32]; 3];
    set[0][0] = 0x05 | live;
    set[1][0] = 0x40 | live;
    set[1][3] = units.len() as u8;
    set[2][0] = 0x41 | live;
    for (index, unit) in units.iter().take(15).enumerate() {
        set[2][2 + 2 * index..4 + 2 * index].copy_from_slice(&unit.to_le_bytes());
    }
    set
}

fn found(slots: &[Slot], format: Format, padded: &[u8; 11]) -> bool {
    holds(&mut Slots(slots.iter()), format, &[*padded]).unwrap()
}

#[test]
fn every_equal_spelling_is_found_and_no_other() {
    let equal = ["DSCF0001.JPG", "dscf0001.jpg", "D\u{17f}CF0001.jPg"];
    let other = ["DSCF0002.JPG", "DSCF0001.RAF", "DSCF0001.JPGX", "DSCF0001.JP", "DSCF0001", "XDSCF0001.JPG"];
    for (names, expected) in [(&equal[..], true), (&other[..], false)] {
        for name in names {
            assert_eq!(found(&[fat_slot(0x41, name)], Format::Fat, b"DSCF0001JPG"), expected, "FAT {name}");
            assert_eq!(found(&exfat_set(name, 0x80), Format::ExFat, b"DSCF0001JPG"), expected, "exFAT {name}");
        }
    }
}

#[test]
fn short_stems_and_missing_extensions_compare_whole() {
    assert!(found(&[fat_slot(0x41, "ab.c")], Format::Fat, b"AB      C  "));
    assert!(found(&exfat_set("ab", 0x80), Format::ExFat, b"AB         "));
    assert!(!found(&exfat_set("ab.", 0x80), Format::ExFat, b"AB         "));
}

#[test]
fn deleted_entries_do_not_count() {
    assert!(!found(&[fat_slot(0xe5, "DSCF0001.JPG")], Format::Fat, b"DSCF0001JPG"));
    assert!(!found(&exfat_set("DSCF0001.JPG", 0), Format::ExFat, b"DSCF0001JPG"));
}

#[test]
fn a_set_behind_a_deleted_one_is_found() {
    let slots: Vec<Slot> = exfat_set("DSCF0001.RAF", 0).into_iter().chain(exfat_set("dscf0001.jpg", 0x80)).collect();
    assert!(found(&slots, Format::ExFat, b"DSCF0001JPG"));
}

#[test]
fn a_folder_that_cannot_be_read_is_not_a_free_name() {
    struct Broken;
    impl Folder for Broken {
        fn next(&mut self) -> Result<Option<Slot>, Failure> {
            Err(Failure(0x104))
        }
    }
    assert_eq!(holds(&mut Broken, Format::Fat, &[*b"DSCF0001JPG"]), Err(Failure(0x104)));
}

#[test]
fn only_creates_below_dcim_are_guarded() {
    assert!(below_dcim(b"A:\\DCIM\\") && below_dcim(b"b:\\dcim\\"));
    for path in [b"A:\\MISC\\", b"A:\\DCIMX", b"A:DCIM\\1", b"\0\0\0\0\0\0\0\0"] {
        assert!(!below_dcim(path));
    }
    assert!([b'w', b's', b'W', b'S'].into_iter().all(creates) && ![b'r', b'a'].into_iter().any(creates));
}

#[test]
fn a_short_name_counts_unless_it_is_deleted_or_a_label() {
    let short = |name: &[u8; 11], attributes: u8| {
        let mut slot = [0; 32];
        slot[..11].copy_from_slice(name);
        slot[11] = attributes;
        slot
    };
    assert!(found(&[short(b"DSCF0001RAF", 0x20)], Format::Fat, b"DSCF0001RAF"));
    assert!(!found(&[short(b"\xe5SCF0001RAF", 0x20)], Format::Fat, b"DSCF0001RAF"));
    assert!(!found(&[short(b"DSCF0001RAF", 8)], Format::Fat, b"DSCF0001RAF"));
}

#[test]
fn raw_and_jpeg_are_partners_and_nothing_else_is() {
    assert_eq!(Name::partner(b"DSCF0001JPG"), Some(*b"DSCF0001RAF"));
    assert_eq!(Name::partner(b"DSCF0001RAF"), Some(*b"DSCF0001JPG"));
    assert_eq!(Name::partner(b"DSCF0001MOV"), None);
}

#[test]
fn one_pictures_two_files_have_the_same_stem() {
    let stem = |path: &str| Stem::of(path.bytes().chain([0]));
    assert_eq!(stem("A:\\DCIM\\100_FUJI\\DSCF0001.RAF"), stem("a:\\DCIM\\100_FUJI\\dscf0001.jpg"));
    assert_ne!(stem("A:\\DCIM\\100_FUJI\\DSCF0001.RAF"), stem("A:\\DCIM\\101_FUJI\\DSCF0001.JPG"));
    assert_eq!(stem("A:\\DCIM\\100_FUJI"), None);
    assert_eq!(stem("A:\\DCIM\\100_FUJI\\A_NAME_PAST_32_BYTES.JPG"), None);
}

fn path(text: &str) -> picture::OpenPath {
    let mut path = [0; 48];
    path[..text.len()].copy_from_slice(text.as_bytes());
    path
}

#[test]
fn only_a_folder_directly_in_dcim_is_made_by_the_owned_writer() {
    for folder in ["A:\\DCIM\\101_FUJI", "A:\\DCIM\\101_FUJI\\"] {
        assert_eq!(picture::folder_below_dcim(&path(folder)), Some("101_FUJI"));
    }
    for other in ["A:\\DCIM", "A:\\DCIM\\", "A:\\DCIM\\101_FUJI\\X", "A:\\MISC\\101_FUJI"] {
        assert_eq!(picture::folder_below_dcim(&path(other)), None, "{other}");
    }
}

#[test]
fn only_a_still_picture_in_a_folder_of_dcim_goes_to_the_owned_writer() {
    let taken = path("A:\\DCIM\\100_FUJI\\DSCF0001.JPG");
    let picture = picture::Picture::of(&taken).unwrap();
    assert_eq!((picture.folder_path, picture.folder, picture.name), ("A:\\DCIM\\100_FUJI", "100_FUJI", "DSCF0001.JPG"));
    assert_eq!(picture.partner().as_str(), "DSCF0001.RAF");
    assert_eq!(picture.number(), picture::PictureNumber { folder: 100, file: 1 });
    for other in ["A:\\DCIM\\100_FUJI\\DSCF0001.MOV", "A:\\DCIM\\DSCF0001.JPG", "A:\\DCIM\\100_FUJI\\X\\DSCF0001.JPG", "A:\\MISC\\100_FUJI\\DSCF0001.JPG", "A:\\DCIM", ""] {
        assert_eq!(picture::Picture::of(&path(other)), None, "{other}");
    }
}

#[test]
fn a_taken_name_or_an_unusable_folder_loses_no_picture() {
    use picture::{Loss, Raw};
    for (raw, loss) in [(Raw::NameTaken, None), (Raw::FolderUnusable, None), (Raw::CardFull, Some(Loss::CardFull)), (Raw::WriteProtected, Some(Loss::CardLocked)), (Raw::NoCard, Some(Loss::CardRemoved)), (Raw::WriteFailed, Some(Loss::WriteFailed)), (Raw::CachesNotWritten, Some(Loss::WriteFailed)), (Raw::CardNeedsCheck, Some(Loss::CardNeedsCheck)), (Raw::TooManyOpen, Some(Loss::Other))] {
        assert_eq!(Loss::of(raw as u32), loss, "{raw:?}");
    }
}
