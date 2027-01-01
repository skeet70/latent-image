use super::tests::{content, found, picture};
use super::*;
use crate::filesystem_exfat_save::next_runs;
use crate::filesystem_card_fixture::{Card, CardKind};
use crate::filesystem_tables::tests::{card as fixture, with, Fault, Medium};
use std::collections::{BTreeMap, BTreeSet};

const CARD: Insertions = Insertions(1);
const FOLDER: &str = "A:/DCIM/100_FUJI";
const NEW_FOLDER: &str = "A:/DCIM/101_FUJI";
const WRITTEN: FatTimestamp = FatTimestamp(0x5d9f_5a21);
const BITMAP: u32 = 5;

/// The fixture without its damaged entry set, which a save refuses.
pub(super) fn card() -> (Vec<u8>, Layout) {
    let Card { bytes: mut whole, .. } = { let mut card = Card::new(CardKind::ExFat, 128); card.forget_damaged(); card };
    let (bytes, layout) = fixture(CardKind::ExFat);
    whole.resize(bytes.len(), 0);
    (whole, layout)
}
fn save_in(io: &mut Medium<'_>, layout: Layout, folder: &str, name: &str, data: &[u8]) -> Result<(), SaveError> {
    let mut writer = PictureWriter::new();
    writer.open(io, CARD, &layout, folder, name, None)?;
    for piece in data.chunks(1000) { writer.write(io, piece)?; }
    writer.close(io, WRITTEN)
}
fn save(io: &mut Medium<'_>, layout: Layout, name: &str, data: &[u8]) -> Result<(), SaveError> { save_in(io, layout, FOLDER, name, data) }
fn create(io: &mut Medium<'_>, layout: Layout) -> Result<(), SaveError> { PictureWriter::new().create_folder(io, CARD, &layout, "101_FUJI", WRITTEN) }

fn number(bytes: &[u8]) -> u64 { bytes.iter().rev().fold(0, |value, byte| value << 8 | u64::from(*byte)) }
fn sum16(sum: u16, byte: u8) -> u16 { sum.rotate_right(1).wrapping_add(u16::from(byte)) }
pub(super) fn at(layout: &Layout, cluster: u32) -> usize { cluster_sector(layout, Cluster(cluster)).unwrap().0 as usize * SECTOR }
fn cluster_bytes(layout: &Layout) -> usize { usize::from(layout.cluster_sectors) * SECTOR }

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct Item { pub(super) clusters: Vec<u32>, pub(super) data: Vec<u8>, chained: bool }

/// Reads the volume by the exFAT specification alone.
struct Reader<'a> { card: &'a [u8], layout: &'a Layout, items: BTreeMap<String, Item>, owners: BTreeSet<u32> }
impl Reader<'_> {
    fn link(&self, cluster: u32) -> u32 { number(&self.card[self.layout.fat_start.0 as usize * SECTOR + cluster as usize * 4..][..4]) as u32 }
    fn used(&self, cluster: u32) -> bool { self.card[at(self.layout, BITMAP) + (cluster as usize - 2) / 8] >> ((cluster - 2) % 8) & 1 != 0 }
    fn clusters(&mut self, what: &str, first: u32, bytes: Option<usize>, chained: bool) -> Result<Vec<u32>, String> {
        let count = bytes.map(|bytes| bytes.div_ceil(cluster_bytes(self.layout)));
        let mut clusters = Vec::new();
        let mut next = first;
        while count != Some(clusters.len()) {
            if !(2..self.layout.clusters + 2).contains(&next) { return if count.is_none() && next == u32::MAX { Ok(clusters) } else { Err(format!("{what} leads to {next:#x}")) }; }
            if !self.used(next) { return Err(format!("{what} has free cluster {next}")); }
            if !self.owners.insert(next) { return Err(format!("{what} shares cluster {next}")); }
            clusters.push(next);
            next = if chained { self.link(next) } else { next + 1 };
        }
        Ok(clusters)
    }
    fn bytes(&self, clusters: &[u32]) -> Vec<u8> { clusters.iter().flat_map(|cluster| &self.card[at(self.layout, *cluster)..][..cluster_bytes(self.layout)]).copied().collect() }
    fn folder(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let entries: Vec<&[u8]> = bytes.chunks_exact(ENTRY).collect();
        let end = entries.iter().position(|entry| entry[0] == 0).unwrap_or(entries.len());
        if entries[end..].iter().any(|entry| entry[0] != 0) { return Err(format!("{path} has entries behind its end")); }
        let mut index = 0;
        while index < end {
            let from = index;
            index += 1;
            if entries[from][0] != 0x85 { continue; }
            let set = &bytes[from * ENTRY..((from + 1 + usize::from(entries[from][1])) * ENTRY).min(bytes.len())];
            let sum = set.iter().enumerate().filter(|(at, _)| !matches!(at, 2 | 3)).fold(0, |sum, (_, byte)| sum16(sum, *byte));
            if u64::from(sum) != number(&set[2..4]) { continue; }
            let stream = &set[ENTRY..2 * ENTRY];
            let units: Vec<u16> = set[2 * ENTRY..].chunks_exact(ENTRY).flat_map(|entry| entry[2..].chunks_exact(2)).map(|unit| number(unit) as u16).take(usize::from(stream[3])).collect();
            let name = format!("{path}/{}", String::from_utf16(&units).unwrap());
            let (first, length, chained) = (number(&stream[20..24]) as u32, number(&stream[24..32]) as usize, stream[1] & 2 == 0);
            let clusters = self.clusters(&name, first, Some(length), chained)?;
            let mut data = self.bytes(&clusters);
            data.truncate(length);
            if set[4] & 0x10 != 0 { self.folder(&name, &data)?; data.clear(); }
            if self.items.insert(name.clone(), Item { clusters, data, chained }).is_some() { return Err(format!("{name} is there twice")); }
        }
        Ok(())
    }
}
pub(super) fn items(card: &[u8], layout: &Layout) -> Result<BTreeMap<String, Item>, String> {
    let mut reader = Reader { card, layout, items: BTreeMap::new(), owners: BTreeSet::new() };
    let root = reader.clusters("the root", layout.root.0, None, true)?;
    reader.folder("A:", &reader.bytes(&root))?;
    Ok(reader.items)
}
/// What is wrong with the items of `before`, folders aside, which can grow.
fn lost(card: &[u8], layout: &Layout, before: &BTreeMap<String, Item>) -> Option<String> {
    let now = match items(card, layout) { Ok(now) => now, Err(error) => return Some(error) };
    before.iter().find(|(name, item)| now.get(*name).is_none_or(|new| new.data != item.data || new.clusters[..item.clusters.len()] != item.clusters)).map(|(name, _)| format!("{name} is lost or changed"))
}
fn used(card: &[u8], layout: &Layout) -> usize { card[at(layout, BITMAP)..][..(layout.clusters as usize).div_ceil(8)].iter().map(|byte| byte.count_ones() as usize).sum() }

/// Runs `change` with every fault at every write. `name` is what it adds, with `data`. Reports what breaks beside the sector
/// that a torn write damages, and what two later saves break.
fn losses(start: &[u8], layout: Layout, name: &str, data: &[u8], change: impl Fn(&mut Medium<'_>) -> Result<(), SaveError>) -> Vec<String> {
    let before = items(start, &layout).unwrap();
    let mut whole = start.to_vec();
    let mut io = Medium::new(&mut whole, None);
    change(&mut io).unwrap();
    let writes = io.writes;
    assert_eq!(lost(&whole, &layout, &before), None);
    assert_eq!(items(&whole, &layout).unwrap()[name].data, data);
    let mut losses = Vec::new();
    for fault in Fault::all() {
        for number in 0..writes {
            let mut report = |what: String| losses.push(format!("{fault:?} at write {number} of {writes}: {what}"));
            let mut card = start.to_vec();
            let first = change(&mut Medium::new(&mut card, Some((number, fault))));
            if matches!(fault, Fault::Torn { .. }) {
                let mut cut = start.to_vec();
                let _ = change(&mut Medium::new(&mut cut, Some((number, Fault::Cut))));
                // Later saves on the torn card touch no data of a picture.
                let mut torn = card.clone();
                for next in ["DSCF0203.JPG", "DSCF0204.JPG"] { let _ = save(&mut Medium::new(&mut torn, None), layout, next, &picture(3000)); }
                for (path, item) in before.iter().filter(|(_, item)| !item.data.is_empty()) {
                    let area = |card: &[u8]| item.clusters.iter().flat_map(|cluster| card[at(&layout, *cluster)..][..cluster_bytes(&layout)].to_vec()).collect::<Vec<_>>();
                    if area(&torn) != area(start) { report(format!("{path} is overwritten")); }
                }
                card = cut;
            }
            match items(&card, &layout) {
                Err(error) => report(error),
                Ok(now) => match now.get(name) {
                    None if first == Ok(()) => report("saved, but not there".into()),
                    // Data the card called written and did not write is the sector driver's to find.
                    Some(item) if item.data != data && !matches!(fault, Fault::Lost) => report("the name stands for other data".into()),
                    _ => {}
                },
            }
            if let Some(what) = lost(&card, &layout, &before) { report(what); }
            for next in ["DSCF0203.JPG", "DSCF0204.JPG"] {
                if let Err(error) = save(&mut Medium::new(&mut card, None), layout, next, &picture(3000)) { report(format!("the next picture: {error:?}")); }
            }
            if let Some(what) = lost(&card, &layout, &before) { report(format!("after the next pictures {what}")); }
        }
    }
    losses
}

#[test]
fn a_picture_of_any_size_reads_back_and_takes_its_clusters_alone() {
    let (start, layout) = card();
    let before = items(&start, &layout).unwrap();
    let cluster = cluster_bytes(&layout);
    for bytes in [0, 1, SECTOR, SECTOR + 1, cluster, cluster + 1, 2 * cluster, 5 * cluster - 3, 60 * cluster] {
        let (mut card, data) = (start.clone(), picture(bytes));
        save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &data).unwrap();
        assert_eq!(lost(&card, &layout, &before), None);
        let item = items(&card, &layout).unwrap().remove("A:/DCIM/100_FUJI/DSCF0102.JPG").unwrap();
        assert_eq!((item.data == data, item.clusters.len()), (true, bytes.div_ceil(cluster)), "{bytes}");
        assert_eq!(used(&card, &layout) - used(&start, &layout), item.clusters.len());
        let entry = found(&card, layout, "DSCF0102.JPG").unwrap();
        assert_eq!((entry.modified, content(&card, layout, &entry) == data), (WRITTEN, true), "{bytes}");
    }
}

#[test]
fn no_fault_of_a_save_costs_more_than_the_torn_sector() {
    let (start, layout) = card();
    for data in [picture(900), picture(6 * SECTOR + 7)] {
        let losses = losses(&start, layout, "A:/DCIM/100_FUJI/DSCF0102.JPG", &data, |io| save(io, layout, "DSCF0102.JPG", &data));
        assert!(losses.is_empty(), "{losses:#?}");
    }
}

#[test]
fn a_name_before_its_clusters_is_noticed() {
    let (start, layout) = card();
    let data = picture(3000);
    let losses = with(Control::NameFirst, || losses(&start, layout, "A:/DCIM/100_FUJI/DSCF0102.JPG", &data, |io| save(io, layout, "DSCF0102.JPG", &data)));
    assert!(!losses.is_empty());
}

/// The new folder gets cluster 3. Stock looks for a folder's next cluster in the table alone, so each has a chain.
#[test]
fn a_folder_that_grows_keeps_every_picture_through_every_fault() {
    let (mut card, layout) = card();
    create(&mut Medium::new(&mut card, None), layout).unwrap();
    let folder = |card: &[u8]| items(card, &layout).unwrap().remove(NEW_FOLDER).unwrap();
    let mut grown = Vec::new();
    for number in 1.. {
        let name = format!("DSCF{number:04}.JPG");
        let mut next = card.clone();
        save_in(&mut Medium::new(&mut next, None), layout, NEW_FOLDER, &name, &[]).unwrap();
        let (old, new) = (folder(&card), folder(&next));
        if new.clusters != old.clusters {
            let losses = losses(&card, layout, &format!("{NEW_FOLDER}/{name}"), &[], |io| save_in(io, layout, NEW_FOLDER, &name, &[]));
            assert!(losses.is_empty(), "{losses:#?}");
            grown.push((new.clusters.clone(), new.chained));
        }
        card = next;
        if grown.len() == 3 { break; }
    }
    assert_eq!(grown, [(vec![3, 4], true), (vec![3, 4, 13], true), (vec![3, 4, 13, 15], true)]);
}

/// 100_FUJI of the fixture has no chain, as a computer makes it.
#[test]
fn a_folder_without_a_chain_gets_one_when_it_grows() {
    let (mut card, layout) = card();
    let name = |number| format!("DSCF{number:04}.JPG");
    let folder = |card: &[u8]| items(card, &layout).unwrap().remove(FOLDER).unwrap();
    for number in 300.. {
        let mut next = card.clone();
        save(&mut Medium::new(&mut next, None), layout, &name(number), &[]).unwrap();
        assert!(!folder(&card).chained);
        if folder(&next).clusters.len() > 1 {
            let losses = losses(&card, layout, &format!("{FOLDER}/{}", name(number)), &[], |io| save(io, layout, &name(number), &[]));
            assert!(losses.is_empty(), "{losses:#?}");
            assert!(folder(&next).chained);
            break;
        }
        card = next;
    }
}

pub(super) fn link_of(card: &[u8], layout: &Layout, cluster: u32) -> u32 { number(&card[layout.fat_start.0 as usize * SECTOR + cluster as usize * 4..][..4]) as u32 }

/// Stock's erase follows the table whatever the entry set says.
#[test]
fn a_picture_in_one_piece_leaves_no_old_chain_in_the_table() {
    let (mut card, layout) = card();
    let (old, neighbour) = (3, 4);
    let entry = layout.fat_start.0 as usize * SECTOR + old * 4;
    card[entry..entry + 4].copy_from_slice(&(neighbour as u32).to_le_bytes());
    save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &[1]).unwrap();
    let item = items(&card, &layout).unwrap().remove("A:/DCIM/100_FUJI/DSCF0102.JPG").unwrap();
    assert_eq!((item.clusters, link_of(&card, &layout, old as u32)), (vec![old as u32], 0));
}

#[test]
fn a_damaged_folder_set_gets_no_second_folder_beside_it() {
    for (cluster, name) in [(8, "DCIM"), (6, "100_FUJI")] {
        let (mut card, layout) = card();
        let area = at(&layout, cluster);
        let set = (area..area + cluster_bytes(&layout)).step_by(ENTRY).find(|at| card[*at] == 0x85 && card[*at + ENTRY] == 0xc0 && usize::from(card[*at + ENTRY + 3]) == name.len()).unwrap();
        card[set + 2] ^= 0xff;
        let before = card.clone();
        let mut io = Medium::new(&mut card, None);
        assert_eq!(save(&mut io, layout, "DSCF0102.JPG", &[1]), Err(SaveError::NeedsCheck), "{name}");
        assert_eq!(PictureWriter::new().check(&mut io, CARD, &layout, FOLDER, "DSCF0102.JPG"), Err(SaveError::NeedsCheck), "{name}");
        assert_eq!(create(&mut io, layout), Err(SaveError::NeedsCheck), "{name}");
        assert!(card == before, "{name}");
    }
}

/// `root_full` leaves no free entry in the root, which then grows.
fn without_dcim(root_full: bool) -> (Vec<u8>, Layout) {
    let (mut card, layout) = card();
    for cluster in [2, 8] {
        let area = at(&layout, cluster);
        for entry in card[area..area + cluster_bytes(&layout)].chunks_exact_mut(ENTRY) {
            if entry[0] == 0x85 && entry[ENTRY - 1] == 0 && cluster == 8 { entry[0] = 5; }
            if cluster == 8 && entry[0] >= 0xc0 { entry[0] &= 0x7f; }
            if root_full && entry[0] & 0x80 == 0 { entry.fill(0); entry[0] = 0xa0; }
        }
    }
    (card, layout)
}

#[test]
fn a_picture_folder_appears_whole_through_every_fault() {
    let (start, layout) = card();
    let found_losses = losses(&start, layout, NEW_FOLDER, &[], |io| create(io, layout));
    assert!(found_losses.is_empty(), "{found_losses:#?}");
    for full in [false, true] {
        let (start, layout) = without_dcim(full);
        assert!(!items(&start, &layout).unwrap().contains_key("A:/DCIM"));
        let before = items(&start, &layout).unwrap();
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        create(&mut io, layout).unwrap();
        let writes = io.writes;
        assert!(items(&whole, &layout).unwrap().contains_key(NEW_FOLDER), "{full}");
        for fault in [Fault::Cut, Fault::Lost, Fault::Misreported, Fault::Refused] {
            for number in 0..writes {
                let mut card = start.clone();
                let _ = create(&mut Medium::new(&mut card, Some((number, fault))), layout);
                assert_eq!(lost(&card, &layout, &before), None, "{full} {fault:?} {number}");
                assert!(matches!(create(&mut Medium::new(&mut card, None), layout), Ok(()) | Err(SaveError::NameTaken)), "{full} {fault:?} {number}");
                assert!(items(&card, &layout).unwrap().contains_key(NEW_FOLDER), "{full} {fault:?} {number}");
            }
        }
    }
}

#[test]
fn a_bitmap_that_calls_a_used_cluster_free_stops_every_write() {
    let (start, layout) = card();
    let owned: Vec<u32> = items(&start, &layout).unwrap().into_values().flat_map(|item| item.clusters).chain([2, 8, BITMAP, 9]).collect();
    for cluster in owned {
        let mut card = start.clone();
        card[at(&layout, BITMAP) + (cluster as usize - 2) / 8] ^= 1 << ((cluster - 2) % 8);
        let damaged = card.clone();
        let mut io = Medium::new(&mut card, None);
        assert_eq!((save(&mut io, layout, "DSCF0102.JPG", &[1]), create(&mut io, layout)), (Err(SaveError::NeedsCheck), Err(SaveError::NeedsCheck)), "{cluster}");
        assert!(card == damaged, "{cluster}");
    }
}

/// The table keeps the chain of the first try, whose clusters the bitmap still calls free.
#[test]
fn a_picture_in_pieces_can_be_saved_again_after_a_cut_behind_its_chain() {
    let (mut card, layout) = card();
    let data = picture(3000);
    let before = card.clone();
    save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &data).unwrap();
    for sector in [BITMAP, 7].map(|cluster| at(&layout, cluster)) { card[sector..sector + SECTOR].copy_from_slice(&before[sector..sector + SECTOR]); }
    save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &data).unwrap();
    assert!(items(&card, &layout).unwrap()["A:/DCIM/100_FUJI/DSCF0102.JPG"].data == data);
}

/// Bits 4096 and up lie in the bitmap's second sector.
#[test]
fn a_picture_across_two_bitmap_sectors_takes_the_right_clusters_and_a_full_card_takes_none() {
    let (mut card, layout) = card();
    let end = at(&layout, layout.clusters + 1) + cluster_bytes(&layout);
    card.resize(end, 0);
    let map = at(&layout, BITMAP);
    card[map..map + 511].fill(0xff);
    let before = items(&card, &layout).unwrap();
    let data = picture(20 * cluster_bytes(&layout));
    let mut next = card.clone();
    save(&mut Medium::new(&mut next, None), layout, "DSCF0102.JPG", &data).unwrap();
    let item = items(&next, &layout).unwrap().remove("A:/DCIM/100_FUJI/DSCF0102.JPG").unwrap();
    assert_eq!((item.clusters, item.chained, item.data == data), ((4090..4110).collect(), false, true));
    let bytes = (layout.clusters as usize).div_ceil(8);
    next[map..map + bytes].fill(0xff);
    let full = next.clone();
    assert_eq!(save(&mut Medium::new(&mut next, None), layout, "DSCF0103.JPG", &data), Err(SaveError::Full));
    assert!(next == full);
    assert_eq!(lost(&next, &layout, &before), None);
}

#[test]
fn the_clusters_of_a_picture_can_be_given_back_exactly_once() {
    let (start, layout) = card();
    for bytes in [900, 9000] {
        let mut card = start.clone();
        save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &picture(bytes)).unwrap();
        let entry = found(&card, layout, "DSCF0102.JPG").unwrap();
        let mut io = Medium::new(&mut card, None);
        let bitmap = bitmap_of(&mut io, &layout).unwrap();
        let mut runs = [Run { first: Cluster(0), count: 0 }; 8];
        let file = Extent { first: entry.first_cluster, bytes: entry.size.0, chained: !entry.contiguous };
        let mut rest = file;
        let count = next_runs(&mut io, &layout, &bitmap, &mut rest, &mut runs).unwrap();
        assert_eq!((runs[..count].iter().map(|run| run.count as usize).sum::<usize>(), rest.bytes), (bytes.div_ceil(cluster_bytes(&layout)), 0));
        // One piece at a time.
        let mut rest = file;
        let mut single = runs[..1].to_vec();
        for run in &runs[..count] {
            assert_eq!(next_runs(&mut io, &layout, &bitmap, &mut rest, &mut single), Ok(1));
            assert_eq!(single, [*run]);
        }
        assert_eq!(rest.bytes, 0);
        let mut release = |io: &mut Medium<'_>| give_back(io, &layout, CARD, &bitmap, &runs[..count], &mut [0; SECTOR], &mut Compared::new());
        release(&mut io).unwrap();
        assert!(release(&mut io).is_err());
        assert!(next_runs(&mut io, &layout, &bitmap, &mut { file }, &mut [Run { first: Cluster(0), count: 0 }; 8]).is_err());
        let map = at(&layout, BITMAP);
        assert_eq!(card[map..map + 625], start[map..map + 625]);
    }
}

#[test]
fn a_picture_that_finds_a_long_enough_run_lies_in_one_piece() {
    let (mut card, layout) = card();
    let mut io = Medium::new(&mut card, None);
    let bitmap = bitmap_of(&mut io, &layout).unwrap();
    let mut pages = TablePages::new();
    let mut every = |wanted| {
        let mut free = FreeBits::new(&mut io, &layout, bitmap, wanted, &mut pages).unwrap();
        core::iter::from_fn(|| free.next(&mut io, &layout, &mut pages).unwrap()).map(|cluster| cluster.0).collect::<Vec<_>>()
    };
    let all = every(1);
    let from = all.windows(9).position(|run| run[8] == run[0] + 8).unwrap();
    let mut turned = all.clone();
    turned.rotate_left(from);
    assert!(from != 0);
    assert_eq!((every(9), every(100_000)), (turned, all));
}

#[test]
fn a_folder_with_a_damaged_entry_set_takes_no_picture() {
    let (mut card, layout) = fixture(CardKind::ExFat);
    let before = card.clone();
    assert_eq!(save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &[1]), Err(SaveError::NeedsCheck));
    assert!(card == before);
}

#[test]
fn a_folder_can_be_deleted_once_its_last_picture_is() {
    let (mut card, layout) = card();
    let mut io = Medium::new(&mut card, None);
    create(&mut io, layout).unwrap();
    save_in(&mut io, layout, NEW_FOLDER, "DSCF0102.JPG", &picture(900)).unwrap();
    let mut delete = |path: &str| Catalog::new(&mut io, &layout, Drive::A).unwrap().delete(&MediaPath::parse(path).unwrap());
    assert_eq!(delete(NEW_FOLDER), Err(CatalogError::DirectoryNotEmpty));
    delete(&format!("{NEW_FOLDER}/DSCF0102.JPG")).unwrap();
    delete(NEW_FOLDER).unwrap();
    assert!(!items(&card, &layout).unwrap().contains_key(NEW_FOLDER));
}

#[test]
fn a_refused_save_on_exfat_leaves_nothing_for_the_next_card() {
    let mut writer = PictureWriter::new();
    let (mut first, layout) = card();
    assert_eq!(writer.open(&mut Medium::new(&mut first, None), CARD, &layout, FOLDER, "DSCF0001.RAF", None), Err(SaveError::NameTaken));
    let (mut second, layout) = fixture(CardKind::Fat16);
    let mut io = Medium::new(&mut second, None);
    io.insertions = 2;
    writer.open(&mut io, Insertions(2), &layout, FOLDER, "DSCF0102.JPG", None).unwrap();
    writer.write(&mut io, &picture(3000)).unwrap();
    writer.close(&mut io, WRITTEN).unwrap();
    let entry = found(&second, layout, "DSCF0102.JPG").unwrap();
    assert!(content(&second, layout, &entry) == picture(3000));
}

#[test]
fn a_taken_name_is_refused_in_every_spelling() {
    let (mut card, layout) = card();
    let mut io = Medium::new(&mut card, None);
    save(&mut io, layout, "DSCF0102.RAF", &[1]).unwrap();
    for name in ["DSCF0001.RAF", "DSCF0001.JPG", "DSCF0102.RAF", "DSCF0102.JPG", "DSCF0002.JPG"] {
        assert_eq!(save(&mut io, layout, name, &[1]), Err(SaveError::NameTaken), "{name}");
    }
    assert_eq!(save_in(&mut io, layout, NEW_FOLDER, "DSCF0103.JPG", &[1]), Err(SaveError::NoFolder));
}
