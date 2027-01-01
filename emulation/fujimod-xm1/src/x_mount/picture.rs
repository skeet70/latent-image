//! Grey bars that are sharp while the focus stands at one declared place. Live view, the sensor's samples and the finished
//! photo show them with the same blur, and the statistics block's contrast is computed from the live picture.

use super::exposure::Scenery;
use super::lens::Place;
use super::mosaic::BlackLevel;
use super::profile::ApertureValue;
use crate::machine::TICKS_PER_MS;
use fujimod_emulator_devices::checkpoint::Checkpoint;
use fujimod_emulator_devices::{Cx, Device};
use fujimod_emulator_exr2_plan::{Model, Plan, WireKind};
use fujimod_emulator_imaging::exr2_isp::contrast::Arithmetic;
use fujimod_emulator_imaging::scene::clocked::ClockedFrames;
use fujimod_emulator_imaging::scene::frames::Pixels;
use fujimod_emulator_imaging::scene::optics::{Options as Optics, Position};
use fujimod_emulator_imaging::scene::{Frame, FramePhases, FramePixels, ImageFrames, SensorFramesHandle, StatisticsCadence, StatisticsFrames};
use fujimod_emulator_imaging::timing::FramePeriod;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::num::NonZeroU16;
use std::sync::Arc;

pub(crate) const WIRE: &str = "x_mount_focus";
pub(crate) const PERIOD_WIRE: &str = "x_mount_frame_period";
/// How often the live picture's blur follows a drive.
pub(crate) const PERIOD: u64 = TICKS_PER_MS / 4;

const LIVE_WIDTH: usize = 2496;
const SENSOR_PER_LIVE: usize = 2;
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
pub(crate) struct Source { pub(crate) input: String, pub(crate) clock: String, pub(crate) live: String, pub(crate) statistics: String, pub(crate) block: String, pub(crate) edges: String, pub(crate) sensor: String, pub(crate) period: u64, pub(crate) black: BlackLevel }

impl Picture {
    /// Has the engine blur the live picture at each frame and compute the contrast from it.
    pub(crate) fn connect(self, plan: &mut Plan, stock_sets_the_frames: bool) -> Result<Source, String> {
        let (input, edges, sensor, black) = plan.nodes.iter_mut().find_map(|node| match &mut node.model {
            Model::ImageInput { edges, sensor: Some(sensor), frame_period, .. } => {
                if stock_sets_the_frames { *frame_period = Some(PERIOD_WIRE.into()); }
                Some((node.name.clone(), edges.clone(), sensor.frames.clone(), sensor.options["black"].as_u64()))
            }
            _ => None,
        }).ok_or("the lens's picture needs the sensor input")?;
        let black = if stock_sets_the_frames {
            plan.wires.insert(PERIOD_WIRE.into(), WireKind::FramePeriod);
            BlackLevel::from_sensor(black.ok_or("the scene needs the sensor's black level")?)?
        } else { BlackLevel::default() };
        let mut source = None;
        let block = plan.nodes.iter().find(|node| matches!(node.model, Model::Statistics { .. })).map(|node| node.name.clone()).ok_or("the lens's picture needs the statistics block")?;
        plan.wires.insert(WIRE.into(), WireKind::OpticalPosition);
        for node in &mut plan.nodes {
            match &mut node.model {
                Model::ExternalFrames { options, position, images, statistics, .. } => {
                    source = Some(Source { input: input.clone(), clock: node.name.clone(), live: images.clone(), statistics: statistics.clone(), block: block.clone(), edges: edges.clone(), sensor: sensor.clone(), period: options.period_ticks, black });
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
pub(crate) struct InPhase { frames: ClockedFrames, sensor: FramePhases, period: u64, follower: Option<Follower>, followed: Option<Followed> }

/// A scene that changes with the sensor's frames, at the period stock sets.
pub(crate) struct Follower { pub(crate) scenery: Arc<Scenery>, pub(crate) period: FramePeriod, pub(crate) images: ImageFrames, pub(crate) statistics: StatisticsFrames, pub(crate) black: BlackLevel }

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Followed { Phase(u64), Frame(u64) }

impl InPhase {
    pub(crate) fn new(frames: Box<dyn Device>, sensor: FramePhases, period: u64, follower: Option<Follower>) -> Result<Self, String> {
        let frames = *(frames as Box<dyn std::any::Any>).downcast::<ClockedFrames>().map_err(|_| "the live picture has another clock")?;
        Ok(Self { frames, sensor, period, follower, followed: None })
    }

    /// The sensor's last frame, or where in the fixed period it began, if the live picture has not followed it yet.
    fn moved(&self) -> Option<Followed> {
        let edge = self.sensor.lock().ok()?[0]?;
        let last = if self.follower.is_some() { Followed::Frame(edge.index) } else { Followed::Phase(edge.tick % self.period) };
        Some(last).filter(|last| self.followed != Some(*last))
    }

    fn follow(&mut self, now: u64) -> Result<(), String> {
        let Some(last) = self.moved() else { return Ok(()) };
        self.followed = Some(last);
        let mut period = self.period;
        if let Some(follower) = &self.follower {
            follower.scenery.next_frame(now, &follower.images, &follower.statistics, follower.black)?;
            period = match *follower.period.lock().map_err(|_| "the sensor's period is poisoned")? { 0 => period, set => set };
        }
        // A shorter period pulls the next frame forward, the longer one leaves it there.
        for period in [1, period] { self.frames.configure(period, StatisticsCadence::EveryNth { frames: 1 }, now)?; }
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
    fn checkpoint(&self) -> Result<Checkpoint, String> { Ok(Checkpoint::encode(self.name(), &self.followed)?.with_children(vec![self.frames.checkpoint()?])) }
    fn validate_checkpoint(&self, saved: &Checkpoint) -> Result<(), String> {
        saved.decode::<Option<Followed>>(self.name())?;
        let [frames] = saved.children() else { return Err("invalid live picture checkpoint".into()) };
        self.frames.validate_checkpoint(frames)
    }
    fn restore_checkpoint(&mut self, saved: &Checkpoint) -> Result<(), String> {
        self.validate_checkpoint(saved)?;
        self.frames.restore_checkpoint(&saved.children()[0])?;
        self.followed = saved.decode(self.name())?;
        Ok(())
    }
    fn fingerprint(&self) -> Result<Value, String> { Ok(json!({"frames": self.frames.fingerprint()?, "followed": self.followed})) }
}

#[derive(Clone)]
pub(crate) struct Seen { picture: Picture, focus: Position, scenery: Option<Arc<Scenery>> }

impl Seen {
    pub(crate) fn new(picture: Picture, focus: Position, scenery: Option<Arc<Scenery>>) -> Self { Self { picture, focus, scenery } }

    pub(crate) fn place(&self) -> Place { Place(self.focus.value() as i16) }
    pub(crate) fn scenery(&self) -> Option<&Arc<Scenery>> { self.scenery.as_ref() }

    /// In photosites.
    pub(crate) fn still_blur(&self) -> usize { self.picture.blur(self.place()) * SENSOR_PER_LIVE }

    /// None when the camera's own development has to make it from the sensor's samples.
    pub(crate) fn photo(&self, width: usize, height: usize) -> Option<Photo> {
        self.scenery.is_none().then(|| Photo { lines: self.picture.lines(self.place(), width), height })
    }
}

pub(crate) struct Photo { lines: Vec<Vec<u8>>, height: usize }
impl Photo {
    pub(crate) fn row(&self, y: usize, row: &mut [u8]) { grey(&self.lines[y * BANDS / self.height], row); }
}

pub(crate) struct PictureOutput { seen: Seen, sensor: SensorFramesHandle }

impl PictureOutput {
    pub(crate) fn new(seen: Seen, live: &ImageFrames, sensor: SensorFramesHandle) -> Result<Self, String> {
        if seen.scenery.is_none() { seen.picture.show_live(live)?; }
        Ok(Self { seen, sensor })
    }

    pub(crate) fn scenery(&self) -> Option<&Scenery> { self.seen.scenery.as_deref() }

    pub(crate) fn follow(&self, place: Place, aperture: Option<ApertureValue>) -> Result<(), String> {
        self.seen.focus.publish(place.0.into());
        if let (Some(scenery), Some(aperture)) = (self.scenery(), aperture) { scenery.open_to(aperture)?; }
        Ok(())
    }

    /// Every colour's photosites get the same samples, of 12 bits.
    pub(crate) fn expose(&self) -> Result<(), String> {
        if self.seen.scenery.is_some() { return Ok(()); }
        let mut sensor = self.sensor.lock().map_err(|_| "sensor frame poisoned")?;
        let (width, height) = (sensor.current.width, sensor.current.height);
        let lines: Vec<Vec<u16>> = self.seen.picture.lines(self.seen.place(), width).into_iter().map(|line| line.into_iter().map(|level| u16::from(level) << 4).collect()).collect();
        let samples = (0..height).flat_map(|y| &lines[y * BANDS / height]).copied().collect();
        sensor.set_frame(Frame::new(width, height, FramePixels::Raw16(samples))?);
        Ok(())
    }
}
