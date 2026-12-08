#![no_std]

// The JPEG device adapter has a 32-bit native ABI; host tests exercise preparation.
#[cfg(not(test))]
mod jpeg_transaction;

#[path = "../vendor_protocol/playback_consumer.rs"]
mod playback_consumer;
#[path = "../vendor_protocol/playback_source_workspace.rs"]
mod playback_source_workspace;

use playback_source_workspace::{prepare_and_dispatch, NativePlaybackContext, Preparation};

unsafe extern "C" {
    fn xm1_playback_retained_dispatch(machine: u32) -> i32;
}

unsafe fn prepare(preparation: Preparation) -> i32 {
    let mut context = unsafe { NativePlaybackContext::new() };
    let code = context.message_code();
    let length = preparation.payload_bytes(code);
    let payload = if length == 0 { &[] } else {
        let pointer = unsafe { core::ptr::read_volatile(0x014e_a6ec as *const u32) };
        unsafe { core::slice::from_raw_parts(pointer as *const u8, length) }
    };
    match prepare_and_dispatch(&mut context, preparation, code, payload, |_, machine| {
        unsafe { xm1_playback_retained_dispatch(machine.index() as u32) }
    }) {
        Ok(result) => result,
        Err(_) => panic!("playback payload length invariant"),
    }
}

/// # Safety
/// Queue 4 must serialize entry. Playback globals must be initialized, and the received payload must cover its source-bound extent without overlapping the preparation destination.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xm1_playback_source_entry() -> i32 {
    unsafe { prepare(Preparation::Source) }
}

/// # Safety
/// Queue 4 must serialize entry. Playback globals must be initialized, and the received payload must cover its mode-bound extent without overlapping the preparation destination.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xm1_playback_mode_entry() -> i32 {
    unsafe { prepare(Preparation::Mode) }
}

#[cfg(not(test))]
#[panic_handler]
fn panic(_information: &core::panic::PanicInfo<'_>) -> ! {
    loop { core::hint::spin_loop(); }
}
