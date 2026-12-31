//! Stock's services under the player, and the hook in its receive loop. Addresses are X-M1 1.50.

use crate::{Command, DecodeRequest, DeviceError, FileAnswer, FileHandle, Kind, Message, Name, Notice, Numbered, Port, Refused, Start, State, Tag, Task, Verdict, View, ZoomKey, ZoomMarks, VERSION};
use crate::devices::{copy_engine, scaler, Callback};
use core::ptr::{addr_of, addr_of_mut, copy_nonoverlapping, read_volatile, write_volatile};
use core::sync::atomic::{compiler_fence, AtomicU32, Ordering::{Relaxed, SeqCst}};
use xm1_player::border::Frame;
use xm1_player::measure::{BlownFrom, Channel, Histogram, MeasuredArea};
use xm1_player::photo_file::Sampling;
use xm1_player::pieces::PieceKind;
use xm1_player::request::{EdgeCompletion, FilterTable, Turn};
use xm1_player::session::{DecodeFailure, Device, DisplayBuffer, ReadFailure};
use xm1_player::view::Display;
use xm1_player::zoom::Direction;
use xm1_player::{BusAddress, ScaleRequest};

type FileCallback = extern "C" fn(i32, u32);

unsafe extern "C" {
    fn player_stock_dispatch();
    fn player_post(code: OwnCode, sender: u32, bytes: u32, payload: *const u32);
    fn player_notify(packet: *const Packet);
    fn player_send(queue: u32, message: *const Header) -> i32;

    fn player_find(request: *const Find);
    fn player_open(done: FileCallback, path: *const Path, mode: u32);
    fn player_position(done: FileCallback, file: FileHandle, offset: u64, origin: u32);
    fn player_read(done: FileCallback, file: FileHandle, bytes: u32, target: BusAddress);
    fn player_close(done: FileCallback, file: FileHandle, read: u32, name: u32);
    fn player_file_information(file: FileHandle, information: *mut FileInformation) -> i32;

    fn player_decoder_initialize(requirements: *const Requirements);
    fn player_decoder_reset_state();
    fn player_decoder_prefix(restore: u32);
    fn player_decoder_start(record: *mut DecoderRecord);
    fn player_decoder_restart(record: *mut DecoderRecord);
    fn player_decoder_release();
    fn player_timer_start(milliseconds: u32, argument: u32, handler: Callback, timer: *mut Timer);
    fn player_timer_cancel(timer: Timer);

    fn player_configuration(byte: u32) -> u8;

    fn player_show(buffer: BusAddress);
    fn player_show_mask(first: u32, second: u32, third: u32);
    fn player_request_frame(plane: u32, shown: Callback);
    fn player_swap_buffers();

    fn player_zoom_level(closer: u32, level: u32);
    fn player_zoom_moves(up: u32, down: u32, right: u32, left: u32);
}

/// Stock's record of a picture. It starts with the path.
const PATH_BYTES: usize = 188;
type Path = [u8; PATH_BYTES];

/// `0x0070ef4c` posts it to the file service.
#[repr(C)]
struct Find {
    done: FileCallback,
    record: *mut Path,
    /// 0: `step` is the place in the order of all pictures.
    from: u32,
    choose: u32,
    step: u32,
    all_groups: u32,
}

/// A message of stock's kernel.
#[repr(C)]
struct Header {
    code: u16,
    sender: u8,
    receiver: u8,
    bytes: u32,
    payload: u32,
}

#[derive(Clone, Copy)]
#[repr(transparent)]
struct Timer(u32);

#[repr(C)]
struct FileInformation {
    retained: [u32; 13],
    bytes: u32,
    after: [u32; 11],
}

/// `0x01220004` reads it.
#[repr(C)]
struct Requirements {
    retained: [u32; 2],
    kind: PieceKind,
    lines: u32,
    width: u16,
    height: u16,
    source: BusAddress,
    bytes: u32,
    target: BusAddress,
    decoded: Callback,
    input_needed: Callback,
}

#[repr(C)]
struct DecoderRecord {
    kind: PieceKind,
    retained_04: [u32; 5],
    source: BusAddress,
    bytes: u32,
    retained_20: [u32; 2],
    status: u32,
    retained_2c: [u32; 12],
    timer: Timer,
    retained_60: [u32; 17],
    decoded: Callback,
    input_needed: Callback,
}

const DECODER: *mut DecoderRecord = 0x014e_ae2c as *mut DecoderRecord;
const CHOSEN_PATH: *mut Path = 0x014e_a9c0 as *mut Path;
const OUTPUT_ROW: *const u32 = 0x014e_a6d8 as *const u32;
const OUTPUT_FILL: *const u8 = 0x014e_a6dc as *const u8;

/// `player_swap_buffers` changes it.
const BUFFER_ON_DISPLAY: *const u8 = 0x014e_a68b as *const u8;

const LIMIT_MILLISECONDS: u32 = 3000;

/// Codes that no stock task sends to queue 4.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum OwnCode {
    Decoded = 0x14f0,
    DecoderInputNeeded = 0x14f1,
    DecoderLimit = 0x14f2,
    Drawn = 0x14f3,
    DrawingLimit = 0x14f4,
    FrameShown = 0x14f5,
    Opened = 0x14f6,
    Positioned = 0x14f7,
    Read = 0x14f8,
    Closed = 0x14f9,
    Found = 0x14fa,
}

const OWN_CODES: [OwnCode; 11] = [
    OwnCode::Decoded,
    OwnCode::DecoderInputNeeded,
    OwnCode::DecoderLimit,
    OwnCode::Drawn,
    OwnCode::DrawingLimit,
    OwnCode::FrameShown,
    OwnCode::Opened,
    OwnCode::Positioned,
    OwnCode::Read,
    OwnCode::Closed,
    OwnCode::Found,
];

const PLAYBACK: u8 = 4;
/// From the owned interface to queue 4: number, command, argument.
const COMMAND: u16 = 0x14e0;

/// The received message, at `0x014ea6e4`.
#[derive(Clone, Copy)]
#[repr(C)]
struct Received {
    code: u16,
    sender: u8,
    receiver: u8,
    bytes: u32,
    payload: u32,
    words: [u32; 49],
}

const RECEIVED: *mut Received = 0x014e_a6e4 as *mut Received;

#[repr(C)]
struct Packet([u32; 19]);

static DECODER_START: AtomicU32 = AtomicU32::new(0);
static DRAWING_START: AtomicU32 = AtomicU32::new(0);

static mut TASK: Task = Task::new();
static mut SERVICES: Services = Services { path: [0; PATH_BYTES], kept: [0; PATH_BYTES], timer: Timer(0), choose: false };
static mut HELD: Received = Received { code: 0, sender: 0, receiver: 0, bytes: 0, payload: 0, words: [0; 49] };

fn post(code: OwnCode, payload: [u32; 2]) {
    const NO_TASK: u32 = 0xff;
    unsafe { player_post(code, NO_TASK, 8, payload.as_ptr()) }
}

extern "C" fn decoded() {
    post(OwnCode::Decoded, [DECODER_START.load(Relaxed), 0]);
}

extern "C" fn decoder_input_needed() {
    post(OwnCode::DecoderInputNeeded, [DECODER_START.load(Relaxed), 0]);
}

extern "C" fn decoder_limit() {
    post(OwnCode::DecoderLimit, [DECODER_START.load(Relaxed), 0]);
}

extern "C" fn drawn() {
    post(OwnCode::Drawn, [DRAWING_START.load(Relaxed), 0]);
}

extern "C" fn drawing_limit() {
    post(OwnCode::DrawingLimit, [DRAWING_START.load(Relaxed), 0]);
}

extern "C" fn frame_shown() {
    unsafe { player_swap_buffers() };
    post(OwnCode::FrameShown, [0; 2]);
}

extern "C" fn found(status: i32, _: u32) {
    post(OwnCode::Found, [status as u32, 0]);
}

extern "C" fn opened(status: i32, file: u32) {
    post(OwnCode::Opened, [status as u32, file]);
}

extern "C" fn positioned(status: i32, _: u32) {
    post(OwnCode::Positioned, [status as u32, 0]);
}

extern "C" fn read(status: i32, _: u32) {
    post(OwnCode::Read, [status as u32, 0]);
}

extern "C" fn closed(status: i32, _: u32) {
    post(OwnCode::Closed, [status as u32, 0]);
}

struct Services {
    path: Path,
    kept: Path,
    timer: Timer,
    /// `path` becomes stock's choice when it is found.
    choose: bool,
}

impl Services {
    unsafe fn limit_drawing(&mut self) {
        unsafe { player_timer_start(LIMIT_MILLISECONDS, 0, drawing_limit, &mut self.timer) };
    }
}

unsafe fn limit_decoder() {
    unsafe { player_timer_start(LIMIT_MILLISECONDS, 0, decoder_limit, addr_of_mut!((*DECODER).timer)) };
}

fn filters() -> FilterTable {
    const FIRST: u32 = 0xc0b0;
    let byte = |index: usize| unsafe { player_configuration(FIRST + index as u32) };
    FilterTable { limits: core::array::from_fn(byte), filters: core::array::from_fn(|index| byte(5 + index)) }
}

/// # Safety
/// Nothing else uses `words` at `memory` during `'a`.
unsafe fn pixels<'a>(memory: BusAddress, words: u32) -> &'a mut [u32] {
    unsafe { core::slice::from_raw_parts_mut(memory.0 as *mut u32, words as usize) }
}

impl Port for Services {
    fn display(&self) -> Option<Display> {
        match unsafe { read_volatile(OUTPUT_ROW) } {
            0 | 1 | 2 | 5 => Some(Display::Standard),
            3 | 4 | 8 => Some(Display::Letterbox),
            6 => Some(Display::High { fill: unsafe { read_volatile(OUTPUT_FILL) } != 0 }),
            7 => Some(Display::Vga),
            _ => None,
        }
    }

    fn on_display(&self) -> DisplayBuffer {
        if unsafe { read_volatile(BUFFER_ON_DISPLAY) } == 0 { DisplayBuffer::First } else { DisplayBuffer::Second }
    }

    fn pictures(&self) -> u32 {
        const SERVICE: *const *const u32 = 0x0091_0204 as *const *const u32;
        const PICTURES: usize = 0x2148 / 4;
        unsafe {
            let service = read_volatile(SERVICE);
            if service.is_null() { 0 } else { read_volatile(service.add(PICTURES)) }
        }
    }

    fn chosen(&self) -> (u32, Name) {
        described(&self.kept)
    }

    fn find(&mut self, place: u32, choose: bool) {
        self.choose = choose;
        let request = Find { done: found, record: &mut self.path, from: 0, choose: choose.into(), step: place, all_groups: u32::MAX };
        unsafe { player_find(&request) };
    }

    fn found(&mut self) -> (u32, Name) {
        if self.choose {
            unsafe { write_volatile(CHOSEN_PATH, self.path) };
        }
        described(&self.path)
    }

    fn keep_chosen_path(&mut self) {
        self.kept = unsafe { read_volatile(CHOSEN_PATH) };
    }

    fn take_kept_path(&mut self) {
        self.path = self.kept;
    }

    fn open(&mut self) {
        unsafe { player_open(opened, &self.path, 0) };
    }

    #[inline(never)]
    fn file_bytes(&mut self, file: FileHandle) -> Option<u32> {
        let mut information = FileInformation { retained: [0; 13], bytes: 0, after: [0; 11] };
        (unsafe { player_file_information(file, &mut information) } == 0).then_some(information.bytes)
    }

    fn position(&mut self, file: FileHandle, offset: u32) {
        unsafe { player_position(positioned, file, offset.into(), 0) };
    }

    fn read(&mut self, file: FileHandle, bytes: u32, target: BusAddress) {
        unsafe { player_read(read, file, bytes, target) };
    }

    fn close(&mut self, file: FileHandle, read: u32) {
        unsafe { player_close(closed, file, read, 0) };
    }

    fn head(&self, bytes: u32) -> &[u8] {
        unsafe { core::slice::from_raw_parts(crate::FILE_SOURCE.0 as *const u8, bytes as usize) }
    }

    #[inline(never)]
    fn copy_from_head(&mut self, offset: u32, bytes: u32, target: BusAddress) {
        unsafe { copy_nonoverlapping((crate::FILE_SOURCE.0 + offset) as *const u8, target.0 as *mut u8, bytes as usize) };
    }

    #[inline(never)]
    fn start_decoder(&mut self, start: Start, request: &DecodeRequest) {
        DECODER_START.store(start.0, Relaxed);
        let requirements = Requirements {
            retained: [0; 2],
            kind: request.kind,
            lines: match request.sampling {
                Sampling::HalfWidth => 0,
                Sampling::HalfWidthAndHeight => 1,
            },
            width: request.size.width,
            height: request.size.height,
            source: request.source,
            bytes: request.bytes,
            target: request.target,
            decoded,
            input_needed: decoder_input_needed,
        };
        unsafe {
            player_decoder_initialize(&requirements);
            player_decoder_reset_state();
            player_decoder_prefix(0);
            if !cfg!(playback_task_control = "silent_decoder") {
                player_decoder_start(DECODER);
            }
            limit_decoder();
        }
    }

    fn stop_decoder_limit(&mut self) {
        unsafe { player_timer_cancel(read_volatile(addr_of!((*DECODER).timer))) };
    }

    fn resume_decoder(&mut self, start: Start, kind: PieceKind, source: BusAddress, bytes: u32) {
        DECODER_START.store(start.0, Relaxed);
        unsafe {
            write_volatile(addr_of_mut!((*DECODER).kind), kind);
            write_volatile(addr_of_mut!((*DECODER).source), source);
            write_volatile(addr_of_mut!((*DECODER).bytes), bytes);
            write_volatile(addr_of_mut!((*DECODER).decoded), decoded);
            write_volatile(addr_of_mut!((*DECODER).input_needed), decoder_input_needed);
            player_decoder_restart(DECODER);
            limit_decoder();
        }
    }

    fn decoder_result(&self) -> Result<(), DecodeFailure> {
        match unsafe { read_volatile(addr_of!((*DECODER).status)) } {
            0 => Ok(()),
            2 => Err(DecodeFailure::TooLarge),
            _ => Err(DecodeFailure::Damaged),
        }
    }

    fn release_decoder(&mut self) {
        unsafe { player_decoder_release() };
    }

    #[inline(never)]
    fn start_scaler(&mut self, start: Start, request: &ScaleRequest) -> Result<(), Refused> {
        DRAWING_START.store(start.0, Relaxed);
        let words = request.configuration(&filters(), BusAddress(drawn as *const () as u32)).map_err(|_| Refused)?;
        scaler::start(&words.0)?;
        unsafe { self.limit_drawing() };
        Ok(())
    }

    #[inline(never)]
    fn start_turn(&mut self, start: Start, request: &ScaleRequest) -> Result<(), Refused> {
        DRAWING_START.store(start.0, Relaxed);
        let Ok(Turn::Engine(words)) = request.turn(BusAddress(drawn as *const () as u32)) else { return Err(Refused) };
        copy_engine::start(&words)?;
        unsafe { self.limit_drawing() };
        Ok(())
    }

    fn drawing_result(&self, device: Device) -> Result<(), DeviceError> {
        if device == Device::CopyEngine { copy_engine::result() } else { Ok(()) }
    }

    fn release_drawing(&mut self, device: Device) {
        unsafe { player_timer_cancel(self.timer) };
        match device {
            Device::Scaler => scaler::give_back(),
            Device::CopyEngine => copy_engine::give_back(),
            Device::Decoder => {}
        }
    }

    fn abort_drawing(&mut self, device: Device) {
        match device {
            Device::Scaler => scaler::abort(),
            Device::CopyEngine => copy_engine::abort(),
            Device::Decoder => {}
        }
        self.release_drawing(device);
    }

    fn lost(&self, device: Device) -> bool {
        const LOST: u32 = 4;
        match device {
            Device::Decoder => unsafe { read_volatile(addr_of!((*DECODER).status)) == LOST },
            Device::Scaler => scaler::lost(),
            Device::CopyEngine => copy_engine::lost(),
        }
    }

    #[inline(never)]
    fn complete(&mut self, edge: &EdgeCompletion) {
        let words = edge.stride / 2 * edge.height.next_multiple_of(4);
        let _ = edge.apply(unsafe { pixels(edge.address, words) });
    }

    #[inline(never)]
    fn frame(&mut self, memory: BusAddress, frame: &Frame) {
        let words = frame.stride / 2 * frame.height;
        let _ = frame.draw(unsafe { pixels(memory, words) });
    }

    fn show(&mut self, buffer: BusAddress) {
        unsafe {
            player_show(buffer);
            player_show_mask(0, 0, 0);
            player_request_frame(2, frame_shown);
        }
    }

    #[inline(never)]
    fn measure(&mut self, memory: BusAddress, area: &MeasuredArea) -> u32 {
        const BLOWN_FROM: u32 = 0x25a;
        let words = area.stride / 2 * area.height;
        let picture = unsafe { pixels(memory, words) };
        let measured = unsafe { &mut *MEASURED };
        for (histogram, channel) in measured.histograms.iter_mut().zip([Channel::Luma, Channel::Red, Channel::Green, Channel::Blue]) {
            let _ = histogram.count(picture, area, channel);
        }
        let blown = BlownFrom(unsafe { player_configuration(BLOWN_FROM) });
        for (bits, pairs) in measured.blown.iter_mut().zip(picture.chunks(32)) {
            *bits = pairs.iter().enumerate().fold(0, |bits, (index, &pair)| bits | u32::from(blown.marks(pair)) << index);
        }
        MEASURED as u32
    }

    #[inline(never)]
    fn publish(&mut self, state: &State) {
        const INTERFACE: u8 = 33;
        const CHANGED: u16 = 0x5549;
        let published = addr_of_mut!(PUBLISHED);
        unsafe {
            let sequence = &(*published).sequence;
            let next = sequence.load(Relaxed) | 1;
            sequence.store(next, Relaxed);
            compiler_fence(SeqCst);
            write_volatile(addr_of_mut!((*published).state), *state);
            compiler_fence(SeqCst);
            sequence.store(next.wrapping_add(1), Relaxed);
            player_send(INTERFACE.into(), &Header { code: CHANGED, sender: PLAYBACK, receiver: INTERFACE, bytes: 0, payload: 0 });
        }
    }

    fn zoom_marks(&mut self, marks: ZoomMarks) {
        let [up, down, right, left] = marks.moves.map(u32::from);
        unsafe {
            player_zoom_moves(up, down, right, left);
            player_zoom_level(u32::from(marks.levels.saturating_sub(marks.level)), marks.level.into());
        }
    }

    #[inline(never)]
    fn notify(&mut self, notice: Notice) {
        let (code, tag) = match notice {
            Notice::PreviewShown(tag) => (0x820, tag),
            Notice::Done(tag) => (0x816, tag),
            Notice::CannotDisplay(tag) => (0x90a, tag),
        };
        let mut packet = Packet([0; 19]);
        packet.0[0] = code;
        packet.0[1] = tag.0;
        unsafe { player_notify(&packet) };
    }
}

/// The owned interface reads it on the same core. `sequence` is odd during a change.
#[repr(C)]
struct Published {
    version: u32,
    sequence: AtomicU32,
    state: State,
}

#[unsafe(link_section = ".player_state")]
#[unsafe(export_name = "xm1_player_state")]
static mut PUBLISHED: Published = Published { version: VERSION, sequence: AtomicU32::new(0), state: State::NOTHING };

/// In stock's thumbnails, which no owned view uses. One bit for each pair of a display buffer.
#[repr(C)]
struct Measured {
    histograms: [Histogram; 4],
    blown: [u32; 1920 * 1088 / 2 / 32],
}

const MEASURED: *mut Measured = 0x468a_cc00 as *mut Measured;

/// The fields that `0x0071a93c` writes.
fn described(record: &Path) -> (u32, Name) {
    let half = |at: usize| u16::from_le_bytes([record[at], record[at + 1]]);
    let place = u32::from(half(0x70)) | u32::from(half(0x72)) << 16;
    let path = record.split(|&byte| byte == 0).next().unwrap_or(&[]);
    let file = path.rsplit(|&byte| byte == b'\\').next().unwrap_or(&[]);
    let mut text = [0; 12];
    for (to, &from) in text.iter_mut().zip(file) {
        *to = from;
    }
    const KIND: u8 = 0x1f;
    (place, Name { folder: half(0x6c), file: half(0x6e), text, kind: Kind(record[0x7c] & KIND) })
}

fn file_result(status: u32, answer: FileAnswer) -> Result<FileAnswer, ReadFailure> {
    const NO_VOLUME: u32 = 2;
    match status {
        0 => Ok(answer),
        NO_VOLUME => Err(ReadFailure::NoCard),
        _ => Err(ReadFailure::File),
    }
}

impl Received {
    fn message(&self) -> Message {
        let [first, second, third, ..] = self.words;
        if let Some(own) = OWN_CODES.into_iter().find(|&own| own as u32 == u32::from(self.code)) {
            return match own {
                OwnCode::Decoded => Message::Decoded(Start(first)),
                OwnCode::DecoderInputNeeded => Message::DecoderInputNeeded(Start(first)),
                OwnCode::DecoderLimit => Message::DecoderLimit(Start(first)),
                OwnCode::Drawn => Message::Drawn(Start(first)),
                OwnCode::DrawingLimit => Message::DrawingLimit(Start(first)),
                OwnCode::FrameShown => Message::FrameShown,
                OwnCode::Opened => Message::File(file_result(first, FileAnswer::Opened(FileHandle(second)))),
                OwnCode::Positioned => Message::File(file_result(first, FileAnswer::Positioned)),
                OwnCode::Read => Message::File(file_result(first, FileAnswer::Read)),
                OwnCode::Closed => Message::File(file_result(first, FileAnswer::Closed)),
                OwnCode::Found => Message::File(file_result(first, FileAnswer::Found)),
            };
        }
        const VIEW: usize = 8;
        match self.code {
            0x0103 => Message::Choose,
            0x0119 if is_photo(unsafe { &*CHOSEN_PATH }) => Message::Show(Tag(second), view(self.words[VIEW])),
            0x0119 => Message::Show(Tag(second), View::Other),
            0x0100 => Message::Enter,
            0x0101 => Message::Leave,
            0x0100..=0x01ff => Message::OtherCommand,
            COMMAND => Command::of(second, third).map_or(Message::Unknown, |command| Message::Own(Numbered(Tag(first), command))),
            _ => Message::Unknown,
        }
    }
}

/// The key that stock's zoom machine takes at `0x012361ec`.
fn view(word: u32) -> View {
    View::Zoom(match word {
        0 => return View::OnePicture,
        0x21 => ZoomKey::Move(Direction::Up),
        0x22 => ZoomKey::Move(Direction::Down),
        0x23 => ZoomKey::Move(Direction::Left),
        0x24 => ZoomKey::Move(Direction::Right),
        0x8c => ZoomKey::Closer,
        0x8f => ZoomKey::FocusPoint,
        0x90 => ZoomKey::Farther,
        0xf3 | 0xf4 => ZoomKey::NewOutput,
        _ => return View::Other,
    })
}

fn is_photo(path: &Path) -> bool {
    path.split(|&byte| byte == 0).next().is_some_and(|path| path.ends_with(b".JPG") || path.ends_with(b".RAF"))
}

/// For the owned interface's task: a command of `own::Command`, posted to the playback task.
///
/// # Safety
/// Only a task calls it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xm1_player_command(number: u32, kind: u32, argument: u32) {
    const INTERFACE: u8 = 1;
    let payload = [number, kind, argument];
    unsafe { player_send(PLAYBACK.into(), &Header { code: COMMAND, sender: INTERFACE, receiver: PLAYBACK, bytes: 12, payload: payload.as_ptr() as u32 }) };
}

/// Takes the place of the call to stock's dispatcher in the task's receive loop.
///
/// # Safety
/// Only task 4 calls it, after a receive.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xm1_playback_task_dispatch() {
    let (task, services, held) = unsafe { (&mut *addr_of_mut!(TASK), &mut *addr_of_mut!(SERVICES), &mut *addr_of_mut!(HELD)) };
    loop {
        let message = unsafe { (*RECEIVED).message() };
        match task.handle(message, services) {
            Verdict::Ours => return,
            Verdict::Stock => return unsafe { player_stock_dispatch() },
            Verdict::Later => {
                *held = unsafe { *RECEIVED };
                return;
            }
            Verdict::OursThenHeld => unsafe { *RECEIVED = *held },
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    loop {}
}
