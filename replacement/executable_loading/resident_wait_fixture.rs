use core::mem::MaybeUninit;
use xm1_executable_loading::{client::CompletionWords, native, protocol::{CallbackArgument, CommandKind}};

#[repr(u32)]
#[derive(Clone, Copy, Eq, PartialEq)]
enum Case {
    Interleaved, RefusedWait, LateReceipt, RefusedSignal, RefusedProducer, OtherMode,
    AuxiliaryMiss, AuxiliaryHit, AuxiliaryRefused, RegionWithoutFont, RegionFontMiss, RegionFontRefused,
    RegionFontHit, RegionInvalid, LastOverlay, OverlayInvalid, Sections, SectionTwoRefused, SectionThreeRefused,
    MissingSection,
    FixedRefused, AdjustmentSkipped, AdjustmentSelected, AdjustmentHeld, ReleaseSleepRefused, ReceiptOverflow,
    Contended,
}

impl Case {
    fn selected_request(self) -> Option<(CommandKind, CallbackArgument)> {
        let (kind, raw) = match self {
            Self::AuxiliaryMiss | Self::AuxiliaryHit | Self::AuxiliaryRefused => (CommandKind::Auxiliary, 0),
            Self::RegionWithoutFont | Self::RegionFontMiss | Self::RegionFontHit | Self::RegionFontRefused => (CommandKind::Region, 34),
            Self::RegionInvalid => (CommandKind::Region, 35),
            Self::LastOverlay => (CommandKind::Section3, 6),
            Self::OverlayInvalid => (CommandKind::Section3, 7),
            Self::Sections | Self::SectionTwoRefused | Self::SectionThreeRefused | Self::MissingSection => (CommandKind::Selected, 0),
            Self::FixedRefused => (CommandKind::FixedBlock, 0),
            Self::AdjustmentSkipped | Self::AdjustmentSelected | Self::AdjustmentHeld | Self::ReceiptOverflow => (CommandKind::Initialize, 0),
            Self::ReleaseSleepRefused => (CommandKind::RegisterCompletion, 0),
            _ => return None,
        };
        Some((kind, CallbackArgument(raw)))
    }
}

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
static mut RESULT: *mut u32 = core::ptr::null_mut();
static mut BOUNDARY_CALLS: usize = 0;

fn boundary_call(tag: u32, arguments: [u32; 3]) {
    unsafe {
        if BOUNDARY_CALLS < 16 {
            let row = (0x0025_0000 as *mut [u32; 4]).wrapping_add(BOUNDARY_CALLS);
            row.write_volatile([tag, arguments[0], arguments[1], arguments[2]]);
            BOUNDARY_CALLS += 1;
        }
    }
}

fn observe(index: usize, value: u32) { unsafe { RESULT.add(index).write(value) } }
fn observed(index: usize) -> u32 { unsafe { RESULT.add(index).read() } }

unsafe fn selected_request(kind: CommandKind, argument: CallbackArgument) {
    let mut receipt = MaybeUninit::<CompletionWords>::uninit();
    unsafe {
        observe(1, native::xm1_loading_request(kind as u32, 90_000_000, 0, argument.0) as u32);
        observe(2, native::xm1_loading_receive_once() as u32);
        let status = native::xm1_loading_observe_completion(kind as u32, receipt.as_mut_ptr());
        observe(3, status as u32);
        if status == 0 {
            let receipt = receipt.assume_init();
            observe(4, receipt.tag);
            observe(5, receipt.primary_code);
            observe(6, receipt.protocol_code);
            observe(7, receipt.completed_bytes);
        }
        observe(8, (0x0082_87f4 as *const u32).read_volatile());
        observe(9, (0x0082_857c as *const u32).read_volatile());
        observe(10, (0x0094_4440 as *const u32).wrapping_add(kind.index()).read_volatile());
    }
}

#[no_mangle]
pub extern "C" fn xm1_resident_wait_control(role: u32, output: *mut [u32; 24]) -> i32 {
    unsafe {
        CASE = match role {
            0 => Case::Interleaved, 1 => Case::RefusedWait, 2 => Case::LateReceipt,
            3 => Case::RefusedSignal, 4 => Case::RefusedProducer, 5 => Case::OtherMode,
            6 => Case::AuxiliaryMiss, 7 => Case::AuxiliaryHit, 8 => Case::AuxiliaryRefused,
            9 => Case::RegionWithoutFont, 10 => Case::RegionFontMiss, 11 => Case::RegionFontRefused,
            12 => Case::RegionFontHit, 13 => Case::RegionInvalid, 14 => Case::LastOverlay,
            15 => Case::OverlayInvalid, 16 => Case::Sections, 17 => Case::SectionTwoRefused,
            18 => Case::SectionThreeRefused, 19 => Case::MissingSection,
            20 => Case::FixedRefused, 21 => Case::AdjustmentSkipped, 22 => Case::AdjustmentSelected,
            23 => Case::AdjustmentHeld, 24 => Case::ReleaseSleepRefused, 25 => Case::ReceiptOverflow,
            26 => Case::Contended,
            _ => return -30,
        };
        RESULT = output.cast::<u32>();
        observe(0, native::xm1_loading_startup(0) as u32);
        if let Some((kind, argument)) = CASE.selected_request() {
            selected_request(kind, argument);
            if CASE == Case::ReceiptOverflow {
                for _ in 0..3 { selected_request(CommandKind::RegisterCompletion, CallbackArgument(0)); }
            }
            return 0;
        }
        if CASE == Case::Contended {
            observe(1, native::xm1_loading_legacy_request(7, callback as *const () as u32, 0x13579) as u32);
            observe(2, native::xm1_loading_receive_once() as u32);
            observe(3, native::xm1_loading_legacy_request(1, 0, 0) as u32);
            return 0;
        }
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
    }
    0
}

extern "C" fn callback(argument: u32, failed: u32) {
    observe(8, observed(8) + 1);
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
        if queue == 100 {
            if (*message).bytes != 8 { return -30; }
            boundary_call(10, [(*message).header, (*message).data.read_unaligned(), (*message).data.wrapping_add(1).read_unaligned()]);
            return if matches!(CASE, Case::RefusedProducer | Case::ReceiptOverflow) { -19 } else { 0 };
        }
        if queue != 60 || (*message).bytes != 8 || SENT == 4 { return -30; }
        (&raw mut QUEUE).cast::<Envelope>().add(SENT).write(Envelope {
            header: (*message).header, id: (*message).data.read_unaligned(), kind: (*message).data.wrapping_add(1).read_unaligned(),
        });
        SENT += 1;
        // The caller holds the sender for the length of its post.
        if CASE == Case::Contended && SENT == 2 {
            observe(4, native::xm1_loading_legacy_request(7, callback as *const () as u32, 0x2468) as u32);
            observe(5, native::xm1_loading_legacy_cancel(8) as u32);
        }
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
        (*message).data.write_unaligned(entry.id);
        (*message).data.wrapping_add(1).write_unaligned(entry.kind);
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
        if CASE == Case::Interleaved && WAITS == 2 {
            // A second task waits for the same command; its own wait below completes it.
            observe(4, native::xm1_loading_legacy_cancel(7) as u32);
            observe(20, (0x94445c as *const u32).read_volatile());
            observe(5, native::xm1_loading_legacy_request(1, 0, 0) as u32);
        } else {
            observe(6, native::xm1_loading_receive_once() as u32);
            if CASE == Case::Interleaved { return -50; }
        }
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
extern "C" fn xm1_loading_delay(_: u32) -> i32 {
    let delays = observed(14) + 1;
    observe(14, delays);
    if delays < 3 { 0 } else { -18 }
}

#[no_mangle]
extern "C" fn xm1_loading_sleep() -> i32 {
    boundary_call(11, [0; 3]);
    if unsafe { CASE } == Case::ReleaseSleepRefused { -18 } else { 0 }
}

#[no_mangle]
extern "C" fn xm1_loading_lookup_resource(section: u32) -> *const u32 {
    let lookups = observed(20);
    observe(20, lookups + 1);
    if lookups < 2 { observe(21 + lookups as usize, section); }
    match section {
        2 if unsafe { CASE } != Case::MissingSection => 0x0023_0000 as *const u32,
        3 => 0x0023_001c as *const u32,
        _ => core::ptr::null(),
    }
}

fn retained_read(block: u32, count: u32, destination: u32, set: u32) -> i32 {
    if unsafe { CASE }.selected_request().is_none() { return 0; }
    let reads = observed(11);
    observe(11, reads + 1);
    if reads < 2 {
        let record = 12 + 4 * reads as usize;
        observe(record, block);
        observe(record + 1, count);
        observe(record + 2, destination);
        observe(record + 3, set);
    }
    match unsafe { CASE } {
        Case::FixedRefused => -23,
        Case::AuxiliaryRefused | Case::RegionFontRefused | Case::SectionTwoRefused if reads == 0 => -17,
        Case::SectionThreeRefused if reads == 1 => -19,
        _ => 0,
    }
}

#[no_mangle]
extern "C" fn xm1_loading_read_indexed(block: u32, count: u32, destination: u32, set: u32) -> i32 {
    if unsafe { CASE } == Case::FixedRefused { boundary_call(set, [block, count, destination]); }
    retained_read(block, count, destination, set)
}

#[no_mangle]
extern "C" fn xm1_loading_read_resource(
    block: u32, count: u32, destination: u32, progress: Option<unsafe extern "C" fn(u32)>, set: u32,
) -> i32 {
    if progress.is_some() { observe(23, 1); }
    retained_read(block, count, destination, set)
}

#[no_mangle]
extern "C" fn xm1_loading_read_adjustment(destination: *mut u8, offset: u32, size: u32) -> i32 {
    let index = unsafe { BOUNDARY_CALLS };
    boundary_call(2 + index as u32, [destination.addr() as u32, offset, size]);
    unsafe {
        if index == 0 { (0x96ca50 as *mut u32).write_volatile(0x0027_0000); }
        if index == 2 && CASE == Case::AdjustmentHeld { loop {} }
    }
    match index { 0 => -7, 3 => -19, _ => 0 }
}

#[no_mangle]
extern "C" fn xm1_loading_read_template(destination: *mut u8, offset: u32, size: u32) -> i32 {
    boundary_call(8, [destination.addr() as u32, offset, size]);
    -27
}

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
