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

/// The wait steps a successfully reached guest-event point took.
#[derive(Debug, Eq, PartialEq)]
pub struct EventWait<E> { waits: u32, event: E }

impl<E> EventWait<E> {
    pub fn waits(&self) -> u32 { self.waits }
    pub fn event(&self) -> &E { &self.event }
}

/// Waits at most `limit` steps for the role's guest event.
pub fn await_event<R: GuestEvent>(source: &mut R, limit: u32) -> Result<EventWait<R::Event>, String> {
    let mut waits = 0;
    loop {
        if let Some(event) = source.occurred()? { return Ok(EventWait { waits, event }); }
        if waits == limit { return Err(format!("guest event not observed after {limit} wait steps")); }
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
    pub fn widened(self, gap: u64, opens: impl Fn(&S) -> bool) -> Self {
        let mut shift = 0;
        let mut floor: Option<u64> = None;
        Self(self.0.into_iter().map(|point| {
            let scheduled = point.tick.0 + shift;
            let tick = floor.map_or(scheduled, |floor| scheduled.max(floor));
            shift += tick - scheduled;
            floor = opens(&point.stimulus).then_some(tick + gap);
            ScheduledPoint { stimulus: point.stimulus, tick: TickOrdinal(tick) }
        }).collect())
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
    /// The unshifted due tick, where a phase shift applies.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_tick: Option<TickOrdinal>,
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
    due: Option<TickOrdinal>,
}

impl<S: Clone + Debug + PartialEq> Stimuli<S> {
    /// The instruction clock, counting from the machine's current state.
    pub fn instructions(machine: &Machine) -> Self {
        Self { timing: Timing::Instructions, origin: origin(machine), reached: Vec::new(), phase_shift: None, due: None }
    }

    /// The board-tick clock, counting from the machine's current state.
    pub fn board_ticks(machine: &Machine, schedule: TickSchedule<S>) -> Self {
        Self { timing: Timing::BoardTicks(schedule), origin: origin(machine), reached: Vec::new(), phase_shift: None, due: None }
    }

    /// The guest-event clock, counting from the machine's current state.
    pub fn guest_events(machine: &Machine) -> Self {
        Self { timing: Timing::GuestEvent, origin: origin(machine), reached: Vec::new(), phase_shift: None, due: None }
    }

    pub fn with_phase_shift(self, phase_shift: PhaseShift) -> Self { Self { phase_shift: Some(phase_shift), ..self } }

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
        match &self.timing {
            Timing::Instructions | Timing::GuestEvent => machine.instructions().checked_add(budget).map(Deadline::instructions)
                .ok_or_else(|| "instruction deadline overflows".into()),
            Timing::BoardTicks(TickSchedule(points)) => {
                let point = points.get(self.reached.len()).ok_or("the tick schedule has no point left")?;
                self.origin.board_tick.checked_add(point.tick.0).and_then(|tick| tick.checked_add(self.shift_ticks()))
                    .map(Deadline::board_tick).ok_or_else(|| "board tick deadline overflows".into())
            }
        }
    }

    /// Marks an instruction-clock point due and returns its shifted deadline, if any.
    pub fn phase_deadline(&mut self, machine: &Machine) -> Result<Option<Deadline>, String> {
        match self.timing {
            Timing::GuestEvent => Err("guest-event point requires a successful event wait".into()),
            Timing::BoardTicks(_) => Ok(None),
            Timing::Instructions => self.mark_due(machine),
        }
    }

    /// Marks a guest-event point due, consuming evidence that its anchor occurred.
    pub fn event_deadline<E>(&mut self, machine: &Machine, _wait: EventWait<E>) -> Result<Option<Deadline>, String> {
        if !matches!(self.timing, Timing::GuestEvent) { return Err("event deadline requires a guest-event clock".into()); }
        self.mark_due(machine)
    }

    /// A replayed stimulus must still have observed its event, and meet the reference deadline.
    pub fn replay_event_deadline<E>(&mut self, machine: &Machine, _wait: EventWait<E>, due: TickOrdinal) -> Result<Deadline, String> {
        if !matches!(self.timing, Timing::GuestEvent) { return Err("event deadline requires a guest-event clock".into()); }
        if self.due.is_some() { return Err("the pending stimulus has not fired".into()); }
        let tick = self.origin.board_tick.checked_add(due.0).and_then(|tick| tick.checked_add(self.shift_ticks()))
            .ok_or("phase deadline overflows")?;
        if tick < machine.session.board.now() { return Err("guest event missed its replay deadline".into()); }
        self.due = Some(due);
        Ok(Deadline::board_tick(tick))
    }

    fn mark_due(&mut self, machine: &Machine) -> Result<Option<Deadline>, String> {
        if self.due.is_some() { return Err("the pending stimulus has not fired".into()); }
        self.due = Some(self.tick(machine));
        self.phase_shift.map(|shift| machine.session.board.now().checked_add(shift.ticks)
            .map(Deadline::board_tick).ok_or_else(|| "phase deadline overflows".into())).transpose()
    }

    fn shift_ticks(&self) -> u64 { self.phase_shift.map_or(0, PhaseShift::ticks) }

    /// Records the next point at the machine's current state. On the board-tick clock it must be
    /// the scheduled stimulus at its scheduled tick plus any phase shift.
    pub fn reach(&mut self, machine: &Machine, stimulus: S) -> Result<(), String> {
        let tick = self.tick(machine);
        let due = if let Timing::BoardTicks(TickSchedule(points)) = &self.timing {
            let index = self.reached.len();
            let point = points.get(index).ok_or_else(|| format!("point {index} ({stimulus:?}) is past the tick schedule"))?;
            if point.stimulus != stimulus {
                return Err(format!("point {index}: the schedule fires {:?}, the scenario {stimulus:?}", point.stimulus));
            }
            Some(point.tick)
        } else {
            if (self.phase_shift.is_some() || matches!(self.timing, Timing::GuestEvent)) && self.due.is_none() {
                return Err("the stimulus has no recorded due tick".into());
            }
            self.due
        };
        if let Some(due) = due {
            let target = due.0.checked_add(self.shift_ticks()).ok_or("phase deadline overflows")?;
            if target != tick.0 {
                return Err(format!("point {} ({stimulus:?}) is at tick {} instead of {target}", self.reached.len(), tick.0));
            }
        }
        self.due = None;
        self.reached.push(ReachedPoint { stimulus, tick, instructions: machine.instructions(), due_tick: self.phase_shift.and(due) });
        Ok(())
    }

    /// Fails when a board-tick run left scheduled points unreached.
    pub fn require_complete(&self) -> Result<(), String> {
        match &self.timing {
            _ if self.due.is_some() => Err("a due stimulus did not fire".into()),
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
        let widened = schedule(&plan).widened(500, |stimulus| stimulus == "release");
        assert_eq!(widened, schedule(&[("press", 0), ("release", 1_000), ("press", 1_500), ("release", 3_400), ("press", 4_400),
            ("release", 5_400), ("end", 5_900)]));
        assert_eq!(TickSchedule::<String>::parse(&serde_json::to_vec(&widened).unwrap()).unwrap(), widened);
        assert_eq!(schedule(&plan).widened(0, |_| true), schedule(&plan));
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
            .with_phase_shift(PhaseShift::new(300, 400).unwrap());
        assert!(stimuli.reach(&machine, "press".into()).is_err(), "the unshifted tick is refused");
        for stimulus in ["press", "release"] { fire_shifted(&mut machine, &mut stimuli, 0, stimulus); }
        assert_eq!(ticks(&stimuli), [300, 1_300]);
        let receipt = serde_json::to_value(stimuli.receipt()).unwrap();
        assert_eq!(receipt["phase_shift"], serde_json::json!({"ticks": 300, "period": 400}));
    }

    #[test]
    fn a_phase_shift_delays_each_instruction_clock_point_after_its_budget() {
        let mut machine = machine_with_code(&[SPIN]);
        let mut stimuli = Stimuli::instructions(&machine).with_phase_shift(PhaseShift::new(500, 1_000).unwrap());
        for (stimulus, budget) in [("press", 0), ("release", 24_000)] { fire_shifted(&mut machine, &mut stimuli, budget, stimulus); }
        assert_eq!(ticks(&stimuli), [500, 2_000]);
    }

    #[test]
    fn a_shifted_instruction_point_requires_its_due_tick_and_exact_deadline() {
        let mut machine = machine_with_code(&[SPIN]);
        let start = machine.session.board.now();
        let mut stimuli = Stimuli::instructions(&machine).with_phase_shift(PhaseShift::new(100, 400).unwrap());
        assert!(stimuli.reach(&machine, "press".to_owned()).is_err());
        let deadline = stimuli.phase_deadline(&machine).unwrap().unwrap();
        assert!(stimuli.reach(&machine, "press".into()).is_err());
        assert!(stimuli.phase_deadline(&machine).is_err());
        run_to(&mut machine, deadline);
        stimuli.reach(&machine, "press".into()).unwrap();
        let point = &stimuli.receipt().points[0];
        assert_eq!(point.due_tick, Some(TickOrdinal(0)));
        assert_eq!(point.tick, TickOrdinal(100));

        stimuli.phase_deadline(&machine).unwrap();
        run_to(&mut machine, Deadline::board_tick(start + 201));
        assert!(stimuli.reach(&machine, "release".into()).is_err());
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
        assert_eq!(await_event(&mut source, 8), Ok(EventWait { waits: 3, event: 3 }));
        assert_eq!(await_event(&mut source, 8), Ok(EventWait { waits: 0, event: 3 }));
    }

    #[test]
    fn a_guest_event_wait_fails_at_its_limit() {
        let mut source = Countdown { at: 4, steps: 0 };
        assert_eq!(await_event(&mut source, 4), Ok(EventWait { waits: 4, event: 4 }));
        let mut source = Countdown { at: 5, steps: 0 };
        assert!(await_event(&mut source, 4).is_err());
        assert_eq!(source.steps, 4);
    }

    #[test]
    fn a_replay_anchor_must_arrive_by_its_shifted_reference_deadline() {
        let mut machine = machine_with_code(&[SPIN]);
        let start = machine.session.board.now();
        let mut stimuli = Stimuli::guest_events(&machine).with_phase_shift(PhaseShift::new(100, 400).unwrap());
        let event = || await_event(&mut Countdown { at: 0, steps: 0 }, 0).unwrap();
        run_to(&mut machine, Deadline::board_tick(start + 399));
        let deadline = stimuli.replay_event_deadline(&machine, event(), TickOrdinal(300)).unwrap();
        assert!(stimuli.reach(&machine, "press".to_owned()).is_err());
        run_to(&mut machine, deadline);
        stimuli.reach(&machine, "press".into()).unwrap();
        assert_eq!(ticks(&stimuli), [400]);
        run_to(&mut machine, Deadline::board_tick(start + 501));
        assert!(stimuli.replay_event_deadline(&machine, event(), TickOrdinal(400)).is_err());
    }

    #[test]
    fn a_guest_event_clock_records_its_points_where_they_fire() {
        let mut machine = machine_with_code(&[SPIN]);
        let mut stimuli = Stimuli::guest_events(&machine).with_phase_shift(PhaseShift::new(100, 400).unwrap());
        for stimulus in ["press", "release"] {
            let mut source = Countdown { at: 0, steps: 0 };
            let deadline = stimuli.deadline(&machine, 2_400).unwrap();
            run_to(&mut machine, deadline);
            assert!(stimuli.reach(&machine, stimulus.into()).is_err());
            let deadline = stimuli.event_deadline(&machine, await_event(&mut source, 0).unwrap()).unwrap().unwrap();
            assert!(stimuli.reach(&machine, stimulus.into()).is_err());
            run_to(&mut machine, deadline);
            stimuli.reach(&machine, stimulus.into()).unwrap();
        }
        assert_eq!(ticks(&stimuli), [200, 400]);
        assert_eq!(serde_json::to_value(stimuli.receipt()).unwrap()["clock"], "guest-event");
    }
}
