//! Measurements of the body's controls, read over USB after a session.
use crate::table::{Byte, Channel, Code, Half, Rows, Word};
use core::num::NonZeroI8;

/// "INP1".
const MAGIC: u32 = 0x3150_4e49;
const EDGES: usize = 32;
const FIRST_READINGS: usize = 32;
const LADDER_ROWS: core::ops::Range<usize> = Rows::UP..Rows::UP + 8;
const MODE_ROWS: core::ops::Range<usize> = 24..36;
/// Dial scans in 10 ms.
const REVERSAL_SCANS: u8 = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Contact { Half, Full }

/// The lowest and highest reading seen; lowest above highest for none.
#[repr(C)]
struct Range { lowest: Half, highest: Half }
impl Range {
    const ZERO: Self = Self { lowest: Half::new(0), highest: Half::new(0) };
    fn clear(&self) {
        self.lowest.set(u16::MAX);
        self.highest.set(0);
    }
    fn extend(&self, reading: u16) {
        if reading < self.lowest.get() { self.lowest.set(reading); }
        if reading > self.highest.get() { self.highest.set(reading); }
    }
}

#[repr(C)]
pub struct Telemetry {
    magic: Word,
    scans: Word,
    /// Scans in which the ladder's keys were all up, by arrows, keys and mode dial.
    unmatched: [Word; 3],
    idle: [Range; 3],
    keys: [Range; 8],
    modes: [Range; 12],
    /// `Board::clock`, with bit 0 for a closed contact and bit 1 for the full one.
    edges: [Word; EDGES],
    edges_seen: Word,
    /// Shutter interrupts that posted a release.
    interrupts_while_down: Word,
    sub_dial_steps: Word,
    sub_dial_reversals: Word,
    main_dial_turns: Word,
    main_dial_long_turns: Word,
    power_line_high: Word,
    /// Scans that found the power countdown full with the line low in the scan before.
    power_countdown_full: Word,
    unknown_flags: Word,
    /// The first readings of the mode dial and of ADC 2 after the start.
    first: [[Half; FIRST_READINGS]; 2],
    contacts: [Byte; 2],
    last_sub_dial_step: Byte,
    scans_since_step: Byte,
    power_line_was_high: Byte,
}
const _: () = assert!(core::mem::size_of::<Telemetry>() == 412);

fn count(word: &Word) { word.set(word.get().wrapping_add(1)); }

impl Telemetry {
    /// `begin` gives the ranges their start values.
    pub const ZERO: Self = Self {
        magic: Word::new(0),
        scans: Word::new(0),
        unmatched: [const { Word::new(0) }; 3],
        idle: [const { Range::ZERO }; 3],
        keys: [const { Range::ZERO }; 8],
        modes: [const { Range::ZERO }; 12],
        edges: [const { Word::new(0) }; EDGES],
        edges_seen: Word::new(0),
        interrupts_while_down: Word::new(0),
        sub_dial_steps: Word::new(0),
        sub_dial_reversals: Word::new(0),
        main_dial_turns: Word::new(0),
        main_dial_long_turns: Word::new(0),
        power_line_high: Word::new(0),
        power_countdown_full: Word::new(0),
        unknown_flags: Word::new(0),
        first: [const { [const { Half::new(0) }; FIRST_READINGS] }; 2],
        contacts: [const { Byte::new(0) }; 2],
        last_sub_dial_step: Byte::new(0),
        scans_since_step: Byte::new(0),
        power_line_was_high: Byte::new(0),
    };

    /// Clears what the start's copy of the early codes left here.
    pub(crate) fn begin(&self) {
        let counts = [&self.scans, &self.edges_seen, &self.interrupts_while_down, &self.sub_dial_steps, &self.sub_dial_reversals, &self.main_dial_turns,
            &self.main_dial_long_turns, &self.power_line_high, &self.power_countdown_full, &self.unknown_flags];
        for word in counts.into_iter().chain(&self.unmatched).chain(&self.edges) { word.set(0); }
        for range in self.idle.iter().chain(&self.keys).chain(&self.modes) { range.clear(); }
        for reading in self.first.iter().flatten() { reading.set(0); }
        for byte in self.contacts.iter().chain([&self.last_sub_dial_step, &self.power_line_was_high]) { byte.set(0); }
        self.scans_since_step.set(u8::MAX);
        self.magic.set(MAGIC);
    }

    pub(crate) fn unknown_flag(&self) { count(&self.unknown_flags); }
    pub(crate) fn power_scanned(&self, high: bool, countdown_full: bool) {
        let was_high = self.power_line_was_high.get() != 0;
        self.power_line_was_high.set(high.into());
        if high { count(&self.power_line_high); } else if countdown_full && !was_high { count(&self.power_countdown_full); }
    }

    #[inline(never)]
    pub(crate) fn scanned(&self, rows: &Rows, voltages: &[Half; 12], closed: [bool; 2], now: impl Fn() -> u32) {
        let reading = |channel: Channel| voltages[channel as usize].get();
        let scan = self.scans.get() as usize;
        for (first, channel) in self.first.iter().zip([Channel::Mode, Channel::Remote]) {
            if let Some(place) = first.get(scan) { place.set(reading(channel)); }
        }
        count(&self.scans);
        let mut matched = [false; 3];
        for (row, range) in rows.0[LADDER_ROWS].iter().zip(&self.keys).chain(rows.0[MODE_ROWS].iter().zip(&self.modes)) {
            if !row.reads_down() { continue; }
            let (group, channel) = match row.operand.get() {
                channel if channel == Channel::Arrows as u32 => (0, Channel::Arrows),
                channel if channel == Channel::Keys as u32 => (1, Channel::Keys),
                _ => (2, Channel::Mode),
            };
            range.extend(reading(channel));
            matched[group] = true;
        }
        for (group, channel) in [Channel::Arrows, Channel::Keys, Channel::Mode].into_iter().enumerate() {
            if matched[group] { continue; }
            self.idle[group].extend(reading(channel));
            count(&self.unmatched[group]);
        }
        for (contact, closed) in [Contact::Half, Contact::Full].into_iter().zip(closed) { self.contact(contact, closed, &now); }
    }

    fn contact(&self, contact: Contact, closed: bool, now: impl Fn() -> u32) {
        let last = &self.contacts[contact as usize];
        if last.get() == u8::from(closed) { return; }
        last.set(closed.into());
        let seen = self.edges_seen.get();
        self.edges_seen.set(seen.wrapping_add(1));
        self.edges[seen as usize % EDGES].set(now() & !3 | (contact as u32) << 1 | u32::from(closed));
    }

    pub(crate) fn interrupted(&self, contact: Contact, down: bool, now: impl Fn() -> u32) {
        if down { self.contact(contact, true, now); } else { count(&self.interrupts_while_down); }
    }

    pub(crate) fn dials_scanned(&self, step: Option<Code>, turned: Option<NonZeroI8>) {
        let since = self.scans_since_step.get().saturating_add(1);
        self.scans_since_step.set(since);
        if let Some(code) = step {
            count(&self.sub_dial_steps);
            let (last, now) = (self.last_sub_dial_step.get(), code.0 as u8);
            if last != now && since <= REVERSAL_SCANS { count(&self.sub_dial_reversals); }
            self.last_sub_dial_step.set(now);
            self.scans_since_step.set(0);
        }
        if let Some(steps) = turned {
            count(&self.main_dial_turns);
            if steps.get().unsigned_abs() > 1 { count(&self.main_dial_long_turns); }
        }
    }
}
