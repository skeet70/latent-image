//! Ordinary (noncompact) image scatter slot placement. Presence is independent
//! of byte extent: an intermediate slot advances only for present, nonzero
//! data, and the final slot is written unconditionally before the terminator.

#[derive(Clone, Copy)]
pub(crate) enum Part { Header, Scan, Secondary, Final }

pub(crate) struct Entry<T> {
    pub data: T,
    pub present: bool,
    pub bytes: u32,
}

/// Preserve each slot write, including intermediate entries overwritten by
/// the next entry. Return the final slot index (the caller terminates after it).
pub(crate) fn ordinary_scatter<T>(secondary: bool, mut read: impl FnMut(Part) -> Entry<T>,
    mut write: impl FnMut(u32, Entry<T>)) -> u32 {
    let mut slot = 1;
    for part in [Part::Header, Part::Scan, Part::Secondary] {
        if !secondary && matches!(part, Part::Secondary) { continue; }
        let entry = read(part);
        let advances = entry.present && entry.bytes != 0;
        write(slot, entry);
        if advances { slot += 1; }
    }
    write(slot, read(Part::Final));
    slot
}
