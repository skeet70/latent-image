use crate::shared::{Callback, Shared};
use crate::watch::Request;

pub(crate) type Payload = [u32; 6];
pub(crate) const PAYLOAD_BYTES: usize = 24;

/// Stock's queue message.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Header {
    pub(crate) request: Request,
    pub(crate) sender: u8,
    pub(crate) receiver: u8,
    pub(crate) bytes: u32,
    pub(crate) payload: u32,
}

/// One value of the lens that someone wants at intervals.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct Order {
    pub(crate) interval: u16,
    pub(crate) left: u16,
    pub(crate) changes: u32,
    pub(crate) change: u32,
    pub(crate) caller: Callback,
    pub(crate) due: u32,
}
#[repr(C)]
pub(crate) struct Watched {
    pub(crate) interval: Shared<u16>,
    pub(crate) left: Shared<u16>,
    pub(crate) changes: Shared<u32>,
    pub(crate) change: Shared<u32>,
    pub(crate) caller: Shared<Callback>,
    pub(crate) due: Shared<u32>,
}
impl Watched {
    pub(crate) fn order(&self, order: Order) {
        self.interval.set(order.interval);
        self.left.set(order.left);
        self.changes.set(order.changes);
        self.change.set(order.change);
        self.caller.set(order.caller);
        self.due.set(order.due);
    }
}
pub(crate) const VALUES: usize = 33;
pub(crate) const STATUS_BYTES: usize = 60;

/// Stock's `0x96aff4`.
#[repr(C)]
pub(crate) struct Watch {
    pub(crate) state: Shared<u32>,
    pub(crate) message: Shared<Header>,
    pub(crate) payload: [Shared<u32>; PAYLOAD_BYTES / 4],
    unused_28: Shared<u32>,
    pub(crate) attach_caller: Shared<Callback>,
    /// A wait for the lens may take 5,000 ticks, and its end counts as an answer.
    pub(crate) patient: Shared<u32>,
    pub(crate) polling: Shared<u32>,
    pub(crate) polling_wanted: Shared<u32>,
    pub(crate) first_start: Shared<u32>,
    pub(crate) second_start: Shared<u32>,
    pub(crate) step_timer: Shared<u32>,
    pub(crate) refusals: Shared<u32>,
    pub(crate) stop_caller: Shared<Callback>,
    pub(crate) looking: Shared<u32>,
    pub(crate) lows: Shared<u32>,
    unused_58: [Shared<u32>; 4],
    pub(crate) poll_timer: Shared<u32>,
    unused_6c: Shared<u32>,
    pub(crate) values: [Watched; VALUES],
    /// The questions on their way to the lens, by value. The first is the status.
    pub(crate) asked: [Shared<u32>; VALUES],
    pub(crate) status: [Shared<u8>; STATUS_BYTES],
    pub(crate) status_known: Shared<u32>,
    pub(crate) status_caller: Shared<Callback>,
    /// The answer to `0x7210` changed at someone else's question.
    pub(crate) moved_7210: Shared<u32>,
    pub(crate) unused_3d0: Shared<u16>,
    unused_3d2: Shared<u16>,
    pub(crate) resumed: Shared<u32>,
    pub(crate) resume_caller: Shared<Callback>,
    pub(crate) suspend_caller: Shared<Callback>,
    pub(crate) pause_caller: Shared<Callback>,
    pub(crate) removal_interrupt: Shared<u32>,
    unused_3e8: Shared<u32>,
    pub(crate) ring_wanted: Shared<u16>,
    unused_3ee: Shared<u16>,
    unused_3f0: Shared<u16>,
    pub(crate) unsupported: Shared<u8>,
    pub(crate) outdated: Shared<u8>,
    pub(crate) limited: Shared<u8>,
    unused_3f5: [Shared<u8>; 3],
    pub(crate) works_limited: Shared<u32>,
    unused_3fc: [Shared<u8>; 9],
    pub(crate) contacts_refused: Shared<u8>,
    pub(crate) unknown: Shared<u8>,
    pub(crate) restricted: Shared<u8>,
}
const _: () = assert!(core::mem::size_of::<Watch>() == 0x408);
const _: () = assert!(core::mem::offset_of!(Watch, attach_caller) == 0x2c);
const _: () = assert!(core::mem::offset_of!(Watch, poll_timer) == 0x68);
const _: () = assert!(core::mem::offset_of!(Watch, asked) == 0x304);
const _: () = assert!(core::mem::offset_of!(Watch, status_known) == 0x3c4);
const _: () = assert!(core::mem::offset_of!(Watch, works_limited) == 0x3f8);
const _: () = assert!(core::mem::offset_of!(Watch, contacts_refused) == 0x405);

/// What others read of the lens. Stock's `0x95e1d0`.
#[repr(C)]
pub(crate) struct Public {
    pub(crate) ready: Shared<u32>,
    pub(crate) attached: Shared<u32>,
    pub(crate) result: Shared<u32>,
    pub(crate) phase: Shared<u32>,
    unused_10: [Shared<u32>; 2],
    pub(crate) waiting: Shared<u16>,
    unused_1a: Shared<u16>,
    pub(crate) waiting_task: Shared<u32>,
    pub(crate) waiting_bits: Shared<u32>,
    pub(crate) answered: Shared<u32>,
}
const _: () = assert!(core::mem::size_of::<Public>() == 0x28);

/// What the camera tells the lens of itself. Stock's `0x8e1f60`.
#[repr(C)]
pub(crate) struct Camera {
    pub(crate) page: [Shared<u8>; 0x80],
    pub(crate) marker: Shared<u16>,
    unused_82: Shared<u16>,
    pub(crate) detection_started: Shared<u32>,
    /// Who asked for one answer to `0x7217`, `0x7210` or `0x7211`.
    pub(crate) caller_7217: Shared<Callback>,
    pub(crate) caller_7210: Shared<Callback>,
    pub(crate) caller_7211: Shared<Callback>,
}
const _: () = assert!(core::mem::offset_of!(Camera, caller_7217) == 0x88);

pub(crate) const PAGE: usize = 0x80;
/// The lens's own description. Stock's `0x93c544`.
pub(crate) type Description = [Shared<u8>; PAGE];

/// Stock's `0x93ade8`.
#[repr(C)]
pub(crate) struct Class {
    pub(crate) model: Shared<u8>,
    unused_1: Shared<u8>,
    pub(crate) version: Shared<u16>,
    pub(crate) bytes_4: [Shared<u8>; 2],
    pub(crate) bytes_6: [Shared<u8>; 2],
    pub(crate) optics: Shared<u8>,
    pub(crate) byte_9: Shared<u8>,
    pub(crate) byte_a: Shared<u8>,
    pub(crate) sends_ring_count: Shared<u8>,
    pub(crate) byte_c: Shared<u8>,
}
const _: () = assert!(core::mem::offset_of!(Class, byte_c) == 0xc);

/// The last lens's names, which stay after it is gone. Stock's `0x955970`.
pub(crate) type LastLens = [Shared<u8>; 0x52];
