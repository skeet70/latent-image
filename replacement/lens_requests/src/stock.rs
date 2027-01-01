use crate::request::{Announced, Command, Commands, Aperture, Count, Drive, Moves, Number, Pair, Question, Refused};
use crate::shared::Callback;

const LINK_TASK: u8 = 0x62;
/// The link's status for a request it did not send.
const NOT_SENT: u32 = 1;
/// What a caller finds where a sent request would have its answer.
static NO_ANSWER: [u32; 5] = [0; 5];

#[repr(C)]
struct Message { number: Number, sender: u8, receiver: u8, bytes: u32, payload: *const u8 }
#[repr(C)]
struct Page { words: [u32; 4], caller: Callback }

extern "C" {
    static xm1_lens_moves: Moves;
    fn xm1_lens_current_task() -> u32;
    fn xm1_lens_send(task: u32, message: *const Message) -> i32;
    fn xm1_lens_program_version(version: *mut u16) -> u32;
}
fn moves() -> &'static Moves { unsafe { &xm1_lens_moves } }

#[inline(never)]
fn refuse(caller: Callback) {
    let Some(caller) = caller.given() else { return };
    // SAFETY: a caller gives the address of a function that takes these two words, one or none.
    let caller: extern "C" fn(u32, *const u32) = unsafe { core::mem::transmute(caller.0) };
    caller(NOT_SENT, NO_ANSWER.as_ptr());
}
#[inline(never)]
fn send(number: Number, payload: *const u8, bytes: u32, refused: Callback) {
    let message = Message { number, sender: unsafe { xm1_lens_current_task() } as u8, receiver: LINK_TASK, bytes, payload };
    if unsafe { xm1_lens_send(u32::from(LINK_TASK), &message) } != 0 { refuse(refused); }
}
fn post<T>(number: u16, payload: &T, refused: Callback) { send(Number(number), (payload as *const T).cast(), core::mem::size_of::<T>() as u32, refused); }
#[inline(never)]
fn ask(number: u16, commands: &Commands) { post(number, commands, commands.caller); }
#[inline(never)]
fn one(number: u16, command: Command, caller: Callback) { ask(number, &Commands::new(caller, [command])); }
#[inline(never)]
fn announce(number: u16, page: Announced, command: u16, caller: Callback) { ask(number, &Commands::new(caller, [Command::new(0x18, page.value()), Command::plain(command)])); }
#[inline(never)]
fn page(number: u16, words: [u32; 4], caller: Callback) { post(number, &Page { words, caller }, caller); }
#[inline(never)]
fn drive(number: u16, count: &Count, commands: &Commands) {
    count.count();
    ask(number, commands);
}
#[inline(never)]
fn never(refused: &Refused, caller: Callback) {
    refused.note(unsafe { xm1_lens_current_task() });
    refuse(caller);
}

/// Requests without an argument: entry, number, command.
macro_rules! plain { ($($entry:ident $number:literal $command:literal),+ $(,)?) => { $(
    #[no_mangle]
    extern "C" fn $entry(caller: Callback) { one($number, Command::plain($command), caller); }
)+ } }
plain! {
    xm1_lens_ask_7202 0x7202 0xff, xm1_lens_ask_7205 0x7205 0x12, xm1_lens_ask_7206 0x7206 0x13, xm1_lens_ask_7209 0x7209 0x16, xm1_lens_ask_720c 0x720c 0x20,
    xm1_lens_ask_7211 0x7211 0x26, xm1_lens_ask_7212 0x7212 0x27, xm1_lens_ask_7214 0x7214 0x30, xm1_lens_ask_7215 0x7215 0x31, xm1_lens_ask_7216 0x7216 0x32,
    xm1_lens_ask_7217 0x7217 0x3f, xm1_lens_ask_721a 0x721a 0x50, xm1_lens_ask_7221 0x7221 0x60, xm1_lens_ask_7229 0x7229 0x81, xm1_lens_ask_723a 0x723a 0x120,
}
/// Requests with one: entry, number, command, the argument's type, its value on the wire.
macro_rules! valued { ($($entry:ident $number:literal $command:literal $argument:ty => $value:expr),+ $(,)?) => { $(
    #[no_mangle]
    unsafe extern "C" fn $entry(argument: *const $argument, caller: Callback) {
        let value: fn($argument) -> u16 = $value;
        one($number, Command::new($command, value(unsafe { argument.read() })), caller);
    }
)+ } }
valued! {
    xm1_lens_ask_720d 0x720d 0x21 Question => Question::wide,
    xm1_lens_ask_720e 0x720e 0x22 Question => Question::narrow,
    xm1_lens_ask_720f 0x720f 0x23 Question => Question::narrow,
    xm1_lens_ask_7210 0x7210 0x24 Question => Question::narrow,
    xm1_lens_ask_7218 0x7218 0x40 Pair => Pair::first_low,
    xm1_lens_ask_722a 0x722a 0x82 Pair => Pair::second_low,
    xm1_lens_ask_722b 0x722b 0xa0 Pair => Pair::switch_and_count,
    xm1_lens_ask_721f 0x721f 0x58 u8 => |switch| u16::from(switch & 1),
    xm1_lens_ask_7240 0x7240 0x150 u8 => |switch| u16::from(switch & 1),
    xm1_lens_ask_7246 0x7246 0x160 u8 => |switch| u16::from(switch & 1),
    xm1_lens_ask_7228 0x7228 0x80 u8 => |mode| u16::from(mode & 7),
    xm1_lens_ask_722d 0x722d 0xa9 u8 => |choice| u16::from(choice & 0xf),
    xm1_lens_ask_722e 0x722e 0xc0 u8 => |choice| u16::from(choice & 0xf),
    xm1_lens_ask_721e 0x721e 0x54 u16 => |speed| speed & 0x7fff,
}
/// Page exchanges: entry, number, command.
macro_rules! announced { ($($entry:ident $number:literal $command:literal),+ $(,)?) => { $(
    #[no_mangle]
    unsafe extern "C" fn $entry(argument: *const Announced, caller: Callback) { announce($number, unsafe { argument.read() }, $command, caller); }
)+ } }
announced! { xm1_lens_ask_7207 0x7207 0x14, xm1_lens_ask_7208 0x7208 0x15, xm1_lens_ask_725c 0x725c 0x96 }

#[no_mangle]
unsafe extern "C" fn xm1_lens_ask_7254(words: *const [u32; 4], caller: Callback) { page(0x7254, unsafe { words.read() }, caller); }
#[no_mangle]
unsafe extern "C" fn xm1_lens_ask_7252(words: *const [u32; 4], caller: Callback) { page(0x7252, unsafe { words.read() }, caller); }
#[no_mangle]
extern "C" fn xm1_lens_ask_7200(opened: Callback, failed: Callback) { post(0x7200, &[opened, failed], failed); }
#[no_mangle]
extern "C" fn xm1_lens_ask_7201(closed: Callback) { post(0x7201, &[closed, Callback::NONE], closed); }

#[no_mangle]
unsafe extern "C" fn xm1_lens_ask_721d(drive: *const Drive, caller: Callback) {
    let mut version = 0;
    unsafe { xm1_lens_program_version(&mut version) };
    self::drive(0x721d, &moves().focus_drives, &unsafe { drive.read() }.commands(caller, version));
}
#[no_mangle]
unsafe extern "C" fn xm1_lens_ask_7222(aperture: *const Aperture, caller: Callback) { drive(0x7222, &moves().aperture_drives, &unsafe { aperture.read() }.commands(caller)); }
#[no_mangle]
extern "C" fn xm1_lens_ask_7241(_: *const u8, caller: Callback) { never(&moves().refused_7241, caller); }
#[no_mangle]
extern "C" fn xm1_lens_ask_7242(_: *const u8, caller: Callback) { never(&moves().refused_7242, caller); }

extern "C" { fn xm1_no_panic_is_reachable() -> !; }
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { xm1_no_panic_is_reachable() } }
