//! The 2.5 ms dial scan.
use crate::driver::{hold_request, Board, Driver, Request, Status};
use crate::table::{Byte, Code, Half, Item, Pin};
use core::num::NonZeroI8;

const POSITIONS: usize = 17;
/// Equal readings after the first that make a position.
const SETTLED_AFTER: u8 = 3;
const DIAL_REQUEST_SCANS: u8 = 200;
/// The configuration item of a position's highest reading, which takes two bytes.
const fn threshold_item(position: u16) -> u16 { if position == 0 { 0x3742 } else { 0x3740 + 4 * (position - 1) } }

pub(crate) struct Dials {
    /// Bit 1 is pad A, bit 0 pad B.
    sub_phase: Byte,
    /// The highest reading of each main dial position. Position 0 posts nothing.
    thresholds: [Half; POSITIONS],
    candidate: Byte,
    position: Byte,
    count: Byte,
    timer_started: Byte,
    request: Byte,
}
impl Dials {
    pub(crate) const NEW: Self = Self {
        sub_phase: Byte::new(0),
        thresholds: [const { Half::new(0) }; POSITIONS],
        candidate: Byte::new(0),
        position: Byte::new(0),
        count: Byte::new(0),
        timer_started: Byte::new(0),
        request: Byte::new(0),
    };
    fn position_of(&self, voltage: u16) -> Option<u8> { self.thresholds.iter().position(|threshold| voltage <= threshold.get()).map(|position| position as u8) }

    /// The positions from the last settled one to a newly settled one.
    fn turned(&self, reading: u8) -> Option<NonZeroI8> {
        let candidate = self.candidate.get();
        if reading != candidate {
            self.count.set(0);
            if reading != 0 { self.candidate.set(reading); }
            return None;
        }
        let count = self.count.get() + 1;
        self.count.set(count % SETTLED_AFTER);
        if count < SETTLED_AFTER { return None; }
        let from = self.position.get();
        self.position.set(reading);
        if reading == 0 || from == 0 { return None; }
        steps(from, reading)
    }
}

/// The shorter way between two of the 16 positions. Half a turn counts as backwards.
fn steps(from: u8, to: u8) -> Option<NonZeroI8> {
    let forwards = to.wrapping_sub(from) % 16;
    NonZeroI8::new(if forwards < 8 { forwards as i8 } else { forwards as i8 - 16 })
}

impl<B: Board> Driver<'_, B> {
    fn sub_phase(&self) -> u8 { u8::from(self.board.level(Pin::SUB_DIAL_A)) << 1 | u8::from(self.board.level(Pin::SUB_DIAL_B)) }

    pub fn start_dials(&self) -> Status {
        let dials = &self.state.dials;
        dials.sub_phase.set(self.sub_phase());
        for (position, threshold) in (0..).zip(&dials.thresholds) { threshold.set(self.limit(Item(threshold_item(position)))); }
        dials.thresholds[0].set(dials.thresholds[0].get().saturating_sub(1));
        let position = dials.position_of(self.board.main_dial_voltage()).unwrap_or(0);
        dials.candidate.set(position);
        dials.position.set(position);
        dials.count.set(0);
        let status = self.board.start_dial_timer(&dials.timer_started);
        self.board.register_lens_callbacks();
        status
    }

    /// The code of a sub-dial step from the last phase to this one, while the dial is not pushed.
    fn sub_dial_step(&self) -> Option<Code> {
        let dials = &self.state.dials;
        let (before, now) = (dials.sub_phase.get(), self.sub_phase());
        dials.sub_phase.set(now);
        let code = match (before, now) {
            (1, 0) => Code::SUB_DIAL_RIGHT,
            (0, 1) => Code::SUB_DIAL_LEFT,
            _ => return None,
        };
        self.board.level(Pin::SUB_DIAL_PUSHED).then_some(code)
    }

    /// Every 2.5 ms on Task 37. Returns how far the main dial turned.
    pub fn scan_dials(&self) -> Option<NonZeroI8> {
        let dials = &self.state.dials;
        let sub_step = self.sub_dial_step();
        if let Some(code) = sub_step { self.board.post(code, 0); }
        let turned = dials.position_of(self.board.main_dial_voltage()).and_then(|reading| dials.turned(reading));
        if let Some(steps) = turned { self.board.post(if steps.get() > 0 { Code::MAIN_DIAL_DOWN } else { Code::MAIN_DIAL_UP }, 0); }
        self.telemetry.dials_scanned(sub_step, turned);
        hold_request(&self.board, Request::Dials, &dials.request, sub_step.is_some() || turned.is_some(), DIAL_REQUEST_SCANS);
        turned
    }
}
