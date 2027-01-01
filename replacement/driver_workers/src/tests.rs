use crate::{intervals::{Intervals, Source, Step}, jobs::{take, Lane, Use, Worker}, timers::{Clock, Timers}, Status};
use std::cell::{Cell, RefCell};

fn workers() -> [Worker; 5] { [Worker::idle(88, 1), Worker::idle(89, 1), Worker::idle(90, 1), Worker::idle(91, 0), Worker::idle(92, 0)] }

#[test]
fn a_job_takes_the_first_idle_worker_of_its_lane_until_none_is_left() {
    let workers = workers();
    assert_eq!([(); 3].map(|()| take(&workers, Lane::First, Use::Job)), [Some(3), Some(4), None]);
    assert_eq!(take(&workers, Lane::Second, Use::Wait), Some(0));
}

#[test]
fn a_released_worker_gives_its_result_once_and_is_free_again() {
    let workers = workers();
    let slot = take(&workers, Lane::First, Use::Job).unwrap();
    workers[slot].set_result(7);
    assert_eq!((workers[slot].release(), workers[slot].release()), (7, 0));
    assert_eq!(take(&workers, Lane::First, Use::Job), Some(slot));
}

#[test]
fn a_chain_runs_each_step_after_its_ticks_and_ends_once() {
    let step = |ticks, callback, next| Step { ticks: Cell::new(ticks), callback: Cell::new(callback), next: Cell::new(next) };
    let steps = [step(0, 0, 0), step(2, 11, 2), step(0, 12, 3), step(1, 13, 0)];
    let (table, seen) = (Intervals::stopped(), RefCell::new(Vec::new()));
    let slot = table.take().unwrap();
    table.load(slot, 1, 2);
    table.count(slot);
    for tick in 1..=5 {
        table.tick(slot, |step| &steps[step as usize], |callback| seen.borrow_mut().push((tick, callback)), || seen.borrow_mut().push((tick, 0)));
    }
    assert_eq!(*seen.borrow(), [(2, 11), (2, 12), (3, 13), (3, 0)]);
    assert!(table.idle() && table.is(Source::Stopped));
}

#[test]
fn a_timer_runs_on_the_clock_its_period_fits_and_is_started_once() {
    let timers = Timers::empty();
    let begin = |clock, _, _, token: &Cell<u32>| { token.set(if clock == Clock::Cyclic { 1 } else { 2 }); Status::DONE };
    assert_eq!(timers.start(0, 20, 5, begin), Status::DONE);
    assert_eq!(timers.start(0, 20, 5, begin), Status::FAILED);
    assert_eq!(timers.start(1, 25, 5, begin), Status::DONE);
    assert_eq!((timers.start(5, 20, 5, begin), timers.start(2, 20, 0, begin)), (Status::BAD_ARGUMENT, Status::BAD_ARGUMENT));
    let ended = RefCell::new(Vec::new());
    for timer in [0, 0, 1] { timers.stop(timer, |clock, token| { ended.borrow_mut().push((clock, token)); Status::DONE }); }
    assert_eq!(*ended.borrow(), [(Clock::Cyclic, 1), (Clock::Driver, 2)]);
}
