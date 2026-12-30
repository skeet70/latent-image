use core::ptr::null_mut;
use core::sync::atomic::{AtomicBool, AtomicU32, Ordering::Relaxed};

const APPLICATION_TASK: u8 = 1;
const MEDIA_MESSAGE_TASK: u8 = 0x65;
/// Our own message to the application task: look again. No stock message has the number, and the interface's is another.
pub const LOOK: u32 = 0x5354;
/// Our own request to the media task.
pub const SETTINGS: u16 = 0x2c40;

/// A message of stock's kernel, which copies it and the payload.
#[repr(C)]
struct Message {
    code: u16,
    sender: u8,
    receiver: u8,
    bytes: u32,
    payload: *mut u32,
}

unsafe extern "C" {
    fn xm1_stock_send(queue: u32, message: *const Message) -> i32;
    fn xm1_stock_post_media(message: *const Message) -> i32;
    fn xm1_stock_timer(milliseconds: u32, repeats: u32, callback: extern "C" fn(), handle: *const AtomicU32) -> i32;
}

/// Callable from the timer's callback too.
pub fn tell_application() {
    // Code, argument and 17 words more.
    let mut posted = [0; 19];
    posted[0] = LOOK;
    let message = Message { code: 0, sender: 0, receiver: APPLICATION_TASK, bytes: size_of_val(&posted) as u32, payload: posted.as_mut_ptr() };
    unsafe { xm1_stock_send(APPLICATION_TASK.into(), &message) };
}

pub fn tell_media() -> bool {
    let message = Message { code: SETTINGS, sender: APPLICATION_TASK, receiver: MEDIA_MESSAGE_TASK, bytes: 0, payload: null_mut() };
    unsafe { xm1_stock_post_media(&message) == 0 }
}

static TIMER: AtomicU32 = AtomicU32::new(0);
static TIMER_RUNS: AtomicBool = AtomicBool::new(false);

extern "C" fn timer_ended() {
    TIMER_RUNS.store(false, Relaxed);
    tell_application();
}

pub fn tell_application_later() {
    const LATER_MS: u32 = 1000;
    if !TIMER_RUNS.swap(true, Relaxed) && unsafe { xm1_stock_timer(LATER_MS, 0, timer_ended, &TIMER) } != 0 {
        // The next message tries again.
        TIMER_RUNS.store(false, Relaxed);
    }
}
