use crate::tracks::{self, Area, Column, Extreme, Extremes, Recorder, Track, AREAS};
use core::ptr::{read_volatile, write_volatile};

extern "C" { fn xm1_stock_trace(word: u32); }

/// The recorder's state, which Root sets up: `xm1_saclac_calc::stock::rate_samples`.
const STATE: u32 = 0x16d_6cbc;
const CLOSED: u32 = STATE;
const RECORDED: u32 = STATE + 4;
const FOLLOWED: u32 = STATE + 5;
/// Where a frame's contrast lies.
const CONTRAST_AT: u32 = STATE + 0x188;
/// The weight of the frame before it lies before it.
const LAST_WEIGHT: u32 = STATE + 0x1ca;
const TRACKS_AT: u32 = STATE + 0x6ac;
const RESULTS_AT: u32 = STATE + 0x6cc;

/// Of a column, in words.
const FRAMES: u32 = 252;
const UNFILLED: u32 = 0xfdfd_fdfd;

/// Byte tables of frames and word tables of values in the results, by track and area: the highest, the one before it, the lowest,
/// the one before it.
const FRAMES_OF: [u32; 4] = [0x5de, 0xc82, 0x688, 0xd2c];
const VALUES_OF: [u32; 4] = [0x238, 0x8dc, 0x4e0, 0xb84];

unsafe fn word(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }
unsafe fn byte(address: u32) -> u8 { unsafe { read_volatile(address as *const u8) } }

struct Words(*mut u32);

impl Column for Words {
    #[inline(always)]
    fn at(&self, frame: u8) -> u32 { unsafe { *self.0.add(usize::from(frame)) } }
}

struct State;

impl Recorder for State {
    fn closed(&self) -> bool { unsafe { word(CLOSED) == 1 } }
    fn followed(&self) -> u8 { unsafe { byte(FOLLOWED) } }
    fn set_followed(&mut self, frames: u8) { unsafe { write_volatile(FOLLOWED as *mut u8, frames) } }
    fn recorded(&self) -> u8 { unsafe { byte(RECORDED) } }
    #[inline(always)]
    fn weight(&self, before: u8) -> u8 { unsafe { byte(LAST_WEIGHT - u32::from(before)) } }
    #[inline(always)]
    fn contrast(&self, area: Area) -> u32 { unsafe { word(word(CONTRAST_AT) + 4 * u32::from(area.0)) } }
    #[inline(always)]
    fn read(&self, area: Area, frame: u8) -> u32 { unsafe { *column(Track::Read, area).add(usize::from(frame)) } }
    /// `0xf8c198`.
    #[inline(never)]
    fn append(&mut self, track: Track, area: Area, frame: u8, value: u32) {
        let (results, place, column) = (unsafe { word(RESULTS_AT) }, place(track, area), column(track, area));
        let at = |table: usize| unsafe { (&mut *((results + FRAMES_OF[table] + place) as *mut u8), &mut *((results + VALUES_OF[table] + 4 * place) as *mut u32)) };
        let [highest, second, lowest, second_lowest] = [at(0), at(1), at(2), at(3)];
        unsafe {
            *column.add(usize::from(frame)) = value;
            *column.add(usize::from(frame) + 1) = UNFILLED;
            xm1_tracks_follow(u32::from(frame), column, highest.0, highest.1, second.0, second.1, lowest.0, lowest.1, second_lowest.0, second_lowest.1);
        }
    }
}

fn place(track: Track, area: Area) -> u32 { track as u32 * AREAS as u32 + u32::from(area.0) }
#[inline(always)]
fn column(track: Track, area: Area) -> *mut u32 { (unsafe { word(TRACKS_AT) } + 4 * FRAMES * place(track, area)) as *mut u32 }

/// Stock's handler `0xf4935c`.
#[no_mangle]
pub extern "C" fn xm1_tracks_message() {
    unsafe { xm1_stock_trace(0x202_0400) };
    tracks::follow_frames(&mut State);
    unsafe { xm1_stock_trace(0x1202_0400) };
}

/// Stock's `0xf8bc10`, which the calculations of `0x3c04` call too.
///
/// # Safety
/// `column` holds a word for `frame` and for each frame named, and the other pointers name separate places.
#[no_mangle]
#[inline(never)]
pub unsafe extern "C" fn xm1_tracks_follow(frame: u32, column: *mut u32, highest: &mut u8, highest_value: &mut u32, second: &mut u8, second_value: &mut u32, lowest: &mut u8, lowest_value: &mut u32, second_lowest: &mut u8, second_lowest_value: &mut u32) {
    let highest = Extremes { now: Extreme { frame: highest, value: highest_value }, before: Extreme { frame: second, value: second_value } };
    let lowest = Extremes { now: Extreme { frame: lowest, value: lowest_value }, before: Extreme { frame: second_lowest, value: second_lowest_value } };
    tracks::follow(frame as u8, &Words(column), [highest, lowest]);
}
