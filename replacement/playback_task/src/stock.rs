//! Stock's services under the player, and the hook in its receive loop. Addresses are X-M1 1.50.

use crate::{CardFault, CardWord, Choice, Command, DecodeRequest, DeviceError, Entry, FileAnswer, FileHandle, Kind, Message, Name, Notice, Numbered, Numbering, Output, Port, Refused, Start, State, Tag, Task, View, ZoomKey, ZoomMarks, VERSION};
use crate::order::{self, Answer, Ask, EraseOrder, Identity};
use crate::devices::{copy_engine, scaler, Callback};
use core::ptr::{addr_of, addr_of_mut, copy_nonoverlapping, read_volatile, write_volatile};
use core::sync::atomic::{compiler_fence, AtomicBool, AtomicU32, Ordering::{Relaxed, SeqCst}};
use xm1_player::border::Frame;
use xm1_player::measure::{BlownFrom, Channel, Histogram, MeasuredArea};
use xm1_player::photo_file::{Sampling, HEAD_BYTES};
use xm1_player::pieces::PieceKind;
use xm1_player::request::{EdgeCompletion, FilterTable, Turn};
use xm1_player::session::{DecodeFailure, Device, DisplayBuffer, ReadFailure};
use xm1_player::view::{Display, Grid};
use xm1_player::zoom::Direction;
use xm1_player::{BusAddress, ScaleRequest};

type FileCallback = extern "C" fn(i32, u32);
type StatusCallback = extern "C" fn(i32);

unsafe extern "C" {
    fn player_notify(packet: *const Packet);
    fn player_send(queue: u32, message: *const Header) -> i32;

    fn player_find(request: *const Find);
    fn player_open(done: FileCallback, path: *const Path, mode: u32);
    fn player_position(done: FileCallback, file: FileHandle, offset: u64, origin: u32);
    fn player_read(done: FileCallback, file: FileHandle, bytes: u32, target: BusAddress);
    fn player_close(done: FileCallback, file: FileHandle, read: u32, name: u32);
    /// It reaches the worker that `player_erase_order` belongs to.
    fn player_delete(done: StatusCallback, path: *const Path);
    static mut player_erase_order: EraseOrder;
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

    fn player_show_mask(first: u32, second: u32, third: u32);
    fn player_request_frame(plane: u32, shown: Callback);
    fn player_request_frame_only(plane: u32, shown: u32);

    fn player_core_signal(signal: u32, first: u32, second: u32);
    fn player_catalog_open(done: StatusCallback);
    fn player_files_list(done: StatusCallback, name: BusAddress);
    fn player_find_named(done: FileCallback, record: *mut Path, choose: u32, path: BusAddress);
    fn player_numbering_device(device: u32);
    fn player_card_information(item: u32, answer: *mut [u32; CARD_WORDS]) -> i32;
    fn player_card_group(group: *mut u32, kind: *mut u8);
    fn player_announce_count(pictures: u32);
    fn player_announce_kind(kind: u32);
    fn player_announce_group(group: u32);
    fn player_announce_speed(speed: u32);
    fn player_announce_protection(protected: u32);
    fn player_announce_card(state: u32);
    fn player_announce_place(place: u32);

    /// 1 when a change to `mode` would show on the output.
    fn player_output_changes(mode: *const PlaneMode) -> u32;
    fn player_output_state(state: *mut u32);
    fn player_output_mode(mode: *const PlaneMode, done: Callback);
    fn player_output_preset(preset: u32, done: Callback);
    fn player_after_frames(request: *const AfterFrames, handle: *mut u32) -> i32;
    fn player_planes_enable(on: u32);
    fn player_external_enable(on: u32);
    fn player_external_format(format: u32);
    fn player_panel(kind: u32);
    fn player_plane_window(plane: u32, window: *const Window);
    fn player_plane_order(plane: u32, order: *const [u32; 2]);
    fn player_plane_colour(colour: u32);
    fn player_plane_on(on: u32);
    fn player_plane_buffer(buffer: BusAddress);
    fn player_plane_scale(size: *const [u16; 2]);
    fn player_plane_picture(picture: *const PlanePicture);
    fn player_overlay(plane: u32, area: *const [u32; 4]);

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

const NAME_BYTES: usize = 0x40;

/// The marks of stock's interface, up to the last field that the player writes.
#[repr(C)]
struct InterfaceRecord {
    retained_00: [u32; 8],
    name: [u8; NAME_BYTES],
    retained_60: [u32; 30],
    /// The picture cannot be shown.
    failed: u32,
    retained_dc: [u32; 10],
    /// Up, down, left, right.
    moves: [u8; 4],
    level: u8,
    /// Levels left to the closest.
    closer: u8,
    retained_10a: u16,
}

const _: () = {
    assert!(core::mem::offset_of!(InterfaceRecord, failed) == 0xd8);
    assert!(core::mem::offset_of!(InterfaceRecord, moves) == 0x104);
    assert!(core::mem::offset_of!(InterfaceRecord, closer) == 0x109);
};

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
/// Request records of the decoder, the scaler and the copy engine, which stock clears at each entry.
const RETAINED_RECORDS: [(usize, usize); 5] =
    [(0x014e_ae2c, 0xac), (0x014e_aca8, 0x98), (0x014e_ad40, 0xec), (0x014e_ac58, 0x50), (0x014e_aaf8, 0x160)];

const CARD_WORDS: usize = 16;
/// Both the state that is read and the preset that leads to it.
const VISIBLE: u32 = 2;

/// Position in the plane's memory and size.
#[derive(Clone, Copy)]
#[repr(C)]
struct Window {
    left: u16,
    top: u16,
    width: u16,
    height: u16,
}

#[repr(C)]
struct PlanePicture {
    window: Window,
    size: [u16; 2],
    stride: u16,
    retained_0e: u16,
    retained_10: u32,
    opacity: u8,
}

/// The argument of `0x006cf4e4`.
#[repr(C)]
struct PlaneMode {
    planes: u32,
    retained_04: u32,
    panels: u32,
    external: u32,
    retained_10: u32,
    resolution: u32,
    retained_18: u32,
}

impl PlaneMode {
    const fn of(output: Output) -> Self {
        let external = output.external_format().is_some();
        Self {
            planes: 2,
            retained_04: 1,
            panels: if output.row == 2 { 2 } else { 1 },
            external: external as u32,
            retained_10: 1,
            resolution: match output.resolution {
                0xd1 => 1,
                0xd2 => 4,
                0xd3 => 5,
                0xd4 => 2,
                0xd5 => 6,
                0xd6 => 7,
                0xd7 => 8,
                0xd8 => 9,
                0xd9 => 10,
                _ => 0,
            },
            retained_18: 0,
        }
    }
}

/// The argument of `0x006c7318`.
#[repr(C)]
struct AfterFrames {
    done: Callback,
    retained_04: u32,
    frames: u32,
    retained_0c: u32,
}

impl Output {
    /// The row from stock's `0x0121e698`.
    const fn named(kind: u32, resolution: u32, filled: u32) -> Self {
        let row = match kind {
            0xcb => 2,
            0xcd | 0xce => 5,
            0xcf => match resolution {
                0xd2 | 0xd3 => 9,
                0xd5..=0xd9 => 6,
                _ => 7,
            },
            _ => 1,
        };
        const WHOLE: u32 = 0xda;
        Self { row, resolution, fill: filled != WHOLE }
    }

    /// The argument that stock gives `0x006d1134`; none for the camera's own display.
    const fn external_format(self) -> Option<u32> {
        Some(match (self.row, self.resolution) {
            (5, resolution) => (resolution == 0xd1) as u32,
            (6, 0xd6) => 7,
            (6, 0xd7 | 0xd9) | (9, _) => 10,
            (6, 0xd8) => 9,
            (6, _) => 6,
            (7, _) => 2,
            _ => return None,
        })
    }

    const fn window(self) -> Window {
        let (width, height) = match self.row {
            6 | 9 => (1920, 1080),
            7 => (640, 480),
            _ => (720, 480),
        };
        Window { left: 0, top: 0, width, height }
    }
}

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
    CatalogOpened = 0x14e1,
    FilesListed = 0x14e2,
    OutputSettled = 0x14e3,
    OutputReady = 0x14e4,
    Chosen = 0x14e5,
    OutputLeft = 0x14e6,
    OutputCleared = 0x14e7,
    OutputDark = 0x14e8,
    Ordered = 0x14e9,
    /// From the task that copies to a computer.
    Borrow = 0x14ea,
    Returned = 0x14eb,
}

const OWN_CODES: [OwnCode; 22] = [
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
    OwnCode::CatalogOpened,
    OwnCode::FilesListed,
    OwnCode::OutputSettled,
    OwnCode::OutputReady,
    OwnCode::Chosen,
    OwnCode::OutputLeft,
    OwnCode::OutputCleared,
    OwnCode::OutputDark,
    OwnCode::Ordered,
    OwnCode::Borrow,
    OwnCode::Returned,
];

const PLAYBACK: u8 = 4;
/// The task that copies to a computer, with `//replacement/usb_copy` in the image.
const COPIER: u8 = 36;
/// To queue 36: whether the memory is lent.
const LENT: u16 = 0x34f1;
/// To queue 36.
const RECALLED: u16 = 0x34f2;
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
static SECOND_ON_DISPLAY: AtomicBool = AtomicBool::new(false);

static mut TASK: Task = Task::new();
static mut SERVICES: Services = Services { path: [0; PATH_BYTES], kept: [0; PATH_BYTES], timer: Timer(0), choose: false, output: Output { row: 0, resolution: 0, fill: false }, files_listed: false, record: core::ptr::null_mut() };

fn tell_copier(code: u16, word: u32) {
    unsafe { player_send(COPIER.into(), &Header { code, sender: PLAYBACK, receiver: COPIER, bytes: 4, payload: (&raw const word) as u32 }) };
}

fn post(code: OwnCode, payload: [u32; 2]) {
    const NO_TASK: u8 = 0xff;
    unsafe { player_send(PLAYBACK.into(), &Header { code: code as u16, sender: NO_TASK, receiver: PLAYBACK, bytes: 8, payload: payload.as_ptr() as u32 }) };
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
    SECOND_ON_DISPLAY.fetch_xor(true, Relaxed);
    post(OwnCode::FrameShown, [0; 2]);
}

extern "C" fn catalog_opened(_: i32) {
    post(OwnCode::CatalogOpened, [0; 2]);
}

extern "C" fn files_listed(status: i32) {
    post(OwnCode::FilesListed, [status as u32, 0]);
}

/// Stock waits for two frames more before it goes on.
extern "C" fn output_changed() {
    let mut handle = 0;
    unsafe { player_after_frames(&AfterFrames { done: output_settled, retained_04: 0, frames: 2, retained_0c: 0 }, &mut handle) };
}

extern "C" fn output_settled() {
    post(OwnCode::OutputSettled, [0; 2]);
}

extern "C" fn output_dark() {
    post(OwnCode::OutputDark, [0; 2]);
}

extern "C" fn output_ready() {
    post(OwnCode::OutputReady, [0; 2]);
}

extern "C" fn chosen(status: i32, _: u32) {
    post(OwnCode::Chosen, [status as u32, 0]);
}

extern "C" fn output_left() {
    post(OwnCode::OutputLeft, [0; 2]);
}

extern "C" fn output_cleared() {
    post(OwnCode::OutputCleared, [0; 2]);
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

extern "C" fn ordered(_: i32) {
    post(OwnCode::Ordered, [0; 2]);
}

struct Services {
    path: Path,
    kept: Path,
    timer: Timer,
    /// `path` becomes stock's choice when it is found.
    choose: bool,
    /// The output that the interface named last.
    output: Output,
    files_listed: bool,
    /// Where stock's interface reads its marks, from its last message.
    record: *mut InterfaceRecord,
}

impl Services {
    /// Writes single fields: the interface has the rest of the record for itself. `change` says whether anything is new.
    fn change_record(&mut self, change: impl FnOnce(&mut InterfaceRecord) -> bool) {
        const RECORD_CHANGED: u32 = 0x82d;
        if unsafe { self.record.as_mut() }.is_some_and(change) {
            self.send_notice(RECORD_CHANGED, 0);
        }
    }

    fn send_notice(&self, code: u32, tag: u32) {
        let mut packet = Packet([0; 19]);
        packet.0[0] = code;
        packet.0[1] = tag;
        unsafe { player_notify(&packet) };
    }

    unsafe fn limit_drawing(&mut self) {
        unsafe { player_timer_start(LIMIT_MILLISECONDS, 0, drawing_limit, &mut self.timer) };
    }
}

/// Stock's `0x01232274`.
#[inline(never)]
unsafe fn show_plane(buffer: BusAddress, display: Display) {
    const OPAQUE: u8 = 0x80;
    let area = display.area();
    let window = Window { left: 0, top: 0, width: area.width, height: area.height };
    let size = [area.width, area.height];
    unsafe {
        player_plane_colour(0);
        player_plane_window(0, &window);
        player_plane_scale(&size);
        player_plane_buffer(buffer);
        player_plane_picture(&PlanePicture { window, size, stride: area.width, retained_0e: 0, retained_10: 0, opacity: OPAQUE });
        player_plane_on(1);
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
    #[inline(never)]
    fn open_catalog(&mut self) {
        SECOND_ON_DISPLAY.store(false, Relaxed);
        unsafe {
            for (place, bytes) in RETAINED_RECORDS {
                core::ptr::write_bytes(place as *mut u8, 0, bytes);
            }
            player_core_signal(6, 0, 0);
            player_catalog_open(catalog_opened);
        }
    }

    #[inline(never)]
    fn darken_output(&mut self) -> bool {
        const DARK: u32 = 0;
        let mut current = 0;
        unsafe {
            let changes = player_output_changes(&PlaneMode::of(self.output)) != 0;
            player_output_state(&mut current);
            let darken = changes && current == VISIBLE;
            if darken {
                player_plane_on(0);
                player_output_preset(DARK, output_dark);
            }
            darken
        }
    }

    #[inline(never)]
    fn set_output(&mut self) {
        let mode = PlaneMode::of(self.output);
        unsafe {
            player_planes_enable(1);
            if let Some(format) = self.output.external_format() {
                player_external_format(format);
                player_external_enable(1);
            } else {
                player_external_enable(0);
                player_panel(if self.output.row == 2 { 2 } else { 1 });
            }
            let window = self.output.window();
            for plane in 0..2 {
                player_plane_window(plane, &window);
            }
            for plane in 0..2 {
                player_plane_order(plane, &[0, 3]);
            }
            player_output_mode(&mode, output_changed);
        }
    }

    fn confirm_output(&mut self) {
        let mut current = 0;
        unsafe {
            player_output_state(&mut current);
            if current == VISIBLE { output_ready() } else { player_output_preset(VISIBLE, output_ready) }
        }
    }

    fn list_files(&mut self, numbering: Numbering) -> bool {
        const NAME: BusAddress = BusAddress(0x0081_4558);
        const STATE: u32 = 1;
        unsafe { player_numbering_device(numbering.0) };
        let mut state = [0; CARD_WORDS];
        self.files_listed = unsafe { player_card_information(STATE, &mut state) } == 0 && CardWord(state[0] as u8).is_clear();
        if self.files_listed {
            unsafe { player_files_list(files_listed, NAME) };
        }
        self.files_listed
    }

    /// Stock's `0x0124a0d4` without the print order.
    #[inline(never)]
    fn examine_card(&mut self) -> Result<(), CardFault> {
        const CARD: u32 = 0;
        const COUNT: u32 = 15;
        let (mut card, mut count) = ([0; CARD_WORDS], [0; CARD_WORDS]);
        let (mut group, mut kind) = (0, 0);
        let word = unsafe {
            let mut status = player_card_information(CARD, &mut card);
            if status == 0 && CardWord(card[0] as u8).is_clear() {
                status = player_card_information(COUNT, &mut count);
                if status == 0 {
                    player_announce_count(count[0]);
                }
            }
            player_card_group(&mut group, &mut kind);
            player_announce_kind(kind.into());
            player_announce_group(group);
            player_announce_speed(match card[1] {
                4 => 1,
                5 | 6 => 2,
                7 => 3,
                8 => 4,
                _ => 0,
            });
            let unlisted = if self.files_listed && status != 0 { CardWord::UNREADABLE } else { 0 };
            let word = CardWord(card[0] as u8 | unlisted);
            player_announce_protection((word.0 & CardWord::WRITE_PROTECTED != 0).into());
            player_announce_card(word.state());
            word
        };
        let fault = word.fault();
        let empty = count[0] == 0 || fault.is_err();
        unsafe {
            player_plane_colour(if empty { empty_colour() } else { 0 });
            if empty {
                player_plane_on(0);
                player_show_mask(0, 0, 0);
                player_show_mask(0, 1, 0);
            }
            player_overlay(0, &[0; 4]);
            player_request_frame_only(2, 0);
        }
        fault
    }

    fn choose(&mut self, choice: Choice) {
        const CHOOSE: u32 = 1;
        let find = |from, step| Find { done: chosen, record: CHOSEN_PATH, from, choose: CHOOSE, step, all_groups: u32::MAX };
        match choice {
            Choice::Newest => unsafe { player_find(&find(2, 0)) },
            Choice::Step(step) => unsafe { player_find(&find(1, step as u32)) },
            Choice::Named(path) => unsafe { player_find_named(chosen, CHOSEN_PATH, CHOOSE, path) },
        }
    }

    fn announce_choice(&mut self) {
        let path = unsafe { &*CHOSEN_PATH };
        let (place, _) = described(path);
        unsafe { player_announce_place(place) };
        let name = core::array::from_fn(|index| path[index]);
        self.change_record(|record| replace(&mut record.name, name) | replace(&mut record.failed, 0));
    }

    fn leave_output(&mut self) {
        const LIVE_VIEW: u32 = 3;
        unsafe {
            player_output_preset(LIVE_VIEW, output_left);
            player_numbering_device(0);
        }
    }

    fn clear_output(&mut self) {
        const ALL: u32 = 0xff;
        unsafe {
            player_plane_colour(0);
            for mask in [0, 1, ALL] {
                player_show_mask(0, mask, 0);
            }
            player_plane_on(0);
            player_overlay(0, &[0; 4]);
            player_request_frame(2, output_cleared);
        }
    }

    fn on_display(&self) -> DisplayBuffer {
        if SECOND_ON_DISPLAY.load(Relaxed) { DisplayBuffer::Second } else { DisplayBuffer::First }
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

    fn erases(&self) -> bool {
        unsafe { read_volatile(addr_of!(player_erase_order.present)) == order::PRESENT }
    }

    fn order(&mut self, ask: Ask) {
        let memory = crate::FILE_SOURCE.0 + HEAD_BYTES;
        unsafe {
            let order = addr_of_mut!(player_erase_order);
            write_volatile(addr_of_mut!((*order).answer), 0);
            write_volatile(addr_of_mut!((*order).memory), memory);
            write_volatile(addr_of_mut!((*order).memory_bytes), crate::PREVIEW_SOURCE.0 - memory);
            write_volatile(addr_of_mut!((*order).ask), ask as u32);
            player_delete(ordered, &self.path);
        }
    }

    fn ordered(&mut self) -> (Option<Answer>, Identity, bool) {
        unsafe {
            let order = addr_of_mut!(player_erase_order);
            // Stock's service can answer without having reached the worker.
            write_volatile(addr_of_mut!((*order).ask), 0);
            let partner = read_volatile(addr_of!((*order).partner));
            (Answer::from_word(read_volatile(addr_of!((*order).answer))), read_volatile(addr_of!((*order).identity)), !partner.is_none())
        }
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

    fn connect(&mut self, output: Output) {
        self.output = output;
    }

    fn show(&mut self, buffer: BusAddress, display: Display) {
        unsafe {
            show_plane(buffer, display);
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

    fn lend(&mut self, lent: bool) {
        tell_copier(LENT, lent.into());
    }

    fn recall(&mut self) {
        tell_copier(RECALLED, 0);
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
        let [up, down, right, left] = marks.moves;
        self.change_record(|record| {
            replace(&mut record.moves, [up, down, left, right])
                | replace(&mut record.level, marks.level)
                | replace(&mut record.closer, marks.levels.saturating_sub(marks.level))
        });
    }

    #[inline(never)]
    fn notify(&mut self, notice: Notice) {
        let (code, tag) = match notice {
            Notice::Entered => (0x803, Tag(0)),
            Notice::PreviewShown(tag) => (0x820, tag),
            Notice::Done(tag) => (0x816, tag),
            Notice::CannotDisplay(tag) => {
                self.change_record(|record| replace(&mut record.failed, 1));
                (0x90a, tag)
            }
            Notice::CardFault(tag, fault) => (fault as u32, tag),
        };
        self.send_notice(code, tag.0);
    }
}

fn replace<T: PartialEq>(field: &mut T, value: T) -> bool {
    let new = *field != value;
    if new {
        *field = value;
    }
    new
}

/// Stock's colour for a card without pictures, `0x0121df50` with 6 and `0x006d19a8`.
fn empty_colour() -> u32 {
    const FIRST: u32 = 0x3c0;
    let [luma, blue, red] = core::array::from_fn(|index| unsafe { player_configuration(FIRST + index as u32) });
    u32::from_le_bytes([red.wrapping_sub(128), blue.wrapping_sub(128), luma, luma])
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
                OwnCode::CatalogOpened => Message::CatalogOpened,
                OwnCode::FilesListed => Message::FilesListed,
                OwnCode::OutputDark => Message::OutputDark,
                OwnCode::Ordered => Message::Ordered,
                OwnCode::Borrow => Message::Borrow,
                OwnCode::Returned => Message::Returned,
                OwnCode::OutputSettled => Message::OutputSettled,
                OwnCode::OutputReady => Message::OutputReady,
                OwnCode::Chosen => Message::Chosen(file_result(first, FileAnswer::Found).map(|_| ())),
                OwnCode::OutputLeft => Message::OutputLeft,
                OwnCode::OutputCleared => Message::OutputCleared,
            };
        }
        const CONNECTED: usize = 6;
        const RESOLUTION: usize = 7;
        const VIEW: usize = 8;
        const STEP: usize = 12;
        const WAY: usize = 15;
        const FILL: usize = 24;
        const NUMBERING: usize = 25;
        const NAME: usize = 42;
        let tag = Tag(second);
        let output = Output::named(self.words[CONNECTED], self.words[RESOLUTION], self.words[FILL]);
        match self.code {
            0x0100 => {
                let numbering = Numbering(if self.words[NUMBERING] <= 3 { self.words[NUMBERING] } else { 0 });
                Message::Enter(Entry { tag, numbering, output })
            }
            0x0101 => Message::Leave(tag),
            // It has no tag, so nobody waits.
            0x0102 => Message::Unknown,
            0x0103 => Message::Choose(tag, choice(self.words[WAY], self.words[STEP], BusAddress(self.words[NAME]))),
            0x011b => Message::Connect(tag, output),
            0x0119 => {
                let view = if is_photo(unsafe { &*CHOSEN_PATH }) { view(self.words[VIEW]) } else { View::Other };
                Message::Show(tag, output, view)
            }
            0x0104..=0x01ff => Message::Refused(tag),
            COMMAND => Command::of(second, third).map_or(Message::Unknown, |command| Message::Own(Numbered(Tag(first), command))),
            _ => Message::Unknown,
        }
    }
}

/// The key that stock's zoom machine takes at `0x012361ec`.
fn view(word: u32) -> View {
    View::Zoom(match word {
        0 => return View::OnePicture,
        1 => return View::Page(Grid::Nine),
        4 => return View::Page(Grid::Hundred),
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

fn choice(way: u32, step: u32, name: BusAddress) -> Choice {
    const ENTRY: u32 = 0x30;
    if way != ENTRY {
        Choice::Step(step as i32)
    } else if name.0 != 0 && unsafe { read_volatile(name.0 as *const u8) } != 0 {
        Choice::Named(name)
    } else {
        Choice::Newest
    }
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
    let (task, services, received) = unsafe { (&mut *addr_of_mut!(TASK), &mut *addr_of_mut!(SERVICES), *RECEIVED) };
    if let 0x0103 | 0x0119 = received.code {
        services.record = received.words[0] as *mut InterfaceRecord;
    }
    let message = received.message();
    task.handle(message, services);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
