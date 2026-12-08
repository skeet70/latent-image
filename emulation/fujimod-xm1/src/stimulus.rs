//! Scenario stimulus timing. A run fires each stimulus after an instruction budget, at a
//! scheduled board tick, or after the role's own guest event. Board ticks are the guest time the
//! device models count, the system timer included. A phase shift delays each stimulus by part of
//! one period of a guest clock.

use crate::machine::{Machine, RunOutcome};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::fmt::Debug;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum StimulusClock {
    /// A point is due once the scenario's instruction budget for it has run.
    Instructions,
    /// A point is due at its scheduled tick ordinal.
    BoardTicks,
    /// A point is due once the role has observed its own guest event since the previous point;
    /// waits between points run instruction budgets.
    GuestEvent,
}

/// Board ticks each stimulus fires after it is due: part of one period of a guest clock.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(try_from = "PhaseShiftFields")]
pub struct PhaseShift { ticks: u64, period: u64 }

#[derive(Deserialize)]
struct PhaseShiftFields { ticks: u64, period: u64 }

impl TryFrom<PhaseShiftFields> for PhaseShift {
    type Error = String;
    fn try_from(PhaseShiftFields { ticks, period }: PhaseShiftFields) -> Result<Self, String> { Self::new(ticks, period) }
}

impl PhaseShift {
    pub fn new(ticks: u64, period: u64) -> Result<Self, String> {
        if 0 < ticks && ticks < period { Ok(Self { ticks, period }) } else { Err(format!("a phase shift of {ticks} ticks is not part of a {period}-tick period")) }
    }
    pub fn ticks(self) -> u64 { self.ticks }
    pub fn period(self) -> u64 { self.period }
}

/// A role's own guest event as its run observes it.
pub trait GuestEvent {
    type Event;
    /// The event, once it has occurred since the previous point.
    fn occurred(&mut self) -> Result<Option<Self::Event>, String>;
    /// Runs the role one wait step.
    fn wait(&mut self) -> Result<(), String>;
}

/// The wait steps a guest-event point took; `event` is `None` when the limit passed without one.
#[derive(Debug, Eq, PartialEq)]
pub struct EventWait<E> { pub waits: u32, pub event: Option<E> }

impl<E> EventWait<E> {
    /// A route that requires a guest event must not substitute a sampled
    /// fallback state for a timeout. An event on the last poll is success.
    pub fn require(self) -> Result<(u32, E), String> {
        self.event.map(|event| (self.waits, event))
            .ok_or_else(|| format!("guest event not observed after {} wait steps", self.waits))
    }
}

/// Waits at most `limit` steps for the role's guest event.
pub fn await_event<R: GuestEvent>(source: &mut R, limit: u32) -> Result<EventWait<R::Event>, String> {
    let mut waits = 0;
    loop {
        if let Some(event) = source.occurred()? { return Ok(EventWait { waits, event: Some(event) }); }
        if waits == limit { return Ok(EventWait { waits, event: None }); }
        source.wait()?;
        waits += 1;
    }
}

/// Board ticks since a run's observation origin.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct TickOrdinal(pub u64);

/// The board tick and total instruction count a run counts from: reset, or its restored checkpoint.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
pub struct Origin {
    pub board_tick: u64,
    pub instructions: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ScheduledPoint<S> {
    pub stimulus: S,
    pub tick: TickOrdinal,
}

/// The points a board-tick run reaches, in order, with nondecreasing ticks. A receipt's
/// stimulus section parses as one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TickSchedule<S>(Vec<ScheduledPoint<S>>);

impl<S: DeserializeOwned> TickSchedule<S> {
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        #[derive(Deserialize)]
        struct Document<S> { points: Vec<ScheduledPoint<S>> }
        let Document { points } = serde_json::from_slice::<Document<S>>(bytes).map_err(|error| format!("tick schedule: {error}"))?;
        if points.is_empty() {
            return Err("tick schedule: no point".into());
        }
        if points.windows(2).any(|pair| pair[1].tick < pair[0].tick) {
            return Err("tick schedule: a tick precedes its predecessor".into());
        }
        Ok(Self(points))
    }
}

impl<S> TickSchedule<S> {
    pub fn followed_by(mut self, next: Self) -> Result<Self, String> {
        let offset = self.0.last().ok_or("preparation schedule has no end")?.tick.0;
        let end = next.0.last().ok_or("following schedule has no end")?.tick.0;
        offset.checked_add(end).ok_or("combined board tick schedule overflows")?;
        self.0.reserve(next.0.len());
        self.0.extend(next.0.into_iter().map(|point| ScheduledPoint {
            stimulus: point.stimulus,
            tick: TickOrdinal(offset + point.tick.0),
        }));
        Ok(self)
    }

    /// Delays each point that follows one `opens` matches, and every later point with it, until it
    /// comes at least `gap` ticks after that point.
    pub fn widened(mut self, gap: u64, opens: impl Fn(&S) -> bool) -> Result<Self, String> {
        let mut shift = 0u64;
        let mut previous_open: Option<u64> = None;
        for point in &mut self.0 {
            let scheduled = point.tick.0.checked_add(shift).ok_or("widened tick schedule overflows")?;
            let tick = match previous_open {
                Some(previous) => scheduled.max(previous.checked_add(gap).ok_or("widened tick schedule overflows")?),
                None => scheduled,
            };
            // scheduled already includes shift, so the new shift is bounded
            // by this tick even when earlier widening accumulated.
            shift += tick - scheduled;
            previous_open = opens(&point.stimulus).then_some(tick);
            point.tick = TickOrdinal(tick);
        }
        Ok(self)
    }
}

impl<S: Serialize> Serialize for TickSchedule<S> {
    fn serialize<Z: serde::Serializer>(&self, serializer: Z) -> Result<Z::Ok, Z::Error> {
        #[derive(Serialize)]
        struct Document<'a, S> { points: &'a [ScheduledPoint<S>] }
        Document { points: &self.0 }.serialize(serializer)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct ReachedPoint<S> {
    pub stimulus: S,
    pub tick: TickOrdinal,
    pub instructions: u64,
    /// Role-local due tick before the explicitly applied phase delay. Absent
    /// for unshifted points and in historical receipts without this evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phase_due_tick: Option<TickOrdinal>,
}

/// Check the realized phase delay independently for a role's recorded
/// stimuli. A dependent clock arms after its previous point; a board-tick
/// schedule instead offsets absolute scheduled ordinals.
pub fn validate_reached_phases<S>(clock: StimulusClock, shift: Option<PhaseShift>, points: &[ReachedPoint<S>]) -> Result<(), String> {
    let mut previous_tick = TickOrdinal(0);
    let mut previous_instructions = 0;
    for (index, point) in points.iter().enumerate() {
        if point.tick < previous_tick || point.instructions < previous_instructions {
            return Err(format!("stimulus {index} precedes its predecessor"));
        }
        match (shift, point.phase_due_tick) {
            (None, None) => (),
            (Some(shift), Some(due)) if due.0.checked_add(shift.ticks()) == Some(point.tick.0)
                && (clock == StimulusClock::BoardTicks || due >= previous_tick) => (),
            _ => return Err(format!("stimulus {index} has no valid role-local phase evidence")),
        }
        previous_tick = point.tick;
        previous_instructions = point.instructions;
    }
    Ok(())
}

#[derive(Debug, Serialize)]
pub struct StimulusReceipt<'a, S> {
    pub clock: StimulusClock,
    pub origin: Origin,
    pub points: &'a [ReachedPoint<S>],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase_shift: Option<PhaseShift>,
}

/// Where a run segment ends: an instruction count, a board tick, or whichever comes first.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Deadline {
    instructions: u64,
    board_tick: Option<u64>,
}

impl Deadline {
    pub const fn instructions(end: u64) -> Self {
        Self { instructions: end, board_tick: None }
    }

    pub const fn board_tick(tick: u64) -> Self {
        Self { instructions: u64::MAX, board_tick: Some(tick) }
    }

    /// This deadline, or `slice` instructions from now when that comes first.
    pub fn within(self, machine: &Machine, slice: u64) -> Self {
        Self { instructions: self.instructions.min(machine.instructions().saturating_add(slice)), ..self }
    }

    pub fn reached(self, machine: &Machine) -> bool {
        machine.instructions() >= self.instructions
            || self.board_tick.is_some_and(|tick| machine.session.board.now() >= tick)
    }

    /// Runs toward the deadline for at most `limit` instructions; a trace stop can end it sooner.
    pub fn run(self, machine: &mut Machine, limit: u64) -> RunOutcome {
        let remaining = self.instructions.saturating_sub(machine.instructions());
        machine.run_until(remaining.min(limit), self.board_tick)
    }
}

enum Timing<S> {
    Instructions,
    BoardTicks(TickSchedule<S>),
    GuestEvent,
}

/// A run's stimulus clock and the points it has reached.
pub struct Stimuli<S> {
    timing: Timing<S>,
    origin: Origin,
    reached: Vec<ReachedPoint<S>>,
    phase_shift: Option<PhaseShift>,
    armed_phase: Option<TickOrdinal>,
}

impl<S: Clone + Debug + PartialEq> Stimuli<S> {
    /// The instruction clock, counting from the machine's current state.
    pub fn instructions(machine: &Machine) -> Self {
        Self::new(Timing::Instructions, origin(machine))
    }

    /// The board-tick clock, counting from the machine's current state.
    pub fn board_ticks(machine: &Machine, schedule: TickSchedule<S>) -> Self {
        Self::new(Timing::BoardTicks(schedule), origin(machine))
    }

    /// The guest-event clock, counting from the machine's current state.
    pub fn guest_events(machine: &Machine) -> Self {
        Self::new(Timing::GuestEvent, origin(machine))
    }

    fn new(timing: Timing<S>, origin: Origin) -> Self {
        Self { timing, origin, reached: Vec::new(), phase_shift: None, armed_phase: None }
    }

    pub fn with_phase_shift(mut self, phase_shift: PhaseShift) -> Result<Self, String> {
        if self.phase_shift.is_some() || !self.reached.is_empty() {
            return Err("phase shift must be declared once before firing any stimulus".into());
        }
        self.phase_shift = Some(phase_shift);
        Ok(self)
    }

    pub fn phase_shift(&self) -> Option<PhaseShift> { self.phase_shift }

    pub fn clock(&self) -> StimulusClock {
        match self.timing {
            Timing::Instructions => StimulusClock::Instructions,
            Timing::BoardTicks(_) => StimulusClock::BoardTicks,
            Timing::GuestEvent => StimulusClock::GuestEvent,
        }
    }

    pub fn tick(&self, machine: &Machine) -> TickOrdinal {
        TickOrdinal(machine.session.board.now() - self.origin.board_tick)
    }

    /// When the next point is due: `budget` instructions from now on the instruction and
    /// guest-event clocks, its scheduled tick plus any phase shift on the board-tick clock.
    pub fn deadline(&self, machine: &Machine, budget: u64) -> Result<Deadline, String> {
        self.deadline_at(machine.instructions(), budget)
    }

    fn deadline_at(&self, instructions: u64, budget: u64) -> Result<Deadline, String> {
        match &self.timing {
            Timing::Instructions | Timing::GuestEvent => instructions.checked_add(budget).map(Deadline::instructions)
                .ok_or_else(|| "instruction deadline overflows".into()),
            Timing::BoardTicks(TickSchedule(points)) => {
                let point = points.get(self.reached.len()).ok_or("the tick schedule has no point left")?;
                let tick = self.shifted_tick(point.tick)?;
                self.origin.board_tick.checked_add(tick.0).map(Deadline::board_tick)
                    .ok_or_else(|| "board tick deadline overflows".into())
            }
        }
    }

    /// Arm the next instruction/guest-event point when its own budget/event
    /// is due. Reach must realize this exact deadline once. Board-clock
    /// schedules already carry their shift in the scheduled deadline.
    pub fn phase_deadline(&mut self, machine: &Machine) -> Result<Option<Deadline>, String> {
        self.phase_deadline_at(machine.session.board.now())
    }

    fn phase_deadline_at(&mut self, board_tick: u64) -> Result<Option<Deadline>, String> {
        match (&self.timing, self.phase_shift) {
            (Timing::BoardTicks(_), _) | (_, None) => Ok(None),
            (_, Some(shift)) => {
                if self.armed_phase.is_some() { return Err("the next stimulus phase is already armed".into()); }
                let due = self.relative_tick(board_tick)?;
                let end = board_tick.checked_add(shift.ticks()).ok_or("phase deadline overflows")?;
                self.armed_phase = Some(due);
                Ok(Some(Deadline::board_tick(end)))
            }
        }
    }

    fn shift_ticks(&self) -> u64 { self.phase_shift.map_or(0, PhaseShift::ticks) }

    fn shifted_tick(&self, tick: TickOrdinal) -> Result<TickOrdinal, String> {
        tick.0.checked_add(self.shift_ticks()).map(TickOrdinal).ok_or_else(|| "shifted board tick overflows".into())
    }

    fn relative_tick(&self, board_tick: u64) -> Result<TickOrdinal, String> {
        board_tick.checked_sub(self.origin.board_tick).map(TickOrdinal).ok_or_else(|| "board tick precedes the stimulus origin".into())
    }

    /// Record the next point only at its scheduled or explicitly armed
    /// shifted tick; unshifted dependent clocks record where they fire.
    pub fn reach(&mut self, machine: &Machine, stimulus: S) -> Result<(), String> {
        self.reach_at(machine.session.board.now(), machine.instructions(), stimulus)
    }

    fn reach_at(&mut self, board_tick: u64, instructions: u64, stimulus: S) -> Result<(), String> {
        let tick = self.relative_tick(board_tick)?;
        let phase_due_tick = match &self.timing {
            Timing::BoardTicks(TickSchedule(points)) => {
                let index = self.reached.len();
                let point = points.get(index).ok_or_else(|| format!("point {index} ({stimulus:?}) is past the tick schedule"))?;
                if point.stimulus != stimulus {
                    return Err(format!("point {index}: the schedule fires {:?}, the scenario {stimulus:?}", point.stimulus));
                }
                let due = self.shifted_tick(point.tick)?;
                if due != tick {
                    return Err(format!("point {index} ({stimulus:?}) is at tick {} instead of {}", tick.0, due.0));
                }
                self.phase_shift.map(|_| point.tick)
            }
            _ if self.phase_shift.is_some() => {
                let armed = self.armed_phase.ok_or("stimulus phase is not armed")?;
                let due = self.shifted_tick(armed)?;
                if due != tick { return Err(format!("shifted stimulus is at tick {} instead of {}", tick.0, due.0)); }
                Some(armed)
            }
            _ => None,
        };
        self.armed_phase = None;
        self.reached.push(ReachedPoint { stimulus, tick, instructions, phase_due_tick });
        Ok(())
    }

    /// Fails when a run left a scheduled point or an armed phase unfired.
    pub fn require_complete(&self) -> Result<(), String> {
        if self.armed_phase.is_some() { return Err("the run left one stimulus phase armed but unfired".into()); }
        match &self.timing {
            Timing::BoardTicks(TickSchedule(points)) if points.len() > self.reached.len() => Err(format!(
                "the run reached {} of {} scheduled points", self.reached.len(), points.len())),
            _ => Ok(()),
        }
    }

    pub fn receipt(&self) -> StimulusReceipt<'_, S> {
        StimulusReceipt { clock: self.clock(), origin: self.origin, points: &self.reached, phase_shift: self.phase_shift }
    }
}

fn origin(machine: &Machine) -> Origin {
    Origin { board_tick: machine.session.board.now(), instructions: machine.instructions() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::tests::machine_with_code;

    const SPIN: u32 = 0xeaff_fffe;
    const WFI: u32 = 0xe320_f003;
    /// `b` back to the preceding word.
    const BACK: u32 = 0xeaff_fffd;

    fn schedule(points: &[(&str, u64)]) -> TickSchedule<String> {
        let points: Vec<_> = points.iter().map(|(stimulus, tick)| serde_json::json!({"stimulus": stimulus, "tick": tick})).collect();
        TickSchedule::parse(&serde_json::to_vec(&serde_json::json!({"points": points})).unwrap()).unwrap()
    }

    fn fire(machine: &mut Machine, stimuli: &mut Stimuli<String>, budget: u64, stimulus: &str) -> Result<(), String> {
        let deadline = stimuli.deadline(machine, budget)?;
        while !deadline.reached(machine) {
            deadline.run(machine, u64::MAX);
            machine.require_running()?;
        }
        stimuli.reach(machine, stimulus.into())
    }

    fn ticks(stimuli: &Stimuli<String>) -> Vec<u64> {
        stimuli.receipt().points.iter().map(|point| point.tick.0).collect()
    }

    #[test]
    fn following_schedule_preserves_each_relative_stimulus_deadline() {
        let combined = schedule(&[("press", 20), ("release", 40)])
            .followed_by(schedule(&[("press", 0), ("release", 15)])).unwrap();
        let document = serde_json::to_value(combined).unwrap();
        assert_eq!(document, serde_json::json!({"points": [
            {"stimulus": "press", "tick": 20},
            {"stimulus": "release", "tick": 40},
            {"stimulus": "press", "tick": 40},
            {"stimulus": "release", "tick": 55},
        ]}));
        assert!(schedule(&[("end", u64::MAX)]).followed_by(schedule(&[("end", 1)])).is_err());
    }

    #[test]
    fn board_tick_points_land_on_their_ticks_from_the_origin() {
        let mut machine = machine_with_code(&[SPIN]);
        machine.run(12_345);
        let start = machine.session.board.now();
        let mut stimuli = Stimuli::board_ticks(&machine, schedule(&[("press", 0), ("release", 1_000), ("end", 25_000)]));
        for stimulus in ["press", "release", "end"] {
            fire(&mut machine, &mut stimuli, 7, stimulus).unwrap();
        }
        stimuli.require_complete().unwrap();
        assert_eq!(ticks(&stimuli), [0, 1_000, 25_000]);
        assert_eq!(machine.session.board.now(), start + 25_000);
        assert_eq!(stimuli.receipt().origin, Origin { board_tick: start, instructions: 12_345 });
    }

    #[test]
    fn board_tick_points_do_not_depend_on_executed_instructions() {
        let mut busy = machine_with_code(&[SPIN]);
        let mut idle = machine_with_code(&[WFI, BACK]);
        let plan = [("press", 0), ("release", 20_000), ("end", 50_000)];
        let mut busy_stimuli = Stimuli::board_ticks(&busy, schedule(&plan));
        let mut idle_stimuli = Stimuli::board_ticks(&idle, schedule(&plan));
        for (stimulus, _) in plan {
            fire(&mut busy, &mut busy_stimuli, 0, stimulus).unwrap();
            fire(&mut idle, &mut idle_stimuli, 0, stimulus).unwrap();
        }
        assert_eq!(ticks(&busy_stimuli), ticks(&idle_stimuli));
        assert!(idle.instructions() < busy.instructions() / 100, "idle {} busy {}", idle.instructions(), busy.instructions());
    }

    #[test]
    fn an_instruction_clock_receipt_is_a_tick_schedule_for_the_same_points() {
        let mut machine = machine_with_code(&[SPIN]);
        let mut stimuli = Stimuli::instructions(&machine);
        for (stimulus, budget) in [("press", 0), ("release", 24_000), ("end", 48_000)] {
            fire(&mut machine, &mut stimuli, budget, stimulus).unwrap();
        }
        let receipt = serde_json::to_vec(&stimuli.receipt()).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&receipt).unwrap()["clock"], "instructions");
        assert_eq!(ticks(&stimuli), [0, 1_000, 3_000]);
        assert_eq!(TickSchedule::<String>::parse(&receipt).unwrap(), schedule(&[("press", 0), ("release", 1_000), ("end", 3_000)]));
    }

    #[test]
    fn a_board_tick_run_refuses_a_point_off_its_schedule() {
        let mut machine = machine_with_code(&[SPIN]);
        let mut stimuli = Stimuli::board_ticks(&machine, schedule(&[("press", 0), ("release", 1_000)]));
        assert!(stimuli.reach(&machine, "release".into()).is_err(), "a different stimulus is refused");
        stimuli.reach(&machine, "press".into()).unwrap();
        machine.run(240);
        assert!(stimuli.reach(&machine, "release".into()).is_err(), "a point before its tick is refused");
        assert!(stimuli.require_complete().is_err(), "an unreached point leaves the run incomplete");
        fire(&mut machine, &mut stimuli, 0, "release").unwrap();
        stimuli.require_complete().unwrap();
        assert!(stimuli.deadline(&machine, 0).is_err(), "no point is left");
        assert!(stimuli.reach(&machine, "end".into()).is_err(), "a point past the schedule is refused");
    }

    #[test]
    fn a_schedule_needs_points_in_tick_order() {
        assert!(TickSchedule::<String>::parse(br#"{"points":[]}"#).is_err());
        assert!(TickSchedule::<String>::parse(br#"{"points":[{"stimulus":"a","tick":5},{"stimulus":"b","tick":4}]}"#).is_err());
        assert!(TickSchedule::<String>::parse(br#"{"points":[{"stimulus":"a","tick":5},{"stimulus":"b","tick":5}]}"#).is_ok());
    }

    #[test]
    fn widening_delays_short_gaps_after_a_release_and_everything_after_them() {
        let plan = [("press", 0), ("release", 1_000), ("press", 1_100), ("release", 3_000), ("press", 4_000), ("release", 5_000), ("end", 5_200)];
        let widened = schedule(&plan).widened(500, |stimulus| stimulus == "release").unwrap();
        assert_eq!(widened, schedule(&[("press", 0), ("release", 1_000), ("press", 1_500), ("release", 3_400), ("press", 4_400),
            ("release", 5_400), ("end", 5_900)]));
        assert_eq!(TickSchedule::<String>::parse(&serde_json::to_vec(&widened).unwrap()).unwrap(), widened);
        assert_eq!(schedule(&plan).widened(0, |_| true).unwrap(), schedule(&plan));
    }

    #[test]
    fn widened_and_shifted_schedule_endpoints_never_wrap() {
        let max = u64::MAX;
        assert!(schedule(&[("open", max - 1), ("next", max)]).widened(2, |s| s == "open").is_err());
        assert!(schedule(&[("open", 0), ("next", 1), ("end", max)]).widened(2, |s| s == "open").is_err());
        // No next point means no required gap, even at the maximum tick.
        assert_eq!(schedule(&[("end", max)]).widened(1, |_| true).unwrap(), schedule(&[("end", max)]));
        let origin = Origin { board_tick: 10, instructions: 0 };
        let shift = PhaseShift::new(2, 3).unwrap();
        let shifted = Stimuli::new(Timing::BoardTicks(schedule(&[("end", max - 1)])), origin).with_phase_shift(shift).unwrap();
        assert!(shifted.deadline_at(0, 1).is_err());
        let mut shifted = shifted;
        assert!(shifted.reach_at(max, 1, "end".into()).is_err());
        let absolute_overflow = Stimuli::new(Timing::BoardTicks(schedule(&[("end", max - 2)])), origin).with_phase_shift(shift).unwrap();
        assert!(absolute_overflow.deadline_at(0, 1).is_err());
    }

    #[test]
    fn a_board_schedule_offsets_absolute_due_ticks_without_rearming_or_accumulating() {
        let origin = Origin { board_tick: 100, instructions: 0 };
        let shift = PhaseShift::new(15, 40).unwrap();
        let plan = schedule(&[("first", 0), ("second", 10)]);
        let mut stimuli = Stimuli::new(Timing::BoardTicks(plan), origin).with_phase_shift(shift).unwrap();
        assert_eq!(stimuli.phase_deadline_at(100).unwrap(), None);
        assert_eq!(stimuli.deadline_at(0, 1).unwrap(), Deadline::board_tick(115));
        assert!(stimuli.reach_at(114, 1, "first".into()).is_err());
        stimuli.reach_at(115, 2, "first".into()).unwrap();
        assert_eq!(stimuli.deadline_at(2, 1).unwrap(), Deadline::board_tick(125));
        stimuli.reach_at(125, 3, "second".into()).unwrap();
        stimuli.require_complete().unwrap();
        let points = stimuli.receipt().points;
        assert_eq!(points.iter().map(|p| p.phase_due_tick).collect::<Vec<_>>(), [Some(TickOrdinal(0)), Some(TickOrdinal(10))]);
        assert_eq!(points.iter().map(|p| p.tick).collect::<Vec<_>>(), [TickOrdinal(15), TickOrdinal(25)]);
        validate_reached_phases(StimulusClock::BoardTicks, Some(shift), points).unwrap();
        assert!(validate_reached_phases(StimulusClock::GuestEvent, Some(shift), points).is_err());
    }

    #[test]
    fn a_dependent_phase_must_be_armed_once_and_reached_at_its_own_deadline() {
        for timing in [Timing::Instructions, Timing::GuestEvent] {
            let origin = Origin { board_tick: 100, instructions: 0 };
            let shift = PhaseShift::new(15, 40).unwrap();
            let mut stimuli = Stimuli::<String>::new(timing, origin).with_phase_shift(shift).unwrap();
            assert!(stimuli.reach_at(200, 1, "early".into()).is_err());
            assert_eq!(stimuli.phase_deadline_at(200).unwrap(), Some(Deadline::board_tick(215)));
            assert!(stimuli.phase_deadline_at(205).is_err());
            assert!(stimuli.reach_at(214, 2, "early".into()).is_err());
            assert!(stimuli.require_complete().is_err());
            stimuli.reach_at(215, 3, "first".into()).unwrap();
            assert!(stimuli.reach_at(215, 3, "reused".into()).is_err());
            assert_eq!(stimuli.phase_deadline_at(270).unwrap(), Some(Deadline::board_tick(285)));
            stimuli.reach_at(285, 4, "second".into()).unwrap();
            stimuli.require_complete().unwrap();
            let clock = stimuli.clock();
            let points = stimuli.receipt().points;
            assert_eq!(points.iter().map(|p| p.phase_due_tick).collect::<Vec<_>>(), [Some(TickOrdinal(100)), Some(TickOrdinal(170))]);
            assert_eq!(points.iter().map(|p| p.tick).collect::<Vec<_>>(), [TickOrdinal(115), TickOrdinal(185)]);
            validate_reached_phases(clock, Some(shift), points).unwrap();
            let mut invalid = points.to_vec();
            invalid[1].phase_due_tick = None;
            assert!(validate_reached_phases(clock, Some(shift), &invalid).is_err());
            invalid[1].phase_due_tick = Some(TickOrdinal(100));
            invalid[1].tick = TickOrdinal(115);
            assert!(validate_reached_phases(clock, Some(shift), &invalid).is_err());
            assert!(stimuli.phase_deadline_at(u64::MAX).is_err());
            assert!(stimuli.phase_deadline_at(400).is_ok());
            assert!(stimuli.reach_at(416, 5, "late".into()).is_err());
            assert!(stimuli.require_complete().is_err());
        }
        let mut unshifted = Stimuli::<String>::new(Timing::GuestEvent, Origin { board_tick: 0, instructions: 0 });
        unshifted.reach_at(0, 0, "first".into()).unwrap();
        assert!(unshifted.with_phase_shift(PhaseShift::new(1, 2).unwrap()).is_err());
    }

    fn run_to(machine: &mut Machine, deadline: Deadline) {
        while !deadline.reached(machine) {
            deadline.run(machine, u64::MAX);
            machine.require_running().unwrap();
        }
    }

    /// Fires `stimulus` once `budget` instructions have run, then under the phase shift.
    fn fire_shifted(machine: &mut Machine, stimuli: &mut Stimuli<String>, budget: u64, stimulus: &str) {
        run_to(machine, stimuli.deadline(machine, budget).unwrap());
        if let Some(deadline) = stimuli.phase_deadline(machine).unwrap() { run_to(machine, deadline); }
        stimuli.reach(machine, stimulus.into()).unwrap();
    }

    #[test]
    fn a_phase_shift_delays_each_board_tick_point_by_its_ticks() {
        let mut machine = machine_with_code(&[SPIN]);
        let mut stimuli = Stimuli::board_ticks(&machine, schedule(&[("press", 0), ("release", 1_000)]))
            .with_phase_shift(PhaseShift::new(300, 400).unwrap()).unwrap();
        assert!(stimuli.reach(&machine, "press".into()).is_err(), "the unshifted tick is refused");
        for stimulus in ["press", "release"] { fire_shifted(&mut machine, &mut stimuli, 0, stimulus); }
        assert_eq!(ticks(&stimuli), [300, 1_300]);
        let receipt = serde_json::to_value(stimuli.receipt()).unwrap();
        assert_eq!(receipt["phase_shift"], serde_json::json!({"ticks": 300, "period": 400}));
    }

    #[test]
    fn a_phase_shift_delays_each_instruction_clock_point_after_its_budget() {
        let mut machine = machine_with_code(&[SPIN]);
        let mut stimuli = Stimuli::instructions(&machine).with_phase_shift(PhaseShift::new(500, 1_000).unwrap()).unwrap();
        for (stimulus, budget) in [("press", 0), ("release", 24_000)] { fire_shifted(&mut machine, &mut stimuli, budget, stimulus); }
        assert_eq!(ticks(&stimuli), [500, 2_000]);
    }

    #[test]
    fn an_unshifted_run_records_no_phase_shift() {
        let machine = machine_with_code(&[SPIN]);
        let mut stimuli = Stimuli::<String>::instructions(&machine);
        assert_eq!(stimuli.phase_deadline(&machine).unwrap(), None);
        assert!(serde_json::to_value(stimuli.receipt()).unwrap().get("phase_shift").is_none());
    }

    #[test]
    fn a_phase_shift_is_part_of_one_period() {
        assert!(PhaseShift::new(0, 400).is_err());
        assert!(PhaseShift::new(400, 400).is_err());
        assert!(PhaseShift::new(399, 400).is_ok());
        assert!(serde_json::from_str::<PhaseShift>(r#"{"ticks":500,"period":400}"#).is_err());
        assert_eq!(serde_json::from_str::<PhaseShift>(r#"{"ticks":150,"period":400}"#).unwrap(), PhaseShift::new(150, 400).unwrap());
    }

    /// An event that occurs after `at` wait steps.
    struct Countdown { at: u32, steps: u32 }

    impl GuestEvent for Countdown {
        type Event = u32;
        fn occurred(&mut self) -> Result<Option<u32>, String> { Ok((self.steps >= self.at).then_some(self.steps)) }
        fn wait(&mut self) -> Result<(), String> {
            self.steps += 1;
            Ok(())
        }
    }

    #[test]
    fn a_guest_event_point_waits_until_its_event() {
        let mut source = Countdown { at: 3, steps: 0 };
        assert_eq!(await_event(&mut source, 8), Ok(EventWait { waits: 3, event: Some(3) }));
        assert_eq!(await_event(&mut source, 8), Ok(EventWait { waits: 0, event: Some(3) }));
    }

    #[test]
    fn a_guest_event_wait_ends_without_an_event_at_its_limit() {
        let mut source = Countdown { at: 10, steps: 0 };
        assert_eq!(await_event(&mut source, 4), Ok(EventWait { waits: 4, event: None }));
        assert_eq!(source.steps, 4);
    }

    #[test]
    fn a_required_guest_event_distinguishes_a_final_poll_from_timeout() {
        let mut final_poll = Countdown { at: 4, steps: 0 };
        let mut timeout = Countdown { at: 5, steps: 0 };
        assert_eq!(await_event(&mut final_poll, 4).unwrap().require(), Ok((4, 4)));
        assert!(await_event(&mut timeout, 4).unwrap().require().is_err());
    }

    #[test]
    fn a_guest_event_clock_records_its_points_where_they_fire() {
        let mut machine = machine_with_code(&[SPIN]);
        let mut stimuli = Stimuli::guest_events(&machine).with_phase_shift(PhaseShift::new(100, 400).unwrap()).unwrap();
        for (stimulus, budget) in [("press", 2_400), ("release", 2_400)] { fire_shifted(&mut machine, &mut stimuli, budget, stimulus); }
        assert_eq!(ticks(&stimuli), [200, 400]);
        assert_eq!(serde_json::to_value(stimuli.receipt()).unwrap()["clock"], "guest-event");
    }
}
