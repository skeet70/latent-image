//! Writes down where the focus goes, for the calculations and the picture's data. A session reads it after a drive.
use crate::drive::Lens;
use crate::focus_requests::{FocusServices, Group};
use crate::start::Wanted;

/// Who gives the goal, by stock's number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Goal {
    /// Requests `0x4204` to `0x4206`: a place of the scale.
    Scale(u32),
    /// Request `0x4207`: the same place at another zoom.
    Combined,
    /// Request `0x420f`.
    Limits,
    /// Request `0x421e`: how the zoom is watched, which is no goal.
    ZoomWatch,
    /// Request `0x4220`: the zoom of the picture.
    Zoom,
    /// The place where the focus stands.
    Here,
}
impl Goal {
    /// `None` for stock's other numbers, which write nothing. `0x2a` belongs to the aperture before a drive that stock never makes.
    pub(crate) fn of(number: u32) -> Option<Self> {
        Some(match number { 4..=6 => Self::Scale(number), 7 => Self::Combined, 0xf => Self::Limits, 0x1e => Self::ZoomWatch, 0x20 => Self::Zoom, 0x54 => Self::Here, _ => return None })
    }
}

/// A zoom with its table.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Zoomed { pub(crate) zoom: u32, pub(crate) table: u32 }
impl Zoomed {
    /// A place of the zoom with its part of the way to the next, as the tables take it.
    pub(crate) fn word(zoom: u32, part: u32) -> u32 { zoom << 16 | part }
}

/// Which way the zoom went, in the picture's data.
const SHORTER: u32 = 0xfe;
const LONGER: u32 = 0xff;
/// The request whose goal the picture's data keep on their own.
const KEPT: u32 = 6;

impl<S: FocusServices> Lens<'_, S> {
    #[inline(never)]
    pub(crate) fn aim(&mut self, goal: Goal, wanted: Wanted) {
        let runtime = self.memory.runtime;
        let jobs = self.services.jobs();
        match goal {
            Goal::Scale(number) => {
                let Some(scale) = jobs.wanted_scale(number) else { return };
                runtime.zoom_read.set(scale as u32);
                let place = self.services.place_of_scale(scale, wanted, runtime.warmth.get());
                runtime.aim.set(place);
                if number == KEPT && self.services.picture_notes_aim() {
                    runtime.last_zoom.set(scale as u32);
                    runtime.last_aim.set(place);
                }
            }
            Goal::Combined => {
                let place = if runtime.aimed.get() == 0 { runtime.aim.get() } else { runtime.place.get() };
                let from = Zoomed { zoom: runtime.zoom_read.get(), table: runtime.zoom_table_read.get() };
                let to = jobs.combined_zoom();
                runtime.aim.set(self.services.place_at_zoom(from, to, place, wanted));
                runtime.last_zoom.set(from.zoom);
                runtime.zoom_read.set(to.zoom);
                runtime.last_table.set(from.table);
                runtime.zoom_table_read.set(to.table);
                runtime.last_aim.set(place);
            }
            Goal::Limits => { runtime.zoom_read.set(jobs.limits_width()); return; }
            Goal::ZoomWatch => { self.watch_zoom(jobs.zoom_watch()); return; }
            Goal::Zoom => {
                let (to, first) = jobs.picture_zoom();
                if !first { self.turn(to); return; }
                runtime.zoom_read.set(to.zoom);
                runtime.zoom_table_read.set(to.table);
                runtime.aim.set(runtime.place.get());
            }
            Goal::Here => {
                if self.services.focus() == Group::Unknown { runtime.aimed.set(0); return; }
                runtime.aim.set(runtime.place.get());
            }
        }
        runtime.aimed.set(1);
    }
    fn turn(&mut self, to: Zoomed) {
        let runtime = self.memory.runtime;
        if (to.zoom as i32).abs_diff(runtime.turned_from.get()) > 1 { runtime.turned.set(1); }
        let before = self.zoom_and_part(runtime.zoom_table.get());
        let after = self.zoom_and_part(to.table);
        let way = match after.cmp(&before) { core::cmp::Ordering::Less => Some(SHORTER), core::cmp::Ordering::Greater => Some(LONGER), core::cmp::Ordering::Equal => None };
        if let Some(way) = way {
            runtime.way.set(way);
            runtime.way_noted.set(way);
        }
        runtime.zoom.set(to.zoom);
        runtime.zoom_table.set(to.table);
    }
    /// Puts back what the goal of a combined drive wrote over.
    pub(crate) fn forget_aim(&mut self) {
        let runtime = self.memory.runtime;
        runtime.aimed.set(0);
        runtime.aim.set(runtime.last_aim.get());
        runtime.zoom_read.set(runtime.last_zoom.get());
        runtime.zoom_table_read.set(runtime.last_table.get());
    }
}
