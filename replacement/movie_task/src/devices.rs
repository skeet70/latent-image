//! The video engine, the sound unit, the converter and the copy, as `xm1_movie` asks for them.
use core::ptr::addr_of_mut;
use core::time::Duration;

use bounded_wait::camera;
use xm1_clock_chip::chip::{self, Chip, Link, SoundRegister};
use xm1_movie::clip::{BusAddress, Coded};
use xm1_movie::codec::{ConfigurationByte, Level, Step, Steps};
use xm1_movie::engine::{self, register::{MODE, NOTICES}, Register};
use xm1_movie::file::StoredLength;
use xm1_movie::sound;
use xm1_movie::task::{CardWork, Converter, Devices, Question, Status};

use crate::card;
use crate::messages::{self, post, Code};
use crate::stock::*;

/// Rows of stock's table at `0x7c9124`, which has the lines `0x4b` and `0x5c` for them.
const ENGINE_INTERRUPT: u32 = 0x52;
const SOUND_INTERRUPT: u32 = 0x26;
/// Bank done, coded and finished.
const NOTICE_BITS: u32 = 1 << 9 | 1 << 10 | 1 << 12 | 1 << 13 | 1 << 15;
/// Between the two readings, as in stock's handler.
const NOTICE_READS: u32 = 3;
/// The microphone level of the sound's settings, from 1.
const LEVEL: u32 = 0x008f_aef0 + 0x1864;
const TICK_MICROSECONDS: u32 = 10_000;
const TICK: Duration = Duration::from_micros(TICK_MICROSECONDS as u64);

#[derive(Clone, Copy)]
struct Shared {
    /// Notices that the task has not taken.
    notices: u32,
    engine_handle: u32,
    sound_handle: u32,
    converter_runs: bool,
    close_status: u32,
    /// The time that has been asked for: whole seconds, and the timer's counts of the next one.
    seconds: u32,
    counts: u32,
    last_count: u32,
}
#[link_section = ".data.state"]
static mut SHARED: Shared = Shared { notices: 0, engine_handle: 0, sound_handle: 0, converter_runs: false, close_status: 0, seconds: 0, counts: 0, last_count: 0 };

macro_rules! shared { ($field:ident) => { addr_of_mut!(SHARED.$field) }; }

pub fn has_notice() -> bool { unsafe { shared!(notices).read_volatile() != 0 } }
pub fn close_status() -> Status { Status(unsafe { shared!(close_status).read() }) }

pub fn power_on() {
    unsafe {
        xm1_stock_engine_clock_on();
        shared!(notices).write_volatile(0);
        xm1_stock_attach_interrupt(ENGINE_INTERRUPT, engine_interrupt, shared!(engine_handle));
        xm1_stock_attach_interrupt(SOUND_INTERRUPT, sound_interrupt, shared!(sound_handle));
        if !shared!(converter_runs).read() {
            shared!(converter_runs).write(true);
            follow(Steps::start_up(stored));
        }
    }
}

pub fn power_off() {
    unsafe {
        xm1_stock_detach_interrupt(shared!(engine_handle).read());
        xm1_stock_detach_interrupt(shared!(sound_handle).read());
        xm1_stock_engine_clock_off();
    }
}

/// The engine keeps its line up until its notices are cleared, so the task gets them from a word.
extern "C" fn engine_interrupt() {
    read(NOTICES.0);
    for _ in 0..NOTICE_READS { read(MODE.0); }
    let pending = read(NOTICES.0) & NOTICE_BITS;
    write(NOTICES.0, pending);
    unsafe { shared!(notices).write_volatile(shared!(notices).read_volatile() | pending) };
    if pending != 0 { post(Code::EngineNotice, 0); }
}

/// The channel gives a pulse for each piece.
extern "C" fn sound_interrupt() { post(Code::SoundPiece, 0) }

pub struct Engine;
impl engine::Port for Engine {
    fn read(&mut self, register: Register) -> u32 { if register == NOTICES { unsafe { shared!(notices).read_volatile() } } else { read(register.0) } }
    fn write(&mut self, register: Register, value: u32) {
        if register == NOTICES {
            // The interrupt has cleared these in the engine, which may have new ones since.
            let held = masked(|| unsafe {
                let held = shared!(notices).read_volatile();
                shared!(notices).write_volatile(held & !value);
                held
            });
            if value & !held != 0 { write(register.0, value & !held); }
        } else {
            write(register.0, value);
        }
    }
    fn fetch(&mut self, from: BusAddress, to: &mut [u8]) {
        for (index, byte) in to.iter_mut().enumerate() { *byte = unsafe { ((from.0 + index as u32) as *const u8).read_volatile() }; }
    }
    fn clean_cache(&mut self) { unsafe { xm1_stock_clean_cache(0, 0) } }
}

pub struct Sound;
impl sound::Port for Sound {
    fn read(&mut self, register: Register) -> u32 { read(register.0) }
    fn write(&mut self, register: Register, value: u32) { write(register.0, value) }
    fn change(&mut self, register: Register, clear: u32, set: u32) { masked(|| write(register.0, read(register.0) & !clear | set)) }
    /// Right while it is asked more often than every 10 ms.
    fn now(&mut self) -> Duration {
        unsafe {
            let (reload, count) = (camera::reload(), camera::count());
            let last = shared!(last_count).replace(count);
            let passed = count.wrapping_sub(last).wrapping_add(if count < last { reload } else { 0 });
            let a_microsecond = (reload / TICK_MICROSECONDS).max(1);
            let (mut seconds, mut counts) = (shared!(seconds).read(), shared!(counts).read() + passed);
            if counts >= a_microsecond * 1_000_000 {
                counts -= a_microsecond * 1_000_000;
                seconds += 1;
            }
            shared!(seconds).write(seconds);
            shared!(counts).write(counts);
            Duration::new(seconds.into(), counts / a_microsecond * 1000)
        }
    }
    fn clean_cache(&mut self) { unsafe { xm1_stock_clean_cache(0, 0) } }
}

#[derive(Default)]
struct Serial { handle: u32 }
impl Link for Serial {
    fn open(&mut self, part: chip::Part) -> Result<(), chip::Silent> {
        let (descriptor, mode) = match part {
            chip::Part::Clock => (9, 2),
            chip::Part::Sound => (0, 0),
        };
        if unsafe { xm1_stock_serial_open(descriptor, mode, &mut self.handle) } == 0 { Ok(()) } else { Err(chip::Silent) }
    }
    /// The converter answers nothing.
    fn transfer(&mut self, word: u16) -> Result<u8, chip::Silent> {
        const TRANSFER_TICKS: u32 = 2;
        struct Tick;
        impl bounded_wait::Timer for Tick {
            fn count(&mut self) -> u32 { camera::count() }
            fn reload(&mut self) -> u32 { camera::reload() }
        }
        unsafe {
            xm1_stock_serial_start(self.handle, 1);
            xm1_stock_serial_send(self.handle, word.into());
            let sent = bounded_wait::until(&mut Tick, TRANSFER_TICKS, |_| {
                let mut words = [0; 7];
                xm1_stock_serial_status(self.handle, &mut words) == 0 && words[0] == 1 && words[1] == 1
            });
            xm1_stock_serial_stop(self.handle);
            sent.map(|_| 0).map_err(|_| chip::Silent)
        }
    }
    fn close(&mut self) { unsafe { xm1_stock_serial_close(self.handle) }; }
}

fn stored(byte: ConfigurationByte) -> u8 { unsafe { xm1_stock_configuration(byte.0.into()) as u8 } }

fn level() -> Level {
    match read(LEVEL) {
        1 => Level::One,
        2 => Level::Two,
        4 => Level::Four,
        _ => Level::Three,
    }
}

fn follow(steps: Steps<fn(ConfigurationByte) -> u8>) {
    for step in steps {
        match step {
            Step::Write { to, value } => {
                // A silent converter leaves the clip without sound.
                if let Some(register) = SoundRegister::new(to.0) { let _ = Chip(Serial::default()).write_sound(register, value); }
            }
            Step::SetClock(speed) => { let _ = sound::set_clock(&mut Sound, speed); }
            Step::Wait(time) if time >= TICK => unsafe { xm1_stock_sleep(time.as_millis() as u32 / 10 + 1) },
            Step::Wait(time) => unsafe { xm1_stock_hold(time.as_micros() as u32) },
        }
    }
}

pub struct Camera;
impl Devices for Camera {
    type Engine = Engine;
    type Sound = Sound;

    fn engine(&mut self) -> Engine { Engine }
    fn sound(&mut self) -> Sound { Sound }
    fn converter(&mut self, list: Converter) {
        match list {
            Converter::Record(speed) => follow(Steps::record(stored, level(), speed)),
            Converter::Rest => follow(Steps::rest(stored)),
        }
    }
    fn make_thumbnail(&mut self) { crate::tags::make_thumbnail() }
    fn copy(&mut self, from: Coded, to: BusAddress, stored: StoredLength) {
        let second = from.second.map_or(0, |part| part.bytes);
        let zeros = stored.bytes() - from.first.bytes - second;
        unsafe {
            match from.second {
                None => { xm1_stock_copy_stream(to.0, from.first.at.0, from.first.bytes, zeros); }
                Some(part) => {
                    xm1_stock_copy_stream(to.0, from.first.at.0, from.first.bytes, 0);
                    xm1_stock_copy_stream(to.0 + from.first.bytes, part.at.0, part.bytes, zeros);
                }
            }
        }
        write(to.0, u32::from_le_bytes(stored.prefix()));
        post(Code::Copied, 0);
    }
    fn card(&mut self, work: CardWork) { card::begin(work) }
    fn answer(&mut self, to: Question, status: Status) {
        if to == Question::Close {
            unsafe { shared!(close_status).write(status.0) };
        } else {
            messages::answer(to, status);
        }
    }
}
