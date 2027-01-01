use super::super::exfat_tests;
use super::super::tests::{content, found, picture};
use super::*;
use crate::filesystem_card_fixture::CardKind;
use crate::filesystem_tables::tests::{card as fixture, free_clusters, kept, lost, set_entry, Fault, Medium};
use crate::filesystem_tables::TableCopy;

const CARD: Insertions = Insertions(1);
const FOLDER: &str = "A:/DCIM/100_FUJI";
const NAME: &str = "DSCF0102.MOV";
const WRITTEN: FatTimestamp = FatTimestamp(0x5d9f_5a21);

fn card(kind: CardKind) -> (Vec<u8>, Layout) { if kind == CardKind::ExFat { exfat_tests::card() } else { fixture(kind) } }

#[derive(Clone, Debug)]
enum Step { Append(Vec<u8>), Commit, Overwrite(usize, Vec<u8>), OverwriteSector(usize, Vec<u8>) }
impl Step {
    fn on_card(&self, writer: &mut PictureWriter, io: &mut Medium<'_>) -> Result<(), SaveError> {
        match self {
            Self::Append(bytes) => writer.write(io, bytes),
            Self::Commit => writer.commit(io, WRITTEN),
            Self::Overwrite(at, bytes) => writer.overwrite(io, *at as u32, bytes),
            Self::OverwriteSector(at, bytes) => writer.overwrite_sector(io, *at as u32, bytes[..].try_into().unwrap()),
        }
    }
    /// What the file holds afterwards, and how much of it has the name.
    fn on(&self, (data, named): &(Vec<u8>, usize)) -> (Vec<u8>, usize) {
        let (mut data, mut named) = (data.clone(), *named);
        match self {
            Self::Append(bytes) => data.extend(bytes),
            Self::Commit => named = data.len(),
            Self::Overwrite(at, bytes) | Self::OverwriteSector(at, bytes) => {
                let end = (at + bytes.len()).min(data.len());
                data[*at..end].copy_from_slice(&bytes[..end - at]);
            }
        }
        (data, named)
    }
}
fn filled(bytes: usize, seed: usize) -> Vec<u8> { picture(bytes + seed).split_off(seed) }

/// As a clip runs: header space, data, a sector in the header, commits, the header in place at the end.
fn course() -> Vec<Step> {
    vec![
        Step::Append(filled(4096, 1)), Step::Append(filled(3000, 2)), Step::OverwriteSector(2048, filled(SECTOR, 3)), Step::Commit,
        Step::Append(filled(5001, 4)), Step::Append(filled(64, 5)), Step::Commit, Step::OverwriteSector(2048, filled(SECTOR, 6)),
        Step::Append(filled(130, 7)), Step::Commit, Step::Overwrite(512, filled(3072, 8)), Step::OverwriteSector(0, filled(SECTOR, 9)),
    ]
}
fn run(io: &mut Medium<'_>, layout: Layout, steps: &[Step]) -> Result<(), (usize, SaveError)> {
    let mut writer = PictureWriter::new();
    writer.open(io, CARD, &layout, FOLDER, NAME, None).and_then(|()| writer.begin_clip(io)).map_err(|error| (0, error))?;
    for (number, step) in steps.iter().enumerate() { step.on_card(&mut writer, io).map_err(|error| (number, error))?; }
    writer.close_clip().map_err(|error| (steps.len(), error))
}
fn states(steps: &[Step]) -> Vec<(Vec<u8>, usize)> {
    let mut states = vec![(Vec::new(), 0)];
    for step in steps { states.push(step.on(states.last().unwrap())); }
    states
}
fn on_card(card: &[u8], layout: Layout) -> Option<Vec<u8>> { found(card, layout, NAME).map(|entry| content(card, layout, &entry)) }
/// Whether each sector of the file is as in one of the two states.
fn between(data: &[u8], old: &(Vec<u8>, usize), new: &(Vec<u8>, usize)) -> bool {
    [old.1, new.1].contains(&data.len()) && data.chunks(SECTOR).enumerate().all(|(number, sector)| {
        [old, new].iter().any(|state| state.0.get(number * SECTOR..).is_some_and(|rest| rest.starts_with(sector)))
    })
}

#[test]
fn a_clip_reads_back_as_it_was_put_together() {
    for kind in CardKind::ALL {
        for seed in 0..12usize {
            let (mut card, layout) = card(kind);
            let mut draw = seed * 7919 + 1;
            let mut next = |below: usize| { draw = draw * 1_103_515_245 + 12_345 & 0x7fff_ffff; (draw >> 8) % below };
            let mut steps = vec![Step::Append(filled(2048, 0))];
            for number in 0..25 {
                let size = states(&steps).last().unwrap().0.len();
                let at = next(size / SECTOR) * SECTOR;
                steps.push(match next(5) {
                    0 | 1 => Step::Append(filled(next(5000) + 1, number)),
                    2 => Step::Commit,
                    3 => Step::OverwriteSector(at, filled(SECTOR, number + 40)),
                    _ => Step::Overwrite(at, filled((next(size / SECTOR - at / SECTOR) + 1) * SECTOR, number + 80)),
                });
            }
            steps.push(Step::Commit);
            let free = free_clusters(&card, &layout).len();
            let before = card.clone();
            run(&mut Medium::new(&mut card, None), layout, &steps).unwrap();
            let expected = &states(&steps).pop().unwrap().0;
            assert!(on_card(&card, layout).as_ref() == Some(expected), "{kind:?} {seed}");
            if kind == CardKind::ExFat {
                let mut now = exfat_tests::items(&card, &layout).unwrap();
                assert!(now.remove(&format!("{FOLDER}/{NAME}")).unwrap().data == *expected);
                let old = exfat_tests::items(&before, &layout).unwrap();
                assert!(old.iter().filter(|(_, item)| !item.data.is_empty()).all(|(name, item)| now[name] == *item));
            } else {
                assert_eq!(free - free_clusters(&card, &layout).len(), expected.len().div_ceil(1024));
                assert_eq!(lost(&card, &layout, &kept(&before, &layout)), None);
            }
        }
    }
}

#[test]
fn after_every_cut_the_named_file_holds_the_last_commit() {
    let steps = course();
    let states = states(&steps);
    for (kind, broken) in CardKind::ALL.map(|kind| (kind, false)).into_iter().chain([(CardKind::ExFat, true)]) {
        let (mut start, layout) = card(kind);
        if broken {
            // Free are 40 to 46, 50 to 53 and 60 to 65: the clip breaks twice.
            let map = exfat_tests::at(&layout, 5);
            let old = start[map..map + 625].to_vec();
            for cluster in (2..5002usize).filter(|cluster| ![40..47, 50..54, 60..66].iter().any(|free| free.contains(cluster))) { start[map + (cluster - 2) / 8] |= 1 << ((cluster - 2) % 8); }
            assert!(start[map..map + 625] != old);
        }
        let mut whole = start.clone();
        let mut io = Medium::new(&mut whole, None);
        run(&mut io, layout, &steps).unwrap();
        let writes = io.writes;
        assert_eq!(on_card(&whole, layout).as_ref(), Some(&states.last().unwrap().0));
        assert!(!broken || !found(&whole, layout, NAME).unwrap().contiguous);
        for fault in [Fault::Cut, Fault::Misreported, Fault::Refused] {
            let mut unnamed = 0;
            for number in 0..writes {
                let mut card = start.clone();
                let mut io = Medium::new(&mut card, Some((number, fault)));
                let (step, _) = run(&mut io, layout, &steps).unwrap_err();
                match on_card(&card, layout) {
                    None => { unnamed += 1; assert_eq!(states[step].1, 0, "{kind:?} {fault:?} {number}"); }
                    Some(data) => assert!(between(&data, &states[step], &states[step + 1]), "{kind:?} {fault:?} {number}: step {step}, {} bytes", data.len()),
                }
                if kind == CardKind::ExFat {
                    let now = exfat_tests::items(&card, &layout).unwrap();
                    let old = exfat_tests::items(&start, &layout).unwrap();
                    assert!(old.iter().filter(|(_, item)| !item.data.is_empty()).all(|(name, item)| now[name] == *item), "{fault:?} {number}");
                    // Stock's erase frees whatever the table leads to.
                    let map = exfat_tests::at(&layout, 5);
                    for cluster in now.get(&format!("{FOLDER}/{NAME}")).into_iter().flat_map(|item| &item.clusters) {
                        let next = exfat_tests::link_of(&card, &layout, *cluster);
                        assert!(next == 0 || next == u32::MAX || card[map + (next as usize - 2) / 8] >> ((next - 2) % 8) & 1 != 0, "{fault:?} {number}: {cluster} leads to free {next}");
                    }
                } else {
                    assert_eq!(lost(&card, &layout, &kept(&start, &layout)), None, "{kind:?} {fault:?} {number}");
                }
            }
            assert!(unnamed != 0 && unnamed < writes);
        }
    }
}

/// Every second cluster is taken, so each new one starts a run, and there are more than a picture may have.
#[test]
fn a_clip_can_lie_in_more_pieces_than_the_writer_holds() {
    for kind in [CardKind::Fat16, CardKind::Fat32, CardKind::ExFat] {
        let (mut card, layout) = card(kind);
        for cluster in (40..layout.clusters.min(3000)).step_by(2) {
            if kind == CardKind::ExFat { card[exfat_tests::at(&layout, 5) + (cluster as usize - 2) / 8] |= 1 << ((cluster - 2) % 8); }
            else { for copy in [TableCopy::First, TableCopy::Second] { set_entry(&mut card, &layout, copy, cluster, end_of_chain(&layout)); } }
        }
        if kind == CardKind::ExFat {
            let map = exfat_tests::at(&layout, 5);
            card[map + 374..map + 625].fill(0xff);
        }
        let end = cluster_sector(&layout, Cluster(3000)).unwrap().0 as usize * SECTOR;
        card.resize(card.len().max(end), 0);
        let steps = [Step::Append(filled(700_001, 1)), Step::Commit, Step::Append(filled(600_000, 2)), Step::OverwriteSector(1024, filled(SECTOR, 3)), Step::Commit];
        run(&mut Medium::new(&mut card, None), layout, &steps).unwrap();
        assert!(on_card(&card, layout).as_ref() == Some(&states(&steps).pop().unwrap().0), "{kind:?}");
        if kind == CardKind::ExFat { exfat_tests::items(&card, &layout).unwrap(); }
    }
}

#[test]
fn a_clip_without_a_commit_leaves_no_name_and_no_taken_cluster() {
    for kind in CardKind::ALL {
        let (mut card, layout) = card(kind);
        let free = free_clusters(&card, &layout);
        let mut io = Medium::new(&mut card, None);
        let mut writer = PictureWriter::new();
        writer.open(&mut io, CARD, &layout, FOLDER, NAME, None).and_then(|()| writer.begin_clip(&mut io)).unwrap();
        writer.write(&mut io, &filled(9000, 1)).unwrap();
        assert!(!writer.is_named());
        writer.release();
        assert_eq!((on_card(&card, layout), free_clusters(&card, &layout)), (None, free), "{kind:?}");
    }
}

#[test]
fn the_open_sector_takes_no_overwrite_and_the_clip_goes_on() {
    let (mut card, layout) = card(CardKind::Fat16);
    let mut io = Medium::new(&mut card, None);
    let mut writer = PictureWriter::new();
    writer.open(&mut io, CARD, &layout, FOLDER, NAME, None).and_then(|()| writer.begin_clip(&mut io)).unwrap();
    writer.write(&mut io, &filled(700, 1)).unwrap();
    writer.commit(&mut io, WRITTEN).unwrap();
    let before = io.writes;
    for (at, bytes) in [(512, 512), (100, 512), (0, 1024), (0, 100)] { assert_eq!(writer.overwrite(&mut io, at, &filled(bytes, 2)), Err(SaveError::Unsupported)); }
    assert_eq!(io.writes, before);
    writer.write(&mut io, &filled(900, 3)).unwrap();
    writer.commit(&mut io, WRITTEN).unwrap();
    writer.close_clip().unwrap();
    assert!(on_card(&card, layout) == Some([filled(700, 1), filled(900, 3)].concat()));
}

#[test]
fn a_place_holds_for_one_write_and_not_across_a_commit() {
    for kind in CardKind::ALL {
        let (mut card, layout) = card(kind);
        let mut io = Medium::new(&mut card, None);
        let mut writer = PictureWriter::new();
        writer.open(&mut io, CARD, &layout, FOLDER, NAME, None).and_then(|()| writer.begin_clip(&mut io)).unwrap();
        let mut expected = filled(4000, 1);
        writer.write_next(&mut io, &expected).unwrap();
        for (at, bytes) in [(512, filled(SECTOR, 2)), (1024, filled(3 * SECTOR, 3))] {
            writer.seek(Some(at)).unwrap();
            writer.write_next(&mut io, &bytes).unwrap();
            expected[at as usize..][..bytes.len()].copy_from_slice(&bytes);
            let next = filled(700, 4);
            writer.write_next(&mut io, &next).unwrap();
            expected.extend(next);
        }
        writer.seek(Some(512)).unwrap();
        writer.commit(&mut io, WRITTEN).unwrap();
        for refused in [Some(513), Some(1 << 20), None] {
            writer.seek(Some(512)).unwrap();
            assert_eq!(writer.seek(refused), Err(SaveError::Unsupported));
        }
        writer.write_next(&mut io, &filled(2048, 5)).unwrap();
        expected.extend(filled(2048, 5));
        writer.commit(&mut io, WRITTEN).unwrap();
        writer.close_clip().unwrap();
        assert!(on_card(&card, layout) == Some(expected), "{kind:?}");
    }
}

#[test]
fn a_clip_goes_on_without_the_append_that_the_card_has_no_room_for() {
    for kind in CardKind::ALL {
        let (mut card, layout) = card(kind);
        card.resize((layout.data_start.0 + layout.clusters * u32::from(layout.cluster_sectors)) as usize * SECTOR, 0);
        let room = free_clusters(&card, &layout).len() * layout.cluster_sectors as usize * SECTOR;
        let mut io = Medium::new(&mut card, None);
        let mut writer = PictureWriter::new();
        writer.open(&mut io, CARD, &layout, FOLDER, NAME, None).and_then(|()| writer.begin_clip(&mut io)).unwrap();
        let mut expected = filled(4196, 1);
        writer.write(&mut io, &expected).unwrap();
        writer.commit(&mut io, WRITTEN).unwrap();
        let piece = filled(3001, 2);
        writer.write(&mut io, &piece).unwrap();
        expected.extend(&piece);
        assert_eq!(writer.write(&mut io, &filled(room, 3)), Err(SaveError::Full), "{kind:?}");
        let last = filled(2 * layout.cluster_sectors as usize * SECTOR + 5, 4);
        writer.write(&mut io, &last).unwrap();
        expected.extend(&last);
        writer.commit(&mut io, WRITTEN).unwrap();
        writer.seek(Some(0)).unwrap();
        writer.write_next(&mut io, &filled(2048, 6)).unwrap();
        expected[..2048].copy_from_slice(&filled(2048, 6));
        writer.close_clip().unwrap();
        assert!(on_card(&card, layout) == Some(expected), "{kind:?}");
    }
}
