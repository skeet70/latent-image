use core::cell::Cell;

pub const WORKERS: usize = 5;

/// The queue of workers a job goes to. Tasks 88 to 90 take from the second, 91 and 92 from the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane { First, Second }

impl Lane {
    /// Stock's callers name the second lane by any word but 0.
    pub fn named(word: u32) -> Self { if word == 0 { Self::First } else { Self::Second } }
    pub fn semaphore(self) -> u32 { match self { Self::First => 165, Self::Second => 166 } }
    fn word(self) -> u32 { match self { Self::First => 0, Self::Second => 1 } }
}

/// What a taken worker does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Use { Job = 1, Wait = 2 }

/// A worker task's record in stock's table.
#[repr(C)]
pub struct Worker {
    task: u32,
    lane: u32,
    result: Cell<u32>,
    used: Cell<u32>,
    caller: Cell<u32>,
}

impl Worker {
    #[cfg(test)]
    pub(crate) fn idle(task: u32, lane: u32) -> Self { Self { task, lane, result: Cell::new(0), used: Cell::new(0), caller: Cell::new(0) } }

    #[inline(always)]
    pub fn task(&self) -> u32 { self.task }
    #[inline(always)]
    pub fn lane(&self) -> Option<Lane> { match self.lane { 0 => Some(Lane::First), 1 => Some(Lane::Second), _ => None } }
    #[inline(always)]
    pub fn waits(&self) -> bool { self.used.get() == Use::Wait as u32 }
    #[inline(always)]
    pub fn set_caller(&self, task: u32) { self.caller.set(task) }
    #[inline(always)]
    pub fn set_result(&self, result: u32) { self.result.set(result) }

    /// Frees the worker and gives back its job's result.
    #[inline(always)]
    pub fn release(&self) -> u32 {
        self.used.set(0);
        self.caller.set(0);
        self.result.replace(0)
    }
}

/// Takes the first idle worker of `lane`.
#[inline(always)]
pub fn take(workers: &[Worker; WORKERS], lane: Lane, used: Use) -> Option<usize> {
    let slot = workers.iter().position(|worker| worker.lane == lane.word() && worker.used.get() == 0)?;
    workers[slot].used.set(used as u32);
    Some(slot)
}
