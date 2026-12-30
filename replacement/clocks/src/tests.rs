use crate::clocks::{AvUser, Board, Clocks, Error, Handle, Register};
use crate::gates::{Gate, LINES};
use bounded_wait::Timer;

/// A clock that answers `ready_after` counts from its request, and a timer that gains `step` counts between reads.
struct Bench { av: u32, count: u32, requested_at: Option<u32>, ready_after: u32, step: u32, polls: usize }
impl Bench {
    fn new(ready_after: u32) -> Self { Self { av: 0, count: 0, requested_at: None, ready_after, step: 7, polls: 0 } }
}
impl Board for Bench {
    fn read(&mut self, register: Register) -> u32 {
        assert_eq!(register, Register::AvClock);
        self.polls += 1;
        let ready = self.requested_at.is_some_and(|at| self.count - at >= self.ready_after);
        self.av | u32::from(ready) << 24
    }
    fn write(&mut self, register: Register, value: u32) {
        assert_eq!(register, Register::AvClock);
        self.av = value & !(1 << 24);
        self.requested_at = (value >> 28 & 1 != 0).then_some(self.count);
    }
    fn allocate(&mut self, _: Gate, _: &mut [Handle; LINES.len()]) { unreachable!() }
    fn keeps_gates_open(&mut self) -> bool { false }
}
impl Timer for Bench {
    fn count(&mut self) -> u32 { self.count += self.step; self.count % RELOAD }
    fn reload(&mut self) -> u32 { RELOAD }
}
const RELOAD: u32 = 30_000;

#[test]
fn a_clock_that_never_answers_leaves_no_request_and_the_next_caller_waits_again() {
    let (mut clocks, mut board) = (Clocks::started(), Bench::new(u32::MAX));
    for tries in 1..=2 {
        assert_eq!(clocks.set_av_clock(&mut board, AvUser::Display, true), Err(Error::NotReady));
        assert_eq!(board.av, 0);
        assert_eq!(clocks.av_waits.not_ready, [0, tries]);
    }
    board.ready_after = 100;
    assert_eq!(clocks.set_av_clock(&mut board, AvUser::Sensor, true), Ok(()));
    assert_eq!(clocks.set_av_clock(&mut board, AvUser::Sensor, false), Ok(()));
    assert_eq!(board.av, 0);
}

#[test]
fn the_wait_is_a_hundred_milliseconds() {
    for (ready_after, expected) in [(299_900, Ok(())), (300_100, Err(Error::NotReady))] {
        assert_eq!(Clocks::started().set_av_clock(&mut Bench::new(ready_after), AvUser::Display, true), expected);
    }
}

#[test]
fn turning_off_never_waits() {
    let (mut clocks, mut board) = (Clocks::started(), Bench::new(50));
    for user in [AvUser::Display, AvUser::Sensor] { clocks.set_av_clock(&mut board, user, true).unwrap(); }
    board.ready_after = u32::MAX;
    for (user, requested) in [(AvUser::Sensor, true), (AvUser::Sensor, true), (AvUser::Display, false), (AvUser::Display, false)] {
        board.polls = 0;
        assert_eq!(clocks.set_av_clock(&mut board, user, false), Ok(()));
        assert!(board.polls <= 2);
        assert_eq!(board.av != 0, requested);
    }
}

#[test]
fn a_timer_that_stands_still_ends_the_wait() {
    let (mut clocks, mut board) = (Clocks::started(), Bench { step: 0, ..Bench::new(1) });
    assert_eq!(clocks.set_av_clock(&mut board, AvUser::Sensor, true), Err(Error::NotReady));
    assert_eq!(board.av, 0);
}
