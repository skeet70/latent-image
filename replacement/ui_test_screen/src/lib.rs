//! The emulator's test screen: ◀ shows the Standard live view with fixed values in place of stock's screen, or gives
//! the display back; ▶ moves its exposure value.
#![no_std]

#[path = "../../ui_screens/examples/states.rs"]
mod states;

use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering};
use ui_drawing::{BufferIndex, DisplayList, Pixel, Renderer, Surface, PANEL_PIXELS};

/// VGLIB's render state and stage geometry (`reports/display-render-contracts/vglib-frame.md`).
const RENDER_STATE: u32 = 0x008e_2098;
const STATUS: u32 = RENDER_STATE + 0x4c;
const REQUESTED_MODE: u32 = RENDER_STATE + 0x7c;
const CURRENT_MODE: u32 = RENDER_STATE + 0x80;
const IMAGES: u32 = RENDER_STATE + 0xc0;
const IMAGE_ADDRESS: u32 = 0x1c;
const FRAME_CALLBACKS: u32 = RENDER_STATE + 0x118;
const CALLBACK_VECTOR: u32 = RENDER_STATE + 0x130;
const RENDER_RESULT: u32 = RENDER_STATE + 0x15c;
const FRONT: u32 = RENDER_STATE + 0x160;
const GEOMETRY: u32 = 0x0082_8d9c;
const PANEL_GEOMETRY: u32 = 480 << 16 | 720;
/// The frame interrupt's registration of the `0xfefe` post.
const PRESENTATION_BRIDGE: u32 = 0x006d_80f0;
const FRAME_PRESENTED: u32 = 0xfefe;
const PRESENTATION_TICKS: u32 = 100;

unsafe extern "C" {
    fn xm1_stock_frame_lock();
    fn xm1_stock_frame_unlock();
    fn xm1_stock_hand_off(geometry: u32, address: u32, mode: u32, result: u32);
    fn xm1_stock_queue_presentation(vector: u32);
    fn xm1_stock_wait(pattern: u32, seen: *mut u32, ticks: u32) -> i32;
    fn xm1_stock_schedule_frame(slot: u32, completion: u32) -> i32;
}

fn word(address: u32) -> u32 {
    // SAFETY: the callers name words of VGLIB's state in RAM.
    unsafe { read_volatile(address as *const u32) }
}
fn set_word(address: u32, value: u32) {
    // SAFETY: as `word`.
    unsafe { write_volatile(address as *mut u32, value) }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum TestScreen {
    Hidden,
    Shown { thirds: u8 },
}

/// Written by the key task, read by the frame step; both run on core 0.
struct Request(AtomicU32);

impl Request {
    const fn hidden() -> Self {
        Self(AtomicU32::new(0))
    }
    fn get(&self) -> TestScreen {
        match self.0.load(Ordering::Relaxed) {
            0 => TestScreen::Hidden,
            shown => TestScreen::Shown { thirds: (shown - 1) as u8 },
        }
    }
    fn set(&self, screen: TestScreen) {
        self.0.store(match screen {
            TestScreen::Hidden => 0,
            TestScreen::Shown { thirds } => u32::from(thirds) + 1,
        }, Ordering::Relaxed);
    }
}

static REQUEST: Request = Request::hidden();

struct Display {
    renderer: Renderer,
    list: DisplayList,
    /// What the front buffer holds; `None` while stock draws.
    shown: Option<u8>,
}

static mut DISPLAY: Display = Display { renderer: Renderer::new(), list: DisplayList::new(), shown: None };

/// Key event codes of `0x6a1c50`.
const LEFT: u32 = 4;
const RIGHT: u32 = 5;
const RELEASE: u32 = 0x80;

/// Whether the test screen takes the key event.
#[no_mangle]
extern "C" fn xm1_ui_key(code: u32) -> bool {
    const LAST_THIRD: u8 = ui_screens::Stops::LIMIT as u8;
    let next = match (code, REQUEST.get()) {
        (LEFT, TestScreen::Hidden) => TestScreen::Shown { thirds: 0 },
        (LEFT, TestScreen::Shown { .. }) => TestScreen::Hidden,
        (RIGHT, TestScreen::Shown { thirds }) => TestScreen::Shown { thirds: if thirds == LAST_THIRD { 0 } else { thirds + 1 } },
        (code, shown) => return code == LEFT | RELEASE || code == RIGHT | RELEASE && shown != TestScreen::Hidden,
    };
    REQUEST.set(next);
    const OWNED_SLOT: u32 = 3;
    unsafe { xm1_stock_schedule_frame(OWNED_SLOT, 0) };
    true
}

/// Whether the test screen made this frame.
#[no_mangle]
extern "C" fn xm1_ui_frame() -> bool {
    // SAFETY: task 73 alone enters the frame step.
    let display = unsafe { &mut *(&raw mut DISPLAY) };
    let panel = word(REQUESTED_MODE) == word(CURRENT_MODE) && matches!(word(CURRENT_MODE), 0 | 1 | 4) && word(GEOMETRY) == PANEL_GEOMETRY;
    let TestScreen::Shown { thirds } = REQUEST.get() else {
        display.shown = None;
        display.renderer.forget();
        return false;
    };
    let (buffer, image) = match word(FRONT) as u8 {
        0 => (BufferIndex::Second, word(IMAGES + 4)),
        _ => (BufferIndex::First, word(IMAGES)),
    };
    if !panel || image == 0 {
        return false;
    }
    unsafe { xm1_stock_frame_lock() };
    if display.shown != Some(thirds) {
        let address = word(image + IMAGE_ADDRESS);
        xm1_ui_draw(display, buffer, address, thirds);
        unsafe { xm1_stock_hand_off(GEOMETRY, address, 0, word(RENDER_RESULT) & 0xff) };
        // SAFETY: the front byte is this step's to advance.
        unsafe { write_volatile(FRONT as *mut u8, buffer as u8) };
        display.shown = Some(thirds);
    }
    xm1_ui_present();
    xm1_ui_complete();
    true
}

#[no_mangle]
#[inline(never)]
fn xm1_ui_draw(display: &mut Display, buffer: BufferIndex, address: u32, thirds: u8) {
    states::live_view(thirds as i8).lay_out(&mut display.list);
    // SAFETY: the back buffer is 720 x 480 x 4 bytes, and nothing scans or draws it under the frame lock.
    let mut surface = Surface::new(unsafe { &mut *(address as *mut [Pixel; PANEL_PIXELS]) });
    display.renderer.draw(buffer, &mut surface, &display.list);
}

/// Waits for the display's frame interrupt.
#[no_mangle]
#[inline(never)]
extern "C" fn xm1_ui_present() {
    let mut seen = 0;
    set_word(CALLBACK_VECTOR, PRESENTATION_BRIDGE);
    unsafe {
        xm1_stock_queue_presentation(CALLBACK_VECTOR);
        xm1_stock_wait(FRAME_PRESENTED, &mut seen, PRESENTATION_TICKS);
    }
}

/// Runs the callbacks of the frame's request and releases the renderer.
#[no_mangle]
#[inline(never)]
extern "C" fn xm1_ui_complete() {
    for slot in (0..6).map(|index| FRAME_CALLBACKS + 4 * index) {
        let callback = word(slot);
        if callback != 0 {
            set_word(slot, 0);
            // SAFETY: stock's request put a function of no arguments there.
            unsafe { core::mem::transmute::<u32, extern "C" fn()>(callback)() };
        }
    }
    set_word(STATUS, 0);
    unsafe { xm1_stock_frame_unlock() };
}

/// The emulator stops at the undefined instruction.
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
