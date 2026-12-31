#![forbid(unsafe_code)]

use core::cell::Cell;

/// An action the operation service or the task calls.
pub type Action = extern "C" fn();

/// One step of a list, as the operation service (`0x64dc9c`) reads it.
#[repr(C)]
pub struct Node {
    pub ticks: Cell<u32>,
    pub action: Cell<Option<Action>>,
    /// The step that follows without the task, 0 at the end of a run.
    pub next: Cell<u32>,
}

/// What Task 34 does.
#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(transparent)]
pub struct Activity(u32);

impl Activity {
    pub const IDLE: Self = Self(0);
    pub const BUSY: Self = Self(1);
}

pub const STEPS: usize = 32;

/// Task 34's state at `0x96bd58`, in stock's layout: the receive descriptor with its payload first.
#[repr(C)]
pub struct Block {
    pub operation: Cell<u16>,
    _sender: Cell<[u8; 2]>,
    pub length: Cell<u32>,
    pub payload: Cell<u32>,
    pub command: Cell<u32>,
    pub completion: Cell<Option<Action>>,
    pub events: Cell<u32>,
    pub activity: Cell<Activity>,
    pub target: Cell<u32>,
    pub timing: Cell<u32>,
    pub source: Cell<u32>,
    pub alternate: Cell<u32>,
    pub enabled: Cell<u32>,
    pub format: Cell<u32>,
    pub first_flag: Cell<u32>,
    pub second_flag: Cell<u32>,
    /// The state the running list leads to; 0 in stock.
    pub destination: Cell<u32>,
    pub channels: [Cell<u32>; 2],
    pub token: Cell<u32>,
    pub steps: [Node; STEPS],
    pub count: Cell<u32>,
    pub index: Cell<u32>,
    pub error: Cell<Option<Action>>,
    pub transition: Cell<u32>,
    pub parameters: [Cell<u32>; 2],
    _1e4: Cell<u32>,
    pub timer: Cell<u32>,
    pub refreshes: Cell<u32>,
    pub level: Cell<u16>,
    _1f2: [Cell<u16>; 45],
    pub alternate_polarity: Cell<u32>,
}

const _: () = {
    use core::mem::{offset_of, size_of};
    assert!(offset_of!(Block, command) == 0xc && offset_of!(Block, target) == 0x1c && offset_of!(Block, channels) == 0x40);
    assert!(offset_of!(Block, steps) == 0x4c && offset_of!(Block, count) == 0x1cc && offset_of!(Block, error) == 0x1d4);
    assert!(offset_of!(Block, timer) == 0x1e8 && offset_of!(Block, level) == 0x1f0);
    assert!(offset_of!(Block, alternate_polarity) == 0x24c && size_of::<Block>() == 0x250 && size_of::<Node>() == 12);
};
