#![forbid(unsafe_code)]

//! Asking the geometry service for the faces in one picture: arming, the picture's gain and
//! thresholds, the completion and the cancel.

use crate::controller::{ProfileGeometry, Refusal, Status, Tables};
use crate::geometry::{AreaSource, BUSY};
use crate::memory::{Location, Memory};
use crate::numeric::{linear, LinearTable};
use crate::ports::{ConfigOffset, FacePorts, FaceServiceControl, GeometryService, StockCode, StockData};
use crate::profile::{ProfileHandle, ProfileKind};
use crate::stock::layout::geometry as state;

const STATE_READY: u32 = 1;
const STATE_ARMED: u32 = 2;
const STATE_SEARCHING: u32 = 3;
const STATE_CANCELLING: u32 = 4;

/// What the callback of a refused start takes.
const NOT_POSTED: i32 = -255;

const GRID_SIDE: u32 = 16;
/// The record kind whose still picture never gets the dark subject's gain.
const KIND_WITHOUT_GAIN: u32 = 47;
const UNSCALED: u32 = 64;
const WHOLE_PERCENT: u32 = 100;
const SENSOR_LEVELS: u32 = 0xfff;
const LEAST_GAIN: u32 = 0x100;
const PAIRED_KIND: ProfileKind = ProfileKind(3);

/// Which picture is searched; the value indexes stock's request records and face counts.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Source {
    LiveView = 0,
    /// A picture whose gain is the armed percentage of the live view's.
    Scaled = 3,
    Still = 4,
}

impl Source {
    pub const fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::LiveView),
            3 => Some(Self::Scaled),
            4 => Some(Self::Still),
            _ => None,
        }
    }

    const fn request_record(self) -> Location { state::REQUESTS.plus(24 * self as u16) }

    const fn faces(self) -> Location { state::ENTRY_MARKS.plus(2 * self as u16) }

    const fn report(self) -> Location {
        match self {
            Self::Still => state::STILL_REPORT,
            _ => state::VIEW_REPORT,
        }
    }
}

/// How dark the picture is against the two configured limits.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Darkness {
    Bright = 0,
    Dim = 1,
    Dark = 2,
}

impl Darkness {
    const fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Bright),
            1 => Some(Self::Dim),
            2 => Some(Self::Dark),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FaceExposure {
    pub record_kind: u32,
    /// A still picture gets no gain for a dark subject.
    pub plain_still: bool,
    pub profile: ProfileHandle,
    /// The last argument of 0xf5f2d8.
    pub adjustment: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct FacePicture {
    pub buffer: StockData,
    /// Width, then height.
    pub size: [u32; 2],
    /// Width, then height, in ten-thousandths.
    pub window_scale: [u32; 2],
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SearchLevels {
    pub gain: u16,
    pub first_threshold: u8,
    pub second_threshold: u8,
}

/// The call to 0x106636c.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchRequest {
    pub still: bool,
    /// An earlier search of the live view found faces.
    pub faces_known: bool,
    pub buffer: StockData,
    /// Height, then width.
    pub size: [u16; 2],
    pub levels: SearchLevels,
}

#[derive(Clone, Copy)]
enum Threshold {
    First,
    Second,
}

fn threshold_offset(threshold: Threshold, source: Source, gained: bool, darkness: u32, record_kind: u32) -> Option<ConfigOffset> {
    let [first, second] = match source {
        Source::Still => [2, 6],
        Source::LiveView | Source::Scaled => match Darkness::from_code(darkness)? {
            Darkness::Bright => [0, 4],
            Darkness::Dim => [8, 10],
            Darkness::Dark => [12, 14],
        },
    };
    let place = gained as u32
        + match threshold {
            Threshold::First => first,
            Threshold::Second => second,
        };
    let [low, high] = match record_kind {
        51 => [0xa414, 0xa41c],
        52 => [0xa425, 0xa42d],
        _ => [0xa050, 0xa106],
    };
    Some(ConfigOffset(if place < 8 { low + place } else { high + place - 8 }))
}

/// The adjustment row of a paired sensor mode (0xeecb00).
const fn paired_adjustment(flags: u8) -> u32 {
    match flags {
        0 => 7,
        1 => 6,
        3 => 10,
        4 => 9,
        5 => 8,
        _ => 4,
    }
}

const fn tenfold(byte: u8) -> i32 { byte as i32 * 10 }

const fn apart(a: i16, b: i16) -> i16 { (a as i32 - b as i32).unsigned_abs() as i16 }

impl<M: Memory, P: FacePorts, T: Tables + LinearTable> ProfileGeometry<M, P, T> {
    fn search_state(&self) -> u32 { self.memory.read_u32(state::RUNNING) }

    fn faces_of(&self, source: Source) -> i16 { self.memory.read_u16(source.faces()) as i16 }

    /// 0xeece1c: the 16 by 16 levels of the live view.
    pub fn set_level_grid(&mut self, grid: StockData) { self.memory.write_u32(state::LEVEL_GRID, grid.0) }

    /// 0xeece40.
    pub fn set_light_level(&mut self, level: i16) { self.memory.write_u16(state::LIMIT, level as u16) }

    /// 0xeece64.
    pub fn arm_face_search(&mut self, source: u32, percent: u32, completion: StockCode) -> Status {
        if self.search_state() != STATE_READY {
            return Err(Refusal::WrongState);
        }
        let source = Source::from_code(source).ok_or(Refusal::BadArgument)?;
        self.memory.write_u32(state::SOURCE, source as u32);
        self.memory.write_u32(state::PERCENT, percent);
        self.memory.write_u32(state::COMPLETION, completion.0);
        self.memory.write_u32(state::RUNNING, STATE_ARMED);
        Ok(())
    }

    /// 0xeed7e4.
    pub fn search_faces(&mut self, exposure: &FaceExposure, picture: &FacePicture) -> Status {
        if self.search_state() != STATE_ARMED {
            return Err(Refusal::WrongState);
        }
        let source = Source::from_code(self.memory.read_u32(state::SOURCE)).ok_or(Refusal::WrongState)?;
        let [width, height] = picture.size;
        for (at, value) in [
            (state::ASKED_RECORD_KIND, exposure.record_kind),
            (state::ASKED_PLAIN_STILL, exposure.plain_still as u32),
            (state::ASKED_BUFFER, picture.buffer.0),
            (state::ASKED_SIZE[0], width),
            (state::ASKED_SIZE[1], height),
            (state::ASKED_PROFILE, exposure.profile.0),
            (state::UNIT_SCALE[0], picture.window_scale[0]),
            (state::UNIT_SCALE[1], picture.window_scale[1]),
        ] {
            self.memory.write_u32(at, value);
        }
        let levels = self.search_levels(source, exposure);
        let still = source == Source::Still;
        let faces_known = !still || self.live_faces_known();
        let size = [height as u16, width as u16];
        let record = source.request_record();
        self.write_levels(record, &levels);
        self.memory.write_u32(record, still as u32);
        self.memory.write_u32(record.plus(0x4), faces_known as u32);
        for (offset, half) in [(0xa, 0), (0xc, 0), (0xe, size[0]), (0x10, size[1])] {
            self.memory.write_u16(record.plus(offset), half);
        }
        self.memory.write_u32(state::SNAPSHOT, height);
        self.memory.write_u32(state::SNAPSHOT.plus(4), width);
        let request = SearchRequest { still, faces_known, buffer: picture.buffer, size, levels };
        if !self.ports.search_faces(&request) {
            return Err(Refusal::PipelineRefused);
        }
        self.memory.write_u32(state::RUNNING, STATE_SEARCHING);
        Ok(())
    }

    /// 0xeed6f0: the levels of the still picture, and whether faces are known.
    pub fn still_search_levels(&mut self, exposure: &FaceExposure) -> (SearchLevels, bool) {
        let levels = self.search_levels(Source::Still, exposure);
        let known = self.live_faces_known();
        self.memory.write_u32(state::SNAPSHOT, 0);
        self.memory.write_u32(state::SNAPSHOT.plus(4), 0);
        (levels, known)
    }

    fn live_faces_known(&self) -> bool { self.faces_of(Source::LiveView) > 0 || self.faces_of(Source::Scaled) > 0 }

    fn write_levels(&mut self, record: Location, levels: &SearchLevels) {
        self.memory.write_u16(record.plus(0x12), levels.gain);
        self.memory.write_u8(record.plus(0x14), levels.first_threshold);
        self.memory.write_u8(record.plus(0x8), levels.second_threshold);
    }

    fn search_levels(&mut self, source: Source, exposure: &FaceExposure) -> SearchLevels {
        let gained = self.dark_subject(source, exposure);
        let darkness = self.darkness(source);
        let gain = self.picture_gain(source, gained, darkness, exposure);
        let mut threshold = |which| match threshold_offset(which, source, gained, darkness, exposure.record_kind) {
            Some(offset) => self.ports.byte(offset),
            None => 0,
        };
        let (first_threshold, second_threshold) = (threshold(Threshold::First), threshold(Threshold::Second));
        self.memory.write_u32(source.report(), first_threshold as u32);
        self.memory.write_u32(source.report().plus(0x4), second_threshold as u32);
        SearchLevels { gain, first_threshold, second_threshold }
    }

    /// 0xeed6b4.
    fn darkness(&mut self, source: Source) -> u32 {
        match source {
            Source::LiveView => {
                let level = self.memory.read_u16(state::LIMIT) as i16 as i32;
                let darkness = if level >= tenfold(self.ports.byte(ConfigOffset(0xa100))) {
                    Darkness::Bright
                } else if level < tenfold(self.ports.byte(ConfigOffset(0xa101))) {
                    Darkness::Dark
                } else {
                    Darkness::Dim
                };
                self.memory.write_u32(state::DARKNESS, darkness as u32);
                darkness as u32
            }
            Source::Scaled => self.memory.read_u32(state::DARKNESS),
            Source::Still => 0,
        }
    }

    /// 0xeec57c.
    fn dark_subject(&mut self, source: Source, exposure: &FaceExposure) -> bool {
        let faces = self.faces_of(Source::LiveView);
        let found = self.memory.read_u32(state::DARK_SUBJECT) != 0;
        match source {
            Source::Still => {
                self.ports.byte(ConfigOffset(0xa04f)) != 0 && exposure.record_kind != KIND_WITHOUT_GAIN && !exposure.plain_still && faces != 0 && found
            }
            Source::Scaled => faces > 0 && found,
            Source::LiveView if self.ports.byte(ConfigOffset(0xa064)) == 0 => false,
            Source::LiveView if faces != 0 => {
                self.memory.write_u16(state::PICTURES_WITHOUT_FACE, 0);
                found
            }
            Source::LiveView => {
                let limit = self.ports.byte(ConfigOffset(if found { 0xa046 } else { 0xa045 }));
                let pictures = self.memory.read_u16(state::PICTURES_WITHOUT_FACE);
                let now = if pictures < limit as u16 {
                    self.memory.write_u16(state::PICTURES_WITHOUT_FACE, pictures + 1);
                    found
                } else {
                    !found && self.contrast_reached()
                };
                if now != found {
                    self.memory.write_u16(state::PICTURES_WITHOUT_FACE, 0);
                }
                self.memory.write_u32(state::DARK_SUBJECT, now as u32);
                now
            }
        }
    }

    fn contrast_reached(&mut self) -> bool {
        let grid = StockData(self.memory.read_u32(state::LEVEL_GRID));
        let margin = self.ports.byte(ConfigOffset(0xa047)) as u32;
        if grid.0 == 0 {
            return false;
        }
        let contrast = self.greatest_contrast(grid, margin);
        let reached = contrast as i32 >= tenfold(self.ports.byte(ConfigOffset(0xa044)));
        if reached {
            self.memory.write_u16(state::CONTRAST, contrast as u16);
        }
        reached
    }

    /// Leaves out `margin` cells at each edge.
    fn greatest_contrast(&mut self, grid: StockData, margin: u32) -> i16 {
        let last = (GRID_SIDE - 1).wrapping_sub(margin) & 0xff;
        if last >= GRID_SIDE {
            return 0;
        }
        let mut greatest = 0;
        for row in margin..=last {
            for column in margin..=last {
                let cell = self.ports.grid_level(grid, row * GRID_SIDE + column);
                let (right, below) = (column != last, row != last);
                let neighbours = [
                    (right, [0, 1]),
                    (right && below, [1, 1]),
                    (below, [1, 0]),
                    (below && column != margin, [1, u32::MAX]),
                ];
                for (_, [down, across]) in neighbours.into_iter().filter(|(inside, _)| *inside) {
                    let other = self.ports.grid_level(grid, (row + down) * GRID_SIDE + column.wrapping_add(across));
                    greatest = apart(cell, other).max(greatest);
                }
            }
        }
        greatest
    }

    /// 0xeec964.
    fn picture_gain(&mut self, source: Source, gained: bool, darkness: u32, exposure: &FaceExposure) -> u16 {
        let base = if gained {
            self.contrast_gain()
        } else {
            self.ports.halfword(ConfigOffset(if source == Source::Still { 0xa02c } else { 0xa02a }))
        } as u32;
        let share = match (source, Darkness::from_code(darkness)) {
            (Source::LiveView | Source::Scaled, Some(Darkness::Dim)) => self.ports.byte(ConfigOffset(0xa102 + gained as u32)) as u32,
            (Source::LiveView | Source::Scaled, Some(Darkness::Dark)) => self.ports.byte(ConfigOffset(0xa104 + gained as u32)) as u32,
            _ => UNSCALED,
        };
        let shared = (base * share) >> 6 & 0xffff;
        let (percent, scaled) = match source {
            Source::Scaled => {
                let percent = self.memory.read_u32(state::PERCENT);
                (percent, percent.wrapping_mul(shared) / 100 & 0xffff)
            }
            _ => (WHOLE_PERCENT, shared),
        };
        let paired = self.profiles.entry(exposure.profile).kind == PAIRED_KIND;
        let row = if paired { paired_adjustment(self.profiles.flags_low(exposure.profile)) } else { 1 };
        let adjustment = self.ports.face_adjustment(paired, exposure.record_kind, row, exposure.adjustment);
        let factor = linear(self.profiles.tables(), adjustment as i32);
        let unit = self.ports.byte(ConfigOffset(0xa112)) as u32;
        let wanted = unit.wrapping_mul(scaled.wrapping_mul(factor)) / 10_000 & 0xffff;
        let most = (self.ports.halfword(ConfigOffset(0xa110)) as u32).min(SENSOR_LEVELS);
        let gain = match most.min(wanted) {
            0..LEAST_GAIN => LEAST_GAIN,
            gain => gain,
        };
        for (offset, value) in [(0xc, base), (0x10, share), (0x14, percent), (0x18, adjustment as i32 as u32), (0x1c, gain)] {
            self.memory.write_u32(source.report().plus(offset), value);
        }
        gain as u16
    }

    fn contrast_gain(&mut self) -> u16 {
        let contrast = self.memory.read_u16(state::CONTRAST) as i16 as i32;
        let slope = self.ports.byte(ConfigOffset(0xa048)) as i32;
        let gain = contrast * slope / 10 + self.ports.signed_halfword(ConfigOffset(0xa049)) as i32;
        let gain = gain.min(self.ports.halfword(ConfigOffset(0xa04b)) as i32);
        gain.max(self.ports.halfword(ConfigOffset(0xa04d)) as i32) as u16
    }

    /// 0xeede5c.
    pub fn complete_face_search(&mut self, status: u32) {
        let Ok(list) = self.standard_areas(&AreaSource { area: [0; 3], ratio: [3, 4] }) else { return };
        let Some(source) = Source::from_code(self.memory.read_u32(state::SOURCE)) else { return };
        self.memory.write_u16(source.faces(), list.count as u16);
        let entered = self.ports.enter_critical();
        for (from, to) in [state::ASKED_PROFILE, state::UNIT_SCALE[0], state::UNIT_SCALE[1]].into_iter().zip([
            state::SEARCHED_PROFILE,
            state::WINDOW_SCALE[0],
            state::WINDOW_SCALE[1],
        ]) {
            let value = self.memory.read_u32(from);
            self.memory.write_u32(to, value);
        }
        let searching = self.search_state() == STATE_SEARCHING;
        let completion = StockCode(self.memory.read_u32(state::COMPLETION));
        if searching {
            self.memory.write_u32(state::RUNNING, STATE_ARMED);
        }
        let status = if self.memory.read_u32(state::SELECTION) == 0 && status == 1 { 0 } else { status };
        self.ports.leave_critical(entered);
        if searching && completion.is_set() {
            self.ports.deliver_face_search(completion, status);
        }
    }

    /// 0xeececc. `completion` is entered at once unless a search has to be cancelled first.
    pub fn cancel_face_search(&mut self, completion: StockCode) -> Status {
        match self.search_state() {
            STATE_ARMED => {
                self.memory.write_u32(state::RUNNING, STATE_READY);
                self.notify_cancelled(completion);
                Ok(())
            }
            STATE_SEARCHING => {
                self.memory.write_u32(state::CANCELLED, completion.0);
                if !self.ports.cancel_face_search() {
                    return Err(Refusal::PipelineRefused);
                }
                self.memory.write_u32(state::RUNNING, STATE_CANCELLING);
                Ok(())
            }
            _ => {
                self.notify_cancelled(completion);
                Err(Refusal::WrongState)
            }
        }
    }
}

impl<M: Memory, P: FaceServiceControl + GeometryService, T> ProfileGeometry<M, P, T> {
    /// 0xeecc34.
    pub fn start_faces(&mut self, callback: StockCode, record_kind: u32) -> Status {
        if self.memory.read_u32(state::RUNNING) != 0 {
            self.ports.notify_geometry(callback, BUSY);
            return Err(Refusal::WrongState);
        }
        let kind = match record_kind {
            51 => 1,
            52 => 2,
            _ => 0,
        };
        if !self.ports.start_faces(kind, callback) {
            self.ports.notify_geometry(callback, NOT_POSTED);
            return Err(Refusal::PipelineRefused);
        }
        Ok(())
    }

    /// 0xeecd94.
    pub fn shut_down_faces(&mut self) -> Status {
        if self.memory.read_u32(state::RUNNING) != STATE_READY {
            return Err(Refusal::WrongState);
        }
        if !self.ports.shut_down_faces() {
            return Err(Refusal::PipelineRefused);
        }
        self.memory.write_u32(state::RUNNING, 0);
        self.memory.write_u32(state::SELECTION, 0);
        Ok(())
    }
}

impl<M: Memory, P: FacePorts, T: Tables + LinearTable> ProfileGeometry<M, P, T> {
    /// 0xeebb28.
    pub fn complete_cancel(&mut self) {
        if self.search_state() == STATE_CANCELLING {
            self.memory.write_u32(state::RUNNING, STATE_READY);
            self.notify_cancelled(StockCode(self.memory.read_u32(state::CANCELLED)));
        }
    }

    fn notify_cancelled(&mut self, completion: StockCode) {
        if completion.is_set() {
            self.ports.notify_geometry(completion, 0);
        }
    }
}
