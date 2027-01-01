//! The owned interface in the camera. It draws in stock's interface task, 33, and shares stock's application task, 1:
//! there it takes the controls while its screens are up, and there it changes the settings.
#![no_std]

mod application;
mod bank;
mod body;
mod message;
mod player;
mod shared;

use core::ptr::read_volatile;
use core::sync::atomic::{AtomicPtr, Ordering};
use body::Xm1;
use input::InputEvent;
use message::{wake_application, Message, CHANGED, INTERFACE_TASK};
use ui_session::{Session, StockCode};

const TICK_MS: u32 = 10;
const TIMED_OUT: i32 = -50;

unsafe extern "C" {
    fn xm1_stock_receive(queue: u32, message: *mut Message, milliseconds: u32) -> i32;
    fn xm1_stock_sleep(milliseconds: u32);
    /// Where the display's task goes for a frame, and the application task for its next message.
    static xm1_ui_frame_step: AtomicPtr<()>;
    static xm1_ui_application_step: AtomicPtr<()>;
    fn xm1_ui_frame_entry();
}

struct Interface {
    body: Xm1,
    session: Session,
    application_hook_installed: bool,
}

// SAFETY: only `INTERFACE` holds a body.
static mut INTERFACE: Interface = Interface { body: unsafe { Xm1::new() }, session: Session::new(), application_hook_installed: false };

impl Interface {
    #[inline(never)]
    fn step(&mut self) {
        if application::EVENTS.take_lost() {
            self.session.handle(&mut self.body, InputEvent { at: ui_panel::now(), kind: input::InputKind::Lost });
        }
        while let Some([code, at]) = application::EVENTS.pop() {
            if let Some(kind) = StockCode(code).input() {
                self.session.handle(&mut self.body, InputEvent { at: input::Tick(at), kind });
            }
        }
        self.session.refresh(&mut self.body, ui_panel::now());
    }

    fn wait_ms(&self) -> u32 {
        let now = ui_panel::now();
        if self.session.holds_display(now) {
            TICK_MS
        } else {
            self.session.next_refresh(now).max(1) * TICK_MS
        }
    }
}

/// Stock's receive in the interface task's loop. It returns stock's messages only while the frame lock is free, which
/// stock's drawing takes in this same task.
#[no_mangle]
extern "C" fn xm1_ui_receive(queue: u32, message: *mut Message, _forever: u32) -> i32 {
    debug_assert!(queue == u32::from(INTERFACE_TASK));
    // SAFETY: the interface task alone calls this.
    let interface = unsafe { &mut *(&raw mut INTERFACE) };
    // SAFETY: this task's own code lies in the place that is closed at the start, so the place is open.
    unsafe { xm1_ui_frame_step.store(xm1_ui_frame_entry as *mut (), Ordering::Release) };
    if !interface.application_hook_installed {
        interface.application_hook_installed = true;
        unsafe { xm1_ui_application_step.store(application::xm1_ui_application_receive as *mut (), Ordering::Release) };
        // A receive that began before this store may still be waiting in stock.
        wake_application();
    }
    loop {
        interface.step();
        let result = unsafe { xm1_stock_receive(queue, message, interface.wait_ms()) };
        // SAFETY: a received message is complete.
        let own = result == 0 && unsafe { read_volatile(&raw const (*message).code) } == CHANGED;
        if own || result == TIMED_OUT {
            continue;
        }
        // No new frame begins until stock's handler has the message.
        while interface.session.holds_display(ui_panel::now()) {
            unsafe { xm1_stock_sleep(TICK_MS) };
            interface.session.finish_frame(&mut interface.body, ui_panel::now());
        }
        return result;
    }
}

/// Whether the owned screens answered stock's frame request.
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
