//! The hardware layer's entries, replaced by functions that record what they were given.

const CALLS: usize = 64;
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
    Ended,
    AttachHandler,
    DetachHandler,
    Forget,
    ReleaseStages,
    Settle,
    ReleaseCapture,
    ReserveRegion,
    RegisterRegion,
    ReleaseRegion,
    DisplayFrame,
    Bytes,
    WatchDisplay,
    ForgetDisplay,
    SearchFaces,
    CancelSearch,
    QueryAreas,
    FacesDelivered,
    Cancelled,
    ReadConverter,
    Display,
    ResetFaces,
    ShutDownFaces,
    ConfigureTask,
    ReadPeakState,
    SetPin,
    LineRequest,
    SetFilterLevel,
    StartGeometry,
    StartFaces,
    TrackFaces,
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

/// Whether the refused call was one a start needs.
pub fn start_refused() -> bool {
    let calls = made();
    let refused = unsafe { REFUSED } as usize;
    let needed = |made: &Made| {
        matches!(
            made.entry,
            Entry::Acquire | Entry::Format | Entry::Configure | Entry::Apply | Entry::Enable | Entry::Disable | Entry::Start | Entry::WriteFilter | Entry::FilterCount
        )
    };
    refused != 0 && refused <= calls.count as usize && calls.made.get(refused - 1).is_some_and(needed)
}

/// The code of the last call, which `returned` noted.
pub fn returned_code() -> u32 {
    let calls = made();
    calls.made.get((calls.count as usize).wrapping_sub(1)).map_or(u32::MAX, |made| made.arguments[0])
}

pub fn started() -> bool { called(&[Entry::Start]) }

fn called(entries: &[Entry]) -> bool { made().made.iter().any(|made| entries.contains(&made.entry)) }

/// What a call achieved, as the judge's `Effect` numbers it: success, start, stop, delivery, a filled record.
pub fn effects() -> u32 {
    let calls = made();
    let succeeded = calls.made.iter().any(|made| made.entry == Entry::Returned && made.arguments[0] == 0);
    let delivered = called(&[Entry::Delivery, Entry::RawDelivery, Entry::DisplayFrame, Entry::FacesDelivered, Entry::Cancelled]);
    let filled = calls.made.iter().any(|made| made.entry == Entry::Bytes && made.arguments[1] != 0);
    [succeeded, called(&[Entry::Start]), called(&[Entry::Stop]), delivered, filled].iter().enumerate().fold(0, |bits, (bit, &seen)| bits | (seen as u32) << bit)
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
unsafe extern "C" fn xm1_record_point(channel: u32, stages: u32, destination: *const u32, record: u32) -> u32 {
    // The words that stock's caller fills for these stages.
    let filled = match stages {
        0x3f => 2..11,
        0x40 => 11..12,
        _ => 0..2,
    };
    note(Entry::PointRaw, [channel, stages, record], digest(filled.map(|index| unsafe { destination.add(index).read() })))
}

/// The completion that the judge hands to the display pair; stock passes a third word with status 0 only.
#[no_mangle]
extern "C" fn xm1_record_display(status: u32, buffer: u32, description: u32) {
    note(Entry::DisplayFrame, [status, buffer, if status == 0 { description } else { 0 }], 0);
}

/// What an entry left in a record of its caller that held `before`.
pub fn bytes(left: &[u8], before: &[u8]) {
    let filled = left.iter().zip(before).any(|(a, b)| a != b);
    note(Entry::Bytes, [left.len() as u32, filled as u32, 0], digest(left.iter().map(|&byte| byte as u32)));
}

/// The completion of an operation that the controller ends; stock passes the second word to all but the auxiliary one.
#[no_mangle]
extern "C" fn xm1_record_ended(status: u32, second: u32) { note(Entry::Ended, [status, second, 0], 0); }

#[no_mangle]
extern "C" fn xm1_record_ended_plain(status: u32) { note(Entry::Ended, [status, 0, 1], 0); }

const HANDLE: u32 = 0x77;

#[no_mangle]
unsafe extern "C" fn xm1_record_attach_handler(unit: u32, handler: u32, mode: u32, handle: *mut u32) -> u32 {
    let refused = note(Entry::AttachHandler, [unit, handler, mode], 0);
    if refused == 0 {
        handle.write(HANDLE + unit);
    }
    refused
}

/// The bytes that stock's caller fills of the block and of the picture's description.
#[no_mangle]
unsafe extern "C" fn xm1_record_search_faces(block: *const u32, picture: *const u32, completion: u32) -> u32 {
    let levels = picture.add(3).read() & 0x00ff_ffff | (block.add(3).cast::<u8>().read() as u32) << 24;
    note(Entry::SearchFaces, [block.read() | block.add(1).read() << 1, picture.read(), levels], digest([picture.add(1).read(), picture.add(2).read(), completion].into_iter()))
}

#[no_mangle]
extern "C" fn xm1_record_cancel_search(completion: u32) -> u32 { note(Entry::CancelSearch, [completion, 0, 0], 0) }

const QUERY_WORDS: usize = 6;
const ANSWER_HALVES: usize = (4 + 10 * 88) / 2;
/// A step's number of the refused call from here on is the count of areas to answer.
const ASKED_AREAS: u32 = 0x100;
const NO_AREAS: u32 = 0x1ff;

#[no_mangle]
unsafe extern "C" fn xm1_record_query_areas(code: u32, query: *const u32, answer: *mut u16) -> i32 {
    let refused = note(Entry::QueryAreas, [code, 0, 0], digest((0..QUERY_WORDS).map(|index| unsafe { query.add(index).read_volatile() })));
    let asked = REFUSED;
    if refused != 0 {
        return -1;
    }
    if asked == NO_AREAS {
        return -11;
    }
    for index in 0..ANSWER_HALVES {
        answer.add(index).write_volatile(index as u16);
    }
    answer.cast::<u8>().write_volatile(asked.checked_sub(ASKED_AREAS).unwrap_or(1) as u8);
    0
}

macro_rules! display_entries {
    ($($name:ident = $number:literal takes $($argument:ident),+;)*) => {
        $(
            #[no_mangle]
            extern "C" fn $name($($argument: u32),+) -> u32 { note(Entry::Display, [$number, $($argument),+, 0], 0) }
        )*
    };
}

display_entries! {
    xm1_record_display_layout = 3 takes a;
    xm1_record_display_graphic = 4 takes a;
    xm1_record_display_bits = 5 takes a;
    xm1_record_display_selection = 6 takes a;
    xm1_record_display_selected = 7 takes a;
    xm1_record_display_colour = 8 takes a;
    xm1_record_display_value = 9 takes a;
    xm1_record_display_event = 10 takes a;
}

#[no_mangle]
extern "C" fn xm1_record_display_quad(channel: u32, values: u32) -> u32 { note(Entry::Display, [1, channel, values], 0) }

/// Stock leaves the first argument, 0, from the call before.
#[no_mangle]
extern "C" fn xm1_record_display_channel(channel: u32, value: u32) -> u32 { note(Entry::Display, [2, channel, value], 0) }

/// Answers with the low byte of the step's number of the refused call.
#[no_mangle]
unsafe extern "C" fn xm1_record_read_converter(channel: u32, value: *mut u8) -> u32 {
    let refused = note(Entry::ReadConverter, [channel, 0, 0], 0);
    value.write(if refused == 0 { REFUSED as u8 } else { 0 });
    refused
}

/// Stock leaves the three bytes behind the count and byte 31 of each area as its stack had them.
#[no_mangle]
unsafe extern "C" fn xm1_record_track_faces(picture: *const u32, areas: *const u8, option: u32, work: u32) -> u32 {
    let unset = |at: usize| matches!(at, 1..=3) || at >= 4 && (at - 4) % 88 == 31;
    let given = (0..4 + 10 * 88).map(|at| if unset(at) { 0 } else { unsafe { areas.add(at).read_volatile() as u32 } });
    let whole = digest((0..5).map(|index| unsafe { picture.add(index).read_volatile() }).chain(given));
    note(Entry::TrackFaces, [option, work, areas.read_volatile() as u32], whole)
}

#[no_mangle]
unsafe extern "C" fn xm1_record_start_geometry(start: *const [u32; 3], callback: u32) -> u32 { note(Entry::StartGeometry, start.read_volatile(), callback) }

#[no_mangle]
extern "C" fn xm1_record_start_faces(kind: u32, callback: u32) -> u32 { note(Entry::StartFaces, [kind, callback, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_reset_faces() -> u32 { note(Entry::ResetFaces, [0; 3], 0) }

#[no_mangle]
extern "C" fn xm1_record_shut_down_faces() -> u32 { note(Entry::ShutDownFaces, [0; 3], 0) }

#[no_mangle]
extern "C" fn xm1_record_configure_task(task: u32, priority: u32) -> u32 { note(Entry::ConfigureTask, [task, priority, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_set_pin(pin: u32, level: u32) -> u32 { note(Entry::SetPin, [pin, level, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_filter_level(channel: u32, level: u32) -> u32 { note(Entry::SetFilterLevel, [channel, level, 0], 0) }

/// Stock leaves the byte at 2 and the upper bits of the fields unwritten.
#[no_mangle]
unsafe extern "C" fn xm1_record_line_request(record: *const u8) -> u32 {
    let byte = |at: usize| unsafe { record.add(at).read_volatile() } as u32;
    note(Entry::LineRequest, [byte(0) | byte(1) << 8, byte(3), byte(4) & 7], 0)
}

/// Answers with the step's number of the refused call.
#[no_mangle]
unsafe extern "C" fn xm1_record_read_peak_state(state: *mut u32) -> u32 {
    note(Entry::ReadPeakState, [0; 3], 0);
    state.write_volatile(REFUSED);
    0
}

/// The completion that the judge hands to a face search.
#[no_mangle]
extern "C" fn xm1_record_faces(first: u32, status: u32) { note(Entry::FacesDelivered, [first, status, 0], 0); }

/// The completion that the judge hands to a cancel.
#[no_mangle]
extern "C" fn xm1_record_cancelled(status: u32) { note(Entry::Cancelled, [status, 0, 0], 0); }

#[no_mangle]
unsafe extern "C" fn xm1_record_watch_display(request: *const [u32; 4], handle: *mut u32) -> u32 {
    let request = request.read();
    let refused = note(Entry::WatchDisplay, [request[0], request[1], request[2]], request[3]);
    handle.write(if refused == 0 { HANDLE } else { 0 });
    refused
}

#[no_mangle]
extern "C" fn xm1_record_forget_display(handle: u32) -> u32 { note(Entry::ForgetDisplay, [handle, 0, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_detach_handler(unit: u32, handle: u32) -> u32 { note(Entry::DetachHandler, [unit, handle, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_forget() -> u32 { note(Entry::Forget, [0; 3], 0) }

#[no_mangle]
extern "C" fn xm1_record_release_stages(channel: u32, stages: u32) -> u32 { note(Entry::ReleaseStages, [channel, stages, 0], 0) }

#[no_mangle]
extern "C" fn xm1_record_settle() -> u32 { note(Entry::Settle, [0; 3], 0) }

#[no_mangle]
extern "C" fn xm1_record_release_capture() -> u32 { note(Entry::ReleaseCapture, [0; 3], 0) }

#[no_mangle]
extern "C" fn xm1_record_reserve_region(region: u32, address: u32, bytes: u32) -> u32 { note(Entry::ReserveRegion, [region, address, bytes], 0) }

#[no_mangle]
extern "C" fn xm1_record_register_region(region: u32, address: u32, bytes: u32) -> u32 { note(Entry::RegisterRegion, [region, address, bytes], 0) }

#[no_mangle]
extern "C" fn xm1_record_release_region(region: u32) -> u32 { note(Entry::ReleaseRegion, [region, 0, 0], 0) }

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
