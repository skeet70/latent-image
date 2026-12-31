//! The start page, in the block the boot records hand over, outside every start-up clear.

use crate::startup::layout::GuestAddress;

pub const PAGE: GuestAddress = GuestAddress(0x400a_0600);
pub const PAGE_BYTES: u32 = 0x40;

pub const PRIMARY_STEP: GuestAddress = PAGE;
pub const PEER_STEP: GuestAddress = PAGE.offset(0x04);
/// The boot record's word at `LENS_POWER`, as the entry found it. Image 4 clears the original at `0x6c292c`.
pub const LENS_POWER_COPY: GuestAddress = PAGE.offset(0x08);
pub const LENS_POWER: GuestAddress = GuestAddress(0x400a_0140);
/// Timer 0 when core 0 starts to wait for core 1, and when it sees core 1's arrival.
pub const WAIT_BEGAN: GuestAddress = PAGE.offset(0x0c);
pub const PEER_ARRIVED: GuestAddress = PAGE.offset(0x10);

/// The last step a core began.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
pub enum Step {
    Entry = 1,
    Publish = 2,
    Controller = 3,
    Setup = 4,
    ReleasePeer = 5,
    Objects = 6,
    Meeting = 7,
    Contexts = 8,
    Tick = 9,
    FirstTasks = 10,
    Autostart = 11,
    Dispatch = 12,
    AwaitRelease = 0x10,
    AwaitOpening = 0x11,
    PeerMissing = 0x80,
    FirstTaskMissing = 0x81,
}
