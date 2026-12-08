use super::shared::{Address32, ServiceCompletion};
use core::mem::MaybeUninit;
use core::ptr::{copy_nonoverlapping, write_volatile};

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct Plane {
    pub(super) format: u32,
    pub(super) address: Address32,
    pub(super) length: u32,
    pub(super) stride: u32,
    pub(super) width: u32,
    pub(super) height: u32,
    pub(super) flags: u32,
}

const _: [(); 28] = [(); core::mem::size_of::<Plane>()];

impl Plane {
    pub(super) fn resized_preview(mut self, width: u32, height: u32) -> Self {
        self.stride = width.wrapping_mul(2);
        self.width = self.stride;
        self.height = height;
        self.length = height.wrapping_mul(self.stride);
        self
    }
}

/// Publish after stage completion. The root path has no secondary producer;
/// only the direct entry supplies a legacy snapshot, whose bytes are opaque.
///
/// # Safety
/// Invoked destination closures must return aligned writable pointers for one
/// plane, disjoint from any supplied snapshot.
#[inline(always)]
pub(super) unsafe fn publish_resize_preview(
    status: ServiceCompletion,
    destination: Plane,
    legacy_snapshot: Option<&MaybeUninit<Plane>>,
    primary: impl FnOnce() -> *mut Plane,
    secondary: impl FnOnce() -> *mut MaybeUninit<Plane>,
) {
    if status.0 != 1 { return; }
    unsafe { write_volatile(primary(), destination) };
    if let Some(snapshot) = legacy_snapshot {
        unsafe { copy_nonoverlapping(snapshot, secondary(), 1) };
    }
}
