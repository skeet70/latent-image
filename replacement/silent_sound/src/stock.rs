type Done = extern "C" fn();
type DoneWith = extern "C" fn(u32);

/// What a stream tells its user, by stock's numbers. 1, a piece has been played, is never sent.
#[repr(u32)]
enum StreamEvent {
    Ready = 0,
    Stopped = 3,
}
type StreamUser = extern "C" fn(StreamEvent);

/// The user's stream request, filled by the user through the next entries.
#[repr(C)]
pub struct Stream { kind: u32, format: u32, channels: [u32; 2], first_level: u32, rate: u32, second_level: u32, user: Option<StreamUser> }
const _: () = assert!(core::mem::size_of::<Stream>() == 0x20);

struct Cell(core::cell::UnsafeCell<Option<StreamUser>>);
// SAFETY: a stream has one user at a time, who begins it before it stops it.
unsafe impl Sync for Cell {}
static STATE: Cell = Cell(core::cell::UnsafeCell::new(None));

#[no_mangle]
#[link_section = ".text.xm1_silent_release"]
extern "C" fn xm1_silent_release(done: Option<Done>) -> i32 { answer(done) }
#[no_mangle]
#[link_section = ".text.xm1_silent_change_output"]
extern "C" fn xm1_silent_change_output(_operation: u32, done: Option<Done>) -> i32 { answer(done) }
#[no_mangle]
#[link_section = ".text.xm1_silent_change_power"]
extern "C" fn xm1_silent_change_power(_operation: u32, done: Option<Done>) -> i32 { answer(done) }
#[no_mangle]
#[link_section = ".text.xm1_silent_set_zoom"]
extern "C" fn xm1_silent_set_zoom(_off: u32, done: Option<Done>) -> i32 { answer(done) }
#[no_mangle]
#[link_section = ".text.xm1_silent_complete"]
extern "C" fn xm1_silent_complete(_request: u32, done: Option<Done>) -> i32 { answer(done) }
#[inline(always)]
fn answer(done: Option<Done>) -> i32 {
    if let Some(done) = done { done(); }
    0
}

// Equal functions in one section become one function.
macro_rules! nothing {
    ($($name:ident $section:literal)+) => { $(#[no_mangle] #[link_section = $section] extern "C" fn $name() -> i32 { 0 })+ };
}
nothing! {
    xm1_silent_nothing_display ".text.xm1_silent_nothing_display"
    xm1_silent_nothing_panel ".text.xm1_silent_nothing_panel"
    xm1_silent_nothing_link ".text.xm1_silent_nothing_link"
    xm1_silent_nothing_mode ".text.xm1_silent_nothing_mode"
    xm1_silent_nothing_release ".text.xm1_silent_nothing_release"
    xm1_silent_write_converter ".text.xm1_silent_write_converter"
    xm1_silent_start ".text.xm1_silent_start"
    xm1_silent_queue_start ".text.xm1_silent_queue_start"
    xm1_silent_stream_mark ".text.xm1_silent_stream_mark"
    xm1_silent_stream_output ".text.xm1_silent_stream_output"
}

/// # Safety
///
/// `stream` is writable, here and in the next three.
#[no_mangle]
unsafe extern "C" fn xm1_silent_stream_format(format: u32, stream: *mut Stream) { unsafe { (*stream).format = format } }
#[no_mangle]
unsafe extern "C" fn xm1_silent_stream_levels(first: u32, second: u32, stream: *mut Stream) {
    unsafe {
        (*stream).first_level = first;
        (*stream).second_level = second;
    }
}
#[no_mangle]
unsafe extern "C" fn xm1_silent_stream_channels(first: u32, second: u32, stream: *mut Stream) { unsafe { (*stream).channels = [first, second] } }
#[no_mangle]
unsafe extern "C" fn xm1_silent_stream_begin(_unit: u32, kind: u32, rate: u32, user: StreamUser, stream: *mut Stream) -> i32 {
    unsafe {
        (*stream).kind = kind;
        (*stream).rate = rate;
        (*stream).user = Some(user);
        STATE.0.get().write(Some(user));
    }
    user(StreamEvent::Ready);
    0
}
/// A stop without a stream has no answer.
#[no_mangle]
extern "C" fn xm1_silent_stream_stop(_how: u32) -> i32 {
    if let Some(user) = unsafe { STATE.0.get().replace(None) } { user(StreamEvent::Stopped); }
    0
}

const PLAYED: i32 = 1;
#[no_mangle]
extern "C" fn xm1_silent_play_clip(_volume: u32, _clip: u32, ticket: u32, done: Option<DoneWith>) -> i32 { played(ticket, done) }
#[no_mangle]
extern "C" fn xm1_silent_play_track(_track: u32, _volume: u32, _list: u32, ticket: u32, done: Option<DoneWith>) -> i32 { played(ticket, done) }
#[inline(always)]
fn played(ticket: u32, done: Option<DoneWith>) -> i32 {
    if let Some(done) = done { done(ticket); }
    PLAYED
}
#[no_mangle]
extern "C" fn xm1_silent_end_track() -> i32 { PLAYED }
/// Stock's service code gives this one with its requests.
#[no_mangle]
extern "C" fn xm1_silent_ignore_end() {}
