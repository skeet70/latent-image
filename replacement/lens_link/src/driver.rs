use crate::frame::{classify_ack, classify_command, fallback_command, CommandWord, PageId, QueuedCommand, RecoveryMode, ResponseContext, ResponseOutcome, RetryCount, RetryLimit, Sequence};
use crate::shared::Shared;
use crate::state::{Event, Handler, State};

/// Microseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Wait(pub(crate) u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Waits {
    pub(crate) after_command: Wait,
    pub(crate) after_reply: Wait,
    pub(crate) after_slow_reply: Wait,
    pub(crate) after_page: Wait,
    pub(crate) after_refused_page: Wait,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub(crate) struct Setup {
    pub(crate) waits: Waits,
    pub(crate) before_recovery: Wait,
    pub(crate) recoveries: u32,
    pub(crate) busy_replies: u32,
}

/// Payload bytes of a page. Two bytes of header and one of check go with them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct PageLength(u16);
impl PageLength {
    pub(crate) const MOST: u16 = 0x81d;
    pub(crate) fn new(bytes: u32) -> Option<Self> { u16::try_from(bytes).ok().filter(|bytes| *bytes <= Self::MOST).map(Self) }
    pub(crate) fn bytes(self) -> usize { usize::from(self.0) }
}

/// Bytes of the link task's memory that stay as they are until the page is sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct Source(pub(crate) u32);

/// Why the wait for the next command has the length it has.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Pause { Reply = 0, SlowReply = 1, Page = 2, RefusedPage = 3 }

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum PageRequest { None = 0, Write = 1, Read = 2 }

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
enum Device { Closed = 0, Idle = 1, Running = 2 }

/// Stock's `0x95d3c0`.
#[repr(C)]
pub(crate) struct Registers {
    waits: Shared<Waits>,
    before_recovery: Shared<Wait>,
    most_recoveries: Shared<u32>,
    most_busy_replies: Shared<u32>,
    /// Stock blinks a lamp for ever on a failure where this is 1.
    unused_blink: Shared<u32>,
    /// Taken over at the next wait's end. None where the first is 0.
    next_waits: Shared<Waits>,
    page_request: Shared<PageRequest>,
    command: Shared<CommandWord>,
    acknowledgement: Shared<CommandWord>,
    sent: Shared<CommandWord>,
    sent_before: Shared<CommandWord>,
    reply: Shared<CommandWord>,
    unused_reply_callback: Shared<u32>,
    write_page: Shared<PageId>,
    unused_54: Shared<u16>,
    write_source: Shared<Source>,
    write_length: Shared<PageLength>,
    unused_5c: Shared<u16>,
    write_checked: Shared<u32>,
    unused_write_callback: Shared<u32>,
    read_page: Shared<PageId>,
    read_length: Shared<PageLength>,
    read_checked: Shared<u32>,
    read_marked: Shared<u32>,
    unused_read_callback: Shared<u32>,
    pause: Shared<Pause>,
    port_state: Shared<Device>,
    port: Shared<u32>,
    timer_state: Shared<Device>,
    timer: Shared<u32>,
    next_sequence: Shared<Sequence>,
    unused_8d: [Shared<u8>; 3],
    expected_sequence: Shared<Sequence>,
    unused_91: [Shared<u8>; 3],
    recoveries: Shared<RetryCount>,
    busy_replies: Shared<RetryCount>,
    recovery: Shared<Recovery>,
}
const _: () = assert!(core::mem::size_of::<Registers>() == 0xa0);
const _: () = assert!(core::mem::offset_of!(Registers, pause) == 0x78);
const _: () = assert!(core::mem::offset_of!(Registers, expected_sequence) == 0x90);

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Recovery { Normal = 0, Awaiting = 1, Restart = 2 }
impl Recovery {
    fn mode(self) -> RecoveryMode {
        match self { Self::Normal => RecoveryMode::Normal, Self::Awaiting => RecoveryMode::Awaiting, Self::Restart => RecoveryMode::Restart }
    }
}
impl From<RecoveryMode> for Recovery {
    fn from(mode: RecoveryMode) -> Self {
        match mode { RecoveryMode::Normal => Self::Normal, RecoveryMode::Awaiting => Self::Awaiting, RecoveryMode::Restart => Self::Restart }
    }
}

const COMMANDS: usize = 20;
const MOST_WAITING: u32 = 18;
/// How far back a resend looks for the command the lens has not acknowledged.
const RESENDS: u32 = 3;

/// The last commands, sent and unsent. Stock's `0x95b254`.
#[repr(C)]
pub(crate) struct Commands {
    records: [Shared<QueuedCommand>; COMMANDS],
    write: Shared<u32>,
    read: Shared<u32>,
    waiting: Shared<u32>,
}
const _: () = assert!(core::mem::size_of::<Commands>() == 0xac);

fn after(index: u32, count: usize) -> u32 { if (index as usize) + 1 < count { index + 1 } else { 0 } }
fn before(index: u32, count: usize) -> u32 { if index == 0 { count as u32 - 1 } else { index - 1 } }

impl Commands {
    fn clear(&self) {
        self.waiting.set(0);
        self.read.set(0);
        self.write.set(0);
    }
    pub(crate) fn room(&self) -> u32 { MOST_WAITING.saturating_sub(self.waiting.get()) }
    fn push(&self, record: QueuedCommand) -> bool {
        let (write, waiting) = (self.write.get(), self.waiting.get());
        let Some(slot) = self.records.get(write as usize).filter(|_| waiting < MOST_WAITING) else { return false };
        slot.set(record);
        self.write.set(after(write, COMMANDS));
        self.waiting.set(waiting + 1);
        true
    }
    fn pop(&self) -> Option<QueuedCommand> {
        let (read, waiting) = (self.read.get(), self.waiting.get());
        if waiting == 0 { return None; }
        let record = self.records.get(read as usize)?.get();
        self.read.set(after(read, COMMANDS));
        self.waiting.set(waiting - 1);
        Some(record)
    }
    /// The command `sequence` again, or the oldest one looked at.
    fn resend(&self, sequence: Sequence) -> Option<QueuedCommand> {
        let mut index = self.read.get();
        let mut skipped = 0;
        let record = loop {
            index = before(index, COMMANDS);
            let record = self.records.get(index as usize)?.get();
            if record.acknowledgement.raw() >> 24 & 7 == u32::from(sequence.get()) { break record; }
            skipped += 1;
            if skipped == RESENDS { break record; }
        };
        self.read.set(after(index, COMMANDS));
        self.waiting.set(self.waiting.get() + skipped);
        Some(record)
    }
}

/// Now, and the three before. Stock's `0x955dd0`.
#[repr(C)]
pub(crate) struct States([Shared<u32>; 4]);
impl States {
    fn state(&self, age: usize) -> Option<State> {
        use State::*;
        const ALL: [State; 16] = [Stopped, Idle, CommandTransmit, CommandDelay, AcknowledgmentTransmit, CompletionDelay, CommandRetryDelay, CommandRetryTransmit,
            AcknowledgmentRetryDelay, AcknowledgmentRetryTransmit, RecoveryDelay, RecoveryTransmit, Failed, PageWriteTransmit, PageReadTransmit, PageAcceptance];
        ALL.get((self.0[age].get() as usize).wrapping_sub(1)).copied()
    }
    fn enter(&self, state: State) {
        for age in (1..4).rev() { self.0[age].set(self.0[age - 1].get()); }
        self.0[0].set(state as u32);
    }
    fn reset(&self) { for state in &self.0 { state.set(State::Stopped as u32); } }
    fn resending(&self) -> bool { self.state(0) == Some(State::CompletionDelay) && self.state(1) == Some(State::RecoveryTransmit) }
}

const HISTORY: usize = 64;

/// The last states and events, for a reader over USB. Stock's `0x96c804`.
#[repr(C)]
pub(crate) struct Steps {
    steps: [[Shared<u32>; 2]; HISTORY],
    next: Shared<u32>,
}
impl Steps {
    fn note(&self, state: u32, event: Event) {
        let next = after(self.next.get(), HISTORY);
        for (index, step) in [(self.next.get(), [state, event as u32]), (next, [0, 0])] {
            if let Some(slot) = self.steps.get(index as usize) { slot[0].set(step[0]); slot[1].set(step[1]); }
        }
        self.next.set(next);
    }
}

/// The first words of the last transfers, for a reader over USB. Stock's `0x919a34`.
#[repr(C)]
pub(crate) struct Words {
    words: [Shared<u32>; HISTORY],
    next: Shared<u32>,
    restarts: Shared<u32>,
}
impl Words {
    fn note(&self, word: CommandWord) {
        let next = self.next.get();
        if let Some(slot) = self.words.get(next as usize) { slot.set(word.raw()); }
        self.next.set(after(next, HISTORY));
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Memory {
    pub(crate) registers: &'static Registers,
    pub(crate) commands: &'static Commands,
    pub(crate) states: &'static States,
    pub(crate) steps: &'static Steps,
    pub(crate) words: &'static Words,
}

/// How long the lens gets after a reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Answer { Quick, Slow }

/// What a device said to a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Refused;

pub(crate) trait Board {
    /// Requester 17 of the shared output level.
    fn hold_level(&mut self, held: bool);
    fn select_pins(&mut self);
    fn open_port(&mut self) -> Result<u32, Refused>;
    fn stop_port(&mut self, port: u32);
    fn close_port(&mut self, port: u32);
    fn open_timer(&mut self) -> Result<u32, Refused>;
    /// Its end calls [`Driver::waited`].
    fn start_timer(&mut self, timer: u32, wait: Wait) -> Result<(), Refused>;
    fn stop_timer(&mut self, timer: u32);
    fn close_timer(&mut self, timer: u32);
    fn put_word(&mut self, word: CommandWord);
    /// The payload is zero without a source.
    fn put_page(&mut self, page: PageId, length: PageLength, source: Option<Source>, check: Check);
    fn first_sent(&self) -> CommandWord;
    /// Sends what was put, and takes as many bytes. Its end calls [`Driver::exchanged`].
    fn exchange(&mut self, port: u32, bytes: usize) -> Result<(), Refused>;
    fn first_received(&self) -> CommandWord;
    fn received(&self, at: usize) -> u8;
    fn replied(&mut self, reply: CommandWord) -> Answer;
    fn failed(&mut self);
    fn page_written(&mut self, page: PageId, confirmed: bool);
    fn page_read(&mut self, page: PageId);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Check { None, Zero, Sum, Marker }
pub(crate) const MARKER: u8 = 0x5a;
const RESET: CommandWord = CommandWord::new(0xa55a_3cc3);
const RESET_ANSWER: CommandWord = CommandWord::new(0xc33c_a55a);
const WORD_BYTES: usize = 4;
const SEQUENCE_BITS: u32 = 0x0700_0000;

pub(crate) struct Driver<'a, B> { pub(crate) memory: &'a Memory, pub(crate) board: &'a mut B }

impl<B: Board> Driver<'_, B> {
    pub(crate) fn open(&mut self, setup: Setup) {
        let Memory { registers, commands, states, .. } = self.memory;
        registers.clear();
        commands.clear();
        states.reset();
        registers.set_up(setup);
        self.step(Event::Initialize);
    }

    /// The caller keeps the link's interrupts out until the devices are stopped.
    pub(crate) fn stop_devices(&mut self) {
        let registers = self.memory.registers;
        if registers.timer_state.get() > Device::Idle {
            self.board.stop_timer(registers.timer.get());
            registers.timer_state.set(Device::Idle);
        }
        if registers.port_state.get() != Device::Closed { self.board.stop_port(registers.port.get()); }
    }
    pub(crate) fn close(&mut self) {
        let registers = self.memory.registers;
        if registers.timer_state.get() != Device::Closed {
            self.board.close_timer(registers.timer.get());
            registers.timer_state.set(Device::Closed);
        }
        if registers.port_state.get() != Device::Closed {
            self.board.close_port(registers.port.get());
            registers.port_state.set(Device::Closed);
        }
        self.step(Event::Stop);
    }

    pub(crate) fn set_waits(&mut self, waits: Waits) { self.memory.registers.waits.set(waits); }
    pub(crate) fn set_next_waits(&mut self, waits: Waits) { self.memory.registers.next_waits.set(waits); }

    /// [`Driver::request`] sends it.
    pub(crate) fn queue(&mut self, command: CommandWord) {
        let Memory { registers, commands, .. } = self.memory;
        let sequence = registers.next_sequence.get();
        registers.next_sequence.set(sequence.next());
        if !commands.push(QueuedCommand::new(command, sequence)) { self.board.failed(); }
    }
    pub(crate) fn queue_write(&mut self, page: PageId, source: Source, length: PageLength, checked: bool) {
        let registers = self.memory.registers;
        registers.write_page.set(page);
        registers.write_source.set(source);
        registers.write_length.set(length);
        registers.write_checked.set(u32::from(checked));
        registers.page_request.set(PageRequest::Write);
    }
    pub(crate) fn queue_read(&mut self, page: PageId, length: PageLength, checked: bool, marked: bool) {
        let registers = self.memory.registers;
        registers.read_page.set(page);
        registers.read_length.set(length);
        registers.read_checked.set(u32::from(checked));
        registers.read_marked.set(u32::from(marked));
        registers.page_request.set(PageRequest::Read);
    }
    pub(crate) fn hold_level(&mut self) { self.board.hold_level(true); }
    pub(crate) fn hold_level_from_idle(&mut self) { if self.memory.states.state(0) == Some(State::Idle) { self.hold_level(); } }
    /// The caller keeps the link's interrupts out.
    pub(crate) fn request(&mut self) { self.step(Event::Request); }

    pub(crate) fn accept_page(&mut self, accepted: bool) {
        self.memory.registers.pause.set(if accepted { Pause::Page } else { Pause::RefusedPage });
        self.step(Event::Accepted);
    }

    pub(crate) fn exchanged(&mut self) {
        self.memory.registers.port_state.set(Device::Idle);
        self.memory.words.note(self.board.first_received());
        self.step(Event::WireCompleted);
    }
    pub(crate) fn waited(&mut self) {
        let registers = self.memory.registers;
        self.board.stop_timer(registers.timer.get());
        registers.timer_state.set(Device::Idle);
        self.take_waits();
        self.step(Event::TimerExpired);
    }
    #[inline(never)]
    fn take_waits(&self) {
        let registers = self.memory.registers;
        let next = registers.next_waits.get();
        if next.after_command != Wait(0) {
            registers.waits.set(next);
            registers.next_waits.set(Waits { after_command: Wait(0), ..next });
        }
    }

    /// Runs in the interrupt. What needs memory of its own is a function of its own.
    fn step(&mut self, mut event: Event) {
        let states = self.memory.states;
        loop {
            self.memory.steps.note(states.0[0].get(), event);
            let Some(state) = states.state(0) else { return };
            let transition = state.transition(event);
            if let Some(next) = self.act(transition.handler, state) { event = next; continue; }
            let Some(next) = transition.next else { return };
            states.enter(next);
            event = Event::Enter;
        }
    }

    fn act(&mut self, handler: Handler, state: State) -> Option<Event> {
        let registers = self.memory.registers;
        match handler {
            Handler::Noop | Handler::Unexpected => None,
            Handler::EnterStopped => {
                if self.memory.states.state(1) != Some(State::Idle) { self.board.hold_level(false); }
                None
            }
            Handler::EnterIdle => { self.board.hold_level(false); None }
            Handler::Register => { self.open_devices(); None }
            Handler::SelectRequest => self.select(),
            Handler::TransmitCommand => {
                if state == State::CommandRetryTransmit {
                    registers.command.set(fallback_command(registers.sent.get()));
                    self.clear_sequence();
                }
                self.exchange_word(registers.command.get());
                registers.sent_before.set(registers.sent.get());
                registers.sent.set(registers.command.get());
                None
            }
            Handler::ValidateCommand => self.answered(),
            Handler::CommandDelay => {
                let waits = registers.waits.get();
                let answered = self.memory.states.state(1) == Some(State::CommandTransmit) && registers.command.get().command_id() != 0;
                self.wait(if answered { waits.after_command } else { waits.after_reply });
                None
            }
            Handler::TransmitAcknowledgment => {
                registers.acknowledgement.set(registers.acknowledgement.get().with_checksum());
                self.exchange_word(registers.acknowledgement.get());
                None
            }
            Handler::ValidateAcknowledgment => self.acknowledged(),
            Handler::CompletionDelay => {
                let waits = registers.waits.get();
                self.wait(match registers.pause.get() {
                    Pause::Reply => waits.after_reply,
                    Pause::SlowReply => waits.after_slow_reply,
                    Pause::Page => waits.after_page,
                    Pause::RefusedPage => waits.after_refused_page,
                });
                registers.pause.set(Pause::Reply);
                None
            }
            Handler::RetryDelay => { self.wait(registers.waits.get().after_command); None }
            Handler::RecoveryDelay => {
                let recoveries = registers.recoveries.get().increment();
                registers.recoveries.set(recoveries);
                if RetryLimit::new(registers.most_recoveries.get()).exceeded(recoveries) { return Some(Event::Exhausted); }
                self.wait(registers.before_recovery.get());
                None
            }
            Handler::TransmitRecovery => { self.exchange_word(RESET); None }
            Handler::ValidateRecovery => (self.board.first_received() != RESET_ANSWER).then_some(Event::Recover),
            Handler::Fail => { self.board.failed(); None }
            Handler::TransmitWrite => {
                let (length, checked) = (registers.write_length.get(), registers.write_checked.get() != 0);
                self.board.put_page(registers.write_page.get(), length, Some(registers.write_source.get()), if checked { Check::Sum } else { Check::None });
                self.exchange_page(length, checked);
                None
            }
            Handler::TransmitRead => {
                let length = registers.read_length.get();
                self.board.put_page(registers.read_page.get(), length, None, if registers.read_marked.get() != 0 { Check::Marker } else { Check::Zero });
                self.exchange_page(length, registers.read_checked.get() != 0);
                None
            }
            Handler::CompleteWrite => {
                let confirmed = registers.write_checked.get() == 0 || self.board.received(registers.write_length.get().bytes() + 2) == MARKER;
                let page = self.received_page();
                self.board.page_written(page, confirmed);
                None
            }
            Handler::CompleteRead => {
                let page = self.received_page();
                self.board.page_read(page);
                None
            }
        }
    }

    fn received_page(&self) -> PageId { PageId::new((self.board.first_received().raw() >> 16) as u16) }
    fn clear_sequence(&self) {
        let acknowledgement = &self.memory.registers.acknowledgement;
        acknowledgement.set(CommandWord::new(acknowledgement.get().raw() & !SEQUENCE_BITS));
    }

    #[inline(never)]
    fn open_devices(&mut self) {
        let registers = self.memory.registers;
        let port = self.board.open_port();
        let timer = self.board.open_timer();
        if let Ok(port) = port {
            registers.port.set(port);
            registers.port_state.set(Device::Idle);
        }
        if let Ok(timer) = timer {
            registers.timer.set(timer);
            registers.timer_state.set(Device::Idle);
        }
        self.board.select_pins();
        if port.is_err() || timer.is_err() { self.board.failed(); }
    }

    #[inline(never)]
    fn select(&mut self) -> Option<Event> {
        let Memory { registers, commands, states, words, .. } = self.memory;
        match registers.page_request.get() {
            PageRequest::None => {}
            request => {
                registers.page_request.set(PageRequest::None);
                return Some(if request == PageRequest::Write { Event::WritePage } else { Event::ReadPage });
            }
        }
        let chosen = if states.resending() {
            let expected = registers.expected_sequence.get();
            let restart = registers.recovery.get() == Recovery::Restart;
            if restart { words.restarts.set(words.restarts.get().saturating_add(1)); }
            commands.resend(if restart { expected.previous() } else { expected })
        } else {
            commands.pop()
        };
        match chosen {
            Some(record) => {
                registers.command.set(record.command);
                registers.acknowledgement.set(record.acknowledgement);
            }
            None if registers.sent.get() == CommandWord::new(0) => return Some(Event::Accepted),
            None => {
                registers.command.set(CommandWord::new(0));
                self.clear_sequence();
            }
        }
        None
    }

    #[inline(never)]
    fn answered(&mut self) -> Option<Event> {
        let registers = self.memory.registers;
        let reply = self.board.first_received();
        registers.reply.set(reply);
        let read = classify_command(&reply.wire_bytes(), registers.sent_before.get(), registers.acknowledgement.get(), registers.recovery.get().mode(),
            self.memory.states.state(1) == Some(State::CompletionDelay) && self.memory.states.state(2) == Some(State::RecoveryTransmit)).ok()?;
        registers.acknowledgement.set(read.acknowledgement);
        registers.recovery.set(read.recovery.into());
        outcome(read.outcome, read.recovery)
    }
    #[inline(never)]
    fn acknowledged(&mut self) -> Option<Event> {
        let registers = self.memory.registers;
        let read = classify_ack(&self.board.first_received().wire_bytes(), ResponseContext {
            current_command: registers.sent.get(),
            previous_command: registers.sent_before.get(),
            last_response: Some(registers.reply.get()),
            expected_sequence: registers.expected_sequence.get(),
            recovery: registers.recovery.get().mode(),
            busy_count: registers.busy_replies.get(),
            busy_limit: RetryLimit::new(registers.most_busy_replies.get()),
        }).ok()?;
        registers.recovery.set(read.recovery.into());
        if read.acknowledges_previous {
            let answer = self.board.replied(registers.reply.get());
            if answer == Answer::Slow { registers.pause.set(Pause::SlowReply); }
            registers.expected_sequence.set(read.expected_sequence);
            registers.recoveries.set(RetryCount::new(0));
            registers.recovery.set(if answer == Answer::Slow { Recovery::Normal } else { Recovery::Awaiting });
        }
        registers.busy_replies.set(read.busy_count);
        outcome(read.outcome, read.recovery)
    }

    fn wait(&mut self, wait: Wait) {
        let registers = self.memory.registers;
        registers.timer_state.set(Device::Running);
        if self.board.start_timer(registers.timer.get(), wait).is_err() { self.board.failed(); }
    }
    fn exchange_word(&mut self, word: CommandWord) {
        self.board.put_word(word);
        self.exchange(WORD_BYTES);
    }
    fn exchange_page(&mut self, length: PageLength, checked: bool) { self.exchange(length.bytes() + 2 + usize::from(checked)); }
    fn exchange(&mut self, bytes: usize) {
        let registers = self.memory.registers;
        self.memory.words.note(self.board.first_sent());
        registers.port_state.set(Device::Running);
        if self.board.exchange(registers.port.get(), bytes).is_err() { self.board.failed(); }
    }
}

fn outcome(outcome: ResponseOutcome, recovery: RecoveryMode) -> Option<Event> {
    match outcome {
        ResponseOutcome::Accepted => None,
        ResponseOutcome::Busy => Some(Event::Busy),
        ResponseOutcome::Recover => Some(Event::Recover),
        ResponseOutcome::Invalid(_) if recovery != RecoveryMode::Awaiting => Some(Event::Invalid),
        ResponseOutcome::Invalid(_) | ResponseOutcome::RetryExhausted => Some(Event::Exhausted),
    }
}

impl Registers {
    fn set_up(&self, setup: Setup) {
        self.waits.set(setup.waits);
        self.before_recovery.set(setup.before_recovery);
        self.most_recoveries.set(setup.recoveries);
        self.most_busy_replies.set(setup.busy_replies);
    }
    fn clear(&self) {
        let waits = Waits { after_command: Wait(0), after_reply: Wait(0), after_slow_reply: Wait(0), after_page: Wait(0), after_refused_page: Wait(0) };
        self.set_up(Setup { waits, before_recovery: Wait(0), recoveries: 0, busy_replies: 0 });
        self.next_waits.set(waits);
        for word in [&self.unused_blink, &self.unused_reply_callback, &self.write_checked, &self.unused_write_callback, &self.read_checked, &self.read_marked,
            &self.unused_read_callback, &self.port, &self.timer] { word.set(0); }
        for half in [&self.unused_54, &self.unused_5c] { half.set(0); }
        for byte in self.unused_8d.iter().chain(&self.unused_91) { byte.set(0); }
        for word in [&self.command, &self.acknowledgement, &self.sent, &self.sent_before, &self.reply] { word.set(CommandWord::new(0)); }
        for page in [&self.write_page, &self.read_page] { page.set(PageId::new(0)); }
        for length in [&self.write_length, &self.read_length] { length.set(PageLength(0)); }
        self.write_source.set(Source(0));
        self.page_request.set(PageRequest::None);
        self.pause.set(Pause::Reply);
        self.port_state.set(Device::Closed);
        self.timer_state.set(Device::Closed);
        self.next_sequence.set(Sequence::FIRST);
        self.expected_sequence.set(Sequence::FIRST);
        self.recoveries.set(RetryCount::new(0));
        self.busy_replies.set(RetryCount::new(0));
        self.recovery.set(Recovery::Normal);
    }
}
