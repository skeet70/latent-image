use core::num::NonZeroU32;

use xm1_saclac_profile_geometry::{controller::{ProfileGeometry, Tables}, memory::Memory, ports::Ports};

pub struct BlockExtent {
    pub size: [u32; 2],
    pub bytes: u32,
}

/// 0xed8dc0. Stock divides by zero if the configured exponent leaves no block height.
pub fn block_extent<M: Memory, P: Ports, T: Tables>(controller: &mut ProfileGeometry<M, P, T>, [width, height]: [u32; 2], format: u32, scale_mode: u32) -> Option<BlockExtent> {
    let block = NonZeroU32::new(controller.scale_denominator(format, scale_mode))?;
    let height = (height.wrapping_sub(1).wrapping_add(block.get()) / block).wrapping_mul(block.get());
    let half_bytes = if format == 1 { 3 } else { 4 };
    Some(BlockExtent { size: [width, height], bytes: (height.wrapping_mul(half_bytes) >> 1).wrapping_mul(width) })
}
