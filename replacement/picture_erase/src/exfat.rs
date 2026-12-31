//! An erase's questions to an exFAT card. It has one table, and a file without a chain says so in its entry set.

use crate::chain::{valid, CardFault, Damage, Fault, Marks};
use crate::erase::{Found, Space, Workspace};
use crate::filesystem_catalog::{next_set, rest_of_set, CatalogError, Cursor, Damaged, Entry, EntryLocation};
use crate::filesystem_exfat_save::{bitmap_of, next_runs, owners, Extent, Owner, Run};
use crate::filesystem_file_cpu::ExfatAllocation;
use crate::filesystem_format::{Cluster, Layout};
use crate::filesystem_permit::{Card, Insertions};
use crate::filesystem_sector::SectorIo;
use crate::filesystem_tables::TablePages;
use crate::filesystem_writer::give_back;
use crate::identity::ShortName;

/// As `erase::find`. A damaged entry set is passed over: what it owns still counts in [`is_own`].
#[inline(never)]
pub(crate) fn find(io: &mut impl SectorIo, layout: &Layout, mut folder: Cursor, name: ShortName, found: &mut Found, entry: &mut Entry) -> Result<bool, Fault> {
    let (mut seen, mut damaged) = (false, 0);
    while next_set(io, layout, &mut folder, &mut Damaged::Count(&mut damaged), entry)? {
        if entry.name.padded() != Some(name.0) {
            continue;
        }
        if seen {
            return Err(Fault::Damaged(Damage::Folder));
        }
        seen = true;
        found.at = entry.location;
        found.extent = Extent { first: entry.first_cluster, bytes: entry.size.0, chained: !entry.contiguous };
        found.others_count = rest_of_set(io, layout, entry, &mut found.others)?;
        io.read_bytes(entry.location.sector, usize::from(entry.location.offset), &mut found.entry).map_err(|_| Fault::Read)?;
    }
    Ok(seen)
}

fn of_chain(error: CatalogError) -> Fault {
    match error {
        CatalogError::Io(_) => Fault::Read,
        _ => Fault::Damaged(Damage::Chain),
    }
}

/// Marks the clusters of the file in `found`. An error if one is free, or if anything else on the card uses one.
#[inline(never)]
pub(crate) fn is_own(io: &mut impl SectorIo, layout: &Layout, marks: &mut Marks<'_>, workspace: &mut Workspace) -> Result<(), Fault> {
    let bitmap = bitmap_of(io, layout)?;
    mark(io, layout, &bitmap, workspace.found.extent, marks, &mut workspace.runs)?;
    let alone = is_alone(io, layout, bitmap, workspace.found.at, marks, &mut workspace.tables)?;
    if alone || cfg!(picture_erase_control_shared_ignored) { Ok(()) } else { Err(Fault::Damaged(Damage::Shared)) }
}

#[inline(never)]
fn mark(io: &mut impl SectorIo, layout: &Layout, bitmap: &ExfatAllocation, mut rest: Extent, marks: &mut Marks<'_>, runs: &mut [Run]) -> Result<(), Fault> {
    if rest.bytes == 0 && rest.first.0 != 0 {
        return Err(Fault::Damaged(Damage::Chain));
    }
    while rest.bytes != 0 {
        let count = next_runs(io, layout, bitmap, &mut rest, runs).map_err(of_chain)?;
        if !runs[..count].iter().flat_map(|run| run.first.0..run.first.0 + run.count).all(|cluster| marks.set(Cluster(cluster))) {
            return Err(Fault::Damaged(Damage::Chain));
        }
    }
    Ok(())
}

/// Whether no marked cluster belongs to anything but the file at `own`.
#[inline(never)]
fn is_alone(io: &mut impl SectorIo, layout: &Layout, bitmap: ExfatAllocation, own: EntryLocation, marks: &Marks<'_>, tables: &mut TablePages) -> Result<bool, CatalogError> {
    let own = Owner::File(own);
    owners(io, layout, bitmap, tables, |card, owner, extent| match owner {
        owner if owner == own => Ok(true),
        // The way into the middle of a chain is `uncrossed`'s to find.
        Owner::File(_) if extent.chained => Ok(!marks.has(extent.first)),
        _ => card.all(extent, |_, cluster| Ok(!marks.has(cluster))),
    })
}

/// Whether no cluster belongs to two of the files, folders and the volume itself.
#[inline(never)]
pub(crate) fn uncrossed(io: &mut impl SectorIo, layout: &Layout, marks: &mut Marks<'_>, tables: &mut TablePages) -> Result<(), CardFault> {
    let bitmap = bitmap_of(io, layout)?;
    let single = owners(io, layout, bitmap, tables, |card, _, extent| card.all(extent, |_, cluster| Ok(valid(layout, cluster) && marks.set(cluster))))?;
    if single { Ok(()) } else { Err(CardFault::Damaged) }
}

/// Gives back the clusters of the file in `found`, whose name is gone, from its start.
#[inline(never)]
pub(crate) fn free(card: &mut impl Card, layout: &Layout, insertions: Insertions, workspace: &mut Workspace) -> Space {
    let Workspace { found, runs, page, compared, .. } = workspace;
    let Ok(bitmap) = bitmap_of(card, layout) else { return Space::Kept };
    let mut rest = found.extent;
    while rest.bytes != 0 {
        let Ok(count) = next_runs(card, layout, &bitmap, &mut rest, runs) else { return Space::Kept };
        let given = give_back(card, layout, insertions, &bitmap, &runs[..count], page, compared);
        if card.stop().stopped() {
            return Space::CardDamaged;
        }
        if given.is_err() || card.insertions() != insertions {
            return Space::Kept;
        }
    }
    Space::Returned
}
