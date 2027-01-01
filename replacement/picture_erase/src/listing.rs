//! The entries of `DCIM`, or of one folder in it, for a computer that copies from the card. Writes nothing to the card.

use crate::chain::Fault;
use crate::erase::{entries_of, folder, Refusal, Workspace, DCIM, HIDDEN};
use crate::filesystem_catalog::{next_entry, Cursor, Damaged, EntryName};
use crate::filesystem_format::Layout;
use crate::filesystem_sector::SectorIo;
use crate::identity::ShortName;
use crate::order::{Listed, Listing, LISTED_BYTES, LISTING_BYTES};

/// `DSCF0001.JPG`, zeros behind the end. `None` for a longer name.
fn text(name: &EntryName) -> Option<[u8; 12]> {
    let mut text = [0; 12];
    for (index, &unit) in name.units().iter().enumerate() {
        *text.get_mut(index)? = u8::try_from(unit).ok().filter(u8::is_ascii)?;
    }
    Some(text)
}

/// Writes a [`Listing`] and its [`Listed`] to the front of `memory`. Hidden entries, entries with a longer name and files of
/// 4 GiB or more are left out.
pub fn list(io: &mut impl SectorIo, layout: &Layout, within: Option<ShortName>, free_clusters: u32, memory: &mut [u8], workspace: &mut Workspace) -> Result<(), Refusal> {
    let Workspace { found, entry, .. } = workspace;
    let (head, rest) = memory.split_at_mut_checked(LISTING_BYTES).ok_or(Refusal::Memory)?;
    let mut places = rest.chunks_exact_mut(LISTED_BYTES);
    let mut count = 0;
    let dcim = folder(io, layout, Cursor::root(layout), DCIM, found, entry)?;
    let cursor = match (dcim, within) {
        (Some(dcim), None) => Some(entries_of(dcim)),
        (Some(dcim), Some(name)) => Some(entries_of(folder(io, layout, entries_of(dcim), name, found, entry)?.ok_or(Refusal::PictureChanged)?)),
        (None, None) => None,
        (None, Some(_)) => return Err(Refusal::PictureChanged),
    };
    if let Some(mut cursor) = cursor {
        let mut damaged = 0;
        while next_entry(io, layout, &mut cursor, &mut Damaged::Count(&mut damaged), entry).map_err(Fault::from)? {
            let (Some(name), Ok(bytes)) = (text(&entry.name), u32::try_from(entry.size.0)) else { continue };
            if entry.attributes.0 & u16::from(HIDDEN) != 0 {
                continue;
            }
            let listed = Listed { name, bytes, written: entry.modified.0, folder: entry.attributes.directory() };
            places.next().ok_or(Refusal::Memory)?.copy_from_slice(&listed.to_bytes());
            count += 1;
        }
    }
    let cluster_bytes = u32::from(layout.cluster_sectors) * u32::from(layout.sector_bytes);
    head.copy_from_slice(&Listing { cluster_bytes, clusters: layout.clusters, free: free_clusters, count }.to_bytes());
    Ok(())
}
