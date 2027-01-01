//! The entries of the writer, the interrupts and the timer. Each becomes a message to the task.
use core::mem::MaybeUninit;
use core::ptr::addr_of_mut;

use xm1_movie::clip::{BusAddress, End, Part, Ring, SAFE_FROM_CUTS};
use xm1_movie::engine::{Banks, Source};
use xm1_movie::file::{FileTime, Indexes, HEADER_BYTES, SECTOR};
use xm1_movie::format::{Format, Rate, Size};
use xm1_movie::task::{Event, Opening, Question, Status, Task};

use crate::card::{self, Step};
use crate::devices::{self, Camera};
use crate::stock::*;
use crate::tags;

const MACHINE: u32 = 0x014d_dd58;
const PRIORITY: u32 = 4;
const SLOTS: usize = 8;
const RING: Ring = Ring { at: BusAddress(0x4780_0000), slot_bytes: 8 << 20 };
/// The sound's place while no buffer is named.
const SPILL: Part = Part { at: BusAddress(0x4733_5200), bytes: 2048 };
/// The recording task's: the picture after which the clip ends.
const LAST_PICTURE: u32 = 0x0157_bdf0 + 0x81d8;
const TICK_MILLISECONDS: u32 = 100;
/// More than the 200 ms of a picture and the 150 ms of a piece.
const MOST_SILENT_TICKS: u32 = 3;

#[repr(u16)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Code {
    Start = 0x2b00,
    Open = 0x2b0a,
    First = 0x2b0b,
    Picture = 0x2b0c,
    Close = 0x2b0d,
    Thumbnail = 0x2b10,
    Stop = 0x2b13,
    EngineNotice = 0x2b20,
    SoundPiece = 0x2b21,
    Copied = 0x2b22,
    Tick = 0x2b23,
    Card = 0x2b24,
}
const CODES: [Code; 12] = [
    Code::Start, Code::Open, Code::First, Code::Picture, Code::Close, Code::Thumbnail, Code::Stop, Code::EngineNotice, Code::SoundPiece, Code::Copied,
    Code::Tick, Code::Card,
];

const RECEIVED: u32 = 1;
const NO_MORE: u32 = 0x5b;
/// Every code is one event, and the message says which code it was.
static EVENTS: [[u32; 2]; CODES.len() + 1] = {
    let mut events = [[0xffff, 0]; CODES.len() + 1];
    let mut index = 0;
    while index < CODES.len() {
        events[index] = [CODES[index] as u32, RECEIVED];
        index += 1;
    }
    events
};
static REACTIONS: [Reaction; 2] = [Reaction { event: RECEIVED, function: Some(receive) }, Reaction { event: NO_MORE, function: None }];
struct States([*const Reaction; 1]);
unsafe impl Sync for States {}
static STATES: States = States([REACTIONS.as_ptr()]);

/// Why a clip ended, for the screen's message.
#[repr(u32)]
#[derive(Clone, Copy)]
enum Told { AsAsked = 0, CardFull = 1, LongestClip = 2, CardTooSlow = 3, Fault = 4 }

impl Told {
    const fn of(end: End, limit: Limit) -> Self {
        match end {
            // The recording task ends a clip at its limit with the same stop as after the button.
            End::Button => match limit {
                Limit::NotReached => Self::AsAsked,
                Limit::Card => Self::CardFull,
                Limit::LongestClip => Self::LongestClip,
            },
            End::Play | End::LowBattery | End::SwitchOff => Self::AsAsked,
            End::CardFull => Self::CardFull,
            End::TimeLimit => Self::LongestClip,
            End::CardTooSlow => Self::CardTooSlow,
            End::SecondTooLarge | End::WriteFailed | End::CardOut | End::EngineSilent => Self::Fault,
        }
    }
}

/// The recording task's limit is the shorter of the longest clip and what the card had room for at the start.
#[derive(Clone, Copy)]
enum Limit { NotReached, Card, LongestClip }

/// The last clip's [`Told`] and the number of clips since the start. The number changes last.
#[repr(C)]
struct Ended { why: Told, clips: u32 }
#[no_mangle]
#[link_section = ".data.ended"]
static mut xm1_movie_task_ended: Ended = Ended { why: Told::AsAsked, clips: 0 };

fn tell(why: Told) {
    unsafe {
        let ended = addr_of_mut!(xm1_movie_task_ended);
        addr_of_mut!((*ended).why).write_volatile(why);
        let clips = addr_of_mut!((*ended).clips);
        clips.write_volatile(clips.read_volatile().wrapping_add(1));
    }
}

struct Running {
    task: Task<'static, Camera, SLOTS>,
    engine_silent: u32,
    sound_silent: u32,
    timer: u32,
    /// So far, up to the recording task's limit, and of the longest clip.
    pictures: u32,
    limit: u32,
    longest: u32,
}
#[link_section = ".data.state"]
static mut RUNNING: MaybeUninit<Running> = MaybeUninit::uninit();
#[link_section = ".data.state"]
static mut LENGTH_SECTOR: [u8; SECTOR] = [0; SECTOR];
#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Closed,
    Running,
    /// A clip that the task does not record. Each question up to the close gets a fault.
    Refused,
}
#[link_section = ".data.state"]
static mut STATE: State = State::Closed;

pub fn post(code: Code, first: u32) { unsafe { xm1_stock_machine_post(MACHINE, code as u32, first, 0, 0) } }

fn ask(code: Code, place: Place, request: u32, words: u32) {
    copy_words(place.at(), request, words);
    post(code, 0);
}

#[no_mangle]
/// `list` is one of the general machine task's.
extern "C" fn xm1_movie_task_open(list: u32, request: u32) {
    unsafe {
        xm1_stock_machine_enter(MACHINE, list, 0, PRIORITY, 0, EVENTS.as_ptr(), STATES.0.as_ptr(), DATA);
        xm1_stock_11d42b4(1);
    }
    ask(Code::Open, Place::Open, request, 18);
}
#[no_mangle]
extern "C" fn xm1_movie_task_first() { post(Code::First, 0) }
#[no_mangle]
extern "C" fn xm1_movie_task_start(request: u32) { ask(Code::Start, Place::Start, request, 84) }
#[no_mangle]
extern "C" fn xm1_movie_task_picture(request: u32) { ask(Code::Picture, Place::Picture, request, 5) }
#[no_mangle]
extern "C" fn xm1_movie_task_stop(request: u32) { ask(Code::Stop, Place::Stop, request, 3) }
#[no_mangle]
extern "C" fn xm1_movie_task_close(request: u32) { ask(Code::Close, Place::Close, request, 6) }

extern "C" fn tick() { post(Code::Tick, 0) }

fn refuse(code: Code) {
    let question = match code {
        Code::Open => Question::Open,
        Code::Start => Question::Start,
        Code::Picture => Question::Picture,
        Code::Stop => Question::Stop,
        Code::Close => {
            unsafe {
                STATE = State::Closed;
                xm1_stock_machine_leave(MACHINE);
            }
            tell(Told::Fault);
            Question::Close
        }
        _ => return,
    };
    answer(question, Status::FAULT);
}

unsafe extern "C" fn receive(machine: *const Machine) {
    let message = *(*machine).message;
    let Some(code) = CODES.into_iter().find(|&code| code as u16 == message.code) else { return };
    let running = &raw mut RUNNING;
    if code == Code::Open {
        card::forget_file();
        STATE = if read(Place::Open.at()) == NORMAL_SPEED { State::Running } else { State::Refused };
        if STATE == State::Running { open(running, set_up()); }
    }
    match STATE {
        State::Closed => return,
        State::Refused => return refuse(code),
        State::Running => {}
    }
    let running = (*running).assume_init_mut();
    running.take(code, message.first);
    if running.task.is_done() {
        STATE = State::Closed;
        xm1_stock_timer_cancel(running.timer);
        devices::power_off();
        xm1_stock_machine_leave(MACHINE);
        tell(Told::of(running.task.end(), running.reached()));
        // The recording task may open the next clip as soon as it has this answer.
        answer(Question::Close, devices::close_status());
    }
}

impl Running {
    const fn reached(&self) -> Limit {
        if self.pictures < self.limit {
            Limit::NotReached
        } else if self.limit < self.longest {
            Limit::Card
        } else {
            Limit::LongestClip
        }
    }

    fn take(&mut self, code: Code, value: u32) {
        match code {
            Code::Open => self.task.event(Event::Open),
            Code::First => {}
            Code::Start => {
                // Every end moves it.
                self.limit = read(LAST_PICTURE);
                self.task.event(Event::Start);
            }
            Code::Picture => {
                let [latest, picture, written] = [0, 4, 8].map(|offset| BusAddress(read(Place::Picture.at() + offset)));
                self.engine_silent = 0;
                self.pictures += 1;
                self.task.event(Event::Picture(Source([picture, written, latest])));
            }
            Code::Stop => self.task.event(Event::Stop),
            Code::Close => {
                let created = FileTime(tags::file_time());
                self.task.event(Event::Close { created, tags: tags::block() });
            }
            Code::Thumbnail => self.task.event(Event::Thumbnail),
            Code::EngineNotice => {
                self.engine_silent = 0;
                while devices::has_notice() { self.task.event(Event::EngineNotice); }
            }
            Code::SoundPiece => {
                self.sound_silent = 0;
                self.task.event(Event::SoundPiece);
            }
            Code::Copied => self.task.event(Event::Copied),
            Code::Tick => self.tick(),
            Code::Card => match card::go_on(value) {
                Step::Busy => {}
                Step::Ended(outcome) => self.task.event(Event::Card(outcome)),
            },
        }
    }

    fn tick(&mut self) {
        self.engine_silent = if self.task.waits_for_engine() { self.engine_silent + 1 } else { 0 };
        self.sound_silent = if self.task.waits_for_sound() { self.sound_silent + 1 } else { 0 };
        if self.engine_silent > MOST_SILENT_TICKS {
            self.engine_silent = 0;
            self.task.event(Event::EngineLate);
        }
        if self.sound_silent > MOST_SILENT_TICKS {
            self.sound_silent = 0;
            self.task.event(Event::SoundLate);
        }
    }
}

pub fn answer(to: Question, status: Status) {
    let place = match to {
        Question::Open => Place::Open.at() + 68,
        Question::Start => Place::Start.at(),
        Question::Picture => Place::Picture.at() + 16,
        Question::Stop => Place::Stop.at(),
        Question::Close => Place::Close.at() + 20,
    };
    let function: Answer = unsafe { core::mem::transmute(read(place) as usize) };
    function(status.0);
}

/// Word 0 of the setup. High-speed films have 1, with sizes and rate values of their own.
const NORMAL_SPEED: u32 = 0;

/// The sizes and rates of the recording task's setup.
fn format() -> Format {
    let [size, rate] = [4, 8].map(|offset| read(Place::Open.at() + offset));
    let size = match size {
        0 => Size::Vga,
        2 => Size::Hd,
        _ => Size::Full,
    };
    let rate = match rate {
        60 if size != Size::Vga => Rate::Sixty,
        24 if size != Size::Vga => Rate::TwentyFour,
        _ => Rate::Thirty,
    };
    let Some(format) = Format::new(size, rate) else { unreachable!() };
    format
}

/// The first configuration item of a format's rate value.
const fn rate_item(format: Format) -> u32 {
    match (format.size(), format.rate()) {
        (Size::Full, Rate::Sixty) => 0x9b95,
        (Size::Full, Rate::Thirty) => 0x9b97,
        (Size::Full, Rate::TwentyFour) => 0x9b99,
        (Size::Hd, Rate::Sixty) => 0x9b9b,
        (Size::Hd, Rate::Thirty) => 0x9b9d,
        (Size::Hd, Rate::TwentyFour) => 0x9b9f,
        (Size::Vga, _) => 0x9ba1,
    }
}

/// Stock's writer below the file service knows neither a name before the close nor data behind the pieces.
const INDEXES: Indexes = if cfg!(movie_safe_from_cuts) { SAFE_FROM_CUTS } else { Indexes::None };

struct Setup { format: Format, limit: u16, seconds: u16, space: u32, timer: u32 }

/// Stock's header planner takes 1,236 bytes of Task 29's 3,072 bytes of stack, so this runs before [`open`] has its frame.
#[inline(never)]
fn set_up() -> Setup {
    let format = format();
    let item = rate_item(format);
    // The longest clip stands 21 items before the rate value.
    let [limit, seconds] = [item, item - 21].map(|item| unsafe { xm1_stock_configuration_half(item) } as u16);
    let space = unsafe { xm1_stock_space_for_clip(0, read(Place::Open.at() + 4), 0) };
    tags::prepare(format, limit, seconds, space);
    devices::power_on();
    let mut timer = 0;
    unsafe { xm1_stock_timer_start(TICK_MILLISECONDS, 1, tick, &mut timer) };
    Setup { format, limit, seconds, space: u32::try_from(space).unwrap_or(u32::MAX), timer }
}

/// The work begins when this frame is gone.
#[inline(never)]
fn open(running: *mut MaybeUninit<Running>, Setup { format, limit, seconds, space, timer }: Setup) {
    let [first, second] = [20, 28].map(|offset| Part { at: BusAddress(read(Place::Open.at() + offset)), bytes: read(Place::Open.at() + offset + 4) });
    let header = read(Place::Open.at() + 44);
    let task = Task::new(Camera, Opening {
        format,
        limit,
        banks: Banks { first, second },
        spill: SPILL,
        ring: RING,
        header: unsafe { &mut *(header as *mut [u8; HEADER_BYTES]) },
        // Stock's header code uses this memory only after the last index is on the card.
        index: unsafe { core::slice::from_raw_parts_mut(tags::SPARE as *mut u8, tags::SPARE_BYTES as usize) },
        sector: unsafe { &mut *addr_of_mut!(LENGTH_SECTOR) },
        indexes: INDEXES,
        most_seconds: seconds.into(),
        most_bytes: space,
        created: FileTime(0),
    });
    unsafe { (*running).write(Running { task, engine_silent: 0, sound_silent: 0, timer, pictures: 0, limit: u32::MAX, longest: u32::from(seconds) * format.rate().pictures() }) };
}
