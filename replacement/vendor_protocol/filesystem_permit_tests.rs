use super::*;
use crate::filesystem_format::SectorCount;
use crate::filesystem_card_fixture::CardKind;
use crate::filesystem_tables::tests::{card, free_clusters, Medium, KINDS};

const CARD: Insertions = Insertions(1);

/// Whether the permit lets `change` of the sector through, and that a refused write leaves the card alone.
fn lets(card: &[u8], layout: &Layout, permit: Permit<'_>, sector: Sector, change: impl FnOnce(&mut [u8])) -> bool {
    let mut after = card.to_vec();
    let mut io = Medium::new(&mut after, None);
    let mut page = [0; SECTOR];
    io.read(sector, &mut page).unwrap();
    change(&mut page);
    let result = Permitted::new(&mut io, layout, permit, CARD, &mut Compared::new()).write(sector, &page);
    if result.is_err() { assert!(after == card); }
    result.is_ok()
}

#[test]
fn a_permit_lets_its_own_bytes_through_and_no_other() {
    for kind in KINDS {
        let (card, layout) = card(kind);
        let folder = cluster_sector(&layout, Cluster(7)).unwrap();
        let next = Sector(folder.0 + 1);
        let names = Permit::Names { sector: folder, entries: 1 << 2 };
        assert!(lets(&card, &layout, names, folder, |page| page[64] = ERASED));
        assert!(!lets(&card, &layout, names, folder, |page| page[64] = 0xe4));
        assert!(!lets(&card, &layout, names, folder, |page| { page[64] = ERASED; page[96] = ERASED }));
        assert!(!lets(&card, &layout, names, folder, |page| { page[64] = ERASED; page[75] ^= 1 }));
        assert!(!lets(&card, &layout, names, next, |page| page[64] = ERASED));

        let record = [0x41; ENTRY];
        let entry = Permit::Entry { at: EntryLocation { sector: next, offset: 64 }, record: &record };
        assert!(lets(&card, &layout, entry, next, |page| page[64..96].fill(0x41)));
        assert!(!lets(&card, &layout, entry, next, |page| page[96..128].fill(0x41)));
        let taken = Permit::Entry { at: EntryLocation { sector: folder, offset: 64 }, record: &record };
        assert!(!lets(&card, &layout, taken, folder, |page| page[64..96].fill(0x41)));

        let cluster = Cluster(free_clusters(&card, &layout)[0]);
        let data = cluster_sector(&layout, cluster).unwrap();
        assert!(lets(&card, &layout, Permit::Clusters { first: cluster, count: 1 }, data, |page| page.fill(1)));
        for sector in [Sector(data.0 - 1), Sector(data.0 + u32::from(layout.cluster_sectors))] {
            assert!(!lets(&card, &layout, Permit::Clusters { first: cluster, count: 1 }, sector, |page| page.fill(1)));
        }
        let edits = [TableEdit { cluster, from: 0, value: 1 }];
        assert!(!lets(&card, &layout, Permit::Table(&edits), layout.fat_start, |page| page[SECTOR - 1] ^= 1));
        assert!(!lets(&card, &layout, Permit::Table(&edits), data, |page| page[0] ^= 1));
    }
}

#[test]
fn nothing_is_written_after_a_stop_with_another_card_or_outside_the_volume() {
    let (mut card, layout) = card(CardKind::Fat32);
    let cluster = Cluster(free_clusters(&card, &layout)[0]);
    let data = cluster_sector(&layout, cluster).unwrap();
    let mut io = Medium::new(&mut card, None);
    let mut write = |io: &mut Medium<'_>, layout: &Layout, permit, sector| Permitted::new(io, layout, permit, CARD, &mut Compared::new()).write(sector, &[1; SECTOR]).is_ok();
    assert!(write(&mut io, &layout, Permit::Clusters { first: cluster, count: 1 }, data));
    let low = Layout { data_start: Sector(100), ..layout };
    assert!(!write(&mut io, &low, Permit::Clusters { first: Cluster(2), count: 1 }, Sector(100)));
    let short = Layout { volume_sectors: SectorCount(data.0 - layout.partition.0), ..layout };
    assert!(!write(&mut io, &short, Permit::Clusters { first: cluster, count: 1 }, data));
    io.insertions = 2;
    assert!(!write(&mut io, &layout, Permit::Clusters { first: cluster, count: 1 }, data));
    io.insertions = 1;
    io.stop.set(Cause::Folder);
    io.stop.set(Cause::Table);
    assert_eq!(io.stop, CardStop(Cause::Folder as u32));
    assert!(!write(&mut io, &layout, Permit::Clusters { first: cluster, count: 1 }, data));
}
