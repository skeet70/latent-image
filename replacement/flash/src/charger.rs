//! The charger's pin, its limits and its pulse timer. Stock: start `0x6b5b40`, stop `0x6b4e54`, full `0x6b53a0`.

use crate::charge::{Charge, Level, LimitRefused, Output, PulseRefused, State};
use crate::limit::{Allowance, Budget, Limit, Tick, Ticks};
use xm1_trace_wire::{charger_progress as wire, switch_off_progress as switch_off};

pub trait Bus {
    /// Whether a body run has shown that `PORT_7_LEVEL` follows pin 7.4 as an output.
    const LEVEL_IS_PROVEN: bool;

    fn load32(&self, address: u32) -> u32;
    fn store32(&mut self, address: u32, value: u32);
    fn store8(&mut self, address: u32, value: u8);
    /// Every earlier store has reached its target.
    fn barrier(&mut self);
    fn on_core0(&self) -> bool;
    /// Runs `run` with interrupts off on this core.
    fn masked<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R;
}

/// Stock's services, in task context with interrupts on.
pub trait Services {
    fn take_pulse_timer(&mut self) -> Result<Slot, PulseRefused>;
    fn program(&mut self, slot: Slot, pulse: &Pulse) -> Result<(), PulseRefused>;
    fn give_back(&mut self, slot: Slot);
    fn wait(&mut self, ticks: Ticks) -> Result<(), PulseRefused>;
}

/// Stock's handle of a taken pulse timer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Slot(core::num::NonZeroU32);

impl Slot {
    pub const fn from_word(word: u32) -> Option<Self> {
        match core::num::NonZeroU32::new(word) {
            Some(word) => Some(Self(word)),
            None => None,
        }
    }

    pub const fn word(self) -> u32 {
        self.0.get()
    }
}

/// The body's settings of the charge, from its configuration items.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    period: u32,
    wait: Ticks,
}

impl Settings {
    /// `frequency` is item `0x121a` in kHz, `wait` item `0x121b` in ticks, at most 40. `restart` is item `0x121d`: unless it is
    /// 0, stock starts the pulse again during a charge.
    pub const fn from_items(frequency: u32, wait: u32, restart: u32) -> Option<Self> {
        if frequency == 0 || frequency > 255 || wait == 0 || wait > 40 || restart != 0 {
            return None;
        }
        // The quotient by steps: the compiler's division routine does not fit beside this code.
        let (mut period, mut rest) = (0, 1000);
        while rest >= frequency {
            rest -= frequency;
            period += 1;
        }
        Some(Self { period, wait: Ticks(wait) })
    }

    pub const fn wait(self) -> Ticks {
        self.wait
    }
}

/// The charger's level in percent, 1 to 99. Stock's timer service refuses the pulse of 100.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Percent(u8);

impl Percent {
    pub const fn new(percent: u32) -> Option<Self> {
        if percent >= 1 && percent <= 99 { Some(Self(percent as u8)) } else { None }
    }
}

/// The pulse timer's period and the time to its edge, in stock's form: microseconds, unit 1, no callback.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Pulse {
    period: u32,
    edge: u32,
    unit: u32,
    level: u32,
    linked: u32,
}

impl Pulse {
    pub const fn new(settings: Settings, level: Percent) -> Self {
        // Stock's division by 100, `0x6b5c24..0x6b5c30`.
        let edge = ((100 - level.0 as u32) * settings.period) as u64 * 0x51eb_851f >> 37;
        Self { period: settings.period, edge: edge as u32, unit: 1, level: 0, linked: 0 }
    }
}

/// Each has one sender at a time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Sender {
    Supply,
    Recorder,
    Playback,
    Lens1,
    Lens2,
    Lens4,
    Lens40,
    Lens80,
}

impl Sender {
    pub const fn from_word(word: u32) -> Option<Self> {
        Some(match word {
            0 => Self::Supply,
            1 => Self::Recorder,
            2 => Self::Playback,
            3 => Self::Lens1,
            4 => Self::Lens2,
            5 => Self::Lens4,
            6 => Self::Lens40,
            7 => Self::Lens80,
            _ => return None,
        })
    }
}

const _: () = assert!(Sender::Lens80 as u32 + 1 == wire::SENDERS);

const ALL_LEAVE: u32 = 0x0101_0101 * wire::LEAVE as u32;

const fn word(offset: u32) -> u32 {
    wire::ALIAS + wire::BASE + offset
}

/// The charger's word of the fault path.
pub const SECOND_LIMIT: u32 = switch_off::ALIAS + switch_off::BASE + switch_off::ARMED + 4 * switch_off::CHARGER;

pub mod registers {
    const PORT_3: u32 = 0xfff8_90c0;
    const PORT_7: u32 = 0xfff8_91c0;
    /// The high half selects the pins, the low half has their values.
    pub const PORT_7_OUTPUT: u32 = PORT_7;
    pub const PORT_3_LEVEL: u32 = PORT_3 + 0x14;
    pub const PORT_7_LEVEL: u32 = PORT_7 + 0x14;
    pub const FLASH_OPEN: u32 = 1 << 2;
    pub const NOT_FULL: u32 = 1 << 2;
    pub const CHARGER: u32 = 1 << 4;
    pub const PULSE_TIMERS: u32 = 0xfffa_9000;
    /// Channel 3, stock's resource `0x14`.
    pub const STOP_PULSE: u32 = 1 << 19;
    pub const TICK: u32 = 0x400c_0800;
}

struct Charger<'a, B>(&'a mut B);

impl<B: Bus> Output for Charger<'_, B> {
    fn forbidden(&self) -> bool {
        self.0.load32(word(wire::LEAVES)) != ALL_LEAVE
            || self.0.load32(word(wire::LEAVES + 4)) != ALL_LEAVE
            || self.0.load32(registers::PORT_3_LEVEL) & registers::FLASH_OPEN == 0
    }

    fn is_full(&self) -> bool {
        self.0.load32(registers::PORT_7_LEVEL) & registers::NOT_FULL == 0
    }

    fn raise(&mut self, first: Limit, second: Limit) -> Result<(), LimitRefused> {
        // The fault path's word is another charge's while it is set.
        if self.0.load32(SECOND_LIMIT) != 0 {
            return Err(LimitRefused);
        }
        self.0.store32(word(wire::FIRST_LIMIT), first.word());
        self.0.store32(SECOND_LIMIT, second.word());
        self.0.barrier();
        if self.0.load32(word(wire::FIRST_LIMIT)) != first.word() || self.0.load32(SECOND_LIMIT) != second.word() {
            return Err(LimitRefused);
        }
        self.0.store32(registers::PORT_7_OUTPUT, registers::CHARGER << 16 | registers::CHARGER);
        Ok(())
    }

    fn lower(&mut self) {
        self.0.store32(registers::PORT_7_OUTPUT, registers::CHARGER << 16);
        self.0.store32(registers::PULSE_TIMERS, registers::STOP_PULSE);
        self.0.barrier();
    }

    fn level(&self) -> Level {
        if !B::LEVEL_IS_PROVEN {
            Level::Unproven
        } else if self.0.load32(registers::PORT_7_LEVEL) & registers::CHARGER == 0 {
            Level::Low
        } else {
            Level::High
        }
    }

    fn first_limit(&self) -> Limit {
        Limit::from_word(self.0.load32(word(wire::FIRST_LIMIT)))
    }

    fn clear_limits(&mut self) {
        self.0.store32(SECOND_LIMIT, 0);
        self.0.store32(word(wire::FIRST_LIMIT), 0);
    }
}

/// What the task asks of the machine: `Charge`'s methods of these names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Request(Allowance),
    Hold,
    Poll,
    Fired,
    End,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Task(Task),
    Tick,
    Commit(bool),
    MayStart,
    MayGiveBack,
}

/// The only access to the machine's words, on core 0 only. The answer is that of the last two steps.
#[inline(never)]
fn step(bus: &mut impl Bus, step: Step) -> bool {
    if !bus.on_core0() {
        return false;
    }
    bus.masked(|bus| {
        let mut charge = Charge {
            state: State::from_word(bus.load32(word(wire::STATE))),
            budget: Budget::new(Ticks(bus.load32(word(wire::BUDGET)))),
            since: Tick(bus.load32(word(wire::SINCE))),
        };
        if charge.budget.left() > Allowance::MOST {
            charge.state = State::Damaged;
        }
        let now = Tick(bus.load32(registers::TICK));
        let charger = &mut Charger(bus);
        let mut answer = false;
        match step {
            Step::Task(Task::Request(limit)) => charge.request(limit),
            Step::Task(Task::Hold) => charge.hold(now, charger),
            Step::Task(Task::Poll) => charge.poll(charger),
            Step::Task(Task::Fired) => charge.fired(),
            Step::Task(Task::End) => charge.end(now, charger),
            Step::Tick => charge.tick(now, charger),
            Step::Commit(pulse) => charge.commit(if pulse { Ok(()) } else { Err(PulseRefused) }, now, charger),
            Step::MayStart => answer = charge.may_start(charger),
            Step::MayGiveBack => answer = charge.may_give_back(charger),
        }
        bus.store32(word(wire::STATE), charge.state as u32);
        bus.store32(word(wire::BUDGET), charge.budget.left().0);
        bus.store32(word(wire::SINCE), charge.since.0);
        answer
    })
}

/// Core 0's tick, after the fault path's check. It needs no particular interrupt mask and calls no service.
pub fn tick(bus: &mut impl Bus) {
    step(bus, Step::Tick);
}

/// `run` and `start` are one task's, on core 0. Every other caller has `set_leave` alone.
pub fn run<B: Bus + Services>(bus: &mut B, task: Task) {
    step(bus, Step::Task(task));
    settle(bus);
}

/// Raises the pin for a requested charge, if nothing forbids it before and after the wait.
pub fn start<B: Bus + Services>(bus: &mut B, level: Percent, settings: Settings) {
    settle(bus);
    if !step(bus, Step::MayStart) {
        return;
    }
    let pulse = bus.take_pulse_timer().and_then(|slot| {
        bus.store32(word(wire::SLOT), slot.word());
        bus.program(slot, &Pulse::new(settings, level))?;
        bus.wait(settings.wait())
    });
    step(bus, Step::Commit(pulse.is_ok()));
    settle(bus);
}

/// From either core.
pub fn set_leave(bus: &mut impl Bus, sender: Sender, granted: bool) {
    bus.store8(word(wire::LEAVES + sender as u32), if granted { wire::LEAVE } else { 0 });
    bus.barrier();
}

/// Gives the pulse timer back unless a charge uses it.
#[inline(never)]
fn settle<B: Bus + Services>(bus: &mut B) {
    if !step(bus, Step::MayGiveBack) {
        return;
    }
    if let Some(slot) = Slot::from_word(bus.load32(word(wire::SLOT))) {
        bus.give_back(slot);
        bus.store32(word(wire::SLOT), 0);
    }
}
