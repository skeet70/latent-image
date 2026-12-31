//! Refuses stock's requests into Wi-Fi and the search database as those two answer a failure themselves.

#![no_std]

/// Refusals since the start, and the last one.
#[repr(C)]
struct Refused {
    search: u32,
    network: u32,
    service: u32,
    key_checks: u32,
    last_request: u32,
    last_caller: u32,
}

#[no_mangle]
#[link_section = ".counts"]
static mut xm1_refused: Refused = Refused { search: 0, network: 0, service: 0, key_checks: 0, last_request: 0, last_caller: 0 };

fn note(count: fn(&mut Refused) -> &mut u32, request: u32, caller: u32) {
    // SAFETY: core 0's tasks alone make these requests, and the borrow ends before the callback runs. A task switch in
    // between can lose a count, never the refusal.
    let refused = unsafe { &mut *(&raw mut xm1_refused) };
    let count = count(refused);
    *count = count.saturating_add(1);
    refused.last_request = request;
    refused.last_caller = caller;
}

const SENT: u32 = 0;

/// The first word of every search request.
#[repr(C)]
struct SearchRequest {
    answer: extern "C" fn(status: &i32),
}

#[no_mangle]
extern "C" fn xm1_refuse_search(search: &SearchRequest, request: u32, caller: u32) -> u32 {
    const FAILED: i32 = -1;
    note(|refused| &mut refused.search, request, caller);
    (search.answer)(&FAILED);
    SENT
}

#[no_mangle]
extern "C" fn xm1_refuse_network(answer: extern "C" fn(status: i32), request: u32, caller: u32) -> u32 {
    const FAILED: i32 = -10;
    note(|refused| &mut refused.network, request, caller);
    answer(FAILED);
    SENT
}

/// The end of a service handler whose argument is wrong.
#[no_mangle]
extern "C" fn xm1_refuse_service(request: u32, caller: u32) -> i32 {
    const WRONG_ARGUMENT: u32 = 0x8000_0000;
    const REFUSED: i32 = -255;
    unsafe extern "C" {
        fn closed_service_result(result: u32);
    }
    note(|refused| &mut refused.service, request, caller);
    // SAFETY: stock's handlers call it from the same task with this value.
    unsafe { closed_service_result(WRONG_ARGUMENT) };
    REFUSED
}

#[no_mangle]
extern "C" fn xm1_refuse_key_check(request: u32, caller: u32) -> u32 {
    const WRONG_KEY: u32 = 1;
    note(|refused| &mut refused.key_checks, request, caller);
    WRONG_KEY
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
