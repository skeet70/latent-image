//! The 25 ms scan, the shutter's interrupts, both starts and the entries retained code calls.
use crate::controls::{mode_position, Readings};
use crate::dial::Dials;
use crate::table::{Byte, Channel, Code, Flags, Half, Item, Kind, PadIndex, Pin, Query, Row, Rows, Slot, Word, BODY, DOWN, REMOTE, ROWS, SLOTS};
use crate::telemetry::{Contact, Telemetry};

/// The result of stock's post and timer services: 0, or its error.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(transparent)]
pub struct Status(pub i32);
impl Status {
    pub const OK: Self = Self(0);
    /// Stock's answer to a repeat for a code without a row.
    pub const NO_ROW: Self = Self(-1);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Keys = 15,
    Dials = 16,
}

/// A combination callback's address, never 0.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Callback(pub u32);

/// The registers and retained services.
pub trait Board {
    fn level(&self, pin: Pin) -> bool;
    /// The pad's level in the sample the loader took at reset.
    fn level_at_reset(&self, pin: Pin) -> bool;
    /// The level that raises the pad's interrupt.
    fn active_level(&self, pad: PadIndex) -> bool;
    /// Reads all ADC results into `Shared::voltages`.
    fn refresh_voltages(&self);
    fn main_dial_voltage(&self) -> u16;
    fn power_word(&self) -> u32;
    fn configuration(&self, item: Item) -> u8;
    fn query(&self, query: Query) -> u32;
    /// 3 MHz.
    fn clock(&self) -> u32;

    fn post(&self, code: Code, argument: u32) -> Status;
    fn card_changed(&self);
    fn request_performance(&self, request: Request, wanted: bool);
    fn combination(&self, callback: Callback);

    /// Attaches the handler of `slot` and stores the handle. An attached pad refuses and keeps its handle.
    fn attach(&self, pad: PadIndex, slot: usize, handle: &Word);
    fn detach(&self, handle: u32);

    /// Reads the power word, sets its countdown and attaches its interrupt.
    fn start_power(&self);
    fn early_posts(&self, take: impl FnMut(Code, u32));
    fn start_devices(&self);
    fn start_scan_timer(&self) -> Status;
    /// Starts the dial timer unless `started`, which it sets with the dispatcher off.
    fn start_dial_timer(&self, started: &Byte) -> Status;
    fn register_lens_callbacks(&self);
}

/// Words at stock's addresses, which retained code also reads or writes.
pub struct Shared<'a> {
    pub rows: &'a Rows,
    /// Whether ADC 2 shows a wired remote.
    pub remote: &'a Row,
    pub slots: &'a [Slot; SLOTS],
    pub voltages: &'a [Half; 12],
    pub power_word: &'a Word,
    /// Scans that still read the power word. Stock's interrupt handler sets it.
    pub power_countdown: &'a Word,
    pub scan_timer: &'a Word,
    pub start_callback: &'a Word,
    pub supply_sample: &'a Half,
}

const POWER_READS: u32 = 8;
const KEY_REQUEST_SCANS: u8 = 20;
/// Item `0xcf`.
const NO_MAINS_POSTS: u8 = 1;
const MAINS_KEEPS_SUPPLY_ROWS: u8 = 2;

/// Codes of one scan. A row appends one at most.
struct Pending {
    codes: [Half; ROWS],
    count: Byte,
}
impl Pending {
    const EMPTY: Self = Self { codes: [const { Half::new(0) }; ROWS], count: Byte::new(0) };
    fn push(&self, code: Code) {
        if !code.names_a_key() { return; }
        let count = self.count.get();
        if let Some(place) = self.codes.get(usize::from(count)) {
            place.set(code.0 as u16);
            self.count.set(count + 1);
        }
    }
    fn is_empty(&self) -> bool { self.count.get() == 0 }
    fn codes(&self) -> &[Half] { &self.codes[..usize::from(self.count.get()).min(ROWS)] }
}

pub struct State {
    pending: Pending,
    /// Shutter stages whose release the scan posted and whose interrupts are still off.
    reattach: [Byte; 2],
    slots_used: Byte,
    remote: Byte,
    supply_options: Byte,
    profile: Byte,
    loaded_profile: Byte,
    started: Byte,
    combination: Word,
    key_request: Byte,
    pub(crate) dials: Dials,

}
impl State {
    pub const NEW: Self = Self {
        pending: Pending::EMPTY,
        reattach: [const { Byte::new(0) }; 2],
        slots_used: Byte::new(0),
        remote: Byte::new(0),
        supply_options: Byte::new(0),
        profile: Byte::new(0),
        loaded_profile: Byte::new(0),
        started: Byte::new(0),
        combination: Word::new(0),
        key_request: Byte::new(0),
        dials: Dials::NEW,

    };
}

/// Configuration items of the supply bands' limits and settling times, by voltage profile.
struct Profile {
    limits: [Item; 3],
    times: [Item; 3],
}
const PROFILES: [Profile; 3] = [
    Profile { limits: [Item(0x384), Item(0x383), Item(0x385)], times: [Item(0x381), Item(0x380), Item(0x382)] },
    Profile { limits: [Item(0x384), Item(0x3a2), Item(0x3a3)], times: [Item(0x381), Item(0x380), Item(0x382)] },
    Profile { limits: [Item(0x384), Item(0x383), Item(0x385)], times: [Item(0x381), Item(0x380), Item(0x382)] },
];

/// Holds `request` while there is input and for `limit` calls after it.
pub(crate) fn hold_request<B: Board>(board: &B, request: Request, age: &Byte, input: bool, limit: u8) {
    match (age.get(), input) {
        (0, false) => {}
        (0, true) => { board.request_performance(request, true); age.set(1); }
        (_, true) => age.set(1),
        (calls, false) if calls >= limit => { board.request_performance(request, false); age.set(0); }
        (calls, false) => age.set(calls + 1),
    }
}

const STAGES: [usize; 2] = [Rows::HALF, Rows::FULL];

pub struct Driver<'a, B> {
    pub board: B,
    pub shared: Shared<'a>,
    pub state: &'a State,
    pub telemetry: &'a Telemetry,
}
impl<B: Board> Driver<'_, B> {
    fn row(&self, index: usize) -> &Row { &self.shared.rows.0[index] }
    fn stages(&self) -> [&Row; 2] { [self.row(Rows::HALF), self.row(Rows::FULL)] }
    fn supply_bands(&self) -> [&Row; 3] { [self.row(Rows::SUPPLY_1), self.row(Rows::SUPPLY_2), self.row(Rows::SUPPLY_3)] }
    fn voltage(&self, channel: u32) -> u16 { self.shared.voltages.get(channel as usize).map_or(0, Half::get) }
    pub(crate) fn limit(&self, item: Item) -> u16 { u16::from_le_bytes([self.board.configuration(item), self.board.configuration(Item(item.0 + 1))]) }

    fn sample(&self, row: &Row) {
        let operand = row.operand.get();
        let down = match row.kind() {
            Some(Kind::Voltage) => (row.lower.get()..=row.upper.get()).contains(&self.voltage(operand)),
            Some(Kind::ConfiguredVoltage) => {
                let voltage = self.voltage(operand);
                self.limit(Item(row.lower.get())) <= voltage && voltage <= self.limit(Item(row.upper.get()))
            }
            Some(Kind::Pad) => u16::from(self.board.level(Pin(operand))) == row.upper.get(),
            Some(Kind::Interrupt) => self.board.active_level(PadIndex(row.upper.get())) == self.board.level(Pin(operand)),
            Some(Kind::Query) => self.board.query(Query(operand)) == u32::from(row.upper.get()),
            None => return,
        };
        row.raw.set(down.into());
    }

    fn sample_rows(&self) {
        let mut found = 0;
        for row in &self.shared.rows.0 {
            row.previous.set(row.raw.get());
            let flags = row.flags();
            if flags.unknown() { self.telemetry.unknown_flag(); }
            if flags.has(Flags::SKIPPED) { row.raw.set(0); continue; }
            let class = row.class();
            if class != 0 && class == found { row.raw.set(0); continue; }
            #[cfg(feature = "writes_back")]
            let settled = row.settled.get();
            self.sample(row);
            #[cfg(feature = "writes_back")]
            row.settled.set(settled);
            if row.reads_down() { found = class; }
        }
    }

    /// Stock's diagnostic for UP and DISP/BACK takes the half press for itself.
    fn combination(&self, code: Code) -> bool {
        let callback = self.state.combination.get();
        let taken = code == Code::HALF && callback != 0 && self.row(Rows::DISP_BACK).is_down() && self.row(Rows::UP).is_down();
        if taken { self.board.combination(Callback(callback)); }
        taken
    }

    /// Whether the row was released.
    fn settle(&self, row: &Row) -> bool {
        let raw = row.raw.get();
        row.count.set(if row.previous.get() == raw { row.count.get().wrapping_add(1) } else { 1 });
        let threshold = row.threshold.get();
        if row.count.get() < threshold { return false; }
        row.count.set(threshold);
        let code = row.code();
        if row.settled.get() == raw {
            let countdown = row.countdown.get();
            if raw != DOWN || countdown == 0 { return false; }
            row.countdown.set(countdown - 1);
            if countdown == 1 {
                self.state.pending.push(code.repeated());
                row.countdown.set(row.interval.get());
            }
            return false;
        }
        row.settled.set(raw);
        if raw == DOWN {
            if self.combination(code) { return false; }
            self.state.pending.push(code);
            row.countdown.set(row.delay.get());
            return false;
        }
        if row.class() == 0 { self.state.pending.push(code.released()); }
        true
    }

    fn slot_of(&self, row: usize) -> Option<(usize, &Slot)> { self.shared.slots.iter().enumerate().find(|(_, slot)| usize::from(slot.row.get()) == row) }
    /// The row's slot, taking the next free one if it has none.
    fn slot_for(&self, row: usize) -> Option<(usize, &Slot)> {
        self.slot_of(row).or_else(|| {
            let next = self.state.slots_used.get();
            let slot = self.shared.slots.get(usize::from(next))?;
            slot.row.set(row as u8);
            self.state.slots_used.set(next + 1);
            Some((next.into(), slot))
        })
    }
    fn attach(&self, pad: u16, (index, slot): (usize, &Slot)) { self.board.attach(PadIndex(pad), index, &slot.handle); }
    fn detach(&self, slot: &Slot) {
        self.board.detach(slot.handle.get());
        slot.handle.set(0);
    }

    fn read_power(&self) {
        let countdown = self.shared.power_countdown;
        if self.board.level(Pin::POWER_CHANGED) {
            self.telemetry.power_line_high();
            countdown.set(POWER_READS);
        } else {
            let left = countdown.get();
            if left == 0 { return; }
            if left == POWER_READS { self.telemetry.power_countdown_full(); }
            countdown.set(left - 1);
        }
        self.shared.power_word.set(self.board.power_word());
    }

    #[inline(never)]
    fn follow_remote(&self) {
        let remote = self.shared.remote;
        remote.previous.set(remote.raw.get());
        self.sample(remote);
        self.settle(remote);
        let now = remote.settled.get();
        if self.state.remote.get() == now { return; }
        let slots = STAGES.map(|stage| self.slot_for(stage));
        let stages = self.stages();
        // A stage that is down has no interrupt attached.
        let up = || stages.into_iter().zip(slots).filter_map(|(row, slot)| Some((row, slot?))).filter(|(row, _)| row.settled.get() == 0);
        if now == DOWN {
            for (_, (_, slot)) in up() { self.detach(slot); }
            for (row, source) in stages.into_iter().zip(REMOTE) { row.take(source); }
        } else {
            for (row, source) in stages.into_iter().zip(BODY) { row.take(source); }
            for (row, slot) in up() { self.attach(row.upper.get(), slot); }
        }
        self.state.remote.set(now);
    }

    fn skip_supply_bands(&self, from: Code) {
        let bands = match from {
            Code::SUPPLY_3 => 3,
            Code::SUPPLY_2 => 2,
            Code::SUPPLY_1 => 1,
            _ => 0,
        };
        for band in self.supply_bands().into_iter().take(bands) { band.skip(true); }
    }
    fn keep_supply_bands(&self) { for band in self.supply_bands() { band.skip(false); } }

    fn load_supply_limits(&self, profile: &Profile) {
        let item = |item: Item| self.board.configuration(item);
        let level = |place: Item| u16::from(item(place)) * 4;
        let options = item(Item(0xcf));
        self.state.supply_options.set(options);
        let mains = self.row(Rows::MAINS);
        mains.lower.set(level(Item(0x38a)));
        self.board.refresh_voltages();
        self.sample(mains);
        let on_mains = mains.reads_down();
        let keeps = options & MAINS_KEEPS_SUPPLY_ROWS != 0;

        let normal = self.row(Rows::SUPPLY_NORMAL);
        let (mains_limit, battery_limit) = (level(Item(0x3a9)), level(Item(0x386)));
        let limit = if keeps { mains_limit.min(battery_limit) } else if on_mains { mains_limit } else { battery_limit };
        normal.lower.set(limit);
        if limit == 0 {
            normal.upper.set(0);
            normal.lower.set(u16::MAX);
        }

        let below = [Some(profile.limits[1]), Some(profile.limits[2]), None];
        for ((row, time), (limit, below)) in self.supply_bands().into_iter().zip(profile.times).zip(profile.limits.into_iter().zip(below)) {
            row.upper.set(level(limit));
            if let Some(below) = below { row.lower.set(level(below) + 1); }
            // The item counts 50 ms, the threshold scans.
            row.threshold.set(item(time).wrapping_mul(2));
            row.count.set(0);
        }
        if on_mains && !keeps { self.skip_supply_bands(Code::SUPPLY_3); }
    }

    pub fn deliver(&self, code: Code) -> Status {
        if !code.names_a_key() { return Status::OK; }
        let half = self.row(Rows::HALF);
        if code == Code::FULL && half.settled.get() == 0 {
            self.board.post(Code::HALF, 0);
            half.settled.set(DOWN);
        }
        if [Code::CARD, Code::CARD_CHANGED, Code::CARD.released()].contains(&code) { self.board.card_changed(); }
        let options = self.state.supply_options.get();
        if code == Code::MAINS || code == Code::MAINS.released() {
            if code == Code::MAINS && options & MAINS_KEEPS_SUPPLY_ROWS == 0 { self.skip_supply_bands(Code::SUPPLY_3); } else { self.keep_supply_bands(); }
            if options & NO_MAINS_POSTS != 0 { return Status::OK; }
        }
        if code.is_supply() { self.skip_supply_bands(code); }
        self.board.post(code, 0)
    }

    /// Releases go before presses, each in row order, and the full press's before the half press's.
    fn deliver_pending(&self) {
        let codes = self.state.pending.codes();
        for (index, place) in codes.iter().enumerate() {
            let mut code = Code(place.get().into());
            if !code.is_release() { continue; }
            if let Some(next) = codes.get(index + 1) {
                if code == Code::HALF.released() && Code(next.get().into()) == Code::FULL.released() {
                    next.set(code.0 as u16);
                    code = Code::FULL.released();
                }
            }
            self.deliver(code);
            place.set(0);
        }
        for place in codes {
            if place.get() != 0 { self.deliver(Code(place.get().into())); }
        }
        self.state.pending.count.set(0);
    }

    fn mode_row(&self) -> Option<&Row> { self.shared.rows.0.iter().find(|row| row.class() == MODE_CLASS && row.reads_down()) }

    fn reattach(&self) {
        for ((stage, row), waits) in STAGES.into_iter().zip(self.stages()).zip(&self.state.reattach) {
            if waits.get() == 0 { continue; }
            waits.set(0);
            if row.is_down() || row.kind() != Some(Kind::Interrupt) { continue; }
            if let Some(slot) = self.slot_of(stage) { self.attach(row.upper.get(), slot); }
        }
    }

    /// Every 25 ms on Task 37.
    pub fn scan(&self) {
        self.board.refresh_voltages();
        self.read_power();
        self.follow_remote();
        let profile = self.state.profile.get();
        if self.state.loaded_profile.get() != profile {
            self.state.loaded_profile.set(profile);
            if let Some(profile) = PROFILES.get(usize::from(profile)) { self.load_supply_limits(profile); }
        }
        self.sample_rows();
        self.telemetry.scanned(self.shared.rows, self.shared.voltages, self.contacts(), || self.board.clock());
        for (index, row) in self.shared.rows.0.iter().enumerate() {
            if row.kind() == Some(Kind::Interrupt) && !row.is_down() || row.flags().has(Flags::SKIPPED) { continue; }
            if self.settle(row) && row.kind() == Some(Kind::Interrupt) {
                for (stage, waits) in STAGES.into_iter().zip(&self.state.reattach) { if stage == index { waits.set(1); } }
            }
        }
        hold_request(&self.board, Request::Keys, &self.state.key_request, !self.state.pending.is_empty(), KEY_REQUEST_SCANS);
        self.deliver_pending();
        self.reattach();
    }

    fn contacts(&self) -> [bool; 2] { self.stages().map(Row::reads_down) }
    pub fn readings(&self) -> Readings {
        let [half_closed, full_closed] = self.contacts();
        Readings { half_closed, full_closed, mode: self.mode_row().and_then(|row| mode_position(row.code())) }
    }

    /// The settled state, not the pad, tells a press from a release.
    pub fn shutter_interrupt(&self, slot: usize) {
        let Some(place) = self.shared.slots.get(slot) else { return };
        let Some(row) = self.shared.rows.0.get(usize::from(place.row.get())) else { return };
        self.detach(place);
        let down = row.settled.get() == 0;
        row.settled.set(down.into());
        row.raw.set(down.into());
        let contact = if usize::from(place.row.get()) == Rows::FULL { Contact::Full } else { Contact::Half };
        self.telemetry.interrupted(contact, down, || self.board.clock());
        if down {
            if !self.combination(row.code()) { self.deliver(row.code()); }
            if row.kind() != Some(Kind::Interrupt) { self.attach(row.lower.get(), (slot, place)); }
        } else {
            if row.class() == 0 { self.deliver(row.code().released()); }
            self.attach(row.upper.get(), (slot, place));
        }
    }

    /// Reads every row once, without settling, before Task 1 takes codes.
    pub fn early_start(&self, callback: u32) {
        self.state.loaded_profile.set(0);
        self.state.profile.set(0);
        self.shared.start_callback.set(callback);
        self.load_supply_limits(&PROFILES[0]);
        self.board.refresh_voltages();
        self.shared.supply_sample.set(self.voltage(Channel::Supply as u32));
        self.board.start_power();
        self.sample_rows();

        let card = self.row(Rows::CARD);
        let present = u16::from(self.board.level_at_reset(Pin(card.operand.get()))) == card.upper.get();
        card.settled.set(present.into());
        if present && card.raw.get() == 0 { self.deliver(Code::CARD.released()); }

        for row in &self.shared.rows.0 {
            if row.flags().has(Flags::SKIPPED) { continue; }
            let raw = row.raw.get();
            row.previous.set(raw);
            if raw == DOWN && !row.is_down() { self.state.pending.push(row.code()); }
            row.settled.set(raw);
            row.count.set(1);
        }
        self.deliver_pending();
        if self.state.started.get() == 0 {
            self.state.started.set(1);
            if self.mode_row().is_none() { self.deliver(Code::AUTO_MODE); }
        }
        for row in &self.shared.rows.0 { row.end_start(); }
    }

    pub fn start(&self, callback: u32) -> Status {
        self.shared.start_callback.set(callback);
        self.board.early_posts(|code, argument| { self.board.post(code, argument); });
        self.telemetry.begin();
        self.board.start_devices();
        self.shared.scan_timer.set(0);
        let status = self.board.start_scan_timer();
        let mut used = 0;
        for (index, row) in self.shared.rows.0.iter().enumerate() {
            if row.kind() != Some(Kind::Interrupt) { continue; }
            let Some(slot) = self.shared.slots.get(used) else { break };
            slot.row.set(index as u8);
            if row.settled.get() == 0 { self.attach(row.upper.get(), (used, slot)); }
            used += 1;
        }
        self.state.slots_used.set(used as u8);
        status
    }

    pub fn release_all(&self) -> Status {
        for row in &self.shared.rows.0 {
            if !row.is_down() || row.class() != 0 || [Code::POWER, Code::MAINS, Code::CARD, Code::LENS].contains(&row.code()) { continue; }
            let status = self.board.post(Code(row.code().0 | 0x80), 0);
            row.settled.set(0);
            if status != Status::OK { return status; }
        }
        Status::OK
    }

    pub fn set_settled(&self, code: Code, value: u32) { if let Some(row) = self.shared.rows.find(code) { row.settled.set((value == 1).into()); } }
    pub fn is_settled(&self, code: Code) -> bool { self.shared.rows.find(code).is_some_and(Row::is_down) }

    /// Repeats `code` after `delay` ms, or after `interval` if that is 0, and then every `interval` ms.
    pub fn set_repeat(&self, code: Code, delay: i32, interval: i32) -> Status {
        let Some(row) = self.shared.rows.find(code) else { return Status::NO_ROW };
        let scans = |time: i32| (time / 25 + i32::from(time % 25 != 0)) as u8;
        row.interval.set(scans(interval));
        row.delay.set(scans(if delay == 0 { interval } else { delay }));
        Status::OK
    }

    /// Whether `profile` is refused.
    pub fn set_voltage_profile(&self, profile: u32) -> bool {
        let refused = profile as usize >= PROFILES.len();
        if !refused { self.state.profile.set(profile as u8); }
        refused
    }

    pub fn supply_state(&self) -> u32 {
        let [band_1, band_2, band_3] = self.supply_bands();
        [self.row(Rows::MAINS), self.row(Rows::SUPPLY_NORMAL), band_3, band_2, band_1].into_iter().enumerate()
            .fold(0, |state, (bit, row)| state | u32::from(row.is_down()) << bit)
    }

    pub fn set_combination(&self, callback: u32) { self.state.combination.set(callback); }
}
const MODE_CLASS: u8 = 1;
