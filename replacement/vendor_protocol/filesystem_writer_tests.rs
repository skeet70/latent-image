use super::*;
use crate::filesystem_card_fixture::CardKind;
use crate::filesystem_catalog::{next_cluster, Entry};
use crate::filesystem_file_cpu::{FileCancellation, FileReader};
use crate::filesystem_permit::CardStop;
use crate::filesystem_tables::tests::{card, card_at, entry, folder_clusters, free_clusters, kept, lost, set_entry, with, Fault, Medium, KINDS};
use crate::filesystem_tables::TableCopy;

const CARD: Insertions = Insertions(1);
const FOLDER: &str = "A:/DCIM/100_FUJI";
const WRITTEN: FatTimestamp = FatTimestamp(0x5d9f_5a21);
/// First clusters in the fixture.
const PICTURE: u32 = 32;
const DCIM: u32 = 6;
const FOLDER_CLUSTER: u32 = 7;

pub(super) fn picture(bytes: usize) -> Vec<u8> { (0..bytes).map(|at| (at / 7 + at % 251) as u8).collect() }

fn save(io: &mut Medium<'_>, layout: Layout, name: &str, data: &[u8], piece: usize) -> Result<(), SaveError> {
    let mut writer = PictureWriter::new();
    writer.open(io, CARD, &layout, FOLDER, name, None)?;
    for piece in data.chunks(piece.max(1)) { writer.write(io, piece)?; }
    writer.close(io, WRITTEN)
}

pub(super) fn found(card: &[u8], layout: Layout, name: &str) -> Option<Entry> {
    let mut copy = card.to_vec();
    Catalog::new(&mut Medium::new(&mut copy, None), &layout, Drive::A).unwrap().resolve(&MediaPath::parse(&format!("{FOLDER}/{name}")).unwrap()).ok()
}
/// The bytes a reader gets.
pub(super) fn content(card: &[u8], layout: Layout, entry: &Entry) -> Vec<u8> {
    let mut copy = card.to_vec();
    let mut io = Medium::new(&mut copy, None);
    let (mut reader, mut data) = (FileReader::new(), vec![0; entry.size.0 as usize]);
    if reader.open(&layout, entry).is_err() { return Vec::new(); }
    let read = if data.is_empty() { 0 } else { reader.read(&mut io, &mut data, &FileCancellation::new()).unwrap_or(0) };
    data.truncate(read);
    data
}
/// The clusters an entry names, all of them in use.
fn chain(card: &[u8], layout: Layout, entry: &Entry) -> Vec<u32> {
    let mut copy = card.to_vec();
    let mut io = Medium::new(&mut copy, None);
    let mut clusters = Vec::new();
    let mut next = Some(entry.first_cluster).filter(|first| first.0 != 0);
    while let Some(cluster) = next { clusters.push(cluster.0); next = next_cluster(&mut io, &layout, cluster).unwrap(); }
    clusters
}

#[test]
fn a_picture_of_any_size_in_any_pieces_reads_back() {
    for kind in KINDS {
        let (start, layout) = card(kind);
        let cluster = usize::from(layout.cluster_sectors) * SECTOR;
        for bytes in [0, 1, SECTOR - 1, SECTOR, SECTOR + 1, cluster, cluster + 1, 5 * cluster - 3] {
            for piece in [1, 7, SECTOR, SECTOR + 5, bytes] {
                let (mut card, data) = (start.clone(), picture(bytes));
                save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &data, piece).unwrap();
                let entry = found(&card, layout, "DSCF0102.JPG").unwrap();
                assert_eq!((entry.size.0 as usize, entry.modified), (bytes, WRITTEN));
                assert_eq!(content(&card, layout, &entry), data, "{kind:?} {bytes} in {piece}");
                assert_eq!(chain(&card, layout, &entry).len(), bytes.div_ceil(cluster));
                assert_eq!(free_clusters(&start, &layout).len() - free_clusters(&card, &layout).len(), bytes.div_ceil(cluster));
            }
        }
    }
}

#[test]
fn a_picture_costs_one_write_per_piece_of_the_card_and_per_table_sector() {
    for (kind, entries) in KINDS.into_iter().zip([342, 256, 128]) {
        let (start, layout) = card(kind);
        let mut card = start.clone();
        let free = free_clusters(&start, &layout);
        let within = free.iter().filter(|cluster| **cluster < entries).count();
        let cluster = usize::from(layout.cluster_sectors) * SECTOR;
        let data = picture((within + 3) * cluster);
        let mut io = Medium::new(&mut card, None);
        save(&mut io, layout, "DSCF0102.JPG", &data, data.len()).unwrap();
        let pieces = 1 + free[..within + 3].windows(2).filter(|pair| pair[0] + 1 != pair[1]).count();
        // Entry 341 of FAT12 lies in both sectors.
        let table_sectors = within.div_ceil(BATCH) + 1 + usize::from(kind == CardKind::Fat12);
        assert_eq!(io.writes, pieces + 2 * table_sectors + 1, "{kind:?}");
        assert_eq!(content(&card, layout, &found(&card, layout, "DSCF0102.JPG").unwrap()), data, "{kind:?}");
    }
}

#[test]
fn a_released_picture_leaves_the_card_as_it_was_but_for_free_clusters() {
    for kind in KINDS {
        let (start, layout) = card(kind);
        let mut card = start.clone();
        let mut writer = PictureWriter::new();
        let mut io = Medium::new(&mut card, None);
        writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0102.JPG", None).unwrap();
        writer.write(&mut io, &picture(9000)).unwrap();
        writer.release();
        writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0103.JPG", None).unwrap();
        assert_eq!(free_clusters(&card, &layout), free_clusters(&start, &layout));
        assert!(found(&card, layout, "DSCF0102.JPG").is_none());
        assert_eq!(lost(&card, &layout, &kept(&start, &layout)), None);
    }
}

#[test]
fn a_taken_name_is_refused_in_every_spelling_and_the_partner_only_within_its_picture() {
    for kind in KINDS {
        let (mut card, layout) = card(kind);
        let mut io = Medium::new(&mut card, None);
        save(&mut io, layout, "DSCF0102.RAF", &[1], 1).unwrap();
        for name in ["DSCF0001.RAF", "DSCF0001.JPG", "DSCF0102.RAF", "DSCF0102.JPG", "DSCF0002.JPG"] {
            assert_eq!(save(&mut io, layout, name, &[1], 1), Err(SaveError::NameTaken), "{kind:?} {name}");
        }
        let mut writer = PictureWriter::new();
        writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0102.JPG", Some("DSCF0102.RAF")).unwrap();
        assert_eq!(writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0103.JPG", None), Err(SaveError::Busy));
        assert_eq!(PictureWriter::new().open(&mut io, CARD, &layout, "A:/DCIM/101_FUJI", "DSCF0103.JPG", None), Err(SaveError::NoFolder));
        assert_eq!(PictureWriter::new().open(&mut io, CARD, &layout, "A:/DCIM", "DSCF0103.JPG", None), Err(SaveError::NeedsCheck));
        assert_eq!(PictureWriter::new().open(&mut io, Insertions(0), &layout, FOLDER, "DSCF0103.JPG", None), Err(SaveError::CardChanged));
    }
}

/// What the faults of a save break: another picture, a name that stands for wrong data, or a picture called saved that is not there.
fn losses() -> Vec<String> {
    let mut found_losses = Vec::new();
    for kind in KINDS {
        let (start, layout) = card(kind);
        let kept = kept(&start, &layout);
        let data = picture(6 * SECTOR + 7);
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        save(&mut io, layout, "DSCF0102.JPG", &data, 1000).unwrap();
        let writes = io.writes;
        for fault in Fault::all() {
            for number in 0..writes {
                let mut card = start.clone();
                let mut io = Medium::new(&mut card, Some((number, fault)));
                let first = save(&mut io, layout, "DSCF0102.JPG", &data, 1000);
                let after = io.writes;
                if io.stop.stopped() {
                    assert_eq!(save(&mut io, layout, "DSCF0103.JPG", &data, 1000), Err(SaveError::Stopped));
                    assert_eq!(io.writes, after);
                }
                let mut report = |what: String| found_losses.push(format!("{kind:?} {fault:?} at write {number}: {what}"));
                if first == Ok(()) && found(&card, layout, "DSCF0102.JPG").is_none() { report("a saved picture is not there".into()); }
                for next in ["DSCF0103.JPG", "DSCF0104.JPG"] { let _ = save(&mut Medium::new(&mut card, None), layout, next, &data, 1000); }
                if let Some(what) = lost(&card, &layout, &kept) { report(what); }
                // Data the card called written and did not write is the sector driver's to find.
                if matches!(fault, Fault::Lost) && first == Ok(()) { continue; }
                for name in ["DSCF0102.JPG", "DSCF0103.JPG", "DSCF0104.JPG"] {
                    if let Some(entry) = found(&card, layout, name) {
                        if entry.size.0 as usize != data.len() || content(&card, layout, &entry) != data { report(format!("{name} has other data")); }
                    }
                }
            }
        }
    }
    found_losses
}

#[test]
fn no_fault_costs_another_pictures_data_or_leaves_a_name_with_wrong_data() {
    assert_eq!(losses(), Vec::<String>::new());
}

#[test]
fn every_rule_of_the_order_is_needed() {
    for (control, loss) in [
        (Control::NameFirst, "has other data"), (Control::NameUnread, "a saved picture is not there"),
    ] {
        let found = with(control, losses);
        for kind in ["Fat12", "Fat16", "Fat32"] { assert!(found.iter().any(|found| found.starts_with(kind) && found.contains(loss)), "{control:?} {kind}: {found:?}"); }
    }
}

#[test]
fn a_picture_that_table_one_alone_forgot_keeps_its_data() {
    for kind in KINDS {
        let (mut start, layout) = card(kind);
        let kept = kept(&start, &layout);
        for cluster in [PICTURE, PICTURE + 2] { set_entry(&mut start, &layout, TableCopy::First, cluster, 0); }
        let after = |control| {
            let mut card = start.clone();
            let _ = with(control, || save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &picture(40 * SECTOR), 4096));
            lost(&card, &layout, &kept)
        };
        assert_eq!(after(Control::None), None, "{kind:?}");
        assert!(after(Control::TableOneOnly).is_some_and(|loss| loss.starts_with("data at")), "{kind:?}");
    }
}

/// A supply that ends in the write of a name can cost the other names in its sector.
#[test]
fn another_picture_loses_its_name_only_in_the_write_of_a_name() {
    for kind in KINDS {
        let (start, layout) = card(kind);
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        save(&mut io, layout, "DSCF0102.JPG", &[1; 700], 700).unwrap();
        let last = io.writes - 1;
        for fault in Fault::all().chain([Fault::Neighbour]) {
            for number in 0..=last {
                let mut card = start.clone();
                let _ = save(&mut Medium::new(&mut card, Some((number, fault))), layout, "DSCF0102.JPG", &[1; 700], 700);
                let gone = found(&card, layout, "DSCF0001.RAF").is_none();
                assert!(!gone || number == last && matches!(fault, Fault::Torn { .. } | Fault::Neighbour), "{kind:?} {fault:?} {number}");
            }
        }
    }
}

#[test]
fn a_neighbour_damaged_in_a_table_or_the_folder_stops_the_card() {
    for kind in KINDS {
        let (start, layout) = card(kind);
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        save(&mut io, layout, "DSCF0102.JPG", &[1; SECTOR], SECTOR).unwrap();
        assert_eq!(io.writes, 4);
        for (number, cause) in [(1, Cause::Table), (2, Cause::Table), (3, Cause::Folder)] {
            let mut card = start.clone();
            let mut io = Medium::new(&mut card, Some((number, Fault::Neighbour)));
            assert_eq!(save(&mut io, layout, "DSCF0102.JPG", &[1; SECTOR], SECTOR), Err(SaveError::Write), "{kind:?} {number}");
            let mut stop = CardStop::new();
            stop.set(cause);
            assert_eq!(io.stop, stop);
        }
    }
}

#[test]
fn a_failed_fat_publication_stops_the_mount_without_freeing_the_picture() {
    let (start, layout) = card(CardKind::Fat32);
    let data = picture(3 * SECTOR);
    let name = "DSCF0102.JPG";
    let next = "DSCF0103.JPG";
    let publication = cluster_sector(&layout, Cluster(FOLDER_CLUSTER)).unwrap();
    let initial_free = free_clusters(&start, &layout).len();
    let allocated = data.len().div_ceil(usize::from(layout.cluster_sectors) * SECTOR);

    for (fault, published) in [(Fault::Refused, false), (Fault::Misreported, true)] {
        let mut card = start.clone();
        let mut io = Medium::with_sector_fault(&mut card, publication, fault);
        assert_eq!(save(&mut io, layout, name, &data, SECTOR), Err(SaveError::Write));
        let free = free_clusters(io.bytes, &layout).len();
        assert_eq!(initial_free - free, allocated);
        let writes = io.writes;
        assert_eq!(PictureWriter::new().check(&mut io, CARD, &layout, FOLDER, next), Err(SaveError::Stopped));
        assert_eq!(io.writes, writes);
        assert_eq!(save(&mut io, layout, next, &data, SECTOR), Err(SaveError::Stopped));
        assert_eq!(io.writes, writes);
        assert_eq!(free_clusters(io.bytes, &layout).len(), free);
        assert!(found(&card, layout, next).is_none());
        assert_eq!(
            found(&card, layout, name).map(|entry| content(&card, layout, &entry)),
            published.then(|| data.clone()),
        );
        let old = "DSCF0001.RAF";
        assert_eq!(
            content(&card, layout, &found(&card, layout, old).unwrap()),
            content(&start, layout, &found(&start, layout, old).unwrap()),
        );
    }
}

#[test]
fn a_picture_with_a_failed_write_gets_no_name() {
    for kind in KINDS {
        for fault in [Fault::Refused, Fault::Misreported] {
            let (start, layout) = card(kind);
            let mut card = start.clone();
            let mut writer = PictureWriter::new();
            let mut io = Medium::new(&mut card, Some((0, fault)));
            writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0102.JPG", None).unwrap();
            assert_eq!(writer.write(&mut io, &[1; SECTOR]), Err(SaveError::Write));
            assert_eq!(writer.write(&mut io, &[1; SECTOR]), Err(SaveError::Write));
            assert_eq!(writer.close(&mut io, WRITTEN), Err(SaveError::Write));
            assert_eq!(io.writes, 1);
            assert!(found(&card, layout, "DSCF0102.JPG").is_none());
            assert_eq!(free_clusters(&card, &layout), free_clusters(&start, &layout));
        }
    }
}

#[test]
fn a_card_that_stops_answering_ends_the_picture_at_the_first_read() {
    for kind in KINDS {
        let (mut card, layout) = card(kind);
        let mut writer = PictureWriter::new();
        let mut io = Medium::new(&mut card, None);
        writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0102.JPG", None).unwrap();
        (io.dead, io.reads) = (true, 0);
        assert_eq!(writer.write(&mut io, &[1; 3000]), Err(SaveError::Read), "{kind:?}");
        assert_eq!(io.reads, 1);
    }
}

#[test]
fn nothing_is_written_to_a_card_put_in_during_a_save() {
    for kind in KINDS {
        for swapped_before_close in [false, true] {
            let (mut card, layout) = card(kind);
            let mut writer = PictureWriter::new();
            let mut io = Medium::new(&mut card, None);
            writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0102.JPG", None).unwrap();
            if swapped_before_close { writer.write(&mut io, &[1; 3000]).unwrap(); }
            let (writes, other) = (io.writes, io.bytes.to_vec());
            io.insertions = 2;
            if !swapped_before_close { assert_eq!(writer.write(&mut io, &[1; 3000]), Err(SaveError::CardChanged)); }
            assert_eq!(writer.close(&mut io, WRITTEN), Err(SaveError::CardChanged), "{kind:?}");
            assert_eq!(io.writes, writes);
            assert!(io.bytes[..] == other[..] && !io.stop.stopped());
        }
    }
}

#[test]
fn a_cluster_that_stock_took_during_a_save_stays_stocks() {
    for kind in KINDS {
        let (mut card, layout) = card(kind);
        let cluster = free_clusters(&card, &layout)[1];
        let mut writer = PictureWriter::new();
        let mut io = Medium::new(&mut card, None);
        writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0102.JPG", None).unwrap();
        writer.write(&mut io, &[1; 3000]).unwrap();
        for copy in [TableCopy::First, TableCopy::Second] { set_entry(io.bytes, &layout, copy, cluster, end_of_chain(&layout)); }
        assert_eq!(writer.close(&mut io, WRITTEN), Err(SaveError::Write), "{kind:?}");
        assert!(found(&card, layout, "DSCF0102.JPG").is_none());
        assert_eq!([TableCopy::First, TableCopy::Second].map(|copy| entry(&card, &layout, copy, cluster)), [end_of_chain(&layout); 2]);
    }
}

#[test]
fn a_card_that_fills_up_during_a_save_gets_no_name_and_loses_nothing() {
    for kind in KINDS {
        let (mut start, layout) = card(kind);
        for cluster in free_clusters(&start, &layout).split_off(3) {
            for copy in [TableCopy::First, TableCopy::Second] { set_entry(&mut start, &layout, copy, cluster, end_of_chain(&layout)); }
        }
        let mut card = start.clone();
        let mut io = Medium::new(&mut card, None);
        let room = 3 * usize::from(layout.cluster_sectors) * SECTOR;
        assert_eq!(save(&mut io, layout, "DSCF0102.JPG", &picture(room + 1), 512), Err(SaveError::Full), "{kind:?}");
        assert_eq!(free_clusters(io.bytes, &layout).len(), 3);
        save(&mut io, layout, "DSCF0103.JPG", &picture(room), 512).unwrap();
        assert!(found(&card, layout, "DSCF0102.JPG").is_none());
        assert_eq!(content(&card, layout, &found(&card, layout, "DSCF0103.JPG").unwrap()), picture(room));
    }
}

/// A card whose picture folder has no free place, and its pictures.
fn full_folder(kind: CardKind) -> (Vec<u8>, Layout, Vec<String>) {
    let (mut card, layout) = card(kind);
    let mut names = Vec::new();
    loop {
        let name = format!("DSCF{:04}.JPG", 200 + names.len());
        let mut next = card.clone();
        save(&mut Medium::new(&mut next, None), layout, &name, name.as_bytes(), 512).unwrap();
        if folder_clusters(&next, &layout).len() > 1 { return (card, layout, names); }
        card = next;
        names.push(name);
    }
}

#[test]
fn a_folder_that_grows_keeps_every_picture_through_every_fault() {
    for kind in KINDS {
        let (start, layout, names) = full_folder(kind);
        let kept = kept(&start, &layout);
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        save(&mut io, layout, "DSCF0102.JPG", b"new", 512).unwrap();
        let writes = io.writes;
        // The empty cluster, two edits in two tables, the data, the chain in two tables and the name.
        assert_eq!(writes, usize::from(layout.cluster_sectors) + 4 + 1 + 2 + 1);
        for fault in Fault::all() {
            for number in 0..writes {
                let mut card = start.clone();
                let first = save(&mut Medium::new(&mut card, Some((number, fault))), layout, "DSCF0102.JPG", b"new", 512);
                assert!(first == Err(SaveError::Write) || matches!(fault, Fault::Lost) && number < usize::from(layout.cluster_sectors) + 5, "{first:?}");
                for next in ["DSCF0103.JPG", "DSCF0104.JPG"] { let _ = save(&mut Medium::new(&mut card, None), layout, next, b"next", 512); }
                assert_eq!(lost(&card, &layout, &kept.without(FOLDER_CLUSTER)), None, "{kind:?} {fault:?} {number}");
                let mut repaired = card.clone();
                let at = |copy: u32| (layout.fat_start.0 + copy * layout.fat_sectors.0) as usize * SECTOR;
                repaired.copy_within(at(1)..at(2), at(0));
                for name in [&names[0], &names[names.len() - 1]] {
                    let read = [&card, &repaired].map(|card| found(card, layout, name).map(|entry| content(card, layout, &entry)));
                    assert!(read.contains(&Some(name.as_bytes().to_vec())), "{kind:?} {fault:?} {number} {name}");
                }
            }
        }
    }
}

/// The only free cluster of the first table sector is followed by used ones, and the folder's last cluster lies in the second,
/// which has gaps.
#[test]
fn a_folder_that_grows_leads_the_picture_into_no_used_cluster() {
    for kind in KINDS {
        let (mut card, layout, _) = full_folder(kind);
        let entries = match kind { CardKind::Fat12 => 342, CardKind::Fat16 => 256, _ => 128 };
        let end = end_of_chain(&layout);
        let filled: Vec<u32> = free_clusters(&card, &layout).into_iter().filter(|cluster| *cluster < entries).collect();
        let mut edit = |card: &mut Vec<u8>, cluster: u32, from: u32, value: u32| {
            edit_tables(&mut Medium::new(card, None), &layout, &[TableEdit { cluster: Cluster(cluster), from, value }], &mut TablePages::new()).unwrap();
        };
        for &cluster in &filled { edit(&mut card, cluster, 0, end); }
        for number in 0.. {
            let mut next = card.clone();
            save(&mut Medium::new(&mut next, None), layout, &format!("DSCF{:04}.JPG", 600 + number), b"x", 512).unwrap();
            if folder_clusters(&next, &layout).len() > 2 { break; }
            card = next;
        }
        assert!(folder_clusters(&card, &layout)[1] >= entries && filled.len() > 8);
        edit(&mut card, filled[0], end, 0);
        let free = free_clusters(&card, &layout);
        let before = card.clone();
        let cluster = usize::from(layout.cluster_sectors) * SECTOR;
        let data = picture(6 * cluster);
        save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &data, data.len()).unwrap();
        assert_eq!(content(&card, layout, &found(&card, layout, "DSCF0102.JPG").unwrap()), data, "{kind:?}");
        for used in filled[1..].iter().filter(|cluster| !free.contains(cluster)) {
            let at = cluster_sector(&layout, Cluster(*used)).unwrap().0 as usize * SECTOR;
            assert!(before[at..at + cluster] == card[at..at + cluster], "{kind:?} cluster {used}");
        }
    }
}

#[test]
fn a_folder_whose_last_entry_lies_in_a_closed_sector_is_full_and_stays_as_it_is() {
    for kind in KINDS {
        let (mut card, layout, _) = full_folder(kind);
        let other = free_clusters(&card, &layout)[0];
        set_entry(&mut card, &layout, TableCopy::Second, other, end_of_chain(&layout));
        let before = card.clone();
        assert_eq!(save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", b"new", 512), Err(SaveError::FolderFull), "{kind:?}");
        assert!(card == before);
    }
}

#[test]
fn a_folder_chain_that_differs_between_the_tables_gets_no_name() {
    for kind in KINDS {
        let (start, layout, _) = full_folder(kind);
        let mut start = start;
        // The other picture's data looks like a free place.
        let at = cluster_sector(&layout, Cluster(PICTURE)).unwrap().0 as usize * SECTOR;
        start[at..at + SECTOR].fill(0);
        for damaged in [DCIM, FOLDER_CLUSTER] {
            for copy in [TableCopy::First, TableCopy::Second] {
                let mut card = start.clone();
                set_entry(&mut card, &layout, copy, damaged, PICTURE);
                let before = card.clone();
                assert_eq!(save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", b"new", 512), Err(SaveError::NeedsCheck), "{kind:?} {damaged}");
                assert!(card == before);
            }
        }
    }
}

#[test]
fn a_save_makes_the_free_count_unknown_in_both_copies_and_changes_nothing_else_there() {
    let (mut card, layout) = card(CardKind::Fat32);
    let places = [1, 7].map(|sector| (layout.partition.0 as usize + sector) * SECTOR);
    for at in places { card[at + 488..at + 496].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]); }
    let before = card.clone();
    save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", b"new", 512).unwrap();
    for at in places {
        assert_eq!(card[at + 488..at + 496], [0xff; 8]);
        assert_eq!((&card[at..at + 488], &card[at + 496..at + SECTOR]), (&before[at..at + 488], &before[at + 496..at + SECTOR]));
    }
}

#[test]
fn a_volume_may_start_anywhere_and_nothing_before_it_is_written() {
    for kind in KINDS {
        for partition in [0, 63, 127, 128] {
            let (start, layout) = card_at(kind, partition);
            let mut card = start.clone();
            let data = picture(3000);
            save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", &data, 1000).unwrap();
            assert_eq!(content(&card, layout, &found(&card, layout, "DSCF0102.JPG").unwrap()), data, "{kind:?} {partition}");
            let before = partition as usize * SECTOR;
            assert!(card[..before] == start[..before]);
        }
    }
}

#[test]
fn a_dot_entrys_upper_half_counts_on_fat32_alone() {
    for kind in KINDS {
        let (mut card, layout) = card(kind);
        let at = cluster_sector(&layout, Cluster(FOLDER_CLUSTER)).unwrap().0 as usize * SECTOR;
        card[at + 20] = 1;
        let expected = if kind == CardKind::Fat32 { Err(SaveError::NeedsCheck) } else { Ok(()) };
        assert_eq!(save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", b"new", 512), expected, "{kind:?}");
    }
}

#[test]
fn a_new_folder_takes_pictures_and_costs_no_other_one_through_every_fault() {
    for kind in KINDS {
        let (start, layout) = card(kind);
        let kept = kept(&start, &layout).without_data(&layout, DCIM);
        let make = |io: &mut Medium<'_>, name: &str| PictureWriter::new().create_folder(io, CARD, &layout, name, WRITTEN);
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        make(&mut io, "101_FUJI").unwrap();
        let writes = io.writes;
        let mut writer = PictureWriter::new();
        writer.open(&mut io, CARD, &layout, "A:/DCIM/101_FUJI", "DSCF0001.RAF", None).unwrap();
        writer.write(&mut io, b"new").unwrap();
        writer.close(&mut io, WRITTEN).unwrap();
        assert_eq!(make(&mut io, "101_FUJI"), Err(SaveError::NameTaken));
        for fault in Fault::all() {
            for number in 0..writes {
                let mut card = start.clone();
                let _ = make(&mut Medium::new(&mut card, Some((number, fault))), "101_FUJI");
                let _ = save(&mut Medium::new(&mut card, None), layout, "DSCF0102.JPG", b"next", 512);
                assert_eq!(lost(&card, &layout, &kept), None, "{kind:?} {fault:?} {number}");
            }
        }
    }
}

#[test]
fn a_card_without_dcim_gets_one() {
    for kind in KINDS {
        let (mut card, layout) = card(kind);
        let root = if kind == CardKind::Fat32 { cluster_sector(&layout, layout.root).unwrap().0 } else { layout.root.0 } as usize * SECTOR;
        let at = root + card[root..root + 2 * SECTOR].windows(11).position(|name| name == b"DCIM       ").unwrap();
        card[at] = 0xe5;
        let mut io = Medium::new(&mut card, None);
        assert_eq!(save(&mut io, layout, "DSCF0102.JPG", b"new", 512), Err(SaveError::NoFolder));
        PictureWriter::new().create_folder(&mut io, CARD, &layout, "100_FUJI", WRITTEN).unwrap();
        save(&mut io, layout, "DSCF0102.JPG", b"new", 512).unwrap();
        assert_eq!(content(&card, layout, &found(&card, layout, "DSCF0102.JPG").unwrap()), b"new");
    }
}

#[test]
fn a_cut_picture_keeps_its_first_bytes_and_no_cluster_behind_them() {
    for kind in KINDS {
        let (start, layout) = card(kind);
        let cluster = usize::from(layout.cluster_sectors) * SECTOR;
        let data = picture(4 * cluster + 9);
        for limit in [0, 1, cluster - 1, cluster, cluster + 1, 4 * cluster + 9, 9 * cluster] {
            let mut card = start.clone();
            let mut io = Medium::new(&mut card, None);
            let mut writer = PictureWriter::new();
            writer.open(&mut io, CARD, &layout, FOLDER, "DSCF0102.JPG", None).unwrap();
            writer.write(&mut io, &data).unwrap();
            writer.cut(limit as u32).unwrap();
            writer.close(&mut io, WRITTEN).unwrap();
            let kept = limit.min(data.len());
            assert_eq!(content(&card, layout, &found(&card, layout, "DSCF0102.JPG").unwrap()), data[..kept], "{kind:?} {limit}");
            assert_eq!(free_clusters(&start, &layout).len() - free_clusters(&card, &layout).len(), kept.div_ceil(cluster));
        }
    }
}

#[test]
fn a_check_says_what_a_save_would_find_and_writes_nothing() {
    for kind in KINDS {
        let (full, layout, _) = full_folder(kind);
        let mut closed = full.clone();
        let other = free_clusters(&full, &layout)[0];
        set_entry(&mut closed, &layout, TableCopy::Second, other, end_of_chain(&layout));
        for (start, name, expected) in [
            (&full, "DSCF0102.JPG", Ok(())), (&full, "DSCF0200.RAF", Err(SaveError::NameTaken)), (&closed, "DSCF0102.JPG", Err(SaveError::FolderFull)),
        ] {
            let mut card = start.clone();
            assert_eq!(PictureWriter::new().check(&mut Medium::new(&mut card, None), CARD, &layout, FOLDER, name), expected, "{kind:?} {name}");
            assert!(card == *start);
        }
    }
}
