//! Grey bars that are sharp while the focus stands at one declared place. Live view, the sensor's samples and the finished
//! photo show them with the same blur, and the statistics block's contrast is computed from the live picture.

use super::lens::Place;
use crate::machine::TICKS_PER_MS;
use fujimod_emulator_devices::checkpoint::Checkpoint;
use fujimod_emulator_devices::{Cx, Device};
use fujimod_emulator_exr2_plan::{Model, Plan, WireKind};
use fujimod_emulator_imaging::exr2_isp::contrast::Arithmetic;
use fujimod_emulator_imaging::scene::clocked::ClockedFrames;
use fujimod_emulator_imaging::scene::frames::Pixels;
use fujimod_emulator_imaging::scene::optics::{Options as Optics, Position};
use fujimod_emulator_imaging::scene::{Frame, FramePhases, FramePixels, ImageFrames, SensorFramesHandle, StatisticsCadence};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::num::NonZeroU16;

pub(crate) const WIRE: &str = "x_mount_focus";
/// How often the live picture's blur follows a drive.
pub(crate) const PERIOD: u64 = TICKS_PER_MS / 4;

const LIVE_WIDTH: usize = 2496;
/// Pixels of the live picture.
const BAR: usize = 140;
const MOST_BLUR: u16 = 64;
/// Rows of bars, each moved against the one above it.
const BANDS: usize = 12;
const MOVED: usize = 35;
const DARK: u8 = 64;
const BRIGHT: u8 = 192;
const NEUTRAL: u8 = 128;

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(crate) struct Picture {
    sharp_at: Place,
    /// Focus steps for one more pixel of blur to each side in the live picture.
    steps_per_pixel: NonZeroU16,
}

/// The plan's names for what shows the picture.
pub(crate) struct Source { pub(crate) clock: String, pub(crate) live: String, pub(crate) edges: String, pub(crate) sensor: String, pub(crate) period: u64 }

impl Picture {
    /// Has the engine blur the live picture at each frame and compute the contrast from it.
    pub(crate) fn connect(self, plan: &mut Plan) -> Result<Source, String> {
        let (input, edges, sensor) = plan.nodes.iter().find_map(|node| match &node.model {
            Model::ImageInput { edges, sensor: Some(sensor), .. } => Some((node.name.clone(), edges.clone(), sensor.frames.clone())),
            _ => None,
        }).ok_or("the lens's picture needs the sensor input")?;
        let mut source = None;
        plan.wires.insert(WIRE.into(), WireKind::OpticalPosition);
        for node in &mut plan.nodes {
            match &mut node.model {
                Model::ExternalFrames { options, position, images, .. } => {
                    source = Some(Source { clock: node.name.clone(), live: images.clone(), edges: edges.clone(), sensor: sensor.clone(), period: options.period_ticks });
                    options.optics = Some(Optics {
                        target_position: self.sharp_at.0.into(),
                        pulses_per_radius: u32::from(self.steps_per_pixel.get()),
                        maximum_radius: MOST_BLUR.into(),
                    });
                    *position = Some(WIRE.into());
                    node.dependencies.push(input.clone());
                }
                Model::Statistics { options, .. } => options.contrast = Some(Arithmetic::SquaredHorizontalGradients { luma_bits: 12 }),
                _ => {}
            }
        }
        source.ok_or_else(|| "the lens's picture needs a live picture".into())
    }

    fn blur(self, place: Place) -> usize { (place.0.abs_diff(self.sharp_at.0) / self.steps_per_pixel).min(MOST_BLUR).into() }

    fn lines(self, place: Place, width: usize) -> Vec<Vec<u8>> {
        let radius = self.blur(place) * width / LIVE_WIDTH;
        (0..BANDS).map(|band| {
            let mut sums = vec![0u32; width + 1];
            for x in 0..width {
                let bar = (x * LIVE_WIDTH / width + band * MOVED) / BAR;
                sums[x + 1] = sums[x] + u32::from(if bar % 2 == 0 { DARK } else { BRIGHT });
            }
            (0..width).map(|x| {
                let (first, end) = (x.saturating_sub(radius), (x + radius + 1).min(width));
                ((sums[end] - sums[first]) / (end - first) as u32) as u8
            }).collect()
        }).collect()
    }

    fn show_live(self, frames: &ImageFrames) -> Result<(), String> {
        let mut frame = frames.0.lock().map_err(|_| "live picture poisoned")?;
        let layout = frame.layout;
        if layout.width != LIVE_WIDTH { return Err(format!("the live picture is {} pixels wide", layout.width)); }
        let mut bytes = vec![NEUTRAL; layout.bytes()?];
        let lines = self.lines(self.sharp_at, layout.width);
        for (y, row) in bytes.chunks_exact_mut(layout.stride).enumerate() { grey(&lines[y * BANDS / layout.height], row); }
        frame.pixels = Pixels::Packed(bytes.into());
        Ok(())
    }
}

/// `Y0, Y1, Cb, Cr`.
fn grey(line: &[u8], row: &mut [u8]) {
    for (pixels, bytes) in line.chunks_exact(2).zip(row.chunks_exact_mut(4)) { bytes.copy_from_slice(&[pixels[0], pixels[1], NEUTRAL, NEUTRAL]); }
}

/// The live picture's clock, one tick behind the sensor's frame. Stock waits for its frames with the sensor stopped too.
pub(crate) struct InPhase { frames: ClockedFrames, sensor: FramePhases, period: u64, phase: Option<u64> }

impl InPhase {
    pub(crate) fn new(frames: Box<dyn Device>, sensor: FramePhases, period: u64) -> Result<Self, String> {
        let frames = *(frames as Box<dyn std::any::Any>).downcast::<ClockedFrames>().map_err(|_| "the live picture has another clock")?;
        Ok(Self { frames, sensor, period, phase: None })
    }

    /// Where in the period the sensor's last frame began, if the live picture is not there yet.
    fn moved(&self) -> Option<u64> {
        let edge = self.sensor.lock().ok()?[0]?;
        Some(edge.tick % self.period).filter(|phase| self.phase != Some(*phase))
    }

    fn follow(&mut self, now: u64) -> Result<(), String> {
        let Some(phase) = self.moved() else { return Ok(()) };
        self.phase = Some(phase);
        // A shorter period pulls the next frame forward, the longer one leaves it there.
        for period in [1, self.period] { self.frames.configure(period, StatisticsCadence::EveryNth { frames: 1 }, now)?; }
        Ok(())
    }
}

impl Device for InPhase {
    fn name(&self) -> &'static str { "x-mount-live-picture" }
    fn read(&mut self, cx: &mut Cx<'_>, address: u64, width: u8) -> u64 { self.frames.read(cx, address, width) }
    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) { self.frames.write(cx, address, width, value); }
    fn next_deadline(&self, now: u64) -> Option<u64> { self.moved().map(|_| now).into_iter().chain(self.frames.next_deadline(now)).min() }
    fn advance(&mut self, cx: &mut Cx<'_>) {
        if let Err(error) = self.follow(cx.now()) { return cx.fail(error); }
        self.frames.advance(cx);
    }
    fn checkpoint(&self) -> Result<Checkpoint, String> { Ok(Checkpoint::encode(self.name(), &self.phase)?.with_children(vec![self.frames.checkpoint()?])) }
    fn validate_checkpoint(&self, saved: &Checkpoint) -> Result<(), String> {
        saved.decode::<Option<u64>>(self.name())?;
        let [frames] = saved.children() else { return Err("invalid live picture checkpoint".into()) };
        self.frames.validate_checkpoint(frames)
    }
    fn restore_checkpoint(&mut self, saved: &Checkpoint) -> Result<(), String> {
        self.validate_checkpoint(saved)?;
        self.frames.restore_checkpoint(&saved.children()[0])?;
        self.phase = saved.decode(self.name())?;
        Ok(())
    }
    fn fingerprint(&self) -> Result<Value, String> { Ok(json!({"frames": self.frames.fingerprint()?, "phase": self.phase})) }
}

#[derive(Clone)]
pub(crate) struct Seen { picture: Picture, focus: Position }

impl Seen {
    pub(crate) fn new(picture: Picture, focus: Position) -> Self { Self { picture, focus } }

    fn place(&self) -> Place { Place(self.focus.value() as i16) }

    pub(crate) fn photo(&self, width: usize, height: usize) -> Photo { Photo { lines: self.picture.lines(self.place(), width), height } }
}

pub(crate) struct Photo { lines: Vec<Vec<u8>>, height: usize }
impl Photo {
    pub(crate) fn row(&self, y: usize, row: &mut [u8]) { grey(&self.lines[y * BANDS / self.height], row); }
}

pub(crate) struct PictureOutput { seen: Seen, sensor: SensorFramesHandle }

impl PictureOutput {
    pub(crate) fn new(seen: Seen, live: &ImageFrames, sensor: SensorFramesHandle) -> Result<Self, String> {
        seen.picture.show_live(live)?;
        Ok(Self { seen, sensor })
    }

    pub(crate) fn follow(&self, place: Place) { self.seen.focus.publish(place.0.into()); }

    /// Every colour's photosites get the same samples, of 12 bits.
    pub(crate) fn expose(&self) -> Result<(), String> {
        let mut sensor = self.sensor.lock().map_err(|_| "sensor frame poisoned")?;
        let (width, height) = (sensor.current.width, sensor.current.height);
        let lines: Vec<Vec<u16>> = self.seen.picture.lines(self.seen.place(), width).into_iter().map(|line| line.into_iter().map(|level| u16::from(level) << 4).collect()).collect();
        let samples = (0..height).flat_map(|y| &lines[y * BANDS / height]).copied().collect();
        sensor.set_frame(Frame::new(width, height, FramePixels::Raw16(samples))?);
        Ok(())
    }
}
