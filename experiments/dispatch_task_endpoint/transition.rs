use core::sync::atomic::{AtomicU32, Ordering};
use crate::record::{Attempt, Completion, Dispatch, Field, Outcome, Prefix, Record, Refusal, Sample, TaskResult};

pub trait QueryContext {
    #[cfg(test)]
    fn eligible_writer(&mut self) -> bool;
    fn capture(&mut self, sample: &mut Sample) -> Result<(), Refusal>;
    fn predict(&self, node: u32) -> TaskResult;
    fn query(&mut self) -> TaskResult;
    fn tick(&self) -> u32;
}

#[repr(transparent)]
pub struct Claim(AtomicU32);

impl Claim {
    pub const fn fresh() -> Self {
        Self(AtomicU32::new(0))
    }
    #[cfg(test)]

    #[inline(always)]
    pub fn take(&self) -> bool {
        self.0.compare_exchange_weak(0, 1, Ordering::Acquire, Ordering::Relaxed).is_ok()
    }
}
pub unsafe fn observe_claimed<M: QueryContext>(machine: &mut M, record: *mut Record, attempt: Attempt, dispatch: Dispatch) {
    let mut prefix = Prefix { dispatch, sample: Sample::EMPTY, prediction: TaskResult(0) };
    let admitted = machine.capture(&mut prefix.sample);
    if let Some(node) = prefix.sample.raw(Field::Node) {
        prefix.prediction = machine.predict(node);
    }
    let refusal = admitted.err().or_else(|| (prefix.prediction.0 != 1).then_some(Refusal::Prediction));
    let prefix_seal = unsafe { Record::prefix(record, attempt, &prefix, refusal) };
    if refusal.is_some() { return; }
    let result = machine.query();
    let return_seal = unsafe { Record::returned(record, prefix_seal, result, machine.tick()) };
    let mut sample = Sample::EMPTY;
    let outcome = if machine.capture(&mut sample).is_err() || !prefix.sample.same_task(&sample) {
        Outcome::RecheckFailed
    } else if result == prefix.prediction {
        Outcome::Returned
    } else {
        Outcome::Mismatched
    };
    unsafe { Record::complete(record, prefix_seal, return_seal, &Completion { sample, outcome }) };
}

#[cfg(test)]
/// `record` and `claim` belong to this attempt and are never reused.
pub unsafe fn observe<M: QueryContext>(machine: &mut M, claim: &Claim, record: *mut Record, attempt: Attempt, dispatch: Dispatch) {
    if !Dispatch::admitted(dispatch.caller, dispatch.args[0], dispatch.entry_sp)
        || !machine.eligible_writer() || !claim.take() { return; }
    unsafe { observe_claimed(machine, record, attempt, dispatch) };
}
