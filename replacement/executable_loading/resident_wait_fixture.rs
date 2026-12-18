use core::mem::MaybeUninit;
use xm1_executable_loading::{client::CompletionWords, native};

#[repr(u32)]
#[derive(Clone, Copy, Eq, PartialEq)]
enum Case { Interleaved, RefusedWait, LateReceipt, RefusedSignal, RefusedProducer, OtherMode }

#[derive(Clone, Copy)]
struct Envelope { header: u32, id: u32, kind: u32 }
const EMPTY: Envelope = Envelope { header: 0, id: 0, kind: 0 };

#[repr(C)]
struct Message { header: u32, bytes: u32, data: *mut u32 }

static mut CASE: Case = Case::Interleaved;
static mut QUEUE: [Envelope; 4] = [EMPTY; 4];
static mut SENT: usize = 0;
static mut TAKEN: usize = 0;
static mut WAITS: u32 = 0;
static mut WOKE: u32 = 0;
static mut RESULT: [u32; 24] = [0; 24];

fn observe(index: usize, value: u32) { unsafe { (&raw mut RESULT).cast::<u32>().add(index).write(value) } }

#[no_mangle]
pub extern "C" fn xm1_resident_wait_control(role: u32, output: *mut [u32; 24]) -> i32 {
    unsafe {
        CASE = match role {
            0 => Case::Interleaved, 1 => Case::RefusedWait, 2 => Case::LateReceipt,
            3 => Case::RefusedSignal, 4 => Case::RefusedProducer, 5 => Case::OtherMode,
            _ => return -30,
        };
        observe(0, native::xm1_loading_startup(0) as u32);
        if CASE != Case::OtherMode {
            if CASE == Case::LateReceipt {
                let mut receipt = MaybeUninit::<CompletionWords>::uninit();
                receipt.as_mut_ptr().cast::<u32>().write(0x12345678);
                observe(1, native::xm1_loading_request_sync(7, 60_000, receipt.as_mut_ptr()) as u32);
                observe(3, receipt.as_ptr().cast::<u32>().read());
                observe(19, native::xm1_loading_observe_completion(7, receipt.as_mut_ptr()) as u32);
                observe(20, native::xm1_loading_legacy_request(1, 0, 0) as u32);
                observe(21, native::xm1_loading_receive_once() as u32);
            } else {
                observe(1, native::xm1_loading_legacy_request(7, callback as *const () as u32, 0x13579) as u32);
                observe(2, native::xm1_loading_legacy_cancel(7) as u32);
                if CASE == Case::RefusedWait {
                    observe(3, native::xm1_loading_legacy_cancel(7) as u32);
                }
                if CASE == Case::Interleaved {
                    observe(11, native::xm1_loading_receive_once() as u32);
                    observe(12, native::xm1_loading_receive_once() as u32);
                    observe(13, native::xm1_loading_legacy_cancel(7) as u32);
                }
            }
        }
        observe(14, WAITS);
        observe(15, SENT as u32);
        for index in 0..3 {
            observe(16 + index, (&raw const QUEUE).cast::<Envelope>().add(index).read().kind);
        }
        observe(22, (0x957600 as *const u32).read_volatile());
        observe(23, (0x94445c as *const u32).read_volatile());
        output.write((&raw const RESULT).read());
    }
    0
}

extern "C" fn callback(argument: u32, failed: u32) {
    let calls = unsafe { (&raw const RESULT).cast::<u32>().add(8).read() };
    observe(8, calls + 1);
    observe(9, argument);
    observe(10, failed);
}

#[no_mangle]
extern "C" fn xm1_loading_mode() -> u32 { u32::from(unsafe { CASE } != Case::OtherMode) }

#[no_mangle]
extern "C" fn xm1_loading_create_channel(_: u32, _: *const ()) -> i32 { 0 }

#[no_mangle]
extern "C" fn xm1_loading_create_task(_: *const ()) -> i32 { 0 }

#[no_mangle]
extern "C" fn xm1_loading_current_task() -> u32 { 59 }

#[no_mangle]
extern "C" fn xm1_loading_send_message(queue: u32, message: *const Message) -> i32 {
    unsafe {
        if queue != 60 || (*message).bytes != 8 || SENT == 4 { return -30; }
        (&raw mut QUEUE).cast::<Envelope>().add(SENT).write(Envelope {
            header: (*message).header, id: (*message).data.read(), kind: (*message).data.add(1).read(),
        });
        SENT += 1;
    }
    0
}

#[no_mangle]
extern "C" fn xm1_loading_receive_message(queue: u32, message: *mut Message, _: u32) -> i32 {
    unsafe {
        if queue != 60 || TAKEN == SENT { return -50; }
        let entry = (&raw const QUEUE).cast::<Envelope>().add(TAKEN).read();
        TAKEN += 1;
        (*message).header = entry.header;
        (*message).bytes = 8;
        (*message).data.write(entry.id);
        (*message).data.add(1).write(entry.kind);
    }
    0
}

#[no_mangle]
extern "C" fn xm1_loading_wait_reserved(semaphore: u32, timeout: u32) -> i32 {
    if semaphore != 0x53 || timeout == 0 { return -30; }
    unsafe {
        WAITS += 1;
        if WAITS == 1 {
            match CASE {
                Case::RefusedWait => return -17,
                Case::Interleaved => return 0,
                _ => {}
            }
        }
        if CASE == Case::Interleaved {
            observe(4, native::xm1_loading_legacy_cancel(7) as u32);
            observe(5, native::xm1_loading_legacy_request(1, 0, 0) as u32);
        }
        observe(6, native::xm1_loading_receive_once() as u32);
        if matches!(CASE, Case::RefusedProducer | Case::RefusedSignal) {
            let mut receipt = MaybeUninit::<CompletionWords>::uninit();
            let status = native::xm1_loading_observe_completion(7, receipt.as_mut_ptr());
            observe(19, status as u32);
            if status == 0 {
                let receipt = receipt.assume_init();
                observe(20, receipt.tag);
                observe(21, receipt.primary_code);
            }
        }
        if CASE == Case::Interleaved {
            observe(7, native::xm1_loading_legacy_request(8, 0, 0) as u32);
            observe(19, native::xm1_loading_request(7, 90_000_000, 0, 0) as u32);
        }
        if CASE == Case::LateReceipt { WOKE = 1; }
    }
    -50
}

#[no_mangle]
extern "C" fn xm1_loading_signal_reserved(_: u32) -> i32 {
    if unsafe { CASE } == Case::RefusedSignal { -17 } else { 0 }
}

#[no_mangle]
extern "C" fn xm1_loading_register_completion(_: i32, _: unsafe extern "C" fn(i32)) -> i32 {
    if unsafe { CASE } == Case::RefusedProducer { -19 } else { 0 }
}

#[no_mangle]
extern "C" fn xm1_loading_sleep() -> i32 { 0 }

#[no_mangle]
extern "C" fn xm1_loading_auxiliary(_: u32) -> i32 { 0 }

#[no_mangle]
extern "C" fn xm1_loading_action1() -> i32 { 0 }

#[no_mangle]
extern "C" fn xm1_lower_read_clock_mask() -> u32 {
    unsafe {
        if WOKE == 1 {
            WOKE = 2;
        } else if WOKE == 2 {
            (0x400c0800 as *mut u32).write_volatile(2);
            WOKE = 3;
        }
        let counter = 0xfff91000 as *mut u32;
        counter.write_volatile(counter.read_volatile() + 1);
    }
    0
}

#[no_mangle]
extern "C" fn xm1_lower_read_clock_restore(_: u32) {}
