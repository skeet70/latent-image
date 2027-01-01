use std::collections::BTreeMap;
use std::time::Duration;

use crate::driver::{Announcement, Board, Driver, Lines, Message, Poll, State, MOST_POLLS};
use crate::transmitter::{Port, Register, StageOption};
use crate::Format;

const OUTCOME: u32 = 0xfff7_6250;
const LINES: u32 = 0xfff7_62dc;
const SENSE_LOST: Lines = Lines { cable: true, receiver: false };
const PLUGGED: Lines = Lines { cable: true, receiver: true };
const OUT: Lines = Lines { cable: false, receiver: false };

struct Bench {
    registers: BTreeMap<u32, u32>,
    messages: Vec<Message>,
    announced: Vec<Announcement>,
    watching: bool,
    polling: bool,
    /// What a request for a block gives, the last for all that follow.
    answers: Vec<u32>,
}

impl Bench {
    fn new() -> Self {
        Self { registers: BTreeMap::from([(LINES, 3)]), messages: Vec::new(), announced: Vec::new(), watching: false, polling: false, answers: vec![4] }
    }

    fn tidy(&self) -> bool {
        self.watching && !self.polling
    }
}

impl Port for Bench {
    fn read(&mut self, register: Register) -> u32 {
        self.registers.get(&register.0).copied().unwrap_or(0)
    }

    fn write(&mut self, register: Register, value: u32) {
        const SEGMENT: u32 = 0xfff7_6310;
        self.registers.insert(register.0, value);
        match register.0 {
            OUTCOME => drop(self.registers.insert(OUTCOME, 0)),
            SEGMENT => {
                let answer = if self.answers.len() > 1 { self.answers.remove(0) } else { self.answers[0] };
                self.registers.insert(OUTCOME, answer);
            }
            _ => {}
        }
    }

    fn hold(&mut self, _: Duration) {}
    fn sleep(&mut self, _: Duration) {}
    fn sleep_tick(&mut self) {}
}

impl Board for Bench {
    fn post(&mut self, message: Message) {
        self.messages.push(message);
    }

    fn watch_cable(&mut self) {
        self.watching = true;
    }

    fn ignore_cable(&mut self) {
        self.watching = false;
    }

    fn start_poll(&mut self) {
        self.polling = true;
    }

    fn stop_poll(&mut self) {
        self.polling = false;
    }

    fn polls(&mut self) -> bool {
        self.polling
    }

    fn announce(&mut self, announcement: Announcement) {
        self.announced.push(announcement);
    }

    fn stage_option(&mut self) -> StageOption {
        StageOption(false)
    }
}

struct Session {
    driver: Driver,
    poll: Poll,
    bench: Bench,
}

impl Session {
    fn new() -> Self {
        let mut session = Self { driver: Driver::NEW, poll: Poll::NEW, bench: Bench::new() };
        session.driver.start(&mut session.bench);
        session
    }

    fn deliver(&mut self) {
        while !self.bench.messages.is_empty() {
            let message = self.bench.messages.remove(0);
            self.driver.handle(message, &mut self.bench);
        }
    }

    fn polls(&mut self, lines: Lines, count: usize) {
        for _ in 0..count {
            if !self.bench.polling {
                return;
            }
            let state = self.driver.state();
            self.bench.messages.extend(self.poll.poll(lines, state));
            if state == State::AwaitBlock {
                self.bench.messages.push(Message::BlockPolled);
            }
            self.deliver();
        }
    }
}

#[test]
fn a_television_is_announced_once_and_gone_once() {
    let mut session = Session::new();
    session.polls(PLUGGED, 40);
    assert_eq!((session.driver.state(), session.driver.format()), (State::Connected, Some(Format::Progressive480)));
    session.polls(OUT, 40);
    assert_eq!(session.bench.announced, [Announcement::Connected, Announcement::Disconnected]);
    assert_eq!(session.driver.format(), None);
    assert!(session.bench.tidy());
}

#[test]
fn a_loose_plug_changes_nothing() {
    let mut session = Session::new();
    for _ in 0..20 {
        session.polls(PLUGGED, 2);
        session.polls(OUT, 1);
    }
    assert!(session.bench.announced.is_empty());
}

#[test]
fn a_cable_pulled_in_any_state_leaves_the_driver_waiting_for_it() {
    for before in 0..12 {
        for lost in [OUT, SENSE_LOST] {
            let mut session = Session::new();
            session.bench.answers = vec![2, 0, 0, 4];
            session.polls(PLUGGED, before);
            session.polls(lost, 8);
            session.polls(OUT, 8);
            assert_eq!(session.driver.state(), State::Unplugged, "after {before} polls");
            assert!(session.bench.tidy(), "after {before} polls");
            let connected = session.bench.announced.iter().filter(|&&said| said == Announcement::Connected).count();
            assert_eq!(session.bench.announced.len(), 2 * connected);
        }
    }
}

#[test]
fn a_silent_television_is_given_up_and_can_be_tried_again() {
    let mut session = Session::new();
    session.bench.answers = vec![0];
    session.polls(PLUGGED, usize::from(MOST_POLLS) + 20);
    assert_eq!(session.driver.state(), State::Unplugged);
    assert!(session.bench.tidy() && session.bench.announced.is_empty());

    session.bench.answers = vec![4];
    session.driver.handle(Message::Attention, &mut session.bench);
    session.polls(PLUGGED, 20);
    assert_eq!(session.driver.state(), State::Connected);
}

#[test]
fn a_failing_block_is_asked_for_four_times() {
    for (answers, state) in [(vec![2, 2, 2, 4], State::Connected), (vec![2, 2, 2, 2, 4], State::Unplugged)] {
        let mut session = Session::new();
        session.bench.answers = answers;
        session.polls(PLUGGED, 40);
        assert_eq!(session.driver.state(), state);
    }
}

#[test]
fn a_blocked_channel_is_given_up() {
    let mut session = Session::new();
    session.bench.registers.insert(LINES, 1);
    session.polls(PLUGGED, 40);
    assert_eq!(session.driver.state(), State::Unplugged);
    assert!(session.bench.tidy());
}
