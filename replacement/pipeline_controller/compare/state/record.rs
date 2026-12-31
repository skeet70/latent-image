//! The hardware layer's entries, replaced by functions that record what they were given.

const CALLS: usize = 48;
const WORK_BLOCK: usize = 0x1699698;
const WORK_WORDS: usize = 0x660 / 4;
/// The bytes of the region block that stock's caller fills for the format stage, and for the alignment stage.
const FORMAT_FIELDS: [core::ops::Range<usize>; 2] = [0x24..0x34, 0..0];
const ALIGNMENT_FIELDS: [core::ops::Range<usize>; 2] = [0xc..0xe, 0x10..0x20];
const ALIGNMENT_STAGE: u32 = 2;

#[repr(u32)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Entry {
    None,
    Enable,
    Disable,
    Apply,
    Configure,
    Format,
    Attach,
    Restore,
    Release,
    Acquire,
    Start,
    Stop,
    FilterCount,
    ReadFilter,
    WriteFilter,
    Collect,
    TakeHardware,
    EnterCritical,
    LeaveCritical,
    Delivery,
    Returned,
    PointRaw,
    PointRawMode,
    RawDelivery,
}

#[repr(C)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Made {
    pub entry: Entry,
    pub arguments: [u32; 3],
    /// Of the work block or the format fields at the time of the call; 0 for the other entries.
    pub digest: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct Calls {
    pub count: u32,
    pub made: [Made; CALLS],
}

impl Calls {
    pub const NONE: Self = Self { count: 0, made: [Made { entry: Entry::None, arguments: [0; 3], digest: 0 }; CALLS] };
}

static mut MADE: Calls = Calls::NONE;
/// The call that is refused, counted from 1; 0 refuses none.
static mut REFUSED: u32 = 0;

pub fn begin(refused: u32) {
    unsafe {
        MADE = Calls::NONE;
        REFUSED = refused;
    }
}

pub fn made() -> &'static Calls { unsafe { &*(&raw const MADE) } }

fn digest(words: impl Iterator<Item = u32>) -> u32 { words.fold(0x811c_9dc5, |sum, word| (sum ^ word).wrapping_mul(0x0100_0193).rotate_left(7)) }

fn note(entry: Entry, arguments: [u32; 3], digest: u32) -> u32 {
    let calls = unsafe { &mut *(&raw mut MADE) };
    if let Some(slot) = calls.made.get_mut(calls.count as usize) {
        *slot = Made { entry, arguments, digest };
    }
    calls.count += 1;
    (calls.count == unsafe { REFUSED }) as u32
}

fn work_digest() -> u32 { digest((0..WORK_WORDS).map(|index| unsafe { (WORK_BLOCK as *const u32).add(index).read_volatile() })) }

#[no_mangle]
extern "C" fn xm1_record_enable(channel: u32, stages: u32, payloads: u32) -> u32 { note(Entry::Enable, [channel, stages, payloads], work_digest()) }

#[no_mangle]
extern "C" fn xm1_record_disable(channel: u32, stages: u32) -> u32 { note(Entry::Disable, [channel, stages, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_apply(channel: u32, stages: u32, payloads: u32) -> u32 { note(Entry::Apply, [channel, stages, payloads], work_digest()) }

#[no_mangle]
extern "C" fn xm1_record_configure(channel: u32, stages: u32, records: u32) -> u32 { note(Entry::Configure, [channel, stages, records], work_digest()) }

#[no_mangle]
unsafe extern "C" fn xm1_record_format(channel: u32, stages: u32, block: *const u8) -> u32 {
    let fields = if stages == ALIGNMENT_STAGE { ALIGNMENT_FIELDS } else { FORMAT_FIELDS };
    note(Entry::Format, [channel, stages, 0], digest(fields.into_iter().flatten().map(|offset| unsafe { block.add(offset).read() } as u32)))
}

#[no_mangle]
unsafe extern "C" fn xm1_record_attach(configuration: *const u32, stages: u32) -> u32 { note(Entry::Attach, [configuration as u32, configuration.read(), stages], 0) }

#[no_mangle]
unsafe extern "C" fn xm1_record_restore(configuration: *const u32, stages: u32) -> u32 { note(Entry::Restore, [configuration as u32, configuration.read(), stages], 0) }

#[no_mangle]
extern "C" fn xm1_record_release(holder: u32) -> u32 { note(Entry::Release, [holder, 0, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_acquire(channel: u32, stages: u32) -> u32 { note(Entry::Acquire, [channel, stages, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_start(channel: u32, stages: u32, record: u32, notify: u32) -> u32 { note(Entry::Start, [channel, stages, record], notify) }

#[no_mangle]
extern "C" fn xm1_record_stop(channel: u32, stages: u32) -> u32 { note(Entry::Stop, [channel, stages, 0], 0) }

#[no_mangle]
unsafe extern "C" fn xm1_record_filter_count(channel: u32, count: *const u32) -> u32 {
    note(Entry::FilterCount, [channel, count.read(), count.add(1).cast::<u16>().read() as u32], 0)
}

const FILTER_BYTES: usize = 71;

/// Fills the record with bytes that name their place.
#[no_mangle]
unsafe extern "C" fn xm1_record_read_filter(channel: u32, into: *mut u8) {
    note(Entry::ReadFilter, [channel, into as u32, 0], 0);
    for offset in 0..FILTER_BYTES {
        into.add(offset).write_volatile(0x80 | offset as u8);
    }
}

#[no_mangle]
unsafe extern "C" fn xm1_record_write_filter(channel: u32, from: *const u8) -> u32 {
    note(Entry::WriteFilter, [channel, from as u32, 0], digest((0..FILTER_BYTES).map(|offset| unsafe { from.add(offset).read_volatile() } as u32)))
}

const RESULT_HALVES: usize = 0x1a8 / 2;

/// Fills the results with halfwords that name their place and the call.
#[no_mangle]
unsafe extern "C" fn xm1_record_collect(channel: u32, stages: u32, into: *mut u16) -> u32 {
    let refused = note(Entry::Collect, [channel, stages, into as u32], 0);
    let call = made().count as u16;
    for index in 0..RESULT_HALVES {
        into.add(index).write_volatile(call << 12 | index as u16);
    }
    refused
}

#[no_mangle]
extern "C" fn xm1_record_take_hardware(holder: u32) -> u32 { note(Entry::TakeHardware, [holder, 0, 0], 0) }

const ENTERED: u32 = 0x5a;

#[no_mangle]
extern "C" fn xm1_record_enter_critical() -> u32 {
    note(Entry::EnterCritical, [0; 3], 0);
    ENTERED
}

#[no_mangle]
extern "C" fn xm1_record_leave_critical(entered: u32) { note(Entry::LeaveCritical, [entered, 0, 0], 0); }

/// The completion that the judge hands to the third operation.
#[no_mangle]
extern "C" fn xm1_record_delivery(status: u32, buffer: u32, results: u32, companion: u32) { note(Entry::Delivery, [buffer, results, companion], status); }

#[no_mangle]
unsafe extern "C" fn xm1_record_point(channel: u32, stages: u32, destination: *const [u32; 2], record: u32) -> u32 {
    let [buffer, bytes] = destination.read();
    note(Entry::PointRaw, [channel << 16 | stages, buffer, bytes], record)
}

#[no_mangle]
extern "C" fn xm1_record_point_mode(channel: u32, stages: u32, record: u32) -> u32 { note(Entry::PointRawMode, [channel, stages, record], 0) }

/// The completion that the judge hands to the primary operation.
#[no_mangle]
extern "C" fn xm1_record_raw_delivery(status: u32, buffer: u32, size: u32, phase: u32, excess: u32) {
    note(Entry::RawDelivery, [buffer, size, phase], excess << 1 | status);
}

pub fn returned(code: u32) { note(Entry::Returned, [code, 0, 0], 0); }

/// Stock's 0xede4b8 by bytes: the word 0x195 becomes 0x198.
#[no_mangle]
unsafe extern "C" fn xm1_adjust_bytewise(at: *mut [u8; 4]) {
    if at.cast::<[u8; 4]>().read_volatile() == 0x195u32.to_le_bytes() {
        at.write_volatile(0x198u32.to_le_bytes());
    }
}

/// A call the compared entries do not make. The undefined instruction ends the native case.
pub fn unexpected() -> ! {
    unsafe { core::arch::asm!(".inst 0xe7f000f0", options(noreturn)) }
}
