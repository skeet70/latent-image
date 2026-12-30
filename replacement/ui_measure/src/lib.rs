//! Times the stores of a whole frame and the display's frame period on the body, without touching the display.
#![no_std]

use core::ptr::{read_volatile, write_volatile};

/// One panel row.
const STRIP_WORDS: usize = 720;
/// Passes over the strip in one block: 120 blocks store as many words as a frame has.
const PASSES: u32 = 4;
/// Normal, non-cacheable and shareable, as the frame buffers are mapped (`0x30c`).
const UNCACHED: u32 = 0x4000_0000;
const BLOCKS: u32 = 120;
const SETTLE_MS: u32 = 15_000;
const PAUSE_MS: u32 = 10;
const FRAME_SAMPLES: u32 = 32;

unsafe extern "C" {
    fn xm1_stock_sleep(milliseconds: u32);
    /// Task 0 is the caller.
    fn xm1_stock_delete_task(task: u32) -> !;
}

fn sleep(milliseconds: u32) {
    // SAFETY: the measurement's task calls it with interrupts on and no lock held.
    unsafe { xm1_stock_sleep(milliseconds) }
}

fn word(address: u32) -> u32 {
    // SAFETY: the callers name words of RAM or status registers that stock polls.
    unsafe { read_volatile(address as *const u32) }
}

/// Thirds of a microsecond.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
struct Moment(u32);

impl Moment {
    fn now() -> Self {
        const COUNTER: u32 = 0xfff9_1000;
        const TICK: u32 = 0x400c_0800;
        const PER_TICK: u32 = 30_000;
        /// Past a turn of the counter whose interrupt has not advanced the tick yet.
        const TURN: u32 = 64;
        loop {
            let tick = word(TICK);
            let count = word(COUNTER);
            if count >= TURN && word(TICK) == tick {
                return Self(tick.wrapping_mul(PER_TICK).wrapping_add(count));
            }
        }
    }
    fn since(self, earlier: Self) -> u32 {
        self.0.wrapping_sub(earlier.0)
    }
}

#[repr(u32)]
#[derive(Clone, Copy)]
enum State {
    Running = 1,
    Done = 2,
    /// The strip was not clear.
    Refused = 3,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Times {
    smallest: u32,
    largest: u32,
    sum: u32,
    blocks: u32,
}

impl Times {
    const NONE: Self = Self { smallest: 0, largest: 0, sum: 0, blocks: 0 };
    fn add(&mut self, time: u32) {
        self.smallest = if self.blocks == 0 { time } else { self.smallest.min(time) };
        self.largest = self.largest.max(time);
        self.sum = self.sum.wrapping_add(time);
        self.blocks += 1;
    }
}

/// What the USB read takes. State 0 is a task that never ran.
#[repr(C)]
struct Results {
    state: u32,
    strip: u32,
    shortest_frame: u32,
    patterns: [Times; 3],
    longest_frame: u32,
}

#[no_mangle]
#[link_section = ".bss.results"]
static mut xm1_ui_measure_results: Results = Results { state: 0, strip: 0, shortest_frame: 0, patterns: [Times::NONE; 3], longest_frame: 0 };

#[no_mangle]
#[link_section = ".bss.strip"]
static mut xm1_ui_measure_strip: [u32; STRIP_WORDS] = [0; STRIP_WORDS];

/// The strip through the uncached alias, the only way it is reached.
#[derive(Clone, Copy)]
struct Strip(*mut u32);

impl Strip {
    fn new() -> Self {
        Self((&raw mut xm1_ui_measure_strip as u32 + UNCACHED) as *mut u32)
    }
    fn is_clear(self) -> bool {
        // SAFETY: the index stays inside the strip.
        (0..STRIP_WORDS).all(|index| unsafe { read_volatile(self.0.add(index)) } == 0)
    }
    fn fill(self, value: u32) {
        const _: () = assert!(STRIP_WORDS % 8 == 0);
        for start in (0..STRIP_WORDS).step_by(8) {
            // SAFETY: eight words from a multiple of eight below the strip's length.
            unsafe {
                core::arch::asm!(
                    "stm {at}, {{r0-r5, r8, r12}}",
                    at = in(reg) self.0.add(start),
                    in("r0") value, in("r1") value, in("r2") value, in("r3") value,
                    in("r4") value, in("r5") value, in("r8") value, in("r12") value,
                    options(nostack, preserves_flags)
                );
            }
        }
    }
    fn text(self, value: u32) {
        let coverage = xm1_ui_measure as usize as *const u8;
        for index in 0..STRIP_WORDS {
            // SAFETY: this unit's code is longer than 256 bytes, and the index stays inside the strip.
            unsafe {
                let byte = read_volatile(coverage.add(index % 256));
                write_volatile(self.0.add(index), value ^ u32::from(byte));
            }
        }
    }
    /// Six runs of 40 words with gaps between them; a block makes 24.
    fn field(self, value: u32) {
        const RUNS: usize = 6;
        const RUN_WORDS: usize = 40;
        const STEP: usize = STRIP_WORDS / RUNS;
        const _: () = assert!(RUN_WORDS <= STEP);
        for start in (0..RUNS).map(|run| run * STEP) {
            for index in start..start + RUN_WORDS {
                // SAFETY: a run is shorter than its step, and the last step ends with the strip.
                unsafe { write_volatile(self.0.add(index), value) };
            }
        }
    }
}

/// One frame of the display: from one start of its timing phase 0 to the next, both seen without an interruption.
/// `None` when none came in 100 ms.
fn frame_time() -> Option<u32> {
    const BANK_SELECTOR: u32 = 0x0094_2a4c;
    const PHASE: u32 = 2;
    const UNINTERRUPTED: u32 = 60;
    const LIMIT: u32 = 300_000;
    let status = if word(BANK_SELECTOR) == 0 { 0xfff6_a030 } else { 0xfff6_d030 };
    let started = Moment::now();
    let mut previous = started;
    let mut set = word(status) & PHASE != 0;
    let mut first: Option<Moment> = None;
    loop {
        let level = word(status) & PHASE != 0;
        let now = Moment::now();
        if now.since(started) > LIMIT {
            return None;
        }
        if level && !set && now.since(previous) < UNINTERRUPTED {
            match first {
                Some(first) => return Some(now.since(first)),
                None => first = Some(now),
            }
        }
        (set, previous) = (level, now);
    }
}

#[no_mangle]
extern "C" fn xm1_ui_measure() -> ! {
    // SAFETY: only this task touches the results.
    let results = unsafe { &mut *(&raw mut xm1_ui_measure_results) };
    let publish = |results: &mut Results, state: State| unsafe { write_volatile(&mut results.state, state as u32) };
    let strip = Strip::new();
    results.strip = strip.0 as u32;
    sleep(SETTLE_MS);
    if strip.is_clear() {
        publish(results, State::Running);
        let patterns: [fn(Strip, u32); 3] = [Strip::fill, Strip::text, Strip::field];
        for (times, pattern) in results.patterns.iter_mut().zip(patterns) {
            for block in 0..BLOCKS {
                let start = Moment::now();
                for pass in 0..PASSES {
                    pattern(strip, block + pass);
                }
                times.add(Moment::now().since(start));
                sleep(PAUSE_MS);
            }
        }
        strip.fill(0);
        for _ in 0..FRAME_SAMPLES {
            if let Some(time) = frame_time() {
                results.shortest_frame = if results.shortest_frame == 0 { time } else { results.shortest_frame.min(time) };
                results.longest_frame = results.longest_frame.max(time);
            }
            sleep(PAUSE_MS);
        }
        publish(results, State::Done);
    } else {
        publish(results, State::Refused);
    }
    // SAFETY: the task holds nothing, and its stack is never reused.
    unsafe { xm1_stock_delete_task(0) }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
