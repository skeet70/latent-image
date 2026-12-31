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
    _0: [u32; 4],
    pub source: Size,
    _1: [u32; 2],
    pub frame: Size,
    pub display: Size,
    _2: [u32; 6],
    pub output_flags: u32,
    _3: [u32; 28],
}
/// The sensor controller's exposure settings, `0x48` bytes at `0x169953c`.
#[derive(Clone, Copy)]
#[repr(C)]
pub struct Exposure {
    _0: [u32; 3],
    pub aperture_index: u32,
    _1: [u32; 3],
    pub aperture_position: u16,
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

const _: () = {
    use core::mem::offset_of;
    assert!(size_of::<Readout>() == 0xc8 && offset_of!(Readout, source) == 0x1c && offset_of!(Readout, frame) == 0x2c && offset_of!(Readout, display) == 0x34 && offset_of!(Readout, output_flags) == 0x54);
    assert!(size_of::<Exposure>() == 0x48 && offset_of!(Exposure, aperture_index) == 0xc && offset_of!(Exposure, aperture_position) == 0x1c);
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
    /// A frame's callbacks from the sensor's second field on.
    fn start_display_signals(&self);

    fn sensor_mode(&self) -> SensorMode;
    /// Whether `mode` is one of the seven that the extra stages cannot use.
    fn mode_is_extended(&self, mode: SensorMode) -> bool;
    fn frame_time(&self, mode: SensorMode) -> Option<u32>;
    fn readout(&self) -> Readout;
    fn set_readout(&self, readout: &Readout);
    /// Marks the settings for the frame that is about to begin.
    fn stamp(&self, readout: &mut Readout);
    fn exposure(&self) -> Exposure;
    fn set_exposure(&self, exposure: &Exposure);
    fn set_targets(&self, frame: u32, display: u32);
    fn aperture_index(&self) -> u32;
    fn aperture_position(&self) -> u16;

    fn place(&self, placement: &Placement) -> bool;
    fn set_picture_shown(&self, shown: bool);
    fn flush_display(&self);
    /// Starts the copies; [`crate::LiveView::reduced`] follows.
    fn reduce(&self, reducing: &Reducing);
}
