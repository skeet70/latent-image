//! The emulator's test screen: ◀ shows the Standard live view with fixed values in place of stock's screen, or gives
//! the display back; ▶ moves its exposure value. It draws in stock's interface task, 33, as UI1 will.
#![no_std]

#[path = "../../ui_screens/examples/states.rs"]
mod states;

use core::ptr::read_volatile;
use core::sync::atomic::{AtomicU32, Ordering};
use ui_commit::{Committer, Shown};
use ui_drawing::DisplayList;
use ui_panel::Panel;

const FOREVER: u32 = u32::MAX;
const POLL_MS: u32 = 10;
const TIMED_OUT: i32 = -50;

/// What stock's receive writes. The caller sets `payload`.
#[repr(C)]
struct Message {
    code: u16,
    sender: u8,
    receiver: u8,
    bytes: u32,
    payload: *mut u8,
}

const INTERFACE_TASK: u8 = 33;
/// No stock message to Task 33 has it.
const CHANGED: u16 = 0x5549;

unsafe extern "C" {
    fn xm1_stock_send(queue: u32, message: *const Message) -> i32;
    fn xm1_stock_receive(queue: u32, message: *mut Message, milliseconds: u32) -> i32;
    fn xm1_stock_sleep(milliseconds: u32);
    fn xm1_stock_schedule_frame(slot: u32, completion: u32) -> i32;
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum TestScreen {
    Hidden,
    Shown { thirds: u8 },
}

/// Written by the key task, read by the interface task; both run on core 0.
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
    let message = Message { code: CHANGED, sender: 0, receiver: INTERFACE_TASK, bytes: 0, payload: core::ptr::null_mut() };
    unsafe { xm1_stock_send(INTERFACE_TASK.into(), &message) };
    true
}

struct Interface {
    panel: Panel,
    committer: Committer,
    list: DisplayList,
    applied: TestScreen,
}

// SAFETY: only `INTERFACE` holds a panel.
static mut INTERFACE: Interface =
    Interface { panel: unsafe { Panel::new() }, committer: Committer::new(), list: DisplayList::new(), applied: TestScreen::Hidden };

impl Interface {
    fn waits_for_frame(&self) -> bool {
        self.committer.next_poll(ui_panel::now()).is_some()
    }

    #[inline(never)]
    fn step(&mut self) {
        let now = ui_panel::now();
        self.committer.poll(&mut self.panel, now);
        let wanted = REQUEST.get();
        if wanted == self.applied {
            return;
        }
        let applied = match (wanted, self.applied) {
            (TestScreen::Hidden, _) => self.give_back(),
            (TestScreen::Shown { thirds }, before) => {
                states::live_view(thirds as i8).lay_out(&mut self.list);
                match before {
                    TestScreen::Hidden if !self.panel.is_ready() => false,
                    TestScreen::Hidden => {
                        self.panel.switch_focus_rectangle(false);
                        self.committer.take(&mut self.panel, now, &self.list);
                        true
                    }
                    TestScreen::Shown { .. } => self.committer.show(&mut self.panel, now, &self.list) != Shown::Busy,
                }
            }
        };
        if applied {
            self.applied = wanted;
        }
    }

    fn give_back(&mut self) -> bool {
        const OWNED_SLOT: u32 = 3;
        let given = self.committer.give_back(&mut self.panel);
        if given {
            self.panel.switch_focus_rectangle(true);
            unsafe { xm1_stock_schedule_frame(OWNED_SLOT, 0) };
        }
        given
    }
}

/// Stock's receive in the interface task's loop. It returns stock's messages only while the test screen does not hold
/// the frame lock, which stock's drawing takes in this same task.
#[no_mangle]
extern "C" fn xm1_ui_receive(queue: u32, message: *mut Message, _forever: u32) -> i32 {
    // SAFETY: the interface task alone calls this.
    let interface = unsafe { &mut *(&raw mut INTERFACE) };
    loop {
        interface.step();
        let wait = if interface.waits_for_frame() { POLL_MS } else { FOREVER };
        let result = unsafe { xm1_stock_receive(queue, message, wait) };
        // SAFETY: a received message is complete.
        let own = result == 0 && unsafe { read_volatile(&raw const (*message).code) } == CHANGED;
        if own || result == TIMED_OUT {
            continue;
        }
        // No new frame begins until stock's handler has the message.
        while interface.waits_for_frame() {
            unsafe { xm1_stock_sleep(POLL_MS) };
            interface.committer.poll(&mut interface.panel, ui_panel::now());
        }
        return result;
    }
}

/// Whether the owned screen answered stock's frame request.
#[no_mangle]
extern "C" fn xm1_ui_frame() -> bool {
    ui_panel::answer_frame_request()
}

#[no_mangle]
extern "C" fn xm1_ui_stock_frame_done() {
    ui_panel::stock_frame_done();
}

/// The emulator stops at the undefined instruction.
#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
