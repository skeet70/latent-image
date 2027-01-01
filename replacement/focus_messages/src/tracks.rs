//! Message `0x3c12`: a frame's contrast in 14 areas, kept as read and smoothed over three frames, each with its highest and
//! its lowest place.

pub const AREAS: usize = 14;

#[derive(Clone, Copy)]
pub struct Area(pub u8);

#[derive(Clone, Copy)]
pub enum Track { Read, Smoothed }

/// A track's area by frame.
pub trait Column { fn at(&self, frame: u8) -> u32; }

pub struct Extreme<'a> { pub frame: &'a mut u8, pub value: &'a mut u32 }

/// The extreme, and the one before it.
pub struct Extremes<'a> { pub now: Extreme<'a>, pub before: Extreme<'a> }

pub trait Recorder {
    fn closed(&self) -> bool;
    fn followed(&self) -> u8;
    fn set_followed(&mut self, frames: u8);
    fn recorded(&self) -> u8;
    /// Hundredths, of the frame so many before the last.
    fn weight(&self, before: u8) -> u8;
    fn contrast(&self, area: Area) -> u32;
    fn read(&self, area: Area, frame: u8) -> u32;
    /// Ends the track with `value` and takes that into its extremes.
    fn append(&mut self, track: Track, area: Area, frame: u8, value: u32);
}

/// `0xf8d620`.
pub fn follow_frames(recorder: &mut impl Recorder) {
    if recorder.closed() { return; }
    loop {
        let frame = recorder.followed();
        if frame >= recorder.recorded() { return; }
        for area in 0..AREAS as u8 { follow_area(recorder, Area(area), frame); }
        recorder.set_followed(frame.wrapping_add(1));
    }
}

#[inline(never)]
fn follow_area(recorder: &mut impl Recorder, area: Area, frame: u8) {
    let value = recorder.contrast(area);
    recorder.append(Track::Read, area, frame, value);
    if frame > 1 {
        let mut sum = 0;
        for before in 0..3 { sum += u64::from(recorder.read(area, frame - before)) * u64::from(recorder.weight(before)); }
        recorder.append(Track::Smoothed, area, frame - 1, (sum / 100) as u32);
    }
    recorder.append(Track::Smoothed, area, frame, value);
}

/// Takes the column's value at `frame` into its extremes. The value at an extreme's frame can have changed since: `0xf8bc10`.
#[inline(always)]
pub fn follow(frame: u8, column: &impl Column, [mut highest, mut lowest]: [Extremes<'_>; 2]) {
    let value = column.at(frame);
    highest.settle(column, |now, before| now <= before);
    lowest.settle(column, |now, before| now >= before);
    if value > *highest.now.value { highest.replace(frame, value); }
    if value < *lowest.now.value { lowest.replace(frame, value); }
}

impl Extremes<'_> {
    #[inline(always)]
    fn settle(&mut self, column: &impl Column, falls_behind: impl Fn(u32, u32) -> bool) {
        let now = column.at(*self.now.frame);
        if now == *self.now.value { return; }
        let before = column.at(*self.before.frame);
        if falls_behind(now, before) {
            *self.now.value = before;
            *self.now.frame = *self.before.frame;
        } else {
            *self.now.value = now;
        }
    }

    #[inline(always)]
    fn replace(&mut self, frame: u8, value: u32) {
        *self.before.value = *self.now.value;
        *self.before.frame = *self.now.frame;
        *self.now.value = value;
        *self.now.frame = frame;
    }
}
