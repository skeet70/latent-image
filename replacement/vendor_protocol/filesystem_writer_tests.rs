use super::*;
use crate::filesystem_card_fixture::CardKind;
use crate::filesystem_catalog::{next_cluster, Entry};
use crate::filesystem_file_cpu::{FileCancellation, FileReader};
use crate::filesystem_tables::tests::{card, free_clusters, kept, lost, with, Control, Fault, Medium, KINDS};

const FOLDER: &str = "A:/DCIM/100_FUJI";
const WRITTEN: FatTimestamp = FatTimestamp(0x5d9f_5a21);

fn picture(bytes: usize) -> Vec<u8> { (0..bytes).map(|at| (at / 7 + at % 251) as u8).collect() }

fn save(io: &mut Medium<'_>, stop: &mut CardStop, layout: Layout, name: &str, data: &[u8], piece: usize) -> Result<(), SaveError> {
    let mut writer = PictureWriter::new();
    writer.open(io, stop, layout, FOLDER, name, None)?;
    for piece in data.chunks(piece.max(1)) { writer.write(io, stop, piece)?; }
    writer.close(io, stop, WRITTEN)
}

fn found(card: &[u8], layout: Layout, name: &str) -> Option<Entry> {
    let mut copy = card.to_vec();
    Catalog::new(&mut Medium::new(&mut copy, None), layout, Drive::A).unwrap().resolve(&MediaPath::parse(&format!("{FOLDER}/{name}")).unwrap()).ok()
}
fn content(card: &[u8], layout: Layout, entry: &Entry) -> Vec<u8> {
    let mut copy = card.to_vec();
    let mut io = Medium::new(&mut copy, None);
    let (mut reader, mut data) = (FileReader::new(), vec![0; entry.size.0 as usize]);
    reader.open(&layout, entry).unwrap();
    if !data.is_empty() { assert_eq!(reader.read(&mut io, &mut data, &FileCancellation::new()), Ok(entry.size.0 as usize)); }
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
                save(&mut Medium::new(&mut card, None), &mut CardStop::new(), layout, "DSCF0102.JPG", &data, piece).unwrap();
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
fn a_chain_over_a_table_sectors_edge_costs_one_write_per_sector_and_table() {
    for (kind, entries) in KINDS.into_iter().zip([342, 256, 128]) {
        let (start, layout) = card(kind);
        let mut card = start.clone();
        let free = free_clusters(&start, &layout);
        let within = free.iter().filter(|cluster| **cluster < entries).count();
        let cluster = usize::from(layout.cluster_sectors) * SECTOR;
        let data = picture((within + 3) * cluster);
        let mut io = Medium::new(&mut card, None);
        save(&mut io, &mut CardStop::new(), layout, "DSCF0102.JPG", &data, data.len()).unwrap();
        // Entry 341 of FAT12 lies in both sectors.
        let table_sectors = within.div_ceil(BATCH) + 1 + usize::from(kind == CardKind::Fat12);
        assert_eq!(io.writes, within + 3 + 2 * table_sectors + 1, "{kind:?}");
        assert_eq!(content(&card, layout, &found(&card, layout, "DSCF0102.JPG").unwrap()), data, "{kind:?}");
    }
}

#[test]
fn a_released_picture_leaves_the_card_as_it_was_but_for_free_clusters() {
    for kind in KINDS {
        let (start, layout) = card(kind);
        let mut card = start.clone();
        let (mut writer, mut stop) = (PictureWriter::new(), CardStop::new());
        let mut io = Medium::new(&mut card, None);
        writer.open(&mut io, &mut stop, layout, FOLDER, "DSCF0102.JPG", None).unwrap();
        writer.write(&mut io, &mut stop, &picture(9000)).unwrap();
        writer.release();
        writer.open(&mut io, &mut stop, layout, FOLDER, "DSCF0103.JPG", None).unwrap();
        assert_eq!(free_clusters(&card, &layout), free_clusters(&start, &layout));
        assert!(found(&card, layout, "DSCF0102.JPG").is_none());
        assert_eq!(lost(&card, &layout, &kept(&start, &layout)), None);
    }
}

#[test]
fn a_taken_name_is_refused_in_every_spelling_and_the_partner_only_within_its_picture() {
    for kind in KINDS {
        let (mut card, layout) = card(kind);
        let mut stop = CardStop::new();
        let mut io = Medium::new(&mut card, None);
        save(&mut io, &mut stop, layout, "DSCF0102.RAF", &[1], 1).unwrap();
        for name in ["DSCF0001.RAF", "DSCF0001.JPG", "DSCF0102.RAF", "DSCF0102.JPG", "DSCF0002.JPG"] {
            assert_eq!(save(&mut io, &mut stop, layout, name, &[1], 1), Err(SaveError::NameTaken), "{kind:?} {name}");
        }
        let mut writer = PictureWriter::new();
        writer.open(&mut io, &mut stop, layout, FOLDER, "DSCF0102.JPG", Some("DSCF0102.RAF")).unwrap();
        assert_eq!(writer.open(&mut io, &mut stop, layout, FOLDER, "DSCF0103.JPG", None), Err(SaveError::Busy));
        assert_eq!(PictureWriter::new().open(&mut io, &mut stop, layout, "A:/DCIM/101_FUJI", "DSCF0103.JPG", None), Err(SaveError::NoFolder));
    }
}

/// What the faults of a save break: another picture, or a name that stands for wrong data.
fn losses() -> Vec<String> {
    let mut found_losses = Vec::new();
    for kind in KINDS {
        let (start, layout) = card(kind);
        let kept = kept(&start, &layout);
        let data = picture(6 * SECTOR + 7);
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        save(&mut io, &mut CardStop::new(), layout, "DSCF0102.JPG", &data, 1000).unwrap();
        let writes = io.writes;
        for fault in Fault::all() {
            for number in 0..writes {
                let mut card = start.clone();
                let mut stop = CardStop::new();
                let mut io = Medium::new(&mut card, Some((number, fault)));
                let first = save(&mut io, &mut stop, layout, "DSCF0102.JPG", &data, 1000);
                let after = io.writes;
                if stop.stopped() {
                    assert_eq!(save(&mut io, &mut stop, layout, "DSCF0103.JPG", &data, 1000), Err(SaveError::Stopped));
                    assert_eq!(io.writes, after);
                }
                for next in ["DSCF0103.JPG", "DSCF0104.JPG"] { let _ = save(&mut Medium::new(&mut card, None), &mut CardStop::new(), layout, next, &data, 1000); }
                let mut report = |what: String| found_losses.push(format!("{kind:?} {fault:?} at write {number}: {what}"));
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
fn no_fault_costs_another_picture_or_leaves_a_name_with_wrong_data() {
    assert_eq!(losses(), Vec::<String>::new());
}

#[test]
fn a_writer_that_never_compares_the_tables_loses_pictures() {
    let found = with(Control::TableOneOnly, losses);
    for kind in ["Fat12", "Fat16", "Fat32"] { assert!(found.iter().any(|loss| loss.starts_with(kind) && loss.contains("data at")), "{kind}: {found:?}"); }
}
