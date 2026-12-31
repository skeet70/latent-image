use crate::attention::{Attention, Edge};
use crate::driver::{Answer, Board, Commands, Driver, Memory as DriverMemory, PageLength, Registers, Setup, Source, States, Steps, Wait, Waits, Words};
use crate::frame::{byte_checksum, CommandWord, PageId};
use crate::reply::{self, Reply, Request, FAULTS};
use crate::shared::{Callback, Shared};

/// A message to the link's task, as stock's queue delivers it.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Header {
    pub(crate) request: Request,
    pub(crate) sender: u8,
    pub(crate) receiver: u8,
    pub(crate) bytes: u32,
    pub(crate) payload: u32,
}

const PAYLOAD_WORDS: usize = 12;
const REPLIES: usize = 10;
const MOST_COMMANDS: u32 = 10;
/// Bits for the 512 commands.
pub(crate) const COMMAND_BYTES: usize = 64;

/// Stock's `0x91a548`.
#[repr(C)]
pub(crate) struct Task {
    pub(crate) message: Shared<Header>,
    pub(crate) payload: [Shared<u32>; PAYLOAD_WORDS],
    setup: Shared<Setup>,
    unused_blink: Shared<u32>,
    shortest: Shared<Waits>,
    quick: Shared<Waits>,
    slow: Shared<Waits>,
    pub(crate) attention: Attention,
    unused_b0: Shared<u32>,
    replies: [Shared<u32>; REPLIES],
    replies_count: Shared<u8>,
    unused_dd: [Shared<u8>; 3],
    unused_e0: [Shared<u32>; 10],
    write_caller: Shared<Callback>,
    read_page: Shared<PageId>,
    read_length: Shared<PageLength>,
    read_checked: Shared<u32>,
    read_marked: Shared<u32>,
    read_caller: Shared<Callback>,
    observer: Shared<Callback>,
    faults: Shared<[u8; FAULTS]>,
    unused_129: Shared<u8>,
    tone: Shared<u16>,
    supported: [Shared<u8>; COMMAND_BYTES],
    all_picture_modes: Shared<u32>,
    support_known: Shared<u32>,
}
const _: () = assert!(core::mem::size_of::<Task>() == 0x174);
const _: () = assert!(core::mem::offset_of!(Task, attention) == 0x9c);
const _: () = assert!(core::mem::offset_of!(Task, write_caller) == 0x108);
const _: () = assert!(core::mem::offset_of!(Task, supported) == 0x12c);

/// A command whose reply is due, the oldest first.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Pending {
    request: Request,
    /// The request's caller hears of the reply to its last command only.
    last: u16,
    command: CommandWord,
    caller: Callback,
    /// Not sent, and answered with the command before it.
    withheld: u32,
}
const PENDING: u32 = 16;

/// Stock's `0x9737b8`.
#[repr(C)]
pub(crate) struct Ring {
    slots: [Shared<Pending>; PENDING as usize],
    write: Shared<u32>,
    read: Shared<u32>,
    count: Shared<u32>,
}
const _: () = assert!(core::mem::size_of::<Ring>() == 0x10c);
fn after(index: u32) -> u32 { if index + 1 < PENDING { index + 1 } else { 0 } }
impl Ring {
    fn clear(&self) { for word in [&self.write, &self.read, &self.count] { word.set(0); } }
    fn room(&self) -> u32 { PENDING.saturating_sub(self.count.get()) }
    fn push(&self, pending: Pending) {
        let write = self.write.get();
        if let Some(slot) = self.slots.get(write as usize) { slot.set(pending); }
        self.write.set(after(write));
        self.count.set(self.count.get() + 1);
    }
    fn first(&self) -> Option<Pending> {
        if self.count.get() == 0 { return None; }
        self.slots.get(self.read.get() as usize).map(Shared::get)
    }
    fn pop(&self) -> Option<Pending> {
        let pending = self.first()?;
        self.read.set(after(self.read.get()));
        self.count.set(self.count.get() - 1);
        Some(pending)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
enum State { Closed = 1, Open = 2 }

/// Now, and the three before. Stock's `0x973760`.
#[repr(C)]
pub(crate) struct LinkStates([Shared<u32>; 4]);
#[cfg(test)]
impl LinkStates {
    pub(crate) fn begin(&self) { self.0[0].set(State::Closed as u32); }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
enum Event { Enter = 0, Message = 1, Open = 2, Close = 3, Commands = 4, Replied = 5, Write = 6, Written = 7, Read = 8, HasRead = 9 }

const HISTORY: usize = 16;
/// The last states and events, for a reader over USB. Stock's `0x957a1c`.
#[repr(C)]
pub(crate) struct LinkSteps {
    steps: [[Shared<u32>; 2]; HISTORY],
    next: Shared<u32>,
}
impl LinkSteps {
    fn note(&self, state: u32, event: Event) {
        let index = self.next.get();
        let next = if (index as usize) + 1 < HISTORY { index + 1 } else { 0 };
        for (index, step) in [(index, [state, event as u32]), (next, [0, 0])] {
            if let Some(slot) = self.steps.get(index as usize) { slot[0].set(step[0]); slot[1].set(step[1]); }
        }
        self.next.set(next);
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Memory {
    pub(crate) task: &'static Task,
    pub(crate) ring: &'static Ring,
    pub(crate) states: &'static LinkStates,
    pub(crate) steps: &'static LinkSteps,
    pub(crate) registers: &'static Registers,
    pub(crate) commands: &'static Commands,
    pub(crate) driver_states: &'static States,
    pub(crate) driver_steps: &'static Steps,
    pub(crate) words: &'static Words,
}
impl Memory {
    pub(crate) fn driver<B: Board>(self, board: &mut B) -> Driver<'_, B> {
        let Self { registers, commands, driver_states: states, driver_steps: steps, words, .. } = self;
        Driver { memory: DriverMemory { registers, commands, states, steps, words }, board }
    }
}

/// What a caller, or the link's observer, is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Status { Done = 0, Closed = 1, PageDamaged = 2, WriteUnconfirmed = 3, LensFault = 4 }

/// The version in the lens's descriptor times a hundred.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct LensVersion(pub(crate) u16);

/// A key of the settings bank.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Key(pub(crate) u32);

pub(crate) trait Services: Board {
    type Locked;
    fn lock(&mut self) -> Self::Locked;
    fn unlock(&mut self, locked: Self::Locked);
    fn setting(&mut self, key: Key) -> u8;
    fn lens_version(&mut self) -> LensVersion;
    fn call(&mut self, callback: Callback, status: Status, data: *const u8) -> u32;
    /// The sum of the page's bytes, and the byte after them.
    fn page_sum(&self, address: u32, length: PageLength) -> (u8, u8);
    fn clear_pin(&mut self);
    /// Pulls the pin low, or leaves it to the lens.
    fn pull_pin(&mut self, pulled: bool);
    fn pin_high(&mut self) -> bool;
    fn register_interrupt(&mut self, edge: Edge, interrupt: &Shared<u32>);
    fn release_interrupt(&mut self, interrupt: u32);
}

struct Group { keys: [Key; 5] }
const SETUP: Group = Group { keys: [Key(0x4053), Key(0x4054), Key(0x4056), Key(0x4057), Key(0x4058)] };
const SHORTEST: Group = Group { keys: [Key(0x405a), Key(0x405b), Key(0x405d), Key(0x405e), Key(0x405f)] };
const QUICK: Group = Group { keys: [Key(0x3e0090), Key(0x3e0091), Key(0x3e0094), Key(0x3e0095), Key(0x3e0096)] };
const SLOW: Group = Group { keys: [Key(0x3e0098), Key(0x3e0099), Key(0x3e0094), Key(0x3e0095), Key(0x3e0096)] };
const BEFORE_RECOVERY: Key = Key(0x4061);
const RECOVERIES: Key = Key(0x4062);
const BUSY_REPLIES: Key = Key(0x4063);
const CAMERA_COMMANDS: Key = Key(0x4000);
const LENS_COMMANDS: Key = Key(0x3e00bf);

fn setting(services: &mut impl Services, key: Key, default: u8) -> u32 {
    u32::from(match services.setting(key) { 0 | 0xff => default, value => value })
}
impl Group {
    fn read(&self, services: &mut impl Services) -> Waits {
        let [after_command, after_reply, after_slow_reply, after_page, after_refused_page] = self.keys;
        Waits {
            after_command: Wait(setting(services, after_command, 50) * 10),
            after_reply: Wait(setting(services, after_reply, 50) * 10),
            after_slow_reply: Wait(setting(services, after_slow_reply, 20) * 100),
            after_page: Wait(setting(services, after_page, 20) * 100),
            after_refused_page: Wait(setting(services, after_refused_page, 20) * 100),
        }
    }
}
impl Waits {
    fn no_shorter_than(self, other: Self) -> Self {
        let longer = |one: Wait, two: Wait| Wait(one.0.max(two.0));
        Self {
            after_command: longer(self.after_command, other.after_command),
            after_reply: longer(self.after_reply, other.after_reply),
            after_slow_reply: longer(self.after_slow_reply, other.after_slow_reply),
            after_page: longer(self.after_page, other.after_page),
            after_refused_page: longer(self.after_refused_page, other.after_refused_page),
        }
    }
}

/// The commands of a lens whose tables do not say which it has.
const fn early_commands(version: u16) -> [u8; COMMAND_BYTES] {
    const RANGES: [(u16, u16); 21] = [(0, 0), (18, 22), (24, 24), (31, 34), (36, 36), (38, 39), (48, 48), (63, 64), (80, 80), (84, 86), (88, 88), (96, 98), (160, 160), (168, 168),
        (192, 192), (200, 201), (255, 255), (272, 282), (288, 289), (336, 340), (352, 352)];
    let mut commands = [0; COMMAND_BYTES];
    let mut range = 0;
    while range < RANGES.len() {
        let mut command = RANGES[range].0;
        while command <= RANGES[range].1 { commands[command as usize / 8] |= 1 << (command % 8); command += 1; }
        range += 1;
    }
    if version != 100 { commands[169 / 8] |= 1 << (169 % 8); }
    if version == 110 { commands[50 / 8] |= 1 << (50 % 8); }
    commands
}
static VERSION_100: [u8; COMMAND_BYTES] = early_commands(100);
static VERSION_101: [u8; COMMAND_BYTES] = early_commands(101);
static VERSION_110: [u8; COMMAND_BYTES] = early_commands(110);

const REFRESH: CommandWord = CommandWord::new(0xff << 6);
fn needs_refresh(command: CommandWord) -> bool { matches!(command.command_id(), 0x40 | 0x56 | 0x58 | 0x62 | 0x80 | 0xa8 | 0xa9) }

const PAGE_REFUSED: u32 = 0;
const PAGE_ACCEPTED: u32 = 1;
const PAGE_CLOSES: u32 = 2;

pub(crate) struct Link<'a, S> { pub(crate) memory: Memory, pub(crate) services: &'a mut S }

impl<S: Services> Link<'_, S> {
    // `in-place.ld` places the functions that are not inlined.
    #[inline(never)]
    pub(crate) fn handle_message(&mut self) { self.step(Event::Message); }

    fn state(&self) -> Option<State> {
        match self.memory.states.0[0].get() { 1 => Some(State::Closed), 2 => Some(State::Open), _ => None }
    }
    fn enter(&self, state: State) {
        let states = &self.memory.states.0;
        for age in (1..4).rev() { states[age].set(states[age - 1].get()); }
        states[0].set(state as u32);
    }

    fn step(&mut self, mut event: Event) {
        loop {
            self.memory.steps.note(self.memory.states.0[0].get(), event);
            let Some(state) = self.state() else { return };
            let next = match (state, event) {
                (_, Event::Message) => match self.classify() { Some(next) => { event = next; continue; } None => None },
                (_, Event::Close) => Some(State::Closed),
                (State::Closed, Event::Enter) => { self.close(); None }
                (State::Closed, Event::Open) => { self.open(); Some(State::Open) }
                (State::Closed, Event::Commands) => { self.refuse_commands(); None }
                (State::Closed, Event::Write) => { self.refuse_page(Status::WriteUnconfirmed); None }
                (State::Closed, Event::Read) => { self.refuse_page(Status::PageDamaged); None }
                (State::Closed, Event::Replied | Event::Written | Event::HasRead) | (State::Open, Event::Enter | Event::Open) => None,
                (State::Open, Event::Commands) => { self.commands(); None }
                (State::Open, Event::Replied) => match self.replied() { Some(next) => { event = next; continue; } None => None },
                (State::Open, Event::Write) => { self.write(); None }
                (State::Open, Event::Written) => match self.written() { Some(next) => { event = next; continue; } None => None },
                (State::Open, Event::Read) => { self.read(); None }
                (State::Open, Event::HasRead) => match self.has_read() { Some(next) => { event = next; continue; } None => None },
            };
            let Some(next) = next else { return };
            self.enter(next);
            event = Event::Enter;
        }
    }

    fn classify(&self) -> Option<Event> {
        Some(match self.memory.task.message.get().request.0 {
            0x7200 => Event::Open,
            0x7201 => Event::Close,
            0x7251 => Event::Replied,
            0x7252 => Event::Write,
            0x7253 => Event::Written,
            0x7254 => Event::Read,
            0x7255 => Event::HasRead,
            0x7202..=0x725c => Event::Commands,
            _ => return None,
        })
    }

    fn word(&self, index: usize) -> u32 { self.memory.task.payload.get(index).map_or(0, Shared::get) }
    fn tell(&mut self, callback: Callback, status: Status, data: *const u8) { if let Some(callback) = callback.given() { self.services.call(callback, status, data); } }
    fn report(&mut self, status: Status) { self.tell(self.memory.task.observer.get(), status, self.memory.task.faults.address()); }

    fn answer(&mut self, pending: Pending, status: Status, reply: u32) {
        if pending.last == 0 { return; }
        let Some(caller) = pending.caller.given() else { return };
        match reply::read(pending.request, (reply >> 16) as u16) {
            None => {}
            Some(Reply::Nothing) => { self.services.call(caller, status, core::ptr::null()); }
            Some(Reply::Fields(fields)) => { self.services.call(caller, status, fields.as_ptr()); }
            Some(Reply::Faults(faults)) => {
                self.memory.task.faults.set(faults);
                self.services.call(caller, status, self.memory.task.faults.address());
            }
        }
    }

    #[inline(never)]
    fn open(&mut self) {
        let task = self.memory.task;
        self.services.pull_pin(false);
        self.services.clear_pin();
        task.attention.open();
        task.observer.set(Callback(self.word(1)));
        task.faults.set([0; FAULTS]);
        let setup = Setup {
            waits: SETUP.read(self.services),
            before_recovery: Wait(setting(self.services, BEFORE_RECOVERY, 30) * 100),
            recoveries: setting(self.services, RECOVERIES, 3),
            busy_replies: setting(self.services, BUSY_REPLIES, 10),
        };
        task.setup.set(setup);
        task.shortest.set(SHORTEST.read(self.services));
        task.quick.set(setup.waits);
        task.slow.set(setup.waits);
        self.memory.ring.clear();
        task.tone.set(0);
        task.support_known.set(0);
        task.all_picture_modes.set(1);
        for (command, key) in task.supported.iter().zip(CAMERA_COMMANDS.0..) { command.set(self.services.setting(Key(key))); }
        self.memory.driver(self.services).open(setup);
        self.tell(Callback(self.word(0)), Status::Done, core::ptr::null());
    }

    #[inline(never)]
    fn close(&mut self) {
        let task = self.memory.task;
        let locked = self.services.lock();
        self.memory.driver(self.services).stop_devices();
        self.services.unlock(locked);
        self.memory.driver(self.services).close();
        for reply in &task.replies { reply.set(0); }
        while let Some(pending) = self.memory.ring.pop() { self.answer(pending, Status::Closed, 0); }
        let nothing = [0; 8];
        self.tell(task.write_caller.get(), Status::WriteUnconfirmed, nothing.as_ptr());
        task.write_caller.set(Callback::NONE);
        self.tell(task.read_caller.get(), Status::PageDamaged, nothing.as_ptr());
        task.read_caller.set(Callback::NONE);
        let locked = self.services.lock();
        let waiting = task.attention.close();
        self.services.unlock(locked);
        if let Some(waiting) = waiting { self.services.call(waiting, Status::Done, core::ptr::null()); }
        if task.message.get().request == Request(0x7201) { self.tell(Callback(self.word(0)), Status::Done, core::ptr::null()); }
    }

    fn refuse_commands(&mut self) {
        let request = self.memory.task.message.get().request;
        if self.count() != 0 { self.answer(Pending { request, last: 1, command: CommandWord::new(0), caller: Callback(self.word(0)), withheld: 0 }, Status::Closed, 0); }
    }
    fn refuse_page(&mut self, status: Status) { self.tell(Callback(self.word(4)), status, [0; 8].as_ptr()); }

    fn count(&self) -> u32 { self.word(11) & 0xff }

    #[inline(never)]
    fn commands(&mut self) {
        let request = self.memory.task.message.get().request;
        let caller = Callback(self.word(0));
        let count = self.count();
        if count > MOST_COMMANDS || self.memory.ring.room() < count + 1 {
            self.refuse_commands();
            return;
        }
        for index in 0..count {
            let command = CommandWord::new(self.word(1 + index as usize));
            let last = index + 1 == count;
            let pending = Pending { request, last: u16::from(last), command, caller, withheld: 0 };
            if self.withholds(request, command) {
                if self.memory.ring.first().is_none() { self.answer(pending, Status::Done, 0); } else { self.memory.ring.push(Pending { withheld: 1, ..pending }); }
                continue;
            }
            self.send(pending);
            if last && needs_refresh(command) { self.send(Pending { request: Request::REFRESH, last: 1, command: REFRESH, caller: Callback::NONE, withheld: 0 }); }
        }
    }
    fn send(&mut self, pending: Pending) {
        self.memory.ring.push(pending);
        self.memory.driver(self.services).hold_level();
        let locked = self.services.lock();
        let mut driver = self.memory.driver(self.services);
        driver.queue(pending.command);
        driver.request();
        self.services.unlock(locked);
    }
    fn withholds(&self, request: Request, command: CommandWord) -> bool {
        let task = self.memory.task;
        let number = command.command_id();
        let supported = task.supported.get(usize::from(number / 8)).is_none_or(|commands| commands.get() >> (number % 8) & 1 != 0);
        if task.support_known.get() != 0 && !supported { return true; }
        let value = (command.raw() >> 16) as u16;
        match request {
            Request::TONE => value == task.tone.get(),
            Request::PICTURE_MODE => task.all_picture_modes.get() == 0 && !matches!(value & 15, 0 | 4),
            _ => false,
        }
    }

    #[inline(never)]
    fn replied(&mut self) -> Option<Event> {
        let task = self.memory.task;
        let failed = self.word(1) != 0;
        let mut status = if failed { Status::Closed } else { Status::Done };
        let count = task.replies_count.get();
        if let Some(slot) = task.replies.get(usize::from(count)) {
            slot.set(self.word(0));
            task.replies_count.set(count + 1);
        }
        let first = task.replies[0].get();
        let answered = self.memory.ring.pop();
        if let Some(pending) = answered {
            self.answer(pending, status, first);
            if pending.last != 0 { task.replies_count.set(0); }
        }
        while self.memory.ring.first().is_some_and(|pending| pending.withheld != 0) {
            if let Some(pending) = self.memory.ring.pop() {
                self.answer(pending, status, 0);
                if pending.last != 0 { task.replies_count.set(0); }
            }
        }
        if let Some(Pending { request, command, .. }) = answered {
            if request == Request::TONE { task.tone.set((command.raw() >> 16) as u16); }
            if request == Request::FAULTS && !failed && first >> 16 != 0 { status = Status::LensFault; }
        }
        if status == Status::Done { return None; }
        self.report(status);
        Some(Event::Close)
    }

    fn page_length(&self, exponent: u32) -> Option<PageLength> { 1u32.checked_shl(exponent & 0xff).and_then(PageLength::new) }
    fn request_page(&mut self) {
        self.memory.driver(self.services).hold_level_from_idle();
        let locked = self.services.lock();
        self.memory.driver(self.services).request();
        self.services.unlock(locked);
    }
    fn write(&mut self) {
        let Some(length) = self.page_length(self.word(2)) else { return self.refuse_page(Status::WriteUnconfirmed) };
        let (page, source, checked) = (PageId::new(self.word(0) as u16), Source(self.word(1)), self.word(3) != 0);
        self.memory.task.write_caller.set(Callback(self.word(4)));
        self.memory.driver(self.services).queue_write(page, source, length, checked);
        self.request_page();
    }
    fn read(&mut self) {
        let Some(length) = self.page_length(self.word(1)) else { return self.refuse_page(Status::PageDamaged) };
        let task = self.memory.task;
        let (page, checked, marked) = (PageId::new(self.word(0) as u16), self.word(2), self.word(3));
        task.read_caller.set(Callback(self.word(4)));
        task.read_page.set(page);
        task.read_length.set(length);
        task.read_checked.set(checked);
        task.read_marked.set(marked);
        self.memory.driver(self.services).queue_read(page, length, checked != 0, marked != 0);
        self.request_page();
    }

    fn written(&mut self) -> Option<Event> {
        let task = self.memory.task;
        let page = [self.word(0) as u16, 0, 0, 0];
        let status = if self.word(1) != 0 { Status::Done } else { Status::WriteUnconfirmed };
        self.end_page(&task.write_caller, status, page.as_ptr().cast())
    }
    fn has_read(&mut self) -> Option<Event> {
        let task = self.memory.task;
        let (page, address) = (self.word(0) as u16, self.word(1));
        let [low, high] = page.to_le_bytes();
        let status = if task.read_checked.get() != 0 {
            let (sum, check) = self.services.page_sum(address, task.read_length.get());
            if byte_checksum(&[low, high, sum]) == check { Status::Done } else { Status::PageDamaged }
        } else {
            Status::Done
        };
        let read = [u32::from(page), address];
        self.end_page(&task.read_caller, status, read.as_ptr().cast())
    }
    fn end_page(&mut self, caller: &Shared<Callback>, status: Status, data: *const u8) -> Option<Event> {
        let answer = match caller.get().given() {
            None => PAGE_ACCEPTED,
            Some(callback) => {
                let answer = self.services.call(callback, status, data);
                caller.set(Callback::NONE);
                answer
            }
        };
        match answer {
            PAGE_REFUSED => self.memory.driver(self.services).accept_page(false),
            PAGE_ACCEPTED => self.memory.driver(self.services).accept_page(true),
            PAGE_CLOSES => {
                self.report(Status::Closed);
                return Some(Event::Close);
            }
            _ => {}
        }
        None
    }

    /// Takes the waits and the commands from the lens's own tables.
    pub(crate) fn use_lens_tables(&mut self) {
        let task = self.memory.task;
        let shortest = task.shortest.get();
        let quick = QUICK.read(self.services).no_shorter_than(shortest);
        let slow = SLOW.read(self.services).no_shorter_than(shortest);
        let locked = self.services.lock();
        task.quick.set(quick);
        task.slow.set(slow);
        self.memory.driver(self.services).set_waits(quick);
        self.services.unlock(locked);
        let commands = match self.services.lens_version() {
            LensVersion(100) => &VERSION_100,
            LensVersion(101) => { task.all_picture_modes.set(0); &VERSION_101 }
            LensVersion(110) => &VERSION_110,
            LensVersion(200..) => {
                for (command, key) in task.supported.iter().zip(LENS_COMMANDS.0..) { command.set(command.get() & self.services.setting(Key(key))); }
                task.support_known.set(1);
                return;
            }
            LensVersion(_) => { task.support_known.set(1); return; }
        };
        for (command, known) in task.supported.iter().zip(commands) { command.set(command.get() & known); }
        task.support_known.set(1);
    }

    /// The waits between a reply and the next word.
    pub(crate) fn pace(&mut self, reply: CommandWord) -> Answer {
        let task = self.memory.task;
        match reply.command_id() {
            SLEEP => { let slow = task.slow.get(); self.memory.driver(self.services).set_waits(slow); }
            WAKE => { let quick = task.quick.get(); self.memory.driver(self.services).set_next_waits(quick); }
            0x14 | 0x15 | 0xc0 | 0xc9 | 0x111..=0x113 | 0x115 | 0x125 => return Answer::Slow,
            _ => {}
        }
        Answer::Quick
    }
}

const SLEEP: u16 = 0x12;
const WAKE: u16 = 0x13;
