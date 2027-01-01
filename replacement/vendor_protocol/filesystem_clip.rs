//! A clip: a file that has its name and its present length on the card while it is still written. After a supply cut the
//! named file holds everything up to the last [`PictureWriter::commit`].

use super::*;

pub(super) struct Clip {
    first: Cluster,
    /// Clusters before those in the first run.
    before: u32,
    /// Clusters of the first run that are the file's on the card.
    joined: u32,
    last: Option<Cluster>,
    chained: bool,
    /// The folder entry as it stands on the card, on exFAT the whole set.
    name: Option<[u8; SET]>,
    /// Where the next write goes instead of the end.
    place: Option<u32>,
}
/// A clip before an append.
pub(super) struct Before { runs: usize, last_count: u32, room: u64, size: u64, joined: u32, free: Free }
impl Clip {
    fn joined(&self) -> u32 { self.before + self.joined }
}

fn cluster_bytes(layout: &Layout) -> u64 { u64::from(layout.cluster_sectors) * SECTOR as u64 }

impl PictureWriter {
    /// Makes a clip of the file that [`Self::open`] has opened. [`Self::write`] appends.
    #[inline(never)]
    pub fn begin_clip(&mut self, card: &mut impl Card) -> Result<(), SaveError> {
        let file = self.open.as_mut().ok_or(SaveError::NotOpen)?;
        if let Free::Bits(bits) = &mut file.free {
            match FreeBits::widest(card, &file.layout, bits.bitmap(), &mut self.work.pages) {
                Ok(widest) => *bits = widest,
                Err(error) => {
                    let error = catalog_error(card, file.insertions, error);
                    self.open = None;
                    return Err(error);
                }
            }
        }
        file.clip = Some(Clip { first: Cluster(0), before: 0, joined: 0, last: None, chained: false, name: None, place: None });
        Ok(())
    }

    pub fn is_clip(&self) -> bool { self.open.as_ref().is_some_and(|file| file.clip.is_some()) }

    /// Whether the clip has its name on the card.
    pub fn is_named(&self) -> bool { self.open.as_ref().and_then(|file| file.clip.as_ref()).is_some_and(|clip| clip.name.is_some()) }

    /// The place of the next [`Self::write_next`]: a sector's start inside the clip. A commit gives it up, and so does `None`.
    pub fn seek(&mut self, offset: Option<u32>) -> Result<(), SaveError> {
        let file = self.open.as_mut().ok_or(SaveError::NotOpen)?;
        let clip = file.clip.as_mut().ok_or(SaveError::NotOpen)?;
        clip.place = offset.filter(|offset| *offset as usize % SECTOR == 0 && u64::from(*offset) < file.size);
        clip.place.map(|_| ()).ok_or(SaveError::Unsupported)
    }

    /// Appends, or writes in place after a [`Self::seek`]: whole sectors, a single one with its read-back.
    pub fn write_next(&mut self, card: &mut impl Card, bytes: &[u8]) -> Result<(), SaveError> {
        let place = self.open.as_mut().and_then(|file| file.clip.as_mut()).and_then(|clip| clip.place.take());
        match (place, <&Page>::try_from(bytes)) {
            (None, _) => self.write(card, bytes),
            (Some(place), Ok(sector)) => self.overwrite_sector(card, place, sector),
            (Some(place), Err(_)) => self.overwrite(card, place, bytes),
        }
    }

    pub(super) fn before_append(&self) -> Option<Before> {
        let file = self.open.as_ref()?;
        let last_count = file.runs.checked_sub(1).map_or(0, |last| self.work.runs[last].count);
        Some(Before { runs: file.runs, last_count, room: file.room, size: file.size, joined: file.clip.as_ref()?.joined(), free: file.free })
    }

    /// After an append for which the card had no room: the clip goes on without it. An append that joined clusters in between
    /// cannot be taken back. The open sector's bytes from before are still in `tail`.
    pub(super) fn go_back(&mut self, before: Before) {
        let Some(file) = &mut self.open else { return };
        if file.clip.as_ref().is_none_or(|clip| clip.joined() != before.joined) { return; }
        (file.runs, file.room, file.size, file.free, file.failed) = (before.runs, before.room, before.size, before.free, None);
        if let Some(last) = before.runs.checked_sub(1) { self.work.runs[last].count = before.last_count; }
    }

    /// Everything appended so far belongs to the named file afterwards. The order: data, the new clusters' own chain, the link
    /// to them, name and length.
    pub fn commit(&mut self, card: &mut impl Card, stamp: impl Into<Stamp>) -> Result<(), SaveError> {
        if let Some(clip) = self.open.as_mut().and_then(|file| file.clip.as_mut()) { clip.place = None; }
        self.in_clip(card, |work, card, file| work.commit_open(card, file, stamp.into()))
    }

    /// Writes whole sectors in place, at a sector's start.
    pub fn overwrite(&mut self, card: &mut impl Card, offset: u32, bytes: &[u8]) -> Result<(), SaveError> {
        self.in_clip(card, |work, card, file| work.place(card, file, offset, bytes))
    }

    /// Writes one sector in place and reads it back.
    pub fn overwrite_sector(&mut self, card: &mut impl Card, offset: u32, bytes: &Page) -> Result<(), SaveError> {
        self.in_clip(card, |work, card, file| {
            work.place(card, file, offset, bytes)?;
            let clip = file.clip.as_ref().ok_or(SaveError::NotOpen)?;
            let (sector, _) = work.sector_at(card, file, clip, offset)?;
            work.pages.load(card, sector).map_err(|_| read_error(card, file.insertions))?;
            if work.pages.first() == bytes { Ok(()) } else { Err(write_error(card, file.insertions)) }
        })
    }

    /// Ends the clip as the last [`Self::commit`] left it.
    pub fn close_clip(&mut self) -> Result<(), SaveError> {
        let named = self.is_named();
        let file = self.open.take().ok_or(SaveError::NotOpen)?;
        match file.failed {
            Some(error) => Err(error),
            None if !named => Err(SaveError::NotOpen),
            None => Ok(()),
        }
    }

    fn in_clip<C: Card>(&mut self, card: &mut C, step: impl FnOnce(&mut Work, &mut C, &mut Open) -> Result<(), SaveError>) -> Result<(), SaveError> {
        let Self { open: Some(file), work, .. } = self else { return Err(SaveError::NotOpen) };
        let result = match file.failed {
            Some(error) => Err(error),
            None if file.clip.is_none() => Err(SaveError::NotOpen),
            None if card.stop().stopped() => Err(SaveError::Stopped),
            None => step(work, card, file),
        };
        // A wrong argument wrote nothing.
        file.failed = file.failed.or(result.err().filter(|error| *error != SaveError::Unsupported));
        result
    }
}

impl Work {
    fn commit_open(&mut self, card: &mut impl Card, file: &mut Open, stamp: Stamp) -> Result<(), SaveError> {
        let held = (file.size % SECTOR as u64) as usize;
        if held != 0 {
            self.tail[held..].fill(0);
            put(file, &mut self.runs, card, &mut self.pages, &mut self.compared, file.size - held as u64, &self.tail)?;
        }
        self.join(card, file)?;
        self.name_clip(card, file, stamp)?;
        self.fetch_tail(card, file)
    }

    /// The bytes of the open sector go to the card and come back, because the tables need its memory.
    pub(super) fn join_keeping_tail(&mut self, card: &mut impl Card, file: &mut Open) -> Result<(), SaveError> {
        let held = (file.size % SECTOR as u64) as usize;
        let at = file.size - held as u64;
        if held != 0 { put(file, &mut self.runs, card, &mut self.pages, &mut self.compared, at, &self.tail)?; }
        self.join(card, file)?;
        self.fetch_tail(card, file)
    }

    fn fetch_tail(&mut self, card: &mut impl Card, file: &Open) -> Result<(), SaveError> {
        let held = file.size % SECTOR as u64;
        if held == 0 { return Ok(()); }
        let clip = file.clip.as_ref().ok_or(SaveError::NotOpen)?;
        let (sector, _) = self.sector_at(card, file, clip, (file.size - held) as u32)?;
        card.read(sector, &mut self.tail).map_err(|_| read_error(card, file.insertions))
    }

    /// Makes the new clusters the file's. The runs then hold the last one alone.
    fn join(&mut self, card: &mut impl Card, file: &mut Open) -> Result<(), SaveError> {
        let Some(mut clip) = file.clip.take() else { return Ok(()) };
        let result = if file.runs == 0 { Ok(()) } else { self.join_runs(card, file, &mut clip) };
        file.clip = Some(clip);
        result
    }

    fn join_runs(&mut self, card: &mut impl Card, file: &mut Open, clip: &mut Clip) -> Result<(), SaveError> {
        let first = self.runs[0];
        let fresh = Run { first: Cluster(first.first.0 + clip.joined), count: first.count - clip.joined };
        let from = usize::from(fresh.count == 0);
        if from == file.runs { return Ok(()); }
        self.runs[0] = fresh;
        let start = self.runs[from].first;
        let result = if EXFAT && file.layout.kind == FatKind::ExFat { self.join_exfat(card, file, clip, from, first) } else { self.link_from(card, file, from) };
        self.runs[0] = first;
        result?;
        let chained = clip.chained || !(EXFAT && file.layout.kind == FatKind::ExFat);
        if let Some(last) = clip.last.filter(|_| chained) { self.lead(card, file, last, start)?; }
        if clip.last.is_none() { clip.first = first.first; }
        let last = self.runs[file.runs - 1];
        clip.before += self.runs[..file.runs - 1].iter().map(|run| run.count).sum::<u32>();
        (clip.joined, clip.last) = (last.count, Some(Cluster(last.first.0 + last.count - 1)));
        self.runs[0] = last;
        file.runs = 1;
        Ok(())
    }

    /// The file's last cluster leads to `next`. Where it does already, nothing is written.
    fn lead(&mut self, card: &mut impl Card, file: &Open, last: Cluster, next: Cluster) -> Result<(), SaveError> {
        let from = entry_in_both(card, &file.layout, last, &mut self.pages).map_err(|error| table_error(card, file.insertions, error))?;
        if from == next.0 { return Ok(()); }
        self.edit(card, &file.layout, file.insertions, &[TableEdit { cluster: last, from, value: next.0 }])
    }

    /// `self.runs[from..]` are the new clusters, and `whole` is the first run with its old ones.
    fn join_exfat(&mut self, card: &mut impl Card, file: &Open, clip: &mut Clip, from: usize, whole: Run) -> Result<(), SaveError> {
        let Free::Bits(bits) = &file.free else { return Err(SaveError::Unsupported) };
        let bitmap = bits.bitmap();
        let goes_on = clip.last.is_none_or(|last| last.0 + 1 == self.runs[from].first.0) && file.runs - from == 1;
        let breaks = !clip.chained && !goes_on;
        clip.chained |= breaks;
        let fresh = &self.runs[from..file.runs];
        write_links(card, &file.layout, file.insertions, fresh, clip.chained, &mut self.tail, &mut self.compared)?;
        mark_clusters(card, &file.layout, file.insertions, &bitmap, fresh, Use::Taken, &mut self.tail, &mut self.compared)?;
        if breaks && clip.last.is_some() {
            // The piece that had no chain. It leads to the new clusters only now that they are taken: stock follows the table.
            let fresh = self.runs[0];
            self.runs[0] = Run { first: clip.first, count: clip.before + whole.count };
            let written = write_links(card, &file.layout, file.insertions, &self.runs[..file.runs], true, &mut self.tail, &mut self.compared);
            self.runs[0] = fresh;
            written?;
        }
        let fresh = &self.runs[from..file.runs];
        self.taken += fresh.iter().map(|run| run.count).sum::<u32>();
        Ok(())
    }

    fn name_clip(&mut self, card: &mut impl Card, file: &mut Open, stamp: Stamp) -> Result<(), SaveError> {
        let exfat = EXFAT && file.layout.kind == FatKind::ExFat;
        let clip = file.clip.as_mut().ok_or(SaveError::NotOpen)?;
        let bytes = if exfat { SET } else { ENTRY };
        let mut new = [0; SET];
        if exfat {
            file_set(&file.name, Extent { first: clip.first, bytes: file.size, chained: clip.chained }, stamp, &mut new);
        } else {
            new[..ENTRY].copy_from_slice(&record(&file.name, clip.first, file.size as u32, stamp));
        }
        match &clip.name {
            Some(old) if old[..bytes] == new[..bytes] => return Ok(()),
            Some(old) => {
                let permit = Permit::Replace { at: file.place, from: &old[..bytes], to: &new[..bytes] };
                self.change(card, &file.layout, file.insertions, file.place.sector, permit, Cause::Folder)?;
            }
            None if exfat => {
                self.set = new;
                self.put_new_set(card, &file.layout, file.insertions, file.place, file.pass)?;
            }
            None => {
                let mut entry = [0; ENTRY];
                entry.copy_from_slice(&new[..ENTRY]);
                self.publish(card, &file.layout, file.insertions, file.place, &entry)?;
                let _ = forget_free_count(card, &file.layout, file.insertions, &mut self.compared, &mut self.tail);
            }
        }
        clip.name = Some(new);
        Ok(())
    }

    fn place(&mut self, card: &mut impl Card, file: &Open, offset: u32, bytes: &[u8]) -> Result<(), SaveError> {
        // The open sector is written again with the next bytes.
        let whole = file.size - file.size % SECTOR as u64;
        let clip = file.clip.as_ref().ok_or(SaveError::NotOpen)?;
        if offset as usize % SECTOR != 0 || bytes.len() % SECTOR != 0 || u64::from(offset) + bytes.len() as u64 > whole { return Err(SaveError::Unsupported); }
        let mut done = 0;
        while done < bytes.len() {
            let (sector, left) = self.sector_at(card, file, clip, offset + done as u32)?;
            let count = (left as usize * SECTOR).min(bytes.len() - done).min(MAX_SECTORS * SECTOR);
            let cluster = Cluster((sector.0 - file.layout.data_start.0) / u32::from(file.layout.cluster_sectors) + 2);
            let clusters = (sector.0 + left - cluster_sector(&file.layout, cluster).map_err(|error| catalog_error(card, file.insertions, error))?.0).div_ceil(u32::from(file.layout.cluster_sectors));
            let written = Permitted::new(card, &file.layout, Permit::Clusters { first: cluster, count: clusters }, file.insertions, &mut self.compared).write(sector, &bytes[done..done + count]);
            written.map_err(|_| write_error(card, file.insertions))?;
            done += count;
        }
        Ok(())
    }

    /// Where a byte of the file lies, and how many sectors follow from there in one piece.
    fn sector_at(&self, card: &mut impl Card, file: &Open, clip: &Clip, offset: u32) -> Result<(Sector, u32), SaveError> {
        let (cluster, within) = ((u64::from(offset) / cluster_bytes(&file.layout)) as u32, (u64::from(offset) % cluster_bytes(&file.layout) / SECTOR as u64) as u32);
        let failed = |card: &mut _, error| catalog_error(card, file.insertions, error);
        let (at, count) = if cluster >= clip.before {
            let mut index = cluster - clip.before;
            let run = self.runs[..file.runs].iter().find(|run| { let here = index < run.count; if !here { index -= run.count; } here }).ok_or(SaveError::Unsupported)?;
            (Cluster(run.first.0 + index), run.count - index)
        } else if EXFAT && file.layout.kind == FatKind::ExFat && !clip.chained {
            (Cluster(clip.first.0 + cluster), clip.joined() - cluster)
        } else {
            let mut at = clip.first;
            for _ in 0..cluster { at = next_cluster(card, &file.layout, at).map_err(|error| failed(card, error))?.ok_or(SaveError::NeedsCheck)?; }
            (at, 1)
        };
        let first = cluster_sector(&file.layout, at).map_err(|error| failed(card, error))?;
        Ok((Sector(first.0 + within), count * u32::from(file.layout.cluster_sectors) - within))
    }
}

#[cfg(test)]
#[path = "filesystem_clip_tests.rs"]
mod tests;
