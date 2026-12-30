//! Card A's medium: raw transfers of the two slots, each path ended with the volume attached or an attach asked for.

use crate::card_a::{Ownership, Permit, PreparedFile, ReadSector, Sector, SectorPage, SECTOR_BYTES, SLOT_SECTORS};
use crate::record::{claims, Page, Side, SLOT_BYTES};
use crate::store::{Held, MediumError, Replace};

/// The card as the media task reaches it.
pub trait Card {
    /// The mounted volume's registration and capacity.
    type Volume: Copy + PartialEq;
    type AttachMark: Copy;

    fn volume(&self) -> Option<Self::Volume>;
    fn locked(&self) -> bool;
    /// The page every transfer goes through.
    fn page(&mut self) -> &mut Page;
    /// Fills the front of `page`. A transfer in either direction marks the volume detached.
    fn read(&mut self, first: Sector, count: u32) -> bool;
    /// Writes all of `page`.
    fn write(&mut self, first: Sector) -> bool;
    fn attach_mark(&self) -> Self::AttachMark;
    fn restore(&mut self, mark: Self::AttachMark);
    fn request_attach(&mut self);
}

/// Transfers on one unchanged volume. After the first that fails, none is made.
struct Session<'a, C: Card> {
    card: &'a mut C,
    volume: C::Volume,
    intact: bool,
}

impl<C: Card> Session<'_, C> {
    fn transfer(&mut self, transfer: impl FnOnce(&mut C) -> bool) -> Result<(), MediumError> {
        let same = |card: &C, volume| if card.volume() == Some(volume) { Ok(()) } else { Err(MediumError::Absent) };
        let result = if self.intact { same(self.card, self.volume) } else { Err(MediumError::Failed) }.and_then(|()| {
            let passed = transfer(self.card);
            same(self.card, self.volume)?;
            if passed { Ok(()) } else { Err(MediumError::Failed) }
        });
        self.intact = result.is_ok();
        result
    }

    fn slot(&mut self, at: Sector) -> Result<&Page, MediumError> {
        self.transfer(|card| card.read(at, SLOT_SECTORS))?;
        Ok(self.card.page())
    }

    fn replace(&mut self, permit: &Permit, side: Side, page: &Page) -> Result<(), MediumError> {
        let at = permit.sector(side);
        self.card.page().copy_from_slice(page);
        self.transfer(|card| card.write(at))?;
        if self.slot(at)? == page {
            Ok(())
        } else {
            self.intact = false;
            Err(MediumError::Failed)
        }
    }
}

impl<C: Card> ReadSector for Session<'_, C> {
    type Error = MediumError;

    fn sector(&mut self, at: Sector) -> Result<&SectorPage, MediumError> {
        self.transfer(|card| card.read(at, 1))?;
        self.card.page().first_chunk::<SECTOR_BYTES>().ok_or(MediumError::Failed)
    }
}

pub struct Raw<C> {
    card: C,
    ownership: Ownership,
}

impl<C: Card> Raw<C> {
    pub const fn new(card: C, file: PreparedFile) -> Self {
        Self { card, ownership: Ownership::new(file) }
    }

    /// After a mount, and after a USB session in which a computer could write the card.
    pub fn card_may_have_changed(&mut self) {
        self.ownership.card_may_have_changed();
    }

    pub fn format_requested(&mut self) {
        self.ownership.format_requested();
    }

    /// Reads slot A, then B. One that cannot be read comes back as a broken slot.
    pub fn read_candidates(&mut self, into: [&mut Page; 2]) -> Result<(), MediumError> {
        let slots = self.ownership.file().slots;
        let mut last = Ok(());
        let mut read = 0;
        for (at, page) in slots.into_iter().zip(into) {
            let result = self.session(|session, _| session.slot(at).map(|slot| page.copy_from_slice(slot)));
            match result {
                Ok(()) => read += 1,
                Err(_) => {
                    page.fill(0);
                    last = result;
                }
            }
        }
        if read > 0 { Ok(()) } else { last }
    }

    /// Whether the card is the one `held` came from and still keeps the file.
    pub fn confirm(&mut self, held: &Held) -> Result<(), MediumError> {
        self.session(|session, ownership| confirm(session, ownership, held))
    }

    pub fn replace(&mut self, replace: &Replace) -> Result<(), MediumError> {
        if self.card.locked() {
            return Err(MediumError::Locked);
        }
        self.session(|session, ownership| {
            confirm(session, ownership, &replace.over)?;
            let place = ownership.file().place();
            let permit = ownership.permit().ok_or(MediumError::NotOurs)?;
            if !claims(session.slot(permit.sector(replace.side))?, &place) {
                return Err(MediumError::NotOurs);
            }
            session.replace(&permit, replace.side, replace.page)
        })
    }

    fn session<T>(&mut self, run: impl FnOnce(&mut Session<C>, &mut Ownership) -> Result<T, MediumError>) -> Result<T, MediumError> {
        let volume = self.card.volume().ok_or(MediumError::Absent)?;
        let mark = self.card.attach_mark();
        let mut session = Session { card: &mut self.card, volume, intact: true };
        let result = run(&mut session, &mut self.ownership);
        if session.intact {
            self.card.restore(mark);
        } else {
            self.ownership.card_may_have_changed();
            self.card.request_attach();
        }
        result
    }
}

fn confirm<C: Card>(session: &mut Session<C>, ownership: &mut Ownership, held: &Held) -> Result<(), MediumError> {
    ownership.examine(session)?;
    let at = ownership.permit().ok_or(MediumError::NotOurs)?.sector(held.side);
    if session.slot(at)? == held.page {
        Ok(())
    } else {
        ownership.disown();
        Err(MediumError::NotOurs)
    }
}

const _: () = assert!(SLOT_SECTORS as usize * SECTOR_BYTES == SLOT_BYTES);
