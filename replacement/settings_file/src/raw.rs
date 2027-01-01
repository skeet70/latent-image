//! Raw transfers of the two slots in our area, each path ended with the volume attached or an attach asked for.

use crate::area::{decode, encode_marker, is_erased, leaves_the_area_free, read_marker, read_unfinished, Place, Sector, SectorPage, SlotPage, Unit};
use crate::area::{AREA, SECTOR_BYTES, SLOT_SECTORS};
use crate::record::{crc32, empty_record, journal_seed, may_follow, BodyIdentity, CardNumber, Record, RecordCrc, Side};
use crate::store::{Held, Layout, MediumError, Reading, Replace};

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

    fn slot_at(&mut self, first: Sector) -> Result<&mut SlotPage, MediumError> {
        self.read(first, SLOT_SECTORS)?;
        Ok(self.card.page())
    }

    fn slot(&mut self, unit: Unit) -> Result<&mut SlotPage, MediumError> {
        self.slot_at(unit.first())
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

/// The units a layout fills, before the marker says that it is done.
const FILLED: [Unit; 4] = [Unit::SettingsA, Unit::SettingsB, Unit::JournalA, Unit::JournalB];

impl<C: Card> Session<'_, C> {
    /// Which units are whole, on a card whose area is otherwise erased. `begun` is the card number of a layout that was
    /// cut off; without it the marker's sector has to be erased too.
    fn survey(&mut self, begun: Option<CardNumber>) -> Result<[bool; 4], MediumError> {
        let mut whole = [false; 4];
        for first in AREA.step_by(SLOT_SECTORS) {
            let page = self.slot_at(Sector(first))?;
            let known = match (FILLED.iter().position(|unit| unit.first().0 == first), begun) {
                (Some(at), Some(card)) => {
                    let place = Place { card, unit: FILLED[at] };
                    whole[at] = place.wrote(page);
                    place.began(page)
                }
                (None, Some(_)) if first == Unit::Marker.first().0 => page.as_chunks().0[1..].iter().all(is_erased),
                _ => page.as_chunks().0.iter().all(is_erased),
            };
            if !known {
                return Err(MediumError::NotOurs);
            }
        }
        Ok(whole)
    }

    /// Writes the page and compares what the card then holds.
    fn write_page(&mut self, first: Sector) -> Result<(), MediumError> {
        let sent = crc32(&[&self.card.page()[..]]);
        self.transfer(|card| card.write(first))?;
        if crc32(&[&self.slot_at(first)?[..]]) == sent {
            Ok(())
        } else {
            self.clean = false;
            Err(MediumError::Failed)
        }
    }

    fn mark(&mut self, card: CardNumber, unfinished_by: Option<&BodyIdentity>) -> Result<(), MediumError> {
        let page = self.card.page();
        page.fill(0);
        let Some(sector) = page.first_chunk_mut() else { unreachable!() };
        encode_marker(card, unfinished_by, sector);
        self.write_page(Unit::Marker.first())
    }

    /// Fills the units that are not `whole`, the settings' with `settings` or empty, then ends the marker's "unfinished".
    fn fill(&mut self, card: CardNumber, whole: [bool; 4], settings: Option<&Record>) -> Result<(), MediumError> {
        for (unit, _) in FILLED.into_iter().zip(whole).filter(|&(_, whole)| !whole) {
            let page = self.card.page();
            page.fill(0);
            let Some(record) = page.first_chunk_mut() else { unreachable!() };
            match unit {
                Unit::JournalA => journal_seed(Side::A, record),
                Unit::JournalB => journal_seed(Side::B, record),
                _ => match settings {
                    Some(settings) => record.copy_from_slice(settings),
                    None => empty_record(card, record),
                },
            }
            Place { card, unit }.encode_in_place(page);
            self.write_page(unit.first())?;
        }
        self.mark(card, None)
    }

    fn can_have_an_area(&mut self) -> Result<(), MediumError> {
        if leaves_the_area_free(self.sector(Sector(0))?) && !self.sector(Sector(1))?.starts_with(b"EFI PART") {
            Ok(())
        } else {
            Err(MediumError::NotOurs)
        }
    }

    /// What a card without a whole marker is: one whose layout this body began, which is then finished, or one that can get
    /// an area.
    fn without_area(&mut self, body: &BodyIdentity, free: impl Fn() -> bool) -> Result<CardNumber, MediumError> {
        self.can_have_an_area()?;
        let Some(card) = read_unfinished(self.sector(Unit::Marker.first())?, body) else {
            self.survey(None)?;
            return Err(MediumError::Unclaimed);
        };
        if self.card.locked() {
            return Err(MediumError::Locked);
        }
        let whole = self.survey(Some(card))?;
        if !free() {
            return Err(MediumError::Busy);
        }
        self.fill(card, whole, None)?;
        Ok(card)
    }
}

pub struct Raw<C>(C);

impl<C: Card> Raw<C> {
    pub const fn new(card: C) -> Self {
        Self(card)
    }

    /// Reads sector 0, the marker, slot A, then B, each once more if it fails. A layout by `body` that was cut off is finished
    /// first, if `free` says so.
    pub fn read_candidates(&mut self, body: &BodyIdentity, [a, b]: [&mut Record; 2], free: impl Fn() -> bool) -> Result<[Reading; 2], MediumError> {
        self.session(|session| {
            let card = match session.card_number() {
                Err(MediumError::Failed) => session.card_number(),
                answer => answer,
            };
            let card = match card {
                Err(MediumError::NotOurs) => session.without_area(body, &free)?,
                answer => answer?,
            };
            Ok([session.candidate(card, Side::A, a)?, session.candidate(card, Side::B, b)?])
        })
    }

    /// Lays out the area on a card that has none, where nothing else lies. `free` is asked before the first write.
    pub fn lay_out(&mut self, layout: &Layout, free: impl Fn() -> bool) -> Result<(), MediumError> {
        if self.0.locked() {
            return Err(MediumError::Locked);
        }
        self.session(|session| {
            session.can_have_an_area()?;
            session.survey(None)?;
            if !free() {
                return Err(MediumError::Busy);
            }
            session.mark(layout.card, Some(layout.body))?;
            session.fill(layout.card, [false; 4], layout.record)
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
