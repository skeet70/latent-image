//! Task 48's memory at `0x16fec34`, in stock's layout.
use crate::Shared;
use core::mem::offset_of;

macro_rules! offsets {
    ($record:ident { $($field:ident: $offset:literal,)* }) => { $(assert!(offset_of!($record, $field) == $offset);)* };
}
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
    Phase(u32) {
        IDLE = 1,
        /// Live view stands and its last picture stays.
        HOLDING = 2,
        STARTING = 3,
        RUNNING = 4,
        PRESS_STARTING = 5,
        PRESS_RUNNING = 6,
        METERED_STARTING = 7,
        METERED_RUNNING = 8,
        SHOT = 9,
        MOVIE_RUNNING = 11,
        MOVIE_RECORDING = 13,
        /// From a stop to the second field after it.
        STOPPING = 14,
    }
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
    Contrast(u32) { NONE = 0, WANTED = 1, STARTED = 2, MEASURING = 3, }
}
codes! {
    /// How a half press that focuses begins.
    PressFocus(u32) {
        /// With the message, not with the first field.
        AT_ONCE = 1,
        /// The focus search reads a copy of every frame.
        ON_COPIES = 2,
    }
}
codes! {
    /// An extra stage between the sensor's picture and the display.
    Process(u8) { NONE = 0, A = 4, B = 5, C = 6, D = 14, }
}
codes! {
    ScalerState(u32) { READY = 1, REFILLING = 3, }
}
codes! {
    SensorMode(u32) {
        /// Of the half press.
        METERED = 20,
    }
}
codes! {
    /// What the display shows after a stop.
    Ending(u32) { HOLD = 0, HIDE = 1, }
}

/// What a stop waits for, one bit each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct StopRequests(pub u16);
impl StopRequests {
    pub const NONE: Self = Self(0);
    pub const PAUSED_PROCESS: Self = Self(0x1);
    pub const SCALER: Self = Self(0x2);
    pub const FACES: Self = Self(0x4);
    pub const AT_4BA8: Self = Self(0x8);
    pub const SCENE_SEARCH: Self = Self(0x10);
    pub const AT_4B84: Self = Self(0x20);
    pub const AT_4B88: Self = Self(0x40);
    pub const OVERLAY: Self = Self(0x100);
    pub const AT_4BA4: Self = Self(0x200);
    pub const PROCESS: Self = Self(0x400);
    pub const REDUCTION: Self = Self(0x800);
    pub const AT_4EF8: Self = Self(0x1000);
    pub fn with(self, other: Self) -> Self { Self(self.0 | other.0) }
    pub fn with_if(self, other: Self, wanted: bool) -> Self { if wanted { self.with(other) } else { self } }
    pub fn without(self, other: Self) -> Self { Self(self.0 & !other.0) }
    pub fn has(self, other: Self) -> bool { self.0 & other.0 != 0 }
}

/// Who still needs a buffer, one bit each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub struct Users(pub u32);
impl Users {
    pub const NONE: Self = Self(0);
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
    unused: Shared<u8>,
}
impl Delayed {
    /// A byte that stock leaves alone.
    pub(crate) fn unused(&self) -> &Shared<u8> { &self.unused }
}

#[repr(C)]
pub struct Rate {
    pub rate: Shared<u16>,
    pub at_2: Shared<u8>,
    _3: u8,
}

#[repr(C)]
pub struct Output {
    /// The read mode that a sender asked for; `read_mode` is the one in use.
    pub mode: Shared<u32>,
    pub window: [Shared<u32>; 2],
    _0: Shared<[u8; 0x4]>,
}

#[repr(C)]
pub struct View {
    pub at_44a0: [Shared<u32>; 2],
    pub aspect: Shared<Aspect>,
    pub overlap: Shared<u32>,
    pub frame_size: Shared<FrameSize>,
    pub record_kind: Shared<u32>,
}

#[repr(C)]
pub struct Picture {
    pub tracking: Shared<u32>,
    pub output_flags: Shared<u32>,
    /// 1: no picture is shown.
    pub blank: Shared<u32>,
    _0: Shared<[u8; 0x4]>,
}

/// For the sensor's controller, with its names (`replacement/saclac/profile_geometry`).
#[repr(C)]
pub struct Settings {
    pub geometry_enabled: Shared<u32>,
    pub geometry_kind: Shared<u32>,
    pub at_44: Shared<u32>,
    pub format: Shared<u32>,
    pub scan_selection: Shared<u32>,
    pub query_mode: Shared<u32>,
    pub record_kinds: [Shared<u32>; 2],
    pub record_code: Shared<u32>,
    pub triplet: [Shared<u16>; 3],
    pub at_78: Shared<i16>,
    _0: Shared<[u8; 0x2]>,
    pub rate: Shared<u16>,
    pub selection: Shared<u32>,
    pub at_70: Shared<u8>,
    pub process: Shared<Process>,
    pub split_second: Shared<u8>,
    _1: Shared<[u8; 0x1]>,
}

#[repr(C)]
pub struct Channel {
    pub processing_option: Shared<u32>,
    /// Not 0: the frames lie in the movie's own pools.
    pub movie: Shared<u32>,
    pub at_4c: Shared<u32>,
    /// 1: a half press that focuses leaves `kept_movie` as it was.
    pub keeps_movie: Shared<u32>,
    /// A start leaves it as it was.
    pub kept: Shared<u32>,
    pub kept_movie: Shared<[u8; 0x9]>,
    pub overlapped: Shared<u8>,
    pub faces: Shared<u8>,
    pub overlay: Shared<u8>,
    _2: Shared<[u8; 0x1]>,
    pub split: Shared<u8>,
    _3: Shared<[u8; 0x12]>,
    pub scan_limit: Shared<u16>,
    _4: Shared<[u8; 0x2]>,
}

#[repr(C)]
pub struct ShotTargets {
    /// Not 0: the sensor's frame goes to a third place too.
    pub extra: Shared<u32>,
    pub extra_target: [Shared<u32>; 3],
    pub extra_area: Shared<[u32; 4]>,
}

#[repr(C)]
pub struct ShotCopy {
    pub height: Shared<u32>,
    pub width: Shared<u32>,
    pub stride: Shared<u32>,
    /// 0: no copy is wanted.
    pub address: Shared<u32>,
    pub size: Shared<u32>,
}

/// Stock's fields that this crate reads or writes. `at_*` have no known meaning here; other code of the task reads them.
#[repr(C)]
pub struct State {
    /// Of the first field's callback at the sensor.
    pub field_handle: Shared<u32>,
    pub stage_handle: Shared<u32>,
    /// First fields since the start.
    pub fields: Shared<u32>,
    /// Second fields handled since the start.
    pub seconds: Shared<u32>,
    /// 1 once a picture was placed.
    pub placements: Shared<u32>,
    pub at_14: Shared<u32>,
    pub phase: Shared<Phase>,
    _0: [u8; 0x18],
    pub capture_buffers: [Buffer; 4],
    pub small_buffers: [Buffer; 4],
    pub display_buffers: [Buffer; 7],
    pub frame_buffers: [Buffer; 5],
    pub movie_buffers: [Buffer; 187],
    _1: [u8; 0x2ee0],
    pub movie_small_buffers: [Buffer; 3],
    pub reductions: [Reduction; 5],
    pub press_buffers: [Buffer; 4],
    pub movie_press_buffers: [Buffer; 4],
    /// Index into `display_buffers`; `0xffff` for none.
    pub shown: Shared<u16>,
    _2: [u8; 0x2],
    /// By display buffer.
    pub frame_times: [Shared<u32>; 7],
    _3: [u8; 0x6],
    pub at_4436: Shared<u16>,
    /// 1: the next pair of buffers counts as filled at once.
    pub skip_field: Shared<u32>,
    pub at_443c: Shared<u32>,
    _4: [u8; 0x4],
    /// For pictures and for the movie.
    pub reduction_memory: [Shared<u32>; 2],
    pub first_fields: Shared<u32>,
    pub second_fields: Shared<u32>,
    _5: [u8; 0x4],
    /// Of the movie's sensor frame.
    pub movie_width: Shared<u32>,
    /// 1 once the frame buffers were cleared.
    pub cleared: Shared<u32>,
    pub area_change: Shared<u32>,
    _6: [u8; 0x4],
    pub output: Output,
    pub at_4478: Shared<u32>,
    pub at_447c: Shared<u32>,
    pub read_mode: Shared<u32>,
    pub at_4484: Shared<u32>,
    pub at_4488: Shared<u32>,
    _7: [u8; 0xc],
    pub at_4498: Shared<u8>,
    _8: [u8; 0x3],
    pub size_change: Shared<Progress>,
    pub view: View,
    pub first_change: Delayed,
    pub at_44c0: Shared<[u32; 4]>,
    pub second_change: Delayed,
    pub picture: Picture,
    _9: [u8; 0x4],
    pub settings: Settings,
    pub configuration_change: Shared<u32>,
    pub channel: Channel,
    pub ending: Shared<Ending>,
    pub stop_pending: Shared<u32>,
    /// 1: a filled buffer becomes the newest.
    pub keep_fields: Shared<u32>,
    pub balance_doubled: Shared<u32>,
    pub reconfiguration: Shared<Reconfiguration>,
    _10: [u8; 0x1c],
    pub contrast: Shared<Contrast>,
    _11: [u8; 0x5c],
    pub shot_time: Shared<u32>,
    pub shot_buffer: Shared<u16>,
    _12: [u8; 0x2],
    pub shot_targets: ShotTargets,
    pub shot_copy: ShotCopy,
    pub at_462c: Shared<u32>,
    pub second_output: Shared<u32>,
    pub at_4634: Shared<u32>,
    pub controller_answer: Shared<u32>,
    _13: [u8; 0x4],
    pub placed: Shared<u32>,
    pub display_ready: Shared<u32>,
    /// 1 while a second field's callback turns the pools.
    pub rotating: Shared<u32>,
    pub at_464c: Shared<u32>,
    _14: [u8; 0x4],
    /// 1: a shot kept no picture and turns its own pools.
    pub shot_pools: Shared<u32>,
    pub at_4658: Shared<u32>,
    pub faces_running: Shared<u32>,
    pub faces_stop: Shared<u32>,
    pub at_4664: Shared<u16>,
    _15: [u8; 0x2],
    pub scaler_busy: Shared<u32>,
    pub scaler: Shared<ScalerState>,
    pub scaler_step: Shared<u32>,
    _16: [u8; 0x12],
    pub at_4686: Shared<u16>,
    _17: [u8; 0x4],
    pub at_468c: Shared<u32>,
    pub scaler_stop: Shared<u32>,
    pub at_4694: Shared<u32>,
    _18: [u8; 0x8],
    pub at_46a0: Shared<u32>,
    pub at_46a4: Shared<u32>,
    _19: [u8; 0x40],
    pub last_zoom_index: Shared<u32>,
    _20: [u8; 0x8],
    pub scaler_job: Shared<u8>,
    _21: [u8; 0x3],
    pub scene_search: Shared<u32>,
    pub process_paused: Shared<u32>,
    _22: [u8; 0x2],
    pub scene_search_stop: Shared<u8>,
    _23: [u8; 0x1],
    pub scene_search_memory: [Shared<u32>; 146],
    _24: [u8; 0x1cc],
    pub overlay_job: Shared<u32>,
    _25: [u8; 0x60],
    pub overlay_flush: Shared<u32>,
    pub overlay_drawing: Shared<u32>,
    pub at_4b84: Shared<u32>,
    pub at_4b88: Shared<u32>,
    _26: [u8; 0xc],
    pub overlay_off: Shared<u32>,
    pub overlay_wanted: Shared<u32>,
    pub at_4ba0: Shared<u32>,
    pub at_4ba4: Shared<u32>,
    pub at_4ba8: Shared<u32>,
    pub at_4bac: Shared<u32>,
    pub stop_requests: Shared<StopRequests>,
    _27: [u8; 0x2],
    pub stopping: Shared<u32>,
    pub process_locked: Shared<u32>,
    _28: [u8; 0x14],
    pub sensor_mode: Shared<SensorMode>,
    _29: [u8; 0x7c],
    pub saved_462c: Shared<u32>,
    _30: [u8; 0x4],
    pub saved_4634: Shared<u32>,
    pub saved_callback_54: Shared<Callback>,
    pub saved_callback_58: Shared<Callback>,
    pub at_4c64: Shared<u32>,
    _31: [u8; 0x60],
    pub focus_window: Shared<u32>,
    pub focus_limits: [Shared<u8>; 6],
    _32: [u8; 0xe],
    pub at_4ce0: Shared<u32>,
    _33: [u8; 0xb0],
    pub process_running: Shared<u32>,
    _34: [u8; 0x8],
    pub process_ready: Shared<u32>,
    _35: [u8; 0xf8],
    pub process_stop: Shared<u32>,
    _36: [u8; 0x8],
    pub at_4ea8: Shared<u32>,
    _37: [u8; 0x20],
    pub at_4ecc: Shared<u8>,
    _38: [u8; 0x1],
    /// The oldest of `rates`.
    pub first_rate: Shared<u8>,
    pub rate_count: Shared<u8>,
    /// A ring of the frame rates that the extra stage has yet to meet.
    pub rates: [Rate; 5],
    pub shown_height: Shared<u32>,
    pub shown_width: Shared<u32>,
    pub press_focus: Shared<PressFocus>,
    pub reducing: Shared<u32>,
    pub at_4ef4: Shared<u8>,
    _40: [u8; 0x3],
    pub at_4ef8: Shared<u32>,
    _41: [u8; 0x10],
    pub at_4f0c: [Shared<u32>; 261],
}

const _: () = {
    offsets!(Output {
        mode: 0x0, window: 0x4,
    });
    assert!(size_of::<Output>() == 0x10);
    offsets!(View {
        at_44a0: 0x0, aspect: 0x8, overlap: 0xc, frame_size: 0x10, record_kind: 0x14,
    });
    assert!(size_of::<View>() == 0x18);
    offsets!(Picture {
        tracking: 0x0, output_flags: 0x4, blank: 0x8,
    });
    assert!(size_of::<Picture>() == 0x10);
    offsets!(Settings {
        geometry_enabled: 0x0, geometry_kind: 0x4, at_44: 0x8, format: 0xc, scan_selection: 0x10, query_mode: 0x14, record_kinds: 0x18, record_code: 0x20, triplet: 0x24, at_78: 0x2a,
        rate: 0x2e, selection: 0x30, at_70: 0x34, process: 0x35, split_second: 0x36,
    });
    assert!(size_of::<Settings>() == 0x38);
    offsets!(Channel {
        processing_option: 0x0, movie: 0x4, at_4c: 0x8, keeps_movie: 0xc, kept: 0x10, kept_movie: 0x14, overlapped: 0x1d, faces: 0x1e, overlay: 0x1f, split: 0x21, scan_limit: 0x34,
    });
    assert!(size_of::<Channel>() == 0x38);
    offsets!(ShotTargets {
        extra: 0x0, extra_target: 0x4, extra_area: 0x10,
    });
    assert!(size_of::<ShotTargets>() == 0x20);
    offsets!(ShotCopy {
        height: 0x0, width: 0x4, stride: 0x8, address: 0xc, size: 0x10,
    });
    assert!(size_of::<ShotCopy>() == 0x14);
    offsets!(State {
        field_handle: 0x0, stage_handle: 0x4, fields: 0x8, seconds: 0xc, placements: 0x10, at_14: 0x14, phase: 0x18, capture_buffers: 0x34, small_buffers: 0x94, display_buffers: 0xf4,
        frame_buffers: 0x19c, movie_buffers: 0x214, movie_small_buffers: 0x427c, reductions: 0x42c4, press_buffers: 0x4350, movie_press_buffers: 0x43b0, shown: 0x4410, frame_times: 0x4414,
        at_4436: 0x4436, skip_field: 0x4438, at_443c: 0x443c, reduction_memory: 0x4444, first_fields: 0x444c, second_fields: 0x4450, movie_width: 0x4458, cleared: 0x445c,
        area_change: 0x4460, output: 0x4468, at_4478: 0x4478, at_447c: 0x447c, read_mode: 0x4480, at_4484: 0x4484, at_4488: 0x4488, at_4498: 0x4498, size_change: 0x449c, view: 0x44a0,
        first_change: 0x44b8, at_44c0: 0x44c0, second_change: 0x44d0, picture: 0x44d8, settings: 0x44ec, configuration_change: 0x4524, channel: 0x4528, ending: 0x4560, stop_pending: 0x4564,
        keep_fields: 0x4568, balance_doubled: 0x456c, reconfiguration: 0x4570, contrast: 0x4590, shot_time: 0x45f0, shot_buffer: 0x45f4, shot_targets: 0x45f8, shot_copy: 0x4618,
        at_462c: 0x462c, second_output: 0x4630, at_4634: 0x4634, controller_answer: 0x4638, placed: 0x4640, display_ready: 0x4644, rotating: 0x4648, at_464c: 0x464c, shot_pools: 0x4654,
        at_4658: 0x4658, faces_running: 0x465c, faces_stop: 0x4660, at_4664: 0x4664, scaler_busy: 0x4668, scaler: 0x466c, scaler_step: 0x4670, at_4686: 0x4686, at_468c: 0x468c,
        scaler_stop: 0x4690, at_4694: 0x4694, at_46a0: 0x46a0, at_46a4: 0x46a4, last_zoom_index: 0x46e8, scaler_job: 0x46f4, scene_search: 0x46f8, process_paused: 0x46fc,
        scene_search_stop: 0x4702, scene_search_memory: 0x4704, overlay_job: 0x4b18, overlay_flush: 0x4b7c, overlay_drawing: 0x4b80, at_4b84: 0x4b84, at_4b88: 0x4b88, overlay_off: 0x4b98,
        overlay_wanted: 0x4b9c, at_4ba0: 0x4ba0, at_4ba4: 0x4ba4, at_4ba8: 0x4ba8, at_4bac: 0x4bac, stop_requests: 0x4bb0, stopping: 0x4bb4, process_locked: 0x4bb8, sensor_mode: 0x4bd0,
        saved_462c: 0x4c50, saved_4634: 0x4c58, saved_callback_54: 0x4c5c, saved_callback_58: 0x4c60, at_4c64: 0x4c64, focus_window: 0x4cc8, focus_limits: 0x4ccc, at_4ce0: 0x4ce0,
        process_running: 0x4d94, process_ready: 0x4da0, process_stop: 0x4e9c, at_4ea8: 0x4ea8, at_4ecc: 0x4ecc, first_rate: 0x4ece, rate_count: 0x4ecf, rates: 0x4ed0, shown_height: 0x4ee4, shown_width: 0x4ee8, press_focus: 0x4eec, reducing: 0x4ef0, at_4ef4: 0x4ef4,
        at_4ef8: 0x4ef8, at_4f0c: 0x4f0c,
    });
    assert!(size_of::<Buffer>() == 0x18 && size_of::<Reduction>() == 0x1c && size_of::<Delayed>() == 8);
    assert!(offset_of!(Delayed, signals) == 4 && size_of::<Rate>() == 4 && offset_of!(Rate, at_2) == 2);
};

/// The task's callbacks at `0x16fe9bc`.
#[repr(C)]
pub struct Callbacks {
    pub started: Shared<Callback>,
    /// The view of a half press that focuses runs.
    pub pressed: Shared<Callback>,
    /// The focus search has a new copy.
    pub picture_copied: Shared<Callback>,
    /// The metered view runs.
    pub metered: Shared<Callback>,
    pub shot: Shared<Callback>,
    _1: [u8; 0x4],
    pub stopped: Shared<Callback>,
    _2: [u8; 0x20],
    pub size_changed: Shared<Callback>,
    pub first_changed: Shared<Callback>,
    _3: [u8; 0x4],
    pub second_changed: Shared<Callback>,
    _4: [u8; 0x8],
    pub at_54: Shared<Callback>,
    pub at_58: Shared<Callback>,
}
const _: () = {
    offsets!(Callbacks {
        started: 0x0, pressed: 0x4, picture_copied: 0x8, metered: 0xc, shot: 0x10, stopped: 0x18, size_changed: 0x3c, first_changed: 0x40, second_changed: 0x48, at_54: 0x54, at_58: 0x58,
    });
};
