//! Handing found faces to the geometry service so that it follows them in the display picture.

use xm1_saclac_profile_geometry::{
    controller::{Refusal, Status},
    memory::{Block, Location, Memory},
    ports::StockData,
    stock::{
        areas::{AreaList, TransitionAreas, AREAS, FIELDS},
        layout::geometry::RUNNING,
    },
};

/// The words of `TrackedPicture`.
const TRACKED_PICTURE: Location = Location::new(Block::GeometryOperation, 0x4c);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TrackedSize {
    Full,
    HalfLines,
    Half,
}

impl TrackedSize {
    pub const fn of(samples: u32, lines: u32) -> Option<Self> {
        match (samples, lines) {
            (640, 480) => Some(Self::Full),
            (640, 240) => Some(Self::HalfLines),
            (320, 240) => Some(Self::Half),
            _ => None,
        }
    }

    const fn word(self) -> u32 {
        match self {
            Self::Full => 640 | 480 << 16,
            Self::HalfLines => 640 | 240 << 16,
            Self::Half => 320 | 240 << 16,
        }
    }

    /// The samples and lines that places in the picture count in.
    const fn scale(self) -> [u32; 2] {
        match self {
            Self::Full | Self::HalfLines => [640, 480],
            Self::Half => [320, 240],
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackedPicture {
    pub buffer: StockData,
    pub size: TrackedSize,
}

impl TrackedPicture {
    /// The record the face service takes: buffer, size, origin, window, whether lines are halved.
    pub const fn words(&self) -> [u32; 5] {
        let size = self.size.word();
        [self.buffer.0, size, 0, size, matches!(self.size, TrackedSize::HalfLines) as u32]
    }
}

/// The last two words of the service's request; live view passes 1 and 0x42e40000.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TrackingWork {
    pub option: u32,
    pub buffer: StockData,
}

#[derive(Clone, Copy)]
enum Side {
    Samples,
    Lines,
}

/// Each position and extent as (area offset, answer offset, side).
const PLACES: [(usize, usize, Side); 6] = [
    (0x00, 0x06, Side::Samples),
    (0x04, 0x08, Side::Lines),
    (0x08, 0x0c, Side::Lines),
    (0x0c, 0x0a, Side::Samples),
    (0x10, 0x00, Side::Samples),
    (0x14, 0x02, Side::Lines),
];

/// `list` in the answer's layout, its places scaled from 640 by 480 to the picture.
fn scaled_answer(list: &AreaList, size: TrackedSize) -> TransitionAreas {
    let [samples, lines] = size.scale();
    let count = list.count.min(AREAS as u32) as u8;
    let mut answer = TransitionAreas { count, ..TransitionAreas::EMPTY };
    for (area, output) in list.areas.iter().zip(&mut answer.areas).take(count as usize) {
        for (from, to, bytes) in FIELDS {
            output[to..to + bytes].copy_from_slice(&area.0[from..from + bytes]);
        }
        for (from, to, side) in PLACES {
            let place = u32::from_le_bytes([area.0[from], area.0[from + 1], area.0[from + 2], area.0[from + 3]]);
            let scaled = match side {
                Side::Samples => place.wrapping_mul(samples) / 640,
                Side::Lines => place.wrapping_mul(lines) / 480,
            };
            output[to..to + 2].copy_from_slice(&(scaled as u16).to_le_bytes());
        }
    }
    answer
}

pub trait FaceTracker {
    /// Follows `areas` in `picture`; false when the service refuses (0x10663d0).
    fn track_faces(&mut self, picture: &TrackedPicture, areas: &TransitionAreas, work: &TrackingWork) -> bool;
}

/// 0xeecf78.
pub fn track_faces(memory: &mut impl Memory, tracker: &mut impl FaceTracker, areas: &AreaList, picture: &TrackedPicture, work: &TrackingWork) -> Status {
    if memory.read_u32(RUNNING) == 0 {
        return Err(Refusal::WrongState);
    }
    let areas = scaled_answer(areas, picture.size);
    for (index, word) in picture.words().into_iter().enumerate() {
        memory.write_u32(TRACKED_PICTURE.plus(4 * index as u16), word);
    }
    if tracker.track_faces(picture, &areas, work) { Ok(()) } else { Err(Refusal::PipelineRefused) }
}
