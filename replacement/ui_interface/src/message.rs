/// A message of stock's kernel. `receive` writes all but `payload`, which its caller sets.
#[repr(C)]
pub struct Message {
    pub code: u16,
    pub sender: u8,
    pub receiver: u8,
    pub bytes: u32,
    pub payload: *mut u8,
}

pub const APPLICATION_TASK: u8 = 1;
pub const INTERFACE_TASK: u8 = 33;
const PLAYBACK_TASK: u8 = 4;
/// Our own message to either task: something waits in its ring. No stock message has the number.
pub const CHANGED: u16 = 0x5549;

/// What stock sends its application task.
#[repr(C)]
pub struct Posted {
    pub code: u32,
    pub argument: u32,
    pub more: [u32; 17],
}

unsafe extern "C" {
    fn xm1_stock_send(queue: u32, message: *const Message) -> i32;
}

/// A full queue wakes its task without this message.
pub fn wake_interface() {
    let message = Message { code: CHANGED, sender: 0, receiver: INTERFACE_TASK, bytes: 0, payload: core::ptr::null_mut() };
    unsafe { xm1_stock_send(INTERFACE_TASK.into(), &message) };
}

pub fn wake_application() {
    post_to_application(CHANGED.into());
}

pub fn post_to_application(code: u32) {
    let mut posted = Posted { code, argument: 0, more: [0; 17] };
    let message = Message {
        code: 0,
        sender: INTERFACE_TASK,
        receiver: APPLICATION_TASK,
        bytes: size_of::<Posted>() as u32,
        payload: (&raw mut posted).cast(),
    };
    // The kernel copies the payload.
    unsafe { xm1_stock_send(APPLICATION_TASK.into(), &message) };
}

/// A command of the player: its number, what to do and the argument.
pub fn post_to_player(words: &mut [u32; 3]) {
    const COMMAND: u16 = 0x14e0;
    let message = Message {
        code: COMMAND,
        sender: APPLICATION_TASK,
        receiver: PLAYBACK_TASK,
        bytes: size_of_val(words) as u32,
        payload: words.as_mut_ptr().cast(),
    };
    // SAFETY: the kernel copies the payload.
    unsafe { xm1_stock_send(PLAYBACK_TASK.into(), &message) };
}
