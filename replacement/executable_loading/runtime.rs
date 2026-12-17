#![no_std]

//! Native-qualification harness only. The production composition links the
//! loading owner into the Root fixed bank; this root adds a bounded drive entry.

extern crate xm1_application_nand;
extern crate xm1_executable_loading;
extern crate xm1_image5_decoder;
extern crate xm1_loading_policy;

use core::{panic::PanicInfo, sync::atomic::Ordering};
use xm1_executable_loading::client::CompletionWords;
use xm1_executable_loading::native;

/// Bounded host entry: configure the real owner, post through its Sender, then
/// execute one Receiver iteration over the RTOS fixture contract.
#[no_mangle]
pub unsafe extern "C" fn xm1_loading_qualification_drive(
    kind: u32,
    callback: u32,
    argument: u32,
    result: *mut CompletionWords,
) -> i32 {
    let status = unsafe { native::xm1_loading_startup(0) };
    if status != 0 { return status; }
    let status = unsafe { native::xm1_loading_legacy_request(kind, callback, argument) };
    if status != 0 { return status; }
    let status = unsafe { native::xm1_loading_receive_once() };
    if status != 0 { return status; }
    unsafe { native::xm1_loading_observe_completion(kind, result) }
}

#[no_mangle]
pub unsafe extern "C" fn xm1_loading_qualification_worker(result: *mut [u32; 3], done: *mut u32) -> i32 {
    let mut payload = [0u32; 2];
    let mut output = [0x5f3c6f00, 4, payload.as_mut_ptr() as u32];
    for cycle in 0..2 {
        unsafe {
            let status = native::xm1_loading_overlay_receive(95, output.as_mut_ptr().cast(), u32::MAX);
            let observed = native::XM1_LOADING_PLAIN_FINAL_CYCLE.load(Ordering::Acquire);
            result.add(cycle).write([status as u32, output[0] & 0xffff, observed]);
            if cycle == 0 {
                done.write(1);
            }
        }
    }
    0
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop { core::hint::spin_loop(); }
}
