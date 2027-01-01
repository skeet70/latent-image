//! What live view needs from the kernel, the sensor's controller and the display.
use crate::state::{Callback, SensorMode};
use xm1_image_messages::LiveViewOperation;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Size { pub height: u32, pub width: u32 }

/// The sensor controller's readout settings, `0xc8` bytes at `0x1699584`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Readout {
    pub mode: u32,
    pub window: [u32; 2],
    _0: u32,
    pub processing_option: u32,
    pub geometry_enabled: u32,
    pub geometry_kind: u32,
    pub source: Size,
    _1: [u32; 2],
    pub frame: Size,
    pub display: Size,
    pub triplet: [u16; 3],
    _2: u16,
    pub at_44: u32,
    pub record_code: u32,
    pub at_4c: u32,
    pub tracking: u32,
    pub output_flags: u32,
    _3: u32,
    pub format: u32,
    pub scan_selection: u32,
    pub query_mode: u32,
    pub record_kinds: [u32; 2],
    pub at_70: u8,
    _4: [u8; 3],
    pub at_74: u32,
    pub at_78: i16,
    _5: u16,
    _6: [u32; 8],
    pub record_kind: u32,
    _7: u16,
    pub rate: u16,
    pub rate_companion: u32,
    pub processing_level: u32,
    pub at_ac: u32,
    _8: u32,
    pub split: u32,
    pub split_second: u32,
    _9: [u32; 2],
    pub scan_limit: u16,
    _10: u16,
}
/// The sensor controller's exposure settings, `0x48` bytes at `0x169953c`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Exposure {
    pub mode: SensorMode,
    _0: [u32; 2],
    pub zoom_index: u32,
    _1: [u32; 3],
    pub focus_position: u16,
    _2: u16,
    _3: [u32; 10],
}

/// A picture on the display. All coordinates are on its 720 x 480 frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Placement {
    pub address: u32,
    pub height: u32,
    pub width: u32,
    /// Lines and columns without a picture: top, bottom, left, right.
    pub margins: [u16; 4],
    pub area_height: u32,
    pub area_width: u32,
    pub area_left: u32,
    pub area_top: u32,
    pub fixed: [u32; 4],
    pub fixed_last: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Plane { pub address: u32, pub stride: u16, _0: [u16; 3] }
impl Plane {
    pub const fn new(address: u32, stride: u16) -> Self { Self { address, stride, _0: [0; 3] } }
}
/// A frame and the five smaller copies to make of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct Reducing { pub source: Plane, pub targets: [Plane; 5] }

/// Where a shot's frame goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub struct ShotReadout {
    pub frame: u32,
    /// 0 for none.
    pub copy: u32,
    pub record_kind: u8,
    pub extra: u32,
    pub extra_target: [u32; 3],
    pub extra_area: [u32; 4],
}
/// The picture that a shot left on the display.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct ShotPicture { pub height: u32, pub width: u32, pub stride: u32, pub address: u32 }

/// An interrupt of the sensor and what live view does in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldCallback { First, Stage, PressFirst, PressStage, MeteredFirst, MeteredStage, ShotFirst }
/// Whose callbacks follow the second field and the display's signal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Watcher { Live, Press, Metered }

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Readout>() == 0xc8 && offset_of!(Readout, source) == 0x1c && offset_of!(Readout, frame) == 0x2c && offset_of!(Readout, display) == 0x34 && offset_of!(Readout, at_44) == 0x44 && offset_of!(Readout, output_flags) == 0x54 && offset_of!(Readout, record_kinds) == 0x68
        && offset_of!(Readout, at_78) == 0x78 && offset_of!(Readout, record_kind) == 0x9c && offset_of!(Readout, rate) == 0xa2 && offset_of!(Readout, split_second) == 0xb8 && offset_of!(Readout, scan_limit) == 0xc4);
    assert!(size_of::<Exposure>() == 0x48 && offset_of!(Exposure, zoom_index) == 0xc && offset_of!(Exposure, focus_position) == 0x1c);
    assert!(size_of::<Placement>() == 0x38 && offset_of!(Placement, area_height) == 0x14 && offset_of!(Placement, fixed) == 0x24);
    assert!(size_of::<Reducing>() == 72);
};

pub trait Services {
    /// Runs `section` with interrupts off.
    fn critical<R>(&self, section: impl FnOnce() -> R) -> R;
    /// Posts to task 48 in the name of the running task.
    fn post(&self, operation: LiveViewOperation);
    /// Posts to task 48 in its own name.
    fn post_from_interrupt(&self, operation: LiveViewOperation);
    fn call(&self, callback: Callback, result: i32);
    fn call_shot(&self, callback: Callback, picture: &ShotPicture);
    /// Gives the handle for [`Services::detach`].
    fn attach(&self, callback: FieldCallback, handle: &crate::Shared<u32>);
    fn detach_field(&self, handle: u32);
    fn detach_stage(&self, handle: u32);
    fn start_display_signals(&self, watcher: Watcher);
    fn stop_display_signals(&self);
    /// A byte of the camera's configuration.
    fn configuration(&self, offset: u16) -> u8;

    fn sensor_mode(&self) -> SensorMode;
    /// Whether `mode` is one of the seven that the extra stages cannot use.
    fn mode_is_extended(&self, mode: SensorMode) -> bool;
    /// Whether a frame begins before the last one has ended.
    fn mode_overlaps(&self, mode: SensorMode) -> bool;
    fn frame_time(&self, mode: SensorMode) -> Option<u32>;
    fn readout(&self) -> Readout;
    fn set_readout(&self, readout: &Readout);
    /// Marks the settings for the frame that is about to begin.
    fn stamp(&self, readout: &mut Readout);
    fn exposure(&self) -> Exposure;
    fn set_exposure(&self, exposure: &Exposure);
    fn set_targets(&self, frame: u32, display: u32);
    /// Starts the readout of both pictures; `watcher` hears of each second field.
    fn start_readout(&self, frame: u32, display: u32, watcher: Watcher) -> u32;
    /// As [`Services::start_readout`], for two wide pictures.
    fn start_wide_readout(&self, frame: u32, display: u32, watcher: Watcher) -> u32;
    fn stop_readout(&self);
    /// Starts the transfers of the readout that a half press prepared.
    fn begin_press_transfers(&self);
    fn start_shot_readout(&self, readout: &ShotReadout) -> u32;
    fn stop_shot_readout_after_frame(&self);
    fn set_selection(&self, selection: u32);
    fn balance(&self, record_code: u32, triplet: [u16; 3], at_78: i16) -> [u16; 3];
    fn switch_extra_target(&self, on: bool);
    fn zoom_index(&self) -> u32;
    fn focus_position(&self) -> u16;

    fn place(&self, placement: &Placement) -> bool;
    fn set_picture_shown(&self, shown: bool);
    fn flush_display(&self);
    /// Starts the copies; [`crate::LiveView::reduced`] follows.
    fn reduce(&self, reducing: &Reducing);
}
