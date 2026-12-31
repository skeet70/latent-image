//! The camera's display for `ui_commit`, over stock's frame state (`reports/display-render-contracts/vglib-frame.md`).
#![no_std]

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use input::Tick;
use ui_commit::{Display, FrameCount};
use ui_drawing::{BufferIndex, Pixel, Surface, PANEL_PIXELS};

const RENDER_STATE: u32 = 0x008e_2098;
const STATUS: u32 = RENDER_STATE + 0x4c;
const REQUESTED_MODE: u32 = RENDER_STATE + 0x7c;
const CURRENT_MODE: u32 = RENDER_STATE + 0x80;
const IMAGES: u32 = RENDER_STATE + 0xc0;
const IMAGE_ADDRESS: u32 = 0x1c;
const FRAME_CALLBACKS: u32 = RENDER_STATE + 0x118;
const RENDER_RESULT: u32 = RENDER_STATE + 0x15c;
const FRONT: u32 = RENDER_STATE + 0x160;
const GEOMETRY: u32 = 0x0082_8d9c;
const PANEL_GEOMETRY: u32 = 480 << 16 | 720;
/// The display's address register of the panel's plane. It holds the address below the uncached alias.
const SCANNED: u32 = 0xfff6_e0b4;
const ALIAS: u32 = 0x4000_0000;

unsafe extern "C" {
    fn xm1_stock_frame_lock();
    fn xm1_stock_frame_unlock();
    fn xm1_stock_hand_off(geometry: u32, address: u32, mode: u32, result: u32);
    /// Fills the empty ones of six slots, which the next commit interrupt clears and calls after it wrote the registers.
    fn xm1_stock_queue_presentation(callbacks: *const CommitCallbacks);
    /// Calls back after frames. The count of all waiting requests goes on only while new ones come in.
    fn xm1_stock_after_frames(request: *const AfterFrames, handle: *mut u32) -> i32;
    fn xm1_stock_switch_rectangle(plane: u32, slot: u32, on: u32);
    fn xm1_stock_sleep(milliseconds: u32);
}

fn word(address: u32) -> u32 {
    // SAFETY: the callers name words of stock's display state and a register that stock reads.
    unsafe { read_volatile(address as *const u32) }
}
fn set_word(address: u32, value: u32) {
    // SAFETY: the callers name words of stock's display state.
    unsafe { write_volatile(address as *mut u32, value) }
}

pub fn now() -> Tick {
    Tick(word(0x400c_0800))
}

#[repr(transparent)]
struct CommitCallbacks([Option<extern "C" fn()>; 6]);

static COUNT_COMMIT: CommitCallbacks = CommitCallbacks([Some(count_commit), None, None, None, None, None]);
static COMMITS: AtomicU32 = AtomicU32::new(0);

/// Runs in the commit interrupt.
extern "C" fn count_commit() {
    COMMITS.store(COMMITS.load(Ordering::Relaxed).wrapping_add(1), Ordering::Relaxed);
}

/// Stock's request to its display scheduler, as its own presentation makes it.
#[repr(C)]
struct AfterFrames {
    done: extern "C" fn(),
    unused: u32,
    frames: u32,
    repeats: u32,
}

static KEEP_COUNTING: CommitCallbacks = CommitCallbacks([Some(keep_counting), None, None, None, None, None]);

/// Runs in the commit interrupt, where stock's presentation asks the scheduler too. Without it a callback that somebody
/// else waits for does not come.
extern "C" fn keep_counting() {
    extern "C" fn nothing() {}
    let mut handle = 0;
    // SAFETY: the scheduler copies the request.
    unsafe { xm1_stock_after_frames(&AfterFrames { done: nothing, unused: 0, frames: 2, repeats: 0 }, &mut handle) };
}

/// Written under the frame lock.
static OWNED: AtomicBool = AtomicBool::new(false);
/// Task 73 is on its way into stock's frame step, which takes the frame lock itself.
static STOCK_STEP: AtomicBool = AtomicBool::new(false);

/// A taken display had a frame of stock's.
static DRAWN_OVER: AtomicBool = AtomicBool::new(false);

/// The camera's display. Its user is one task on core 0.
pub struct Panel(());

impl Panel {
    /// # Safety
    /// One task holds the only `Panel`.
    pub const unsafe fn new() -> Self {
        Self(())
    }
    /// Whether stock's stage is the camera's own screen, with both buffers there.
    pub fn is_ready(&self) -> bool {
        let mode = word(CURRENT_MODE);
        word(REQUESTED_MODE) == mode && matches!(mode, 0 | 1 | 4) && word(GEOMETRY) == PANEL_GEOMETRY
            && [BufferIndex::First, BufferIndex::Second].into_iter().all(|buffer| image(buffer) != 0)
    }
    /// The focus frame that the display lays over the plane.
    pub fn switch_focus_rectangle(&mut self, on: bool) {
        unsafe { xm1_stock_switch_rectangle(0, 0, u32::from(on)) }
    }
}

fn image(buffer: BufferIndex) -> u32 {
    word(IMAGES + 4 * buffer as u32)
}
fn address(buffer: BufferIndex) -> u32 {
    word(image(buffer) + IMAGE_ADDRESS)
}

impl Display for Panel {
    fn lock(&mut self) {
        loop {
            unsafe { xm1_stock_frame_lock() };
            if !STOCK_STEP.load(Ordering::Relaxed) {
                return;
            }
            unsafe {
                xm1_stock_frame_unlock();
                xm1_stock_sleep(10);
            }
        }
    }
    fn unlock(&mut self) {
        unsafe { xm1_stock_frame_unlock() }
    }
    fn set_owned(&mut self, owned: bool) {
        OWNED.store(owned, Ordering::Relaxed);
    }
    fn front(&self) -> BufferIndex {
        match word(FRONT) as u8 {
            0 => BufferIndex::First,
            _ => BufferIndex::Second,
        }
    }
    fn set_front(&mut self, buffer: BufferIndex) {
        // SAFETY: the frame lock's holder writes the front byte.
        unsafe { write_volatile(FRONT as *mut u8, buffer as u8) }
    }
    fn surface(&mut self, buffer: BufferIndex) -> Surface<'_> {
        // SAFETY: a stage-0 buffer has the panel's size, and stock leaves it alone while the frame lock is held.
        Surface::new(unsafe { &mut *(address(buffer) as *mut [Pixel; PANEL_PIXELS]) })
    }
    fn hand_off(&mut self, buffer: BufferIndex) {
        unsafe { xm1_stock_hand_off(GEOMETRY, address(buffer), 0, word(RENDER_RESULT) & 0xff) }
    }
    fn watch_frame(&mut self) {
        unsafe { xm1_stock_queue_presentation(&COUNT_COMMIT) }
    }
    fn frames(&self) -> FrameCount {
        FrameCount(COMMITS.load(Ordering::Relaxed))
    }
    fn scanned(&self) -> Option<BufferIndex> {
        let scanned = word(SCANNED) & !ALIAS;
        [BufferIndex::First, BufferIndex::Second].into_iter().find(|buffer| address(*buffer) & !ALIAS == scanned)
    }
    fn take_drawn_over(&mut self) -> bool {
        // Tasks of one core: a store between the two halves is seen by the next call.
        DRAWN_OVER.load(Ordering::Relaxed) && {
            DRAWN_OVER.store(false, Ordering::Relaxed);
            true
        }
    }
}

/// Stock's frame step, in Task 73. While the owned screens are up it hands over their buffer once more, runs the request's
/// callbacks and draws nothing, except where the request changes the display's mode: only stock's step does that.
/// False leaves the frame to stock's step, after which `stock_frame_done` is due.
pub fn answer_frame_request() -> bool {
    unsafe { xm1_stock_frame_lock() };
    let owned = OWNED.load(Ordering::Relaxed);
    let answers = owned && word(REQUESTED_MODE) == word(CURRENT_MODE);
    if answers {
        let shown = if word(FRONT) as u8 == 0 { BufferIndex::First } else { BufferIndex::Second };
        // SAFETY: the frame lock is held, and the buffer is the one on show.
        unsafe {
            xm1_stock_hand_off(GEOMETRY, address(shown), 0, word(RENDER_RESULT) & 0xff);
            xm1_stock_queue_presentation(&KEEP_COUNTING);
        }
        for slot in (0..6).map(|index| FRAME_CALLBACKS + 4 * index) {
            let callback = word(slot);
            if callback != 0 {
                set_word(slot, 0);
                // SAFETY: stock's request put a function of no arguments there.
                unsafe { core::mem::transmute::<u32, extern "C" fn()>(callback)() };
            }
        }
        set_word(STATUS, 0);
    }
    STOCK_STEP.store(!answers, Ordering::Relaxed);
    unsafe { xm1_stock_frame_unlock() };
    answers
}

pub fn stock_frame_done() {
    DRAWN_OVER.store(OWNED.load(Ordering::Relaxed), Ordering::Relaxed);
    STOCK_STEP.store(false, Ordering::Relaxed);
}
