//! Raw transfers of the two slots in our area, each path ended with the volume attached or an attach asked for.

use crate::area::{decode, leaves_the_area_free, read_marker, Place, Sector, SectorPage, SlotPage, Unit, SECTOR_BYTES, SLOT_SECTORS};
use crate::record::{may_follow, CardNumber, Record, RecordCrc, Side};
use crate::store::{Held, MediumError, Reading, Replace};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transfer {
    Passed,
    Failed,
    /// Took far longer than a good one. The driver's answer does not count.
    TooSlow,
}

/// The card as the media task reaches it.
pub trait Card {
    /// The mounted volume's registration and capacity.
    type Volume: Copy + PartialEq;
    type AttachMark: Copy;

    fn volume(&self) -> Option<Self::Volume>;
    fn locked(&self) -> bool;
    /// The page every transfer goes through.
    fn page(&mut self) -> &mut SlotPage;
    /// Fills the front of `page`. A transfer in either direction marks the volume detached.
    fn read(&mut self, first: Sector, count: usize) -> Transfer;
    /// Writes all of `page`.
    fn write(&mut self, first: Sector) -> Transfer;
    fn attach_mark(&self) -> Self::AttachMark;
    fn restore(&mut self, mark: Self::AttachMark);
    fn request_attach(&mut self);
}

/// Ends a sector before it is read.
const UNREAD: [u8; 4] = *b"\xa5NR\x5a";

fn sectors_mut(page: &mut SlotPage) -> impl Iterator<Item = &mut SectorPage> {
    page.as_chunks_mut().0.iter_mut()
}

/// Transfers on one unchanged volume.
struct Session<'a, C: Card> {
    card: &'a mut C,
    volume: C::Volume,
    /// Every transfer passed.
    clean: bool,
}

impl<C: Card> Session<'_, C> {
    fn transfer(&mut self, transfer: impl FnOnce(&mut C) -> Transfer) -> Result<(), MediumError> {
        let result = match transfer(self.card) {
            Transfer::TooSlow => Err(MediumError::TooSlow),
            _ if self.card.volume() != Some(self.volume) => Err(MediumError::Absent),
            Transfer::Passed => Ok(()),
            Transfer::Failed => Err(MediumError::Failed),
        };
        self.clean &= result.is_ok();
        result
    }

    /// Stock's driver reports a read whose last try failed as good and leaves the page as it was.
    fn read(&mut self, first: Sector, count: usize) -> Result<(), MediumError> {
        self.transfer(|card| {
            for sector in sectors_mut(card.page()).take(count) {
                sector[SECTOR_BYTES - UNREAD.len()..].copy_from_slice(&UNREAD);
            }
            match card.read(first, count) {
                Transfer::Passed if sectors_mut(card.page()).take(count).any(|sector| sector.ends_with(&UNREAD)) => Transfer::Failed,
                answer => answer,
            }
        })
    }

    fn sector(&mut self, at: Sector) -> Result<&SectorPage, MediumError> {
        self.read(at, 1)?;
        self.card.page().first_chunk().ok_or(MediumError::Failed)
    }

    fn slot(&mut self, unit: Unit) -> Result<&mut SlotPage, MediumError> {
        self.read(unit.first(), SLOT_SECTORS)?;
        Ok(self.card.page())
    }

    /// The number of a card that still has our area.
    fn card_number(&mut self) -> Result<CardNumber, MediumError> {
        if !leaves_the_area_free(self.sector(Sector(0))?) {
            return Err(MediumError::NotOurs);
        }
        read_marker(self.sector(Unit::Marker.first())?).ok_or(MediumError::NotOurs)
    }

    /// Reads a slot, once more if the first try fails. Only one of ours is copied.
    fn candidate(&mut self, card: CardNumber, side: Side, into: &mut Record) -> Result<Reading, MediumError> {
        let unit = Unit::from(side);
        for _ in 0..2 {
            match self.slot(unit) {
                Ok(page) if (Place { card, unit }).wrote(page) => {
                    into.copy_from_slice(decode(page));
                    return Ok(Reading::Ours);
                }
                Ok(_) => return Ok(Reading::Foreign),
                Err(MediumError::Failed) => {}
                Err(error) => return Err(error),
            }
        }
        Ok(Reading::Unreadable)
    }

    fn confirm(&mut self, held: &Held) -> Result<CardNumber, MediumError> {
        let card = self.card_number()?;
        let unit = Unit::from(held.side);
        if (Place { card, unit }).holds(self.slot(unit)?, held.record) { Ok(card) } else { Err(MediumError::NotOurs) }
    }

    /// Reads the slot about to be replaced: every sector ours, and no record that `held` may not follow.
    fn admit(&mut self, place: &Place, held: &Record, tried: Option<RecordCrc>) -> Result<(), MediumError> {
        let page = self.slot(place.unit)?;
        if !place.wrote(page) {
            Err(MediumError::Damaged)
        } else if !may_follow(held, decode(page), tried) {
            Err(MediumError::NotOurs)
        } else {
            Ok(())
        }
    }
}

pub struct Raw<C>(C);

impl<C: Card> Raw<C> {
    pub const fn new(card: C) -> Self {
        Self(card)
    }

    /// Reads sector 0, the marker, slot A, then B, each once more if it fails.
    pub fn read_candidates(&mut self, [a, b]: [&mut Record; 2]) -> Result<[Reading; 2], MediumError> {
        self.session(|session| {
            let card = match session.card_number() {
                Err(MediumError::Failed) => session.card_number()?,
                answer => answer?,
            };
            Ok([session.candidate(card, Side::A, a)?, session.candidate(card, Side::B, b)?])
        })
    }

    /// Whether the card is the one `held` came from.
    pub fn confirm(&mut self, held: &Held) -> Result<(), MediumError> {
        self.session(|session| session.confirm(held).map(|_| ()))
    }

    /// Asks `free` before the first transfer and once more before the write.
    pub fn replace(&mut self, replace: &Replace, free: impl Fn() -> bool) -> Result<(), MediumError> {
        if !free() {
            return Err(MediumError::Busy);
        }
        if self.0.locked() {
            return Err(MediumError::Locked);
        }
        self.session(|session| {
            let place = Place { card: session.confirm(&replace.over)?, unit: replace.side.into() };
            session.admit(&place, replace.over.record, replace.tried)?;
            place.encode(replace.record, session.card.page());
            if !free() {
                return Err(MediumError::Busy);
            }
            session.transfer(|card| card.write(place.unit.first()))?;
            if place.holds(session.slot(place.unit)?, replace.record) {
                Ok(())
            } else {
                session.clean = false;
                Err(MediumError::Failed)
            }
        })
    }

    fn session<T>(&mut self, run: impl FnOnce(&mut Session<C>) -> Result<T, MediumError>) -> Result<T, MediumError> {
        let volume = self.0.volume().ok_or(MediumError::Absent)?;
        let mark = self.0.attach_mark();
        let mut session = Session { card: &mut self.0, volume, clean: true };
        let result = run(&mut session);
        if session.clean {
            self.0.restore(mark);
        } else {
            self.0.request_attach();
        }
        result
    }
}
