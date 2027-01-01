use super::*;
use crate::filesystem_card::{CardSectors, CardTransfer, Page};
use crate::filesystem_card_fixture::{Card, CardKind, SECTOR};
use crate::filesystem_catalog::{CreateKind, EntryName};
use crate::filesystem_format::{FormatControl, FormatError, Sector, SectorCount};
use crate::filesystem_mount::mount;
use crate::filesystem_runtime::HostVolume;

struct Medium<'a>(&'a [u8]);
impl CardTransfer for Medium<'_> {
    fn transfer(&mut self, first: Sector, output: &mut [u8]) -> Result<(), FormatError> {
        let at = first.0 as usize * SECTOR;
        output.copy_from_slice(&self.0[at..at + output.len()]);
        Ok(())
    }
}

/// The survey of a card after `added`, folders first by their `/` at the end. The card holds DCIM/100_FUJI/DSCF0001.RAF.
fn surveyed(kind: CardKind, added: &[&str]) -> Result<Survey, CatalogError> {
    let mut card = Card::new(kind, 64);
    card.forget_damaged();
    let capacity = SectorCount(card.capacity);
    let mut page = Page::new();
    let layout = mount(&mut CardSectors::new(Medium(&card.bytes), capacity, &mut page), capacity, &FormatControl::new()).unwrap().layout;
    let mut volume = HostVolume::adopt(&mut card.bytes, SECTOR as u16).unwrap();
    for path in added {
        let (path, create) = path.strip_suffix('/').map_or((*path, CreateKind::File), |path| (path, CreateKind::Directory));
        let (parent, name) = path.rsplit_once('/').unwrap();
        Catalog::new(&mut volume, &layout, Drive::A).unwrap().create(&MediaPath::parse(parent).unwrap(), EntryName::parse(name).unwrap(), create).unwrap();
    }
    survey(&mut volume, layout, &mut Workspace::new())
}

/// Folder, highest file and number of files.
fn numbers(highest: Option<Highest>) -> Option<(u16, Option<u16>, u32)> {
    highest.map(|highest| (highest.folder.0, highest.file.map(|file| file.0), highest.files))
}

#[test]
fn the_highest_folder_and_its_highest_file_win() {
    for kind in CardKind::ALL {
        let found = surveyed(kind, &[]).unwrap();
        assert_eq!((numbers(found.own), numbers(found.any)), (Some((100, Some(1), 1)), Some((100, Some(1), 1))), "{kind:?}");
        let found = surveyed(kind, &[
            "A:/DCIM/102_FUJI/", "A:/DCIM/101_FUJI/", "A:/DCIM/105CANON/", "A:/DCIM/101_FUJI/DSCF9000.JPG", "A:/DCIM/105CANON/IMG_0400.JPG",
            "A:/DCIM/102_FUJI/DSCF0012.JPG", "A:/DCIM/102_FUJI/DSCF0011.RAF", "A:/DCIM/102_FUJI/DSCF0099.TXT", "A:/DCIM/102_FUJI/DSCF0000.JPG",
        ]).unwrap();
        assert_eq!((numbers(found.own), numbers(found.any)), (Some((102, Some(12), 2)), Some((105, Some(400), 1))), "{kind:?}");
        assert!(!found.long_name_higher && !found.any.unwrap().doubled, "{kind:?}");
    }
}

#[test]
fn an_empty_folder_has_no_highest_file() {
    assert_eq!(numbers(surveyed(CardKind::Fat32, &["A:/DCIM/101_FUJI/"]).unwrap().own), Some((101, None, 0)));
}

#[test]
fn a_folder_number_that_exists_twice_is_told_only_at_the_top() {
    for (added, doubled) in [
        (&["A:/DCIM/101_FUJI/", "A:/DCIM/101CANON/"][..], true),
        (&["A:/DCIM/100CANON/", "A:/DCIM/101_FUJI/"][..], false),
    ] {
        assert_eq!(surveyed(CardKind::Fat32, added).unwrap().any.unwrap().doubled, doubled, "{added:?}");
    }
}

#[test]
fn files_and_folders_do_not_stand_in_for_each_other() {
    let found = surveyed(CardKind::ExFat, &["A:/DCIM/200_FUJI", "A:/DCIM/100_FUJI/DSCF0500.JPG/"]).unwrap();
    assert_eq!(numbers(found.any), Some((100, Some(1), 1)));
}

#[test]
fn a_higher_number_only_a_long_name_carries_is_told_and_not_taken() {
    // A small letter gives the file a long name beside `DSCF07~1JPG`.
    let found = surveyed(CardKind::Fat32, &["A:/DCIM/100_FUJI/DSCF0700.jpg"]).unwrap();
    assert_eq!((numbers(found.own), found.long_name_higher), (Some((100, Some(1), 1)), true));
}
