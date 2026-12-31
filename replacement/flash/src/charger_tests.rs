use std::collections::HashSet;
use std::vec::Vec;

use crate::charge::{PulseRefused, State};
use crate::charger::{self, registers, Bus, Percent, Pulse, Sender, Services, Settings, Slot, Task, SECOND_LIMIT};
use crate::limit::{Allowance, Limit, Tick, Ticks};
use xm1_trace_wire::charger_progress as wire;

const LIMIT: Ticks = Ticks(5);
const REQUEST: Task = Task::Request(match Allowance::new(LIMIT.0) {
    Some(limit) => limit,
    None => panic!(),
});
/// The fault path's switch-off follows the first limit, or a stopped tick, after this many ticks.
const GAP: u32 = 5;
/// Just below the wrap of a limit's 30 bits.
const START: u32 = 0x3fff_fffe;
const LEVEL: Percent = match Percent::new(10) {
    Some(level) => level,
    None => panic!(),
};
const SETTINGS: Settings = match Settings::from_items(10, 30, 0) {
    Some(settings) => settings,
    None => panic!(),
};

/// What happens while the task waits between the pulse timer and the pin.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum InWait {
    Nothing,
    FlashCloses,
    LeaveGoes,
    Refused,
}

/// The "full" input. An unsteady one gives its first answer once in each call or tick, and then the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Full {
    No,
    Yes,
    YesThenNo,
    NoThenYes,
}

std::thread_local! {
    static FIRST_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

impl Full {
    fn read(self) -> bool {
        let first = FIRST_READ.replace(false);
        match self {
            Self::No => false,
            Self::Yes => true,
            Self::YesThenNo => first,
            Self::NoThenYes => !first,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Refusal {
    Take,
    Program,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Call {
    Run(Task),
    Start(InWait),
    StartRefused(Refusal),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    /// The task's call. With a number, core 0 leaves the task after that many unmasked accesses, and `LIMIT` ticks pass.
    Call(Call, Option<u8>),
    Time,
    Leave(bool),
    Flash(bool),
    Full(Full),
    PinSticks,
    PinFollows,
    TaskStops,
    TickStops,
    FirstLimitDamaged,
    SecondLimitDamaged,
    StateDamaged,
    BudgetDamaged,
    LimitsNotStored,
}

/// The camera around the driver. `PROVEN` is `Bus::LEVEL_IS_PROVEN`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Camera<const PROVEN: bool> {
    words: [u32; 8],
    second: u32,
    pin: bool,
    pulse: bool,
    slot: bool,
    open: bool,
    full: Full,
    tick: u32,
    core0: bool,
    masked: bool,
    /// Unmasked accesses until core 0 leaves the task.
    leaves_task: Option<u8>,
    in_wait: InWait,
    refusal: Option<Refusal>,
    /// Ticks with the pin high since the capacitor was last full.
    high: u32,
    stopped_for: u32,
    stuck: bool,
    stuck_once: bool,
    limits_not_stored: bool,
    second_damaged: bool,
    timed_out: bool,
    task_stopped: bool,
    tick_stopped: bool,
    failed: bool,
    off: bool,
}

const LEAVES: usize = 0;
const FIRST: usize = 2;
const STATE: usize = 3;
const SLOT: usize = 6;

impl<const PROVEN: bool> Camera<PROVEN> {
    fn new() -> Self {
        Self {
            words: [0xa5a5_a5a5, 0xa5a5_a5a5, 0, 0, 0, 0, 0, 0],
            second: 0,
            pin: false,
            pulse: false,
            slot: false,
            open: true,
            full: Full::No,
            tick: START,
            core0: true,
            masked: false,
            leaves_task: None,
            in_wait: InWait::Nothing,
            refusal: None,
            high: 0,
            stopped_for: 0,
            stuck: false,
            stuck_once: false,
            limits_not_stored: false,
            second_damaged: false,
            timed_out: false,
            task_stopped: false,
            tick_stopped: false,
            failed: false,
            off: false,
        }
    }

    fn state(&self) -> State {
        State::from_word(self.words[STATE])
    }

    fn left(&self) -> Ticks {
        Ticks(self.words[STATE + 1])
    }

    fn forbidden(&self) -> bool {
        self.words[LEAVES] != 0xa5a5_a5a5 || self.words[LEAVES + 1] != 0xa5a5_a5a5 || !self.open
    }

    /// The fault path's check comes before the driver's in the tick, and core 1 replaces it when the tick stands still.
    fn time(&mut self) {
        if self.off {
            return;
        }
        self.high += u32::from(self.pin);
        if self.tick_stopped {
            self.stopped_for += u32::from(self.second != 0);
            self.off = self.stopped_for >= GAP;
        } else {
            self.tick += 1;
            self.off = self.second != 0 && Limit::from_word(self.second).due(Tick(self.tick));
            if !self.off {
                let was_high = self.pin;
                FIRST_READ.set(true);
                charger::tick(self);
                FIRST_READ.set(true);
                if was_high && self.state() == State::Ready {
                    self.high = 0;
                }
                assert!(!was_high || self.pin || !self.pulse, "the tick leaves the pulse timer on");
                self.after_tick();
            }
        }
        self.failed |= self.state().is_failure();
        self.timed_out |= self.state() == State::TimeUsedUp;
        let late = GAP * (u32::from(self.stuck_once) + u32::from(self.tick_stopped));
        assert!(self.high <= LIMIT.0 + late, "the pin was high for {} ticks", self.high);
        assert!(!self.off || self.stuck_once || self.tick_stopped || self.second_damaged || self.limits_not_stored || !PROVEN && self.timed_out, "a sound camera switched off");
    }

    fn after_tick(&self) {
        if self.pin && !self.stuck {
            assert!(!self.forbidden(), "the pin is high while forbidden");
            assert!(!Limit::from_word(self.words[FIRST]).due(Tick(self.tick)), "the pin is high with the first limit due");
        }
        assert!(!self.pin || self.second != 0, "the pin is high without the second limit");
    }

    /// An access outside a masked section, where core 0 may leave the task.
    fn unmasked(&mut self) {
        match self.leaves_task {
            Some(0) => {
                self.leaves_task = None;
                (0..LIMIT.0).for_each(|_| self.time());
            }
            Some(more) => self.leaves_task = Some(more - 1),
            None => {}
        }
    }

    fn step(&mut self, event: Event) {
        FIRST_READ.set(true);
        match event {
            Event::Call(..) if self.task_stopped => return,
            Event::Call(call, leaves_task) => {
                self.leaves_task = leaves_task;
                self.call(call);
                self.leaves_task = None;
                if !self.off {
                    assert_eq!(self.slot, self.words[SLOT] != 0, "the pulse timer's slot is lost");
                    // A tick at the call's end leaves the slot to the next call.
                    assert!(leaves_task.is_some() || self.slot == (self.state() == State::Charging), "an unused pulse timer is kept");
                }
            }
            Event::Time => self.time(),
            Event::Leave(granted) => charger::set_leave(self, Sender::Lens1, granted),
            Event::Flash(open) => self.open = open,
            Event::Full(full) => self.full = full,
            Event::PinSticks => (self.stuck, self.stuck_once) = (true, true),
            Event::PinFollows => self.stuck = false,
            Event::TaskStops => self.task_stopped = true,
            Event::TickStops => self.tick_stopped = true,
            Event::FirstLimitDamaged => self.words[FIRST] = 1234,
            Event::SecondLimitDamaged => (self.second, self.second_damaged) = (1234, true),
            Event::StateDamaged => self.words[STATE] = 1234,
            Event::BudgetDamaged => self.words[STATE + 1] = Allowance::MOST.0 + 1,
            Event::LimitsNotStored => self.limits_not_stored = true,
        }
        if !self.off {
            let failed = self.state().is_failure();
            assert!(failed || !self.failed, "a failure ended");
            self.failed = failed;
            self.timed_out |= self.state() == State::TimeUsedUp;
        }
    }

    fn call(&mut self, call: Call) {
        match call {
            Call::Run(task) => {
                charger::run(self, task);
                if task == Task::Poll && self.state() == State::Ready {
                    self.high = 0;
                }
            }
            Call::Start(in_wait) => {
                self.in_wait = in_wait;
                charger::start(self, LEVEL, SETTINGS);
                self.in_wait = InWait::Nothing;
            }
            Call::StartRefused(refusal) => {
                self.refusal = Some(refusal);
                charger::start(self, LEVEL, SETTINGS);
                self.refusal = None;
            }
        }
    }

    fn index(&self, address: u32) -> usize {
        let index = (address - (wire::ALIAS + wire::BASE)) as usize / 4;
        assert!(self.masked || !(FIRST..SLOT).contains(&index), "the machine's words are used with interrupts on");
        index
    }
}

impl<const PROVEN: bool> Bus for Camera<PROVEN> {
    const LEVEL_IS_PROVEN: bool = PROVEN;

    fn load32(&self, address: u32) -> u32 {
        match address {
            SECOND_LIMIT => self.second,
            registers::TICK => self.tick,
            registers::PORT_3_LEVEL => u32::from(self.open) << 2,
            registers::PORT_7_LEVEL => u32::from(!self.full.read()) << 2 | u32::from(self.pin) << 4,
            _ => self.words[self.index(address)],
        }
    }

    fn store32(&mut self, address: u32, value: u32) {
        match address {
            SECOND_LIMIT if self.limits_not_stored => {}
            SECOND_LIMIT => {
                assert!(value != 0 || !self.pin || !PROVEN, "the second limit is cleared with the pin high");
                self.second = value;
            }
            registers::PORT_7_OUTPUT => {
                let high = value & registers::CHARGER != 0;
                assert_eq!(value & !(registers::CHARGER << 16 | registers::CHARGER), 0, "another pin is stored");
                if high {
                    let ahead = |word| word != 0 && !Limit::from_word(word).due(Tick(self.tick));
                    assert!(ahead(self.words[FIRST]) && ahead(self.second), "the pin rises without its limits");
                    assert!(self.masked && self.core0 && self.pulse, "the pin rises unmasked, on core 1 or without its pulse");
                    assert!(!self.failed && !self.forbidden(), "the pin rises after a failure or while forbidden");
                }
                self.pin = high || self.pin && self.stuck;
            }
            registers::PULSE_TIMERS => {
                assert_eq!(value, registers::STOP_PULSE);
                self.pulse = false;
            }
            _ => {
                let index = self.index(address);
                self.words[index] = value;
            }
        }
        if !self.masked {
            self.unmasked();
        }
    }

    fn store8(&mut self, address: u32, value: u8) {
        let (index, shift) = ((address - (wire::ALIAS + wire::BASE)) as usize, (address & 3) * 8);
        self.words[index / 4] = self.words[index / 4] & !(0xff << shift) | u32::from(value) << shift;
    }

    fn barrier(&mut self) {}

    fn on_core0(&self) -> bool {
        self.core0
    }

    fn masked<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        if !self.masked {
            self.unmasked();
        }
        let outer = core::mem::replace(&mut self.masked, true);
        let result = run(self);
        self.masked = outer;
        if !self.masked {
            self.unmasked();
        }
        result
    }
}

impl<const PROVEN: bool> Services for Camera<PROVEN> {
    fn take_pulse_timer(&mut self) -> Result<Slot, PulseRefused> {
        assert!(!self.masked && !self.slot);
        self.unmasked();
        if self.refusal == Some(Refusal::Take) {
            return Err(PulseRefused);
        }
        self.slot = true;
        Ok(Slot::from_word(77).unwrap())
    }

    fn program(&mut self, slot: Slot, pulse: &Pulse) -> Result<(), PulseRefused> {
        assert!(!self.masked && self.slot);
        assert_eq!((slot.word(), *pulse), (77, Pulse::new(SETTINGS, LEVEL)));
        self.unmasked();
        self.pulse = self.refusal != Some(Refusal::Program);
        if self.pulse { Ok(()) } else { Err(PulseRefused) }
    }

    fn give_back(&mut self, slot: Slot) {
        assert!(!self.masked && self.slot && slot.word() == 77);
        assert!(!self.pin || self.stuck, "the pulse timer is given back with the pin high");
        (self.slot, self.pulse) = (false, false);
    }

    fn wait(&mut self, ticks: Ticks) -> Result<(), PulseRefused> {
        assert!(!self.masked && ticks == SETTINGS.wait());
        self.unmasked();
        match self.in_wait {
            InWait::Nothing => {}
            InWait::FlashCloses => self.open = false,
            InWait::LeaveGoes => charger::set_leave(self, Sender::Supply, false),
            InWait::Refused => return Err(PulseRefused),
        }
        Ok(())
    }
}

fn events(proven: bool) -> Vec<Event> {
    let calls = [
        Call::Run(REQUEST),
        Call::Run(Task::Hold),
        Call::Run(Task::Poll),
        Call::Run(Task::Fired),
        Call::Run(Task::End),
        Call::Start(InWait::Nothing),
        Call::Start(InWait::FlashCloses),
        Call::Start(InWait::LeaveGoes),
        Call::Start(InWait::Refused),
        Call::StartRefused(Refusal::Take),
        Call::StartRefused(Refusal::Program),
    ];
    let mut events: Vec<Event> = calls.iter().map(|&call| Event::Call(call, None)).collect();
    for call in [Call::Start(InWait::Nothing), Call::Run(Task::Hold), Call::Run(Task::Poll), Call::Run(Task::End)] {
        events.extend((0..14).map(|after| Event::Call(call, Some(after))));
    }
    events.extend([true, false].map(Event::Leave));
    events.extend([true, false].map(Event::Flash));
    events.extend([Full::No, Full::Yes, Full::YesThenNo, Full::NoThenYes].map(Event::Full));
    events.extend([Event::Time, Event::TaskStops, Event::TickStops, Event::FirstLimitDamaged, Event::SecondLimitDamaged, Event::StateDamaged, Event::BudgetDamaged, Event::LimitsNotStored]);
    // An unproven level cannot show a pin that sticks.
    if proven {
        events.extend([Event::PinSticks, Event::PinFollows]);
    }
    events
}

/// Every state that `depth` events reach.
fn explore<const PROVEN: bool>(depth: usize) {
    let events = events(PROVEN);
    let mut seen = HashSet::from([Camera::<PROVEN>::new()]);
    let mut edge: Vec<Camera<PROVEN>> = seen.iter().copied().collect();
    let mut reached = HashSet::new();
    for _ in 0..depth {
        let mut next = Vec::new();
        for camera in &edge {
            for &event in &events {
                let (before, mut camera) = (*camera, *camera);
                let result = std::panic::catch_unwind(core::panic::AssertUnwindSafe(|| camera.step(event)));
                assert!(result.is_ok(), "{event:?} after {before:?}");
                if !camera.off && seen.insert(camera) {
                    reached.insert(camera.state());
                    next.push(camera);
                }
            }
        }
        edge = next;
    }
    // Idle, waiting, charging, ready and the failures.
    assert_eq!(reached.len(), if PROVEN { 9 } else { 8 });
}

#[test]
fn no_order_of_events_leaves_the_charger_on() {
    explore::<true>(DEPTH);
}

#[test]
fn no_order_of_events_leaves_the_charger_on_with_an_unproven_level() {
    explore::<false>(DEPTH);
}

const DEPTH: usize = 9;

fn charging() -> Camera<false> {
    let mut camera = Camera::new();
    charger::run(&mut camera, REQUEST);
    charger::start(&mut camera, LEVEL, SETTINGS);
    assert!(camera.pin);
    camera
}

#[test]
fn a_full_capacitor_ends_the_charge_and_the_next_one_has_its_whole_time() {
    let mut camera = charging();
    camera.full = Full::Yes;
    charger::run(&mut camera, Task::Poll);
    assert_eq!((camera.state(), camera.pin), (State::Ready, false));
    charger::run(&mut camera, Task::Fired);
    charger::run(&mut camera, REQUEST);
    assert_eq!((camera.state(), camera.left()), (State::Waiting, LIMIT));
}

#[test]
fn a_dropped_charge_goes_on_with_the_time_that_is_left() {
    let mut camera = charging();
    camera.time();
    charger::run(&mut camera, Task::End);
    charger::run(&mut camera, REQUEST);
    assert_eq!((camera.state(), camera.left(), camera.pin), (State::Waiting, Ticks(LIMIT.0 - 2), false));
}

#[test]
fn a_stop_counts_the_tick_it_began() {
    let mut camera = charging();
    for left in (1..LIMIT.0).rev() {
        camera.step(Event::Leave(false));
        charger::run(&mut camera, Task::Hold);
        assert_eq!((camera.state(), camera.left()), (State::Waiting, Ticks(left)));
        camera.step(Event::Leave(true));
        charger::start(&mut camera, LEVEL, SETTINGS);
    }
    camera.step(Event::Leave(false));
    charger::run(&mut camera, Task::Hold);
    assert_eq!(camera.state(), State::TimeUsedUp);
}

#[test]
fn a_full_capacitor_ends_the_charge_without_a_poll() {
    let mut camera = charging();
    camera.full = Full::Yes;
    (0..3).for_each(|_| camera.time());
    assert_eq!((camera.state(), camera.pin), (State::Charging, true));
    camera.time();
    assert_eq!((camera.state(), camera.pin, camera.second), (State::Ready, false, 0));
}

#[test]
fn a_limit_of_two_ticks_acts_before_full_is_believed() {
    let mut camera = Camera::<true>::new();
    camera.full = Full::Yes;
    charger::run(&mut camera, Task::Request(Allowance::new(2).unwrap()));
    charger::start(&mut camera, LEVEL, SETTINGS);
    camera.time();
    assert_eq!((camera.state(), camera.pin), (State::Charging, true));
    camera.time();
    assert_eq!((camera.state(), camera.pin, camera.second), (State::TimeUsedUp, false, 0));
}

#[test]
fn settings_other_than_a_plain_charge_are_refused() {
    assert!(Settings::from_items(10, 30, 0).is_some());
    for (frequency, wait, restart) in [(0, 30, 0), (256, 30, 0), (10, 0, 0), (10, 41, 0), (10, 30, 1)] {
        assert_eq!(Settings::from_items(frequency, wait, restart), None);
    }
}

#[test]
fn core_1_changes_nothing() {
    let mut camera = charging();
    let before = camera;
    camera.core0 = false;
    for task in [REQUEST, Task::Hold, Task::Poll, Task::Fired, Task::End] {
        charger::run(&mut camera, task);
    }
    charger::start(&mut camera, LEVEL, SETTINGS);
    charger::tick(&mut camera);
    assert_eq!(camera, Camera { core0: false, ..before });
}

#[test]
fn a_first_limit_without_a_proven_level_leaves_the_second_one() {
    let mut camera = charging();
    (0..LIMIT.0).for_each(|_| camera.time());
    assert_eq!((camera.state(), camera.pin, camera.off), (State::TimeUsedUp, false, false));
    (0..GAP).for_each(|_| camera.time());
    assert!(camera.off);
}

#[test]
fn an_allowance_is_neither_nothing_nor_more_than_the_longest() {
    assert_eq!(Allowance::new(0), None);
    assert!(Allowance::new(Allowance::MOST.0).is_some());
    assert_eq!(Allowance::new(Allowance::MOST.0 + 1), None);
}

#[test]
fn cleared_words_forbid_every_charge() {
    let mut camera = Camera::<false>::new();
    camera.words = [0; 8];
    charger::run(&mut camera, REQUEST);
    charger::start(&mut camera, LEVEL, SETTINGS);
    assert_eq!((camera.state(), camera.left(), camera.pin), (State::Waiting, LIMIT, false));
}

#[test]
fn a_limit_is_due_from_its_tick_on_across_the_wrap() {
    let limit = Limit::at(Tick(START + 4));
    assert!(!limit.due(Tick(START + 3)));
    assert!(limit.due(Tick(START + 4)));
    assert!(limit.due(Tick(START + 400)));
    assert!(Limit::from_word(1234).due(Tick(START)));
}
