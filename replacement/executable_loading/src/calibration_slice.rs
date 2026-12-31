#[cfg(any(test, loading_resident_calibration))]
use crate::nand::{BLOCK_BYTES, dma_read::ByteCount};

#[repr(transparent)]
pub(super) struct FlashOffset(pub(super) u32);

#[cfg(any(test, loading_resident_calibration))]
#[derive(Clone, Copy)]
pub(super) enum Medium { Profile, Template }

#[cfg(any(test, loading_resident_calibration))]
impl Medium {
    const fn first(self) -> u32 { match self { Self::Profile => 0x29, Self::Template => 7 } }
    const fn limit(self) -> u32 { match self { Self::Profile => 0x520000, Self::Template => 0x60000 } }
}

#[cfg(any(test, loading_resident_calibration))]
pub(super) enum Window {
    Partial { first: u32, within: u32, offset: u32, bytes: u32 },
    Whole { first: u32, blocks: u32, offset: u32 },
}

#[cfg(any(test, loading_resident_calibration))]
pub(super) struct Slice { first: u32, within: u32, offset: u32, bytes: u32 }

#[cfg(any(test, loading_resident_calibration))]
impl Slice {
    pub(super) fn admit(medium: Medium, offset: FlashOffset, bytes: ByteCount, cache_bytes: ByteCount) -> Option<Self> {
        let FlashOffset(offset) = offset;
        let bytes = u32::try_from(bytes.get()).ok()?;
        let end = offset.checked_add(bytes)?;
        if offset & 1 != 0 || end > medium.limit() || end as usize > cache_bytes.get() { return None; }
        Some(Self { first: medium.first() + offset / BLOCK_BYTES, within: offset % BLOCK_BYTES, offset, bytes })
    }

    pub(super) fn transfer(self, mut read: impl FnMut(Window) -> i32) -> i32 {
        let Self { mut first, within, mut offset, mut bytes } = self;
        if within != 0 {
            let head = bytes.min(BLOCK_BYTES - within);
            let status = read(Window::Partial { first, within, offset, bytes: head });
            if status != 0 || head == bytes { return status; }
            first += 1;
            offset += head;
            bytes -= head;
        }
        let blocks = bytes / BLOCK_BYTES;
        if blocks != 0 {
            let status = read(Window::Whole { first, blocks, offset });
            if status != 0 { return status; }
            first += blocks;
            offset += blocks * BLOCK_BYTES;
            bytes %= BLOCK_BYTES;
        }
        if bytes == 0 { 0 } else { read(Window::Partial { first, within: 0, offset, bytes }) }
    }
}

#[cfg(test)]
#[path = "calibration_slice_tests.rs"]
mod tests;
