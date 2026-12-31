//! Task 48's memory at `0x16fec34`, in stock's layout.
use crate::Shared;
use core::mem::offset_of;

macro_rules! codes {
    ($(#[$meta:meta])* $name:ident($raw:ty) { $($(#[$code:meta])* $code_name:ident = $value:expr,)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        #[repr(transparent)]
        pub struct $name(pub $raw);
        impl $name { $($(#[$code])* pub const $code_name: Self = Self($value);)* }
    };
}

codes! {
    /// The task's state.
    Phase(u32) { STARTING = 3, RUNNING = 4, SCALED = 7, SCALED_RUNNING = 8, PAIRED = 14, }
}
codes! {
    BufferState(u32) {
        FREE = 0,
        FILLING = 1,
        FILLED = 2,
        NEWEST = 3,
        SHOWN = 5,
        LEAVING = 6,
        /// No longer the newest, but in use.
        HELD = 13,
        REDUCING = 21,
        REDUCED = 23,
        /// The sensor began it before the last second field was handled.
        FILLING_AHEAD = 27,
    }
}
codes! {
    Aspect(u32) { FOUR_BY_THREE = 0x4_0003, SIXTEEN_BY_NINE = 0x10_0009, THREE_BY_TWO = 0x3_0002, SQUARE = 0x1_0001, }
}
codes! {
    FrameSize(u32) { WIDE_A = 2, WIDE_B = 3, SMALL_SECOND = 10, }
}
codes! {
    /// A change that waits for the next field.
    Progress(u32) { IDLE = 0, WANTED = 1, SENT = 2, }
}
codes! {
    Reconfiguration(u32) { IDLE = 0, FIRST_FIELD = 1, SECOND_FIELD = 2, THIRD_FIELD = 3, DONE = 4, }
}
codes! {
    /// The contrast measuring that focus uses.
    Contrast(u32) { WANTED = 1, STARTED = 2, }
}
codes! {
    /// An extra stage between the sensor's picture and the display.
    Process(u8) { A = 4, B = 5, C = 6, D = 14, }
}
codes! {
    ScalerState(u32) { READY = 1, REFILLING = 3, }
}
codes! {
    SensorMode(u32) {}
}

/// Who still needs a buffer, one bit each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Users(pub u32);
impl Users {
    pub const PROCESS: Self = Self(0x10);
    pub const REDUCTION_SOURCE: Self = Self(0x200);
    pub const REDUCTION_TARGET: Self = Self(0x400);
    pub const PROCESS_TARGET: Self = Self(0x4_0000);
    pub fn with(self, other: Self) -> Self { Self(self.0 | other.0) }
    pub fn without(self, other: Self) -> Self { Self(self.0 & !other.0) }
    pub fn any_of(self, other: Self) -> bool { self.0 & other.0 != 0 }
    pub fn none(self) -> bool { self.0 == 0 }
}

/// A code address of whoever asked for a call; 0 is none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Callback(pub u32);

#[repr(C)]
pub struct Buffer {
    pub address: Shared<u32>,
    pub state: Shared<BufferState>,
    pub width: Shared<u32>,
    pub height: Shared<u32>,
    pub users: Shared<Users>,
    _tail: u32,
}

/// Five smaller copies of one frame.
#[repr(C)]
pub struct Reduction {
    pub state: Shared<BufferState>,
    pub users: Shared<Users>,
    pub addresses: [Shared<u32>; 5],
}

/// A change that is answered two display signals after it was made.
#[repr(C)]
pub struct Delayed {
    pub progress: Shared<Progress>,
    pub signals: Shared<u8>,
}

/// Stock's fields that this crate reads or writes.
#[repr(C)]
pub struct Rate {
    pub rate: Shared<u16>,
    pub at_2: Shared<u8>,
    _3: u8,
}

#[repr(C)]
pub struct State {
    _0: [u8; 0x8],
    /// First fields since the start.
    pub fields: Shared<u32>,
    /// Second fields handled since the start.
    pub seconds: Shared<u32>,
    /// 1 once a picture was placed.
    pub placements: Shared<u32>,
    _1: [u8; 0x4],
    pub phase: Shared<Phase>,
    _2: [u8; 0x78],
    pub small_buffers: [Buffer; 4],
    pub display_buffers: [Buffer; 7],
    pub frame_buffers: [Buffer; 5],
    _3: [u8; 0x40b0],
    pub reductions: [Reduction; 5],
    _4: [u8; 0xc0],
    /// Index into `display_buffers`.
    pub shown: Shared<u16>,
    _5: [u8; 0x2],
    /// By display buffer.
    pub frame_times: [Shared<u32>; 7],
    _6: [u8; 0x8],
    /// 1: the next pair of buffers counts as filled at once.
    pub skip_field: Shared<u32>,
    _7: [u8; 0x10],
    pub first_fields: Shared<u32>,
    pub second_fields: Shared<u32>,
    _8: [u8; 0x4],
    /// Of the movie's sensor frame.
    pub movie_width: Shared<u32>,
    _8b: [u8; 0x4],
    pub area_change: Shared<u32>,
    _9: [u8; 0x8],
    pub read_window: [Shared<u32>; 2],
    _10: [u8; 0xc],
    pub read_mode: Shared<u32>,
    _11: [u8; 0x18],
    pub size_change: Shared<Progress>,
    _12: [u8; 0x8],
    pub aspect: Shared<Aspect>,
    _13: [u8; 0x4],
    pub frame_size: Shared<FrameSize>,
    pub record_kind: Shared<u32>,
    pub first_change: Delayed,
    _15: [u8; 0x10],
    pub second_change: Delayed,
    _16: [u8; 0x4],
    pub output_flags: Shared<u32>,
    /// 1: no picture is shown.
    pub blank: Shared<u32>,
    _17: [u8; 0x3d],
    pub process: Shared<Process>,
    _18: [u8; 0x2],
    pub configuration_change: Shared<u32>,
    _19: [u8; 0x4],
    /// Not 0: the frames lie in the movie's own pools.
    pub movie: Shared<u32>,
    _19b: [u8; 0x16],
    pub faces: Shared<u8>,
    _20: [u8; 0x21],
    /// 1: a filled buffer becomes the newest.
    pub keep_fields: Shared<u32>,
    _21: [u8; 0x4],
    pub reconfiguration: Shared<Reconfiguration>,
    _22: [u8; 0x1c],
    pub contrast: Shared<Contrast>,
    _23: [u8; 0x9c],
    pub second_output: Shared<u32>,
    _24: [u8; 0xc],
    pub placed: Shared<u32>,
    pub display_ready: Shared<u32>,
    /// 1 while a second field callback turns the pools.
    pub rotating: Shared<u32>,
    _25: [u8; 0x1c],
    pub scaler_busy: Shared<u32>,
    pub scaler: Shared<ScalerState>,
    pub scaler_step: Shared<u32>,
    _26: [u8; 0x88],
    pub process_paused: Shared<u32>,
    _27: [u8; 0x49c],
    pub overlay_wanted: Shared<u32>,
    _28: [u8; 0x10],
    pub stop_requests: Shared<u16>,
    _29: [u8; 0x2],
    pub stopping: Shared<u32>,
    pub process_locked: Shared<u32>,
    _30: [u8; 0x14],
    pub sensor_mode: Shared<SensorMode>,
    _31: [u8; 0xf4],
    pub focus_window: Shared<u32>,
    _32: [u8; 0xc8],
    pub process_running: Shared<u32>,
    _33: [u8; 0x8],
    pub process_ready: Shared<u32>,
    _34: [u8; 0x14c],
    pub reducing: Shared<u32>,
}

const _: () = {
    assert!(offset_of!(State, fields) == 0x8);
    assert!(offset_of!(State, seconds) == 0xc);
    assert!(offset_of!(State, placements) == 0x10);
    assert!(offset_of!(State, phase) == 0x18);
    assert!(offset_of!(State, small_buffers) == 0x94);
    assert!(offset_of!(State, display_buffers) == 0xf4);
    assert!(offset_of!(State, frame_buffers) == 0x19c);
    assert!(offset_of!(State, reductions) == 0x42c4);
    assert!(offset_of!(State, shown) == 0x4410);
    assert!(offset_of!(State, frame_times) == 0x4414);
    assert!(offset_of!(State, skip_field) == 0x4438);
    assert!(offset_of!(State, first_fields) == 0x444c);
    assert!(offset_of!(State, second_fields) == 0x4450);
    assert!(offset_of!(State, movie_width) == 0x4458);
    assert!(offset_of!(State, area_change) == 0x4460);
    assert!(offset_of!(State, read_window) == 0x446c);
    assert!(offset_of!(State, read_mode) == 0x4480);
    assert!(offset_of!(State, size_change) == 0x449c);
    assert!(offset_of!(State, aspect) == 0x44a8);
    assert!(offset_of!(State, frame_size) == 0x44b0);
    assert!(offset_of!(State, record_kind) == 0x44b4);
    assert!(offset_of!(State, first_change) == 0x44b8);
    assert!(offset_of!(State, second_change) == 0x44d0);
    assert!(offset_of!(State, output_flags) == 0x44dc);
    assert!(offset_of!(State, blank) == 0x44e0);
    assert!(offset_of!(State, process) == 0x4521);
    assert!(offset_of!(State, configuration_change) == 0x4524);
    assert!(offset_of!(State, movie) == 0x452c);
    assert!(offset_of!(State, faces) == 0x4546);
    assert!(offset_of!(State, keep_fields) == 0x4568);
    assert!(offset_of!(State, reconfiguration) == 0x4570);
    assert!(offset_of!(State, contrast) == 0x4590);
    assert!(offset_of!(State, second_output) == 0x4630);
    assert!(offset_of!(State, placed) == 0x4640);
    assert!(offset_of!(State, display_ready) == 0x4644);
    assert!(offset_of!(State, rotating) == 0x4648);
    assert!(offset_of!(State, scaler_busy) == 0x4668);
    assert!(offset_of!(State, scaler) == 0x466c);
    assert!(offset_of!(State, scaler_step) == 0x4670);
    assert!(offset_of!(State, process_paused) == 0x46fc);
    assert!(offset_of!(State, overlay_wanted) == 0x4b9c);
    assert!(offset_of!(State, stop_requests) == 0x4bb0);
    assert!(offset_of!(State, stopping) == 0x4bb4);
    assert!(offset_of!(State, process_locked) == 0x4bb8);
    assert!(offset_of!(State, sensor_mode) == 0x4bd0);
    assert!(offset_of!(State, focus_window) == 0x4cc8);
    assert!(offset_of!(State, process_running) == 0x4d94);
    assert!(offset_of!(State, process_ready) == 0x4da0);
    assert!(offset_of!(State, reducing) == 0x4ef0);
    assert!(size_of::<Buffer>() == 0x18 && size_of::<Reduction>() == 0x1c && size_of::<Delayed>() == 8);
    assert!(offset_of!(Delayed, signals) == 4);
};

/// The task's callbacks at `0x16fe9bc`.
#[repr(C)]
pub struct Callbacks {
    pub started: Shared<Callback>,
    _0: [u32; 14],
    pub size_changed: Shared<Callback>,
    pub first_changed: Shared<Callback>,
    _1: u32,
    pub second_changed: Shared<Callback>,
}
const _: () = assert!(offset_of!(Callbacks, size_changed) == 0x3c && offset_of!(Callbacks, first_changed) == 0x40 && offset_of!(Callbacks, second_changed) == 0x48);
