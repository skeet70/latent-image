//! From the cable to a picture on the television: stock's task `0x6d6c9c` and its poll `0x6d5be0`.

use crate::capabilities::{further_blocks, Capabilities};
use crate::channel::{self, Outcome};
use crate::transmitter::{self, enter, Port, StageOption};
use crate::{Format, Link, Signal};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Message {
    /// The cable's interrupt.
    Attention,
    Plugged,
    Unplugged,
    /// One poll while a block is awaited.
    BlockPolled,
    /// To the driver from itself.
    Continue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Announcement {
    Connected,
    Disconnected,
}

pub trait Board: Port {
    fn post(&mut self, message: Message);
    /// The interrupt that comes once with the next change of the cable.
    fn watch_cable(&mut self);
    fn ignore_cable(&mut self);
    fn start_poll(&mut self);
    fn stop_poll(&mut self);
    fn polls(&mut self) -> bool;
    fn announce(&mut self, announcement: Announcement);
    fn stage_option(&mut self) -> StageOption;
}

/// Stock's numbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum State {
    Unplugged = 0,
    CheckChannel = 1,
    ClearChannel = 2,
    Request = 3,
    AwaitBlock = 4,
    ReadBlock = 5,
    Start = 6,
    Connected = 7,
}

/// After a first try.
const REPEATS: u8 = 3;
/// Polls without an answer. Stock waits until the cable is out.
pub const MOST_POLLS: u8 = 100;

#[derive(Clone, Copy, Debug)]
pub struct Driver {
    state: State,
    channel_tries: u8,
    block_tries: u8,
    polls: u8,
    /// The block asked for, and the last one there is.
    block: u8,
    last_block: u8,
    capabilities: Capabilities,
    /// While connected.
    signal: Signal,
}

impl Driver {
    /// All zero bytes, like the memory before the first start.
    pub const NEW: Self = Self {
        state: State::Unplugged,
        channel_tries: 0,
        block_tries: 0,
        polls: 0,
        block: 0,
        last_block: 0,
        capabilities: Capabilities::NONE,
        signal: Signal { format: Format::Interlaced1080At60, link: Link::Hdmi },
    };

    pub const fn state(&self) -> State {
        self.state
    }

    /// The format the television gets, while it is connected.
    pub fn format(&self) -> Option<Format> {
        (self.state == State::Connected).then_some(self.signal.format)
    }

    /// Before the first message.
    pub fn start(&mut self, board: &mut impl Board) {
        *self = Self::NEW;
        enter(board, transmitter::State::Idle);
        self.attend(board);
    }

    pub fn handle(&mut self, message: Message, board: &mut impl Board) {
        match (message, self.state) {
            (Message::Attention, State::Unplugged) => self.attend(board),
            (Message::Plugged, State::Unplugged) if board.polls() => self.go_on(State::CheckChannel, board),
            (Message::Unplugged, State::Unplugged) => {
                board.stop_poll();
                board.watch_cable();
            }
            (Message::Unplugged, State::Connected) => {
                transmitter::stop(board);
                self.wait_for_cable(board);
                board.announce(Announcement::Disconnected);
            }
            (Message::Unplugged, state) => {
                if matches!(state, State::Request | State::AwaitBlock | State::ReadBlock) {
                    channel::stop(board);
                }
                enter(board, transmitter::State::Idle);
                self.wait_for_cable(board);
            }
            (Message::Continue, State::CheckChannel) => self.check_channel(board),
            (Message::Continue, State::ClearChannel) => {
                channel::clear(board);
                self.channel_tries += 1;
                self.go_on(State::CheckChannel, board);
            }
            (Message::Continue, State::Request) => {
                self.state = State::AwaitBlock;
                self.polls = 0;
                channel::request(self.block, board);
            }
            (Message::BlockPolled, State::AwaitBlock) => self.await_block(board),
            (Message::Continue, State::ReadBlock) => self.read_block(board),
            (Message::Continue, State::Start) => {
                let signal = self.capabilities.signal();
                transmitter::start(signal, board.stage_option(), board);
                self.signal = signal;
                self.state = State::Connected;
                board.announce(Announcement::Connected);
            }
            _ => {}
        }
    }

    fn attend(&mut self, board: &mut impl Board) {
        channel::power(board);
        board.start_poll();
    }

    fn go_on(&mut self, state: State, board: &mut impl Board) {
        self.state = state;
        board.post(Message::Continue);
    }

    /// Forgets the television.
    fn wait_for_cable(&mut self, board: &mut impl Board) {
        board.ignore_cable();
        board.stop_poll();
        board.watch_cable();
        *self = Self::NEW;
    }

    fn check_channel(&mut self, board: &mut impl Board) {
        enter(board, transmitter::State::Asking);
        if channel::is_free(board) {
            self.go_on(State::Request, board);
        } else if self.channel_tries < REPEATS {
            self.go_on(State::ClearChannel, board);
        } else {
            transmitter::rest(board);
            self.wait_for_cable(board);
        }
    }

    fn await_block(&mut self, board: &mut impl Board) {
        match channel::outcome(board) {
            Some(Outcome::Done) => {
                self.block_tries = 0;
                self.go_on(State::ReadBlock, board);
            }
            Some(Outcome::Failed) if self.block_tries < REPEATS => {
                self.block_tries += 1;
                self.go_on(State::Request, board);
            }
            Some(Outcome::Failed) => self.give_up(board),
            None => {
                self.polls += 1;
                if self.polls == MOST_POLLS {
                    channel::clear(board);
                    self.give_up(board);
                }
            }
        }
    }

    fn give_up(&mut self, board: &mut impl Board) {
        channel::stop(board);
        enter(board, transmitter::State::Idle);
        transmitter::rest(board);
        self.wait_for_cable(board);
    }

    /// A block with a fault adds nothing.
    fn read_block(&mut self, board: &mut impl Board) {
        let block = channel::block(board);
        if self.block == 0 {
            self.last_block = further_blocks(&block).unwrap_or(0);
        } else {
            self.capabilities = self.capabilities.add(&block).unwrap_or(self.capabilities);
        }
        if self.block < self.last_block {
            self.block += 1;
            self.go_on(State::Request, board);
        } else {
            channel::stop(board);
            self.go_on(State::Start, board);
        }
    }
}

/// What the poll sees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Lines {
    /// Pin 0.1 is low.
    pub cable: bool,
    /// Bit 6 of `0xfff7637c`: the television is on.
    pub receiver: bool,
}

/// Three equal polls count.
const EQUAL_POLLS: u8 = 3;

#[derive(Clone, Copy, Debug)]
pub struct Poll {
    without_cable: u8,
    without_receiver: u8,
    with_both: u8,
}

fn counts(count: &mut u8, seen: bool) -> bool {
    *count = if seen { *count + 1 } else { 0 };
    let enough = *count == EQUAL_POLLS;
    if enough {
        *count = 0;
    }
    enough
}

impl Poll {
    pub const NEW: Self = Self { without_cable: 0, without_receiver: 0, with_both: 0 };

    /// The change of the cable, if one is settled.
    pub fn poll(&mut self, lines: Lines, state: State) -> Option<Message> {
        if counts(&mut self.without_cable, !lines.cable) {
            return Some(Message::Unplugged);
        }
        if state == State::Unplugged {
            return counts(&mut self.with_both, lines.cable && lines.receiver).then_some(Message::Plugged);
        }
        counts(&mut self.without_receiver, !lines.receiver).then_some(Message::Unplugged)
    }
}
