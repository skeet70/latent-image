//! A synthetic contrast: every cell of the statistics block's first output, `0xfff18500`, holds one number that is highest at a
//! declared focus place.

use super::lens::Place;
use crate::machine::TICKS_PER_MS;
use fujimod_emulator_imaging::scene::{StatisticsFrames, StatisticsSpan, frames::StatisticsFrame};
use serde::{Deserialize, Serialize};
use std::num::{NonZeroU16, NonZeroU32};
use std::sync::{Arc, Mutex};

pub(crate) const PERIOD: u64 = TICKS_PER_MS;
const DESTINATION: usize = 0;
/// Two planes of 16 by 16 words.
const CELLS: usize = 2 * 16 * 16;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Contrast {
    peak: Place,
    /// Steps from the peak at which the number is half as high.
    half_at: NonZeroU16,
    height: NonZeroU32,
    /// The number far from the peak.
    floor: u32,
}

impl Contrast {
    fn at(self, place: Place) -> u32 {
        let [distance, half] = [u64::from(place.0.abs_diff(self.peak.0)), u64::from(self.half_at.get())].map(|steps| steps * steps);
        self.floor.saturating_add((u64::from(self.height.get()) * half / (half + distance)) as u32)
    }
}

pub(crate) struct ContrastOutput { contrast: Contrast, frame: Arc<Mutex<StatisticsFrame>> }

impl ContrastOutput {
    pub(crate) fn new(contrast: Contrast, frames: &StatisticsFrames) -> Self { Self { contrast, frame: frames.0.clone() } }

    pub(crate) fn show(&self, place: Place) -> Result<(), String> {
        let bytes = self.contrast.at(place).to_le_bytes().repeat(CELLS);
        let mut frame = self.frame.lock().map_err(|_| "statistics frame poisoned")?;
        match frame.spans.iter_mut().find(|span| span.destination == DESTINATION) {
            Some(span) => span.bytes = bytes,
            None => frame.spans.push(StatisticsSpan { destination: DESTINATION, offset: 0, bytes }),
        }
        Ok(())
    }
}
