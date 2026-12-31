#![forbid(unsafe_code)]

use core::num::NonZeroU32;
use crate::word::Word;


#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Milliseconds(pub u32);
impl Milliseconds {
    /// Timer interrupts, 2.5 ms each, rounded up.
    fn ticks(self) -> u32 { (self.0 / 5 * 2 + (self.0 % 5 * 2).div_ceil(5)).max(1) }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TimerHandle(NonZeroU32);
impl TimerHandle {
    pub const fn new(word: u32) -> Option<Self> {
        match NonZeroU32::new(word) { Some(word) => Some(Self(word)), None => None }
    }
    pub const fn word(self) -> u32 { self.0.get() }
}
impl From<TimerHandle> for HandleWord {
    fn from(handle: TimerHandle) -> Self { Self(handle.word()) }
}

/// A handle word as a retained caller passed it, possibly zero or stale; the retained resolver decides what it names.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HandleWord(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SlotIndex(u8);
impl SlotIndex {
    pub const fn new(index: u8) -> Option<Self> {
        if index < 32 { Some(Self(index)) } else { None }
    }
    pub const fn get(self) -> u8 { self.0 }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Repeat { Once, Periodic }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error { Uninitialized, Exhausted, Backend(i32) }
impl Error {
    pub const fn status(self) -> i32 {
        match self { Self::Uninitialized => -255, Self::Exhausted => -20, Self::Backend(word) => word }
    }
}

/// A callback as the word a slot stores.
pub trait CallbackWord: Copy {
    fn word(self) -> NonZeroU32;
    fn from_word(word: NonZeroU32) -> Self;
}

const FREE: u32 = 0;
const ACTIVE: u32 = 1;
const CLAIMED: u32 = 2;
const PERIODIC: u32 = 1;

/// Stock's slot layout.
#[repr(C)]
struct Slot { state: Word, next: Word, reload: Word, repeat: Word, callback: Word }
impl Slot {
    const fn new() -> Self {
        Self { state: Word::new(FREE), next: Word::new(0), reload: Word::new(0), repeat: Word::new(0), callback: Word::new(0) }
    }
}

pub trait TimerPorts<C: CallbackWord> {
    fn allocate(&mut self, slot: SlotIndex) -> Result<TimerHandle, Error>;
    fn resolve(&mut self, timer: HandleWord) -> Result<SlotIndex, Error>;
    fn release(&mut self, slot: SlotIndex);
    fn invoke(&mut self, callback: C);
}

/// `start`, `cancel`, `set_reload` and `shutdown` exclude each other in the caller. `tick` makes stock's accesses in
/// stock's order, and any of them can run between two.
#[repr(C)]
pub struct Timers {
    initialized: Word,
    slots: [Slot; 32],
}
impl Default for Timers {
    fn default() -> Self { Self::new() }
}
impl Timers {
    pub const fn new() -> Self {
        Self { initialized: Word::new(0), slots: [const { Slot::new() }; 32] }
    }

    pub fn initialized(&self) -> bool { self.initialized.get() != 0 }

    pub fn initialize(&self) -> Result<(), Error> {
        if self.initialized() { return Err(Error::Uninitialized); }
        self.initialized.set(1);
        Ok(())
    }

    /// `output` holds the handle before a tick can expire the timer.
    pub fn start<C: CallbackWord>(&self, period: Milliseconds, repeat: Repeat, callback: Option<C>, output: &Word, ports: &mut impl TimerPorts<C>) -> Result<TimerHandle, Error> {
        if !self.initialized() { return Err(Error::Uninitialized); }
        let (index, slot) = self.slots.iter().enumerate().find(|(_, slot)| slot.state.get() == FREE).ok_or(Error::Exhausted)?;
        slot.state.set(CLAIMED);
        let handle = ports.allocate(SlotIndex(index as u8))?;
        output.set(handle.word());
        let reload = period.ticks();
        slot.next.set(if period.0 == 0 { 1 } else { reload + 1 });
        slot.reload.set(reload);
        slot.repeat.set(if repeat == Repeat::Periodic { PERIODIC } else { 0 });
        slot.callback.set(callback.map_or(0, |callback| callback.word().get()));
        slot.state.set(ACTIVE);
        Ok(handle)
    }

    pub fn cancel<C: CallbackWord>(&self, handle: HandleWord, ports: &mut impl TimerPorts<C>) {
        if let Ok(index) = ports.resolve(handle) {
            self.slots[usize::from(index.0)].state.set(FREE);
            ports.release(index);
        }
    }

    pub fn set_reload<C: CallbackWord>(&self, handle: HandleWord, period: Milliseconds, ports: &mut impl TimerPorts<C>) -> Result<(), Error> {
        let index = ports.resolve(handle)?;
        self.slots[usize::from(index.0)].reload.set(period.ticks());
        Ok(())
    }

    pub fn tick<C: CallbackWord>(&self, ports: &mut impl TimerPorts<C>) {
        if !self.initialized() { return; }
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.state.get() != ACTIVE { continue; }
            slot.next.set(slot.next.get().wrapping_sub(1));
            if slot.next.get() != 0 { continue; }
            if let Some(callback) = NonZeroU32::new(slot.callback.get()) { ports.invoke(C::from_word(callback)); }
            if slot.repeat.get() == PERIODIC {
                slot.next.set(slot.reload.get());
            } else {
                ports.release(SlotIndex(index as u8));
                slot.state.set(FREE);
            }
        }
    }

    /// Releases the slots that hold a handle. A slot whose handle allocation failed stays claimed through
    /// shutdown and the next initialize, as in stock.
    pub fn shutdown<C: CallbackWord>(&self, ports: &mut impl TimerPorts<C>) {
        for (index, slot) in self.slots.iter().enumerate() {
            if slot.state.get() == ACTIVE {
                slot.state.set(FREE);
                ports.release(SlotIndex(index as u8));
            }
        }
        self.initialized.set(0);
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DelayTask(u8);
impl DelayTask {
    pub const fn new(task: u8) -> Option<Self> {
        if task >= 1 && task <= 104 { Some(Self(task)) } else { None }
    }
    pub const fn get(self) -> u8 { self.0 }
}
/// Expiries left before each waiting task's delay ends; 0 is no wait.
pub struct Delays {
    tasks: [Word; 104],
}
impl Default for Delays { fn default() -> Self { Self::new() } }
impl Delays {
    pub const fn new() -> Self { Self { tasks: [const { Word::new(0) }; 104] } }
    pub fn begin(&self, task: DelayTask, period: Milliseconds, timer_running: bool) {
        let extra = u32::from(period.0 != 0 && timer_running);
        self.tasks[usize::from(task.0 - 1)].set(period.ticks() + extra);
    }
    /// A completed task can begin its next delay inside `complete`.
    pub fn tick(&self, mut complete: impl FnMut(DelayTask)) -> bool {
        let mut had_waiter = false;
        for (index, task) in self.tasks.iter().enumerate() {
            let remaining = task.get();
            if remaining == 0 { continue; }
            had_waiter = true;
            task.set(remaining - 1);
            if remaining == 1 { complete(DelayTask(index as u8 + 1)); }
        }
        had_waiter
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DelayMessage { Tick, Unsupported }
pub trait TaskPorts<C: Copy> {
    fn invoke(&mut self, callback: C);
    fn fault(&mut self);
}
pub fn delay_message<C: Copy>(message: DelayMessage, callback: Option<C>, receive_failed: bool, ports: &mut impl TaskPorts<C>) {
    if receive_failed { ports.fault(); }
    match message {
        DelayMessage::Tick => { if let Some(callback) = callback { ports.invoke(callback); } }
        DelayMessage::Unsupported => ports.fault(),
    }
}
pub fn timer_message<C: Copy>(callback: Option<C>, ports: &mut impl TaskPorts<C>) {
    if let Some(callback) = callback { ports.invoke(callback); }
}

