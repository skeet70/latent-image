//! The scaler's state at 0x169bb98 in X-M1 1.50.

use super::{BusAddress, SceneRequest};

pub const PICTURES: usize = 6;
const LEVELS: usize = 7;

pub(crate) const RESULTS: [BusAddress; 2] = [BusAddress(0x5fea_0280), BusAddress(0x5fea_1280)];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct Filter {
    pub(crate) second_flag: u32,
    pub(crate) scaled_shifts: [u8; 3],
    pub(crate) values: [u8; 4],
    pub(crate) unused: u8,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct Limit {
    pub(crate) enabled: u32,
    pub(crate) most: u16,
    pub(crate) unused: u16,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(C)]
pub struct Level {
    pub(crate) source: BusAddress,
    pub(crate) source_line_bytes: u16,
    pub(crate) source_samples: u16,
    pub(crate) source_lines: u16,
    unused: u16,
    pub(crate) follows: u32,
    pub(crate) source_transfer: u16,
    pub(crate) source_half_block: u8,
    unused_source: u8,
    pub(crate) target: BusAddress,
    pub(crate) line_bytes: u16,
    pub(crate) samples: u16,
    pub(crate) lines: u16,
    unused_target: u16,
    pub(crate) enabled: u32,
    pub(crate) transfer: u16,
    pub(crate) half_block: u8,
    unused_block: u8,
    pub(crate) filter: Filter,
    pub(crate) limit: Limit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct Levels {
    pub(crate) used: u8,
    /// The level each picture converts next.
    pub(crate) next: [u8; PICTURES],
    unused: u8,
    pub(crate) levels: [Level; LEVELS],
}

/// The first of the smaller places is the work memory itself.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct Slot {
    pub(crate) picture: BusAddress,
    pub(crate) smaller: [BusAddress; 6],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct Transform {
    pub(crate) mask: u32,
    pub(crate) flags: [u8; 4],
    pub(crate) limits: [u32; 2],
    pub(crate) offset: u32,
    pub(crate) shifts: [u32; 3],
    pub(crate) filter: Filter,
    pub(crate) first_limit: Limit,
    pub(crate) following_limit: Limit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct Windows {
    pub(crate) columns: u32,
    pub(crate) rows: u32,
    pub(crate) origin: [u32; 2],
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) steps: [u32; 2],
    pub(crate) count: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct Statistics {
    pub(crate) level: u32,
    pub(crate) shift: u32,
    pub(crate) kind: u32,
    pub(crate) unused: [u32; 2],
    pub(crate) gains: [u32; 4],
    pub(crate) divisor: u32,
    pub(crate) threshold: u32,
    pub(crate) floor: u32,
    pub(crate) ceiling: u32,
    pub(crate) weights: [u32; 3],
    pub(crate) limits: [u32; 2],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(C)]
pub struct ScalerState {
    pub(crate) request: SceneRequest,
    pub(crate) converted: u32,
    /// Entries of live view, as below; 0 for none.
    pub(crate) level_listener: u32,
    pub(crate) sum_listener: u32,
    pub(crate) filter_listener: u32,
    pub(crate) pictures: [BusAddress; PICTURES],
    pub(crate) lines: u32,
    pub(crate) samples: u32,
    pub(crate) line_bytes: u32,
    pub(crate) halves: u32,
    pub(crate) slots: [Slot; PICTURES],
    pub(crate) results: [BusAddress; 2],
    pub(crate) levels: Levels,
    pub(crate) transform: Transform,
    pub(crate) windows: Windows,
    pub(crate) statistics: Statistics,
}

const _: () = {
    assert!(core::mem::size_of::<Level>() == 60);
    assert!(core::mem::offset_of!(ScalerState, slots) == 104);
    assert!(core::mem::offset_of!(ScalerState, levels) == 280);
    assert!(core::mem::offset_of!(ScalerState, transform) == 708);
    assert!(core::mem::offset_of!(ScalerState, windows) == 768);
    assert!(core::mem::offset_of!(ScalerState, statistics) == 804);
    assert!(core::mem::size_of::<ScalerState>() == 876);
};
