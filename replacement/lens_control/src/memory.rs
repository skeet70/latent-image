use crate::shared::{Callback, Shared};

/// What a group did last: 0 at rest, else the side it went to.
pub(crate) const REST: u32 = 0;
pub(crate) const FIRST_SIDE: u32 = 1;
pub(crate) const OTHER_SIDE: u32 = 2;

/// What stock's tables of places keep between two of their calls.
#[repr(C)]
pub(crate) struct Wants {
    has_scale: Shared<u32>,
    scale: Shared<i32>,
    place: Shared<i16>,
    unused_0a: Shared<u16>,
    zooms: [Shared<u32>; 2],
    tables: [Shared<u32>; 2],
    last_place: Shared<i16>,
    unused_1e: Shared<u16>,
    has_last: Shared<u32>,
    last_scale: Shared<i32>,
}
impl Wants {
    /// `zoom` is one past the lens's places.
    pub(crate) fn clear(&self, zoom: u32, table: u32) {
        for has in [&self.has_scale, &self.has_last] { has.set(0); }
        for scale in [&self.scale, &self.last_scale] { scale.set(i32::MIN); }
        for place in [&self.place, &self.last_place] { place.set(i16::MIN); }
        for word in &self.zooms { word.set(zoom); }
        for word in &self.tables { word.set(table); }
    }
}
const _: () = assert!(core::mem::size_of::<Wants>() == 0x28);

/// Stock's `0x942ab0`.
#[repr(C)]
pub(crate) struct Runtime {
    pub(crate) zoom: Shared<u32>,
    pub(crate) zoom_table: Shared<u32>,
    /// A word of the start's asker.
    pub(crate) start_kind: Shared<u32>,
    unused_0c: Shared<u32>,
    /// The goal before the last one.
    pub(crate) last_zoom: Shared<u32>,
    pub(crate) last_table: Shared<u32>,
    pub(crate) last_aim: Shared<i16>,
    unused_1a: Shared<u16>,
    pub(crate) zoom_read: Shared<u32>,
    pub(crate) zoom_table_read: Shared<u32>,
    /// Where a drive to a wanted place goes.
    pub(crate) aim: Shared<i16>,
    unused_26: Shared<u16>,
    unused_28: Shared<u32>,
    /// 1 once a place has been worked out.
    pub(crate) aimed: Shared<u32>,
    pub(crate) wants: Wants,
    /// Which way the zoom went last, for the picture's data.
    pub(crate) way: Shared<u32>,
    pub(crate) seen: [Shared<u32>; 5],
    pub(crate) turned_from: Shared<i32>,
    /// The zoom has left that place by more than one.
    pub(crate) turned: Shared<u32>,
    pub(crate) zoom_words: [Shared<u32>; 2],
    pub(crate) zoom_ends: [Shared<i16>; 4],
    pub(crate) zoom_watcher: Shared<Callback>,
    unused_8c: [Shared<u32>; 3],
    pub(crate) way_noted: Shared<u32>,
    unused_9c: [Shared<u32>; 5],
    pub(crate) halted: Shared<u32>,
    unused_b4: [Shared<u32>; 2],
    /// The request whose wanted place the messages without a request of their own go with.
    pub(crate) current: Shared<u32>,
    unused_c0: Shared<u32>,
    pub(crate) values_watcher: Shared<Callback>,
    pub(crate) place_watcher: Shared<Callback>,
    pub(crate) place_watched: Shared<u32>,
    unused_d0: Shared<u32>,
    pub(crate) place: Shared<i16>,
    unused_d6: Shared<u16>,
    pub(crate) aperture: Shared<u32>,
    pub(crate) zoom_moves: Shared<u32>,
    pub(crate) focus_moves: Shared<u32>,
    pub(crate) aperture_moves: Shared<u32>,
    pub(crate) zoom_side: Shared<u32>,
    pub(crate) focus_side: Shared<u32>,
    pub(crate) aperture_side: Shared<u32>,
    /// 1 while the lens gives no value for its zoom, its focus, its aperture.
    pub(crate) unknown: [Shared<u32>; 3],
    pub(crate) switch_100: Shared<u32>,
    pub(crate) switch_104: Shared<u32>,
    pub(crate) switch_108: Shared<u32>,
    /// The aperture may move while the focus does.
    pub(crate) together: Shared<u32>,
    pub(crate) kept_place: Shared<i16>,
    unused_112: Shared<u16>,
    pub(crate) kept_zoom: Shared<i32>,
    pub(crate) kept_aperture: Shared<u32>,
    pub(crate) kept_approach: Shared<u32>,
    unused_120: [Shared<u32>; 5],
    pub(crate) warmth_side: Shared<u32>,
    pub(crate) warmth: Shared<u32>,
    pub(crate) zoom_slow: Shared<u32>,
    pub(crate) scaled_place: Shared<i16>,
    unused_142: Shared<u16>,
    pub(crate) scaled_warmth: Shared<u32>,
    /// The scale of the wanted distance.
    pub(crate) scale: Shared<i32>,
    unused_14c: Shared<u32>,
}
const _: () = assert!(core::mem::offset_of!(Runtime, zoom_read) == 0x1c);
const _: () = assert!(core::mem::offset_of!(Runtime, place) == 0xd4);
const _: () = assert!(core::mem::offset_of!(Runtime, unknown) == 0xf4);
const _: () = assert!(core::mem::offset_of!(Runtime, aim) == 0x24);
const _: () = assert!(core::mem::offset_of!(Runtime, turned) == 0x74);
const _: () = assert!(core::mem::offset_of!(Runtime, way_noted) == 0x98);
const _: () = assert!(core::mem::offset_of!(Runtime, halted) == 0xb0);
const _: () = assert!(core::mem::offset_of!(Runtime, kept_approach) == 0x11c);
const _: () = assert!(core::mem::offset_of!(Runtime, warmth) == 0x138);
const _: () = assert!(core::mem::size_of::<Runtime>() == 0x150);
const _: () = assert!(core::mem::offset_of!(Runtime, scale) == 0x148);

/// The lens's last answers. Stock's `0x95b304`.
#[repr(C)]
pub(crate) struct Answers {
    pub(crate) zoom_missing: Shared<u32>,
    pub(crate) zoom: Shared<u32>,
    pub(crate) place: Shared<i16>,
    unused_0a: Shared<u16>,
    pub(crate) aperture_missing: Shared<u32>,
    pub(crate) aperture: Shared<u32>,
    unused_14: Shared<u32>,
    pub(crate) place_failed: Shared<u32>,
    pub(crate) aperture_failed: Shared<u32>,
    pub(crate) zoom_failed: Shared<u32>,
    unused_24: [Shared<u32>; 12],
    /// Whether the last orders to the lens arrived: the group that reports its end, and the movement.
    pub(crate) report_failed: Shared<u32>,
    pub(crate) order_failed: Shared<u32>,
    unused_5c: [Shared<u32>; 4],
    pub(crate) unknown_failed: Shared<u32>,
    pub(crate) switches_failed: Shared<u32>,
    pub(crate) warmth_failed: Shared<u32>,
    unused_78: [Shared<u32>; 2],
    pub(crate) switches: [Shared<u32>; 3],
    pub(crate) unknown: [Shared<u32>; 3],
}
const _: () = assert!(core::mem::size_of::<Answers>() == 0x98);
const _: () = assert!(core::mem::offset_of!(Answers, report_failed) == 0x54);
const _: () = assert!(core::mem::offset_of!(Answers, unknown_failed) == 0x6c);
const _: () = assert!(core::mem::offset_of!(Answers, switches) == 0x80);

/// One movement under way.
#[repr(C)]
pub(crate) struct Movement {
    /// The tick by which it has to be over, with bit 31. 0 for none.
    pub(crate) due: Shared<u32>,
    pub(crate) timer: Shared<u32>,
    pub(crate) done: Shared<Callback>,
}
/// Where stock keeps its ten completion functions, `0x9160c8`.
#[repr(C)]
pub(crate) struct Movements {
    pub(crate) focus: Movement,
    pub(crate) aperture: Movement,
    pub(crate) start: Movement,
    /// A movement did not end in time. No other begins until the next start of the camera.
    pub(crate) stopped: Shared<u16>,
    /// The movement whose end pin 0.7 reports, as `Mover` gives it. 0 for none.
    pub(crate) at_pin: Shared<u16>,
}
const _: () = assert!(core::mem::size_of::<Movements>() == 0x28);

/// The last focus drive, for whoever reads the camera's memory afterwards. It lies where stock's tables kept the events of its machines, `0x955e68`.
#[repr(C)]
pub(crate) struct LastDrive {
    pub(crate) from: Shared<i16>,
    pub(crate) to: Shared<i16>,
    /// In ticks of 10 ms.
    pub(crate) ordered: Shared<u32>,
    pub(crate) ended: Shared<u32>,
    pub(crate) drives: Shared<u32>,
    pub(crate) refused: Shared<u32>,
}
const _: () = assert!(core::mem::size_of::<LastDrive>() <= 0x22);

pub(crate) struct Memory { pub(crate) last_drive: &'static LastDrive, pub(crate) runtime: &'static Runtime, pub(crate) answers: &'static Answers, pub(crate) movements: &'static Movements, pub(crate) aperture_kind: &'static Shared<u32> }
