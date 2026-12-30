use crate::{delay::{wait, Stopped, Timer, MARGIN}, failure, handles, Status, Step};
use core::cell::Cell;

/// A timer that moves on by `step` counts each time it is read.
struct Clock { now: Cell<u32>, reload: u32, step: u32, passed: Cell<u32> }
impl Clock {
    fn new(start: u32, step: u32) -> Self { Self { now: Cell::new(start), reload: 30_000, step, passed: Cell::new(0) } }
}
impl Timer for Clock {
    fn count(&self) -> u32 {
        let now = self.now.get();
        self.now.set((now + self.step) % (self.reload + 1));
        self.passed.set(self.passed.get() + self.step);
        now
    }
    fn reload(&self) -> u32 { self.reload }
}

#[test]
fn a_delay_lasts_three_counts_per_microsecond_from_any_start() {
    for start in [0, 1, 15_000, 29_990, 29_999, 30_000] {
        for (microseconds, step) in [(1, 1), (100, 1), (250, 7), (250, 1)] {
            let clock = Clock::new(start, step);
            let counts = wait(&clock, microseconds).unwrap();
            assert!((3 * microseconds + MARGIN..3 * microseconds + MARGIN + step).contains(&counts), "{start} {microseconds} {step}: {counts}");
            assert_eq!(counts, clock.passed.get() - clock.step);
        }
    }
}

#[test]
fn a_delay_ends_when_the_timer_stands_still_or_is_not_set() {
    assert_eq!(wait(&Clock::new(5, 0), 1), Err(Stopped::TimerStill));
    for reload in [0, 10_000_001] { assert_eq!(wait(&Clock { reload, ..Clock::new(0, 1) }, 1), Err(Stopped::TimerNotSet)); }
}

#[test]
fn a_handle_is_found_until_its_entry_is_released() {
    let (table, last) = ([const { Cell::new(0) }; 3], Cell::new(6));
    assert_eq!(handles::allocate(&table, 1, &last), Status::DONE);
    assert_eq!(handles::find(&table, 7), Some(1));
    assert_eq!(handles::allocate(&table, 1, &last), Status::IN_USE);
    assert_eq!(handles::release(&table, 1), Status::DONE);
    assert_eq!(handles::find(&table, 7), None);
    assert_eq!(handles::find(&table, 0), None);
    assert_eq!((handles::allocate(&table, 3, &last), handles::release(&table, 3)), (Status::UNKNOWN, Status::UNKNOWN));
}

#[test]
fn a_serial_skips_zero_and_every_held_one() {
    let (table, last) = ([Cell::new(1), Cell::new(0), Cell::new(2)], Cell::new(u32::MAX));
    assert_eq!(handles::allocate(&table, 1, &last), Status::DONE);
    assert_eq!((table[1].get(), last.get()), (3, 3));
}

#[test]
fn a_failure_word_and_a_panic_line_name_the_task_and_status() {
    assert_eq!(failure(93, Status(-50)), 0x005d_ffce);
    assert_eq!((Step::FirstTask.line(17), Step::InterfaceTable.line(4), Step::InterfaceTable.line(u32::MAX)), (1017, 5004, 5999));
}
