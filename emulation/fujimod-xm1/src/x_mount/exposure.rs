//! The exposure stock programs at the image input, `0xfff10000`, and what the scene looks like at it. The sensor's frames
//! then come at the raster stock sets.

use super::mosaic::{BlackLevel, Brightness, Live, Mosaic, Raster, Reference, Scene, Windows};
use super::picture::Seen;
use super::profile::ApertureValue;
use crate::machine::TICKS_PER_MS;
use fujimod_emulator_devices::checkpoint::Checkpoint;
use fujimod_emulator_devices::{Cx, Device};
use fujimod_emulator_exr2_isp_input::ImageInput;
use fujimod_emulator_exr2_isp_statistics::Block18000;
use fujimod_emulator_imaging::exr2_isp::dma::physical;
use fujimod_emulator_imaging::scene::frames::StatisticsSpan;
use fujimod_emulator_imaging::scene::{Frame, FramePixels, ImageFrames, SensorFramesHandle, StatisticsFrames};
use fujimod_emulator_imaging::timing::FramePeriod;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard};

const BASE: u64 = 0xfff1_0000;
const LINE: u64 = BASE + 0x54;
const LINES: u64 = BASE + 0x58;
const LIST_COUNT: u64 = BASE + 0x9c;
const LIST_START: u64 = BASE + 0x154;
const LIST_ADDRESS: u64 = BASE + 0x174;
const RAW_OUTPUT: u64 = BASE + 0x35c;
const LIST_BEGINS: u32 = 0x1_0001;
/// The controls of the outputs that move the first and the second curtain, each followed by its first point.
const CURTAINS: [u64; 2] = [BASE + 0xc4, BASE + 0xd8];
/// Set by stock with a new point, cleared by the block once a frame has taken it. Stock writes no point while it is set.
const PENDING: u64 = 1 << 16;
/// Less one.
const RASTER: u32 = 0x3fff;
/// Stock's generator counts at 54 MHz, `0x10032ec`.
const CLOCK_MHZ: u64 = 54;

/// Registers of the sensor by their number in the command's second byte.
const MODE: u8 = 1;
/// In `MODE`: the curtains end the exposure.
const BY_CURTAINS: u8 = 4;
const START_LINE: [u8; 2] = [6, 7];
const GAIN: [u8; 2] = [0x36, 0x37];
/// Stock turns its number into a gain by it, `0x100444c`.
const GAIN_SCALE: f64 = 4095.0;
/// The number of ISO 200 in a still (recorded in the emulator).
const ISO_200_GAIN: u16 = 712;

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq)]
pub(super) struct Exposure { seconds: f64, gain: f64 }

fn gain(number: u16) -> f64 { GAIN_SCALE / (GAIN_SCALE - f64::from(number)).max(1.0) }

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
struct Program { clocks: u32, lines: u32, start_line: u16, gain: u16, by_curtains: bool, points: [u32; 2], opened_clocks: u32 }

impl Program {
    fn store(&mut self, register: u8, value: u8) {
        if register == MODE { self.by_curtains = value & BY_CURTAINS != 0; }
        for (word, [low, high]) in [(&mut self.start_line, START_LINE), (&mut self.gain, GAIN)] {
            let [mut first, mut second] = word.to_le_bytes();
            if register == low { first = value; } else if register == high { second = value; }
            *word = u16::from_le_bytes([first, second]);
        }
    }

    /// The start line counts in pairs.
    fn exposure(self) -> Exposure {
        let clocks = if self.by_curtains { self.opened_clocks } else { self.lines.saturating_sub(2 * u32::from(self.start_line)).max(1) * self.clocks };
        Exposure { seconds: f64::from(clocks) / (CLOCK_MHZ * 1_000_000) as f64, gain: gain(self.gain) }
    }

    /// The second curtain follows the first within one frame. Longer times lose their whole frames.
    fn set_point(&mut self, curtain: usize, point: u32) {
        self.points[curtain] = (point & RASTER) * self.clocks + (point >> 16 & RASTER);
        let [first, second] = self.points;
        self.opened_clocks = (second + self.lines * self.clocks).saturating_sub(first) % (self.lines * self.clocks).max(1);
    }

    fn period(self) -> u64 { u64::from(self.clocks) * u64::from(self.lines) * TICKS_PER_MS / (CLOCK_MHZ * 1000) }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Light {
    programmed: Exposure,
    /// Of the frame that the sensor gathers, and of the one it has read out.
    gathering: Exposure,
    read_out: Exposure,
    aperture: ApertureValue,
    windows: Windows,
    shown: Option<(Brightness, Windows)>,
    frames: Vec<(u64, Exposure, Brightness)>,
    stills: Vec<(u64, Exposure, Brightness)>,
}

pub(crate) struct Scenery { mosaic: Mosaic, reference: Reference, live: Mutex<Option<Live>>, light: Mutex<Light> }

impl Scenery {
    pub(super) fn read(scene: &Scene) -> Result<Self, String> {
        Ok(Self { mosaic: scene.read()?, reference: scene.reference(), live: Mutex::default(), light: Mutex::default() })
    }

    fn light(&self) -> Result<MutexGuard<'_, Light>, String> { self.light.lock().map_err(|_| "the scene's light is poisoned".into()) }

    fn brightness(&self, exposure: Exposure, aperture: ApertureValue) -> Brightness {
        let reference = self.reference.seconds() * self.reference.iso() / 200.0 * gain(ISO_200_GAIN) * self.reference.f_number().aperture_value().transmission();
        Brightness(exposure.seconds * exposure.gain * aperture.transmission() / reference)
    }

    pub(super) fn open_to(&self, aperture: ApertureValue) -> Result<(), String> { self.light()?.aperture = aperture; Ok(()) }

    /// The sensor has read a frame out.
    pub(super) fn next_frame(&self, now: u64, images: &ImageFrames, statistics: &StatisticsFrames, black: BlackLevel) -> Result<(), String> {
        let mut light = self.light()?;
        let light = &mut *light;
        light.read_out = std::mem::replace(&mut light.gathering, light.programmed);
        let brightness = self.brightness(light.read_out, light.aperture);
        let before = light.shown.replace((brightness, light.windows));
        if before == light.shown { return Ok(()); }
        let mut live = self.live.lock().map_err(|_| "the live scene is poisoned")?;
        let mut image = images.0.lock().map_err(|_| "live picture poisoned")?;
        let live = live.get_or_insert_with(|| self.mosaic.live(image.layout));
        if before.is_none_or(|(before, _)| before != brightness) {
            light.frames.push((now, light.read_out, brightness));
            image.prepared = Some(live.developed(brightness).into());
        }
        let mut measured = statistics.0.lock().map_err(|_| "live statistics poisoned")?;
        for (destination, bytes) in [(CELL_OUTPUT, live.cells(brightness, &light.windows)), (DARK_OUTPUT, light.windows.dark_sums(black))] {
            measured.spans.retain(|span| span.destination != destination);
            measured.spans.push(StatisticsSpan { destination, offset: 0, bytes });
        }
        Ok(())
    }

    pub(super) fn receipt(&self) -> Result<Value, String> {
        let light = self.light()?;
        Ok(json!({"frames": light.frames, "stills": light.stills}))
    }
}

/// `0xfff18508` and `0xfff18518`.
const CELL_OUTPUT: usize = 2;
const DARK_OUTPUT: usize = 6;
const STATISTICS: u64 = 0xfff1_8000;

/// Tells the scene which windows stock measures.
pub(super) struct WindowTap { pub(super) inner: Block18000, scenery: Arc<Scenery> }

impl WindowTap {
    pub(super) const NAME: &str = "x-mount-statistics";
    pub(super) fn new(inner: Box<dyn Device>, scenery: Arc<Scenery>) -> Result<Self, String> {
        let inner = *(inner as Box<dyn std::any::Any>).downcast::<Block18000>().map_err(|_| "the scene needs the statistics producer")?;
        Ok(Self { inner, scenery })
    }
}

impl Device for WindowTap {
    fn name(&self) -> &'static str { Self::NAME }
    fn read(&mut self, cx: &mut Cx<'_>, address: u64, width: u8) -> u64 { self.inner.read(cx, address, width) }
    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) {
        match self.scenery.light() {
            Ok(mut light) => light.windows.store(address.wrapping_sub(STATISTICS), value as u32),
            Err(error) => return cx.fail(error),
        }
        self.inner.write(cx, address, width, value);
    }
    fn pollable(&self, address: u64, width: u8) -> bool { self.inner.pollable(address, width) }
    fn next_deadline(&self, now: u64) -> Option<u64> { self.inner.next_deadline(now) }
    fn event(&mut self, cx: &mut Cx<'_>, token: u64) { self.inner.event(cx, token); }
    fn advance(&mut self, cx: &mut Cx<'_>) { self.inner.advance(cx); }
    fn save(&self) -> Value { self.inner.save() }
    fn checkpoint(&self) -> Result<Checkpoint, String> { self.inner.checkpoint() }
    fn validate_checkpoint(&self, saved: &Checkpoint) -> Result<(), String> { self.inner.validate_checkpoint(saved) }
    fn restore_checkpoint(&mut self, saved: &Checkpoint) -> Result<(), String> { self.inner.restore_checkpoint(saved) }
    fn fingerprint(&self) -> Result<Value, String> { self.inner.fingerprint() }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct TapState { program: Program, list: u32, commands: usize, raw: bool, curtain_due: [Option<u64>; 2], still_taken: bool, taken: Option<(super::lens::Place, Brightness)> }

/// Makes the sensor's samples when a raw frame is about to be read out.
pub(super) struct SensorTap { pub(super) inner: ImageInput, seen: Seen, scenery: Arc<Scenery>, period: FramePeriod, sensor: SensorFramesHandle, black: BlackLevel, state: TapState }

impl SensorTap {
    pub(super) const NAME: &str = "x-mount-sensor";
    pub(super) fn new(inner: Box<dyn Device>, seen: Seen, scenery: Arc<Scenery>, period: FramePeriod, sensor: SensorFramesHandle, black: BlackLevel) -> Result<Self, String> {
        let inner = *(inner as Box<dyn std::any::Any>).downcast::<ImageInput>().map_err(|_| "the scene needs the image input")?;
        Ok(Self { inner, seen, scenery, period, sensor, black, state: TapState::default() })
    }

    fn observe(&mut self, cx: &mut Cx<'_>, address: u64, value: u32) -> Result<(), String> {
        let program = &mut self.state.program;
        match address {
            LINE => program.clocks = (value & RASTER) + 1,
            LINES => program.lines = (value & RASTER) + 1,
            LIST_ADDRESS => self.state.list = value,
            LIST_COUNT => self.state.commands = (value >> 16) as usize + 1,
            RAW_OUTPUT => {
                self.state.raw = value & 1 != 0;
                self.state.still_taken = false;
            }
            LIST_START if value == LIST_BEGINS => {
                let mut list = vec![0; 8 * self.state.commands];
                cx.ram_read(physical(self.state.list.into(), list.len())?, &mut list)?;
                for command in list.chunks_exact(8) { program.store(command[1], command[2]); }
            }
            _ => {
                let Some(curtain) = CURTAINS.iter().position(|control| address == control + 4) else { return Ok(()) };
                program.set_point(curtain, value);
            }
        }
        self.scenery.light()?.programmed = program.exposure();
        *self.period.lock().map_err(|_| "the sensor's period is poisoned")? = program.period();
        Ok(())
    }

    fn expose(&mut self, now: u64) -> Result<(), String> {
        let mut light = self.scenery.light()?;
        let exposure = if self.state.program.by_curtains { self.state.program.exposure() } else { light.gathering };
        let brightness = self.scenery.brightness(exposure, light.aperture);
        let place = self.seen.place();
        self.state.still_taken = true;
        light.stills.push((now, exposure, brightness));
        if self.state.taken == Some((place, brightness)) { return Ok(()); }
        self.state.taken = Some((place, brightness));
        let mut sensor = self.sensor.lock().map_err(|_| "sensor frame poisoned")?;
        let raster = Raster { width: sensor.current.width, height: sensor.current.height };
        let samples = self.scenery.mosaic.expose(raster, brightness, self.seen.still_blur(), self.black);
        sensor.set_frame(Frame::new(raster.width, raster.height, FramePixels::Raw16(samples))?);
        Ok(())
    }
}

impl Device for SensorTap {
    fn name(&self) -> &'static str { Self::NAME }
    fn read(&mut self, cx: &mut Cx<'_>, address: u64, width: u8) -> u64 { self.inner.read(cx, address, width) }
    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) {
        if let Err(error) = self.observe(cx, address, value as u32) { return cx.fail(error); }
        if let Some(curtain) = CURTAINS.iter().position(|control| address == *control) {
            self.state.curtain_due[curtain] = (value & PENDING != 0).then_some(cx.now() + self.state.program.period().max(1));
        }
        self.inner.write(cx, address, width, value);
    }
    fn pollable(&self, address: u64, width: u8) -> bool { self.inner.pollable(address, width) }
    fn next_deadline(&self, now: u64) -> Option<u64> {
        self.inner.next_deadline(now).into_iter().chain(self.state.curtain_due.into_iter().flatten()).min()
    }
    fn event(&mut self, cx: &mut Cx<'_>, token: u64) { self.inner.event(cx, token); }
    fn advance(&mut self, cx: &mut Cx<'_>) {
        let now = cx.now();
        if self.state.raw && !self.state.still_taken && self.inner.next_deadline(now).is_some_and(|due| due <= now) {
            if let Err(error) = self.expose(now) { return cx.fail(error); }
        }
        self.inner.advance(cx);
        for (address, due) in CURTAINS.into_iter().zip(&mut self.state.curtain_due) {
            if due.take_if(|due| *due <= now).is_some() {
                let value = self.inner.read(cx, address, 4);
                if value & PENDING != 0 { self.inner.write(cx, address, 4, value & !PENDING); }
            }
        }
    }
    fn save(&self) -> Value { json!({"inner": self.inner.save(), "sensor": self.state}) }
    fn checkpoint(&self) -> Result<Checkpoint, String> {
        Ok(Checkpoint::encode(self.name(), &(&self.state, &*self.scenery.light()?))?.with_children(vec![self.inner.checkpoint()?]))
    }
    fn validate_checkpoint(&self, saved: &Checkpoint) -> Result<(), String> {
        saved.decode::<(TapState, Light)>(self.name())?;
        let [inner] = saved.children() else { return Err("invalid sensor checkpoint".into()) };
        self.inner.validate_checkpoint(inner)
    }
    fn restore_checkpoint(&mut self, saved: &Checkpoint) -> Result<(), String> {
        self.validate_checkpoint(saved)?;
        self.inner.restore_checkpoint(&saved.children()[0])?;
        let (state, light) = saved.decode(self.name())?;
        self.state = state;
        *self.scenery.light()? = light;
        Ok(())
    }
    fn fingerprint(&self) -> Result<Value, String> { Ok(json!({"inner": self.inner.fingerprint()?, "sensor": self.state})) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_exposure_follows_the_lines_the_start_and_the_gain() {
        // Live view in dim light and the search for focus, as recorded.
        let mut program = Program { clocks: 1030, lines: 5242, ..Program::default() };
        for (register, value) in [(6, 14), (7, 0), (0x36, 0x09), (0x37, 0x0f)] { program.store(register, value); }
        let Exposure { seconds, gain } = program.exposure();
        assert!((seconds - 0.099_45).abs() < 1e-4 && (gain - 16.65).abs() < 0.01, "{seconds} {gain}");
        assert_eq!(program.period(), 1_199_835);
        // A still of 1/64 s, whose curtains stand in two frames, and one of 1/128 s.
        for (lines, first, second, seconds) in [(1132, 147 << 16 | 850, 1190 << 16 | 425, 1.0 / 64.0), (1062, 1190 << 16 | 2, 1041 << 16 | 356, 1.0 / 128.0)] {
            let mut program = Program { clocks: 1192, lines, by_curtains: true, ..Program::default() };
            program.set_point(0, first);
            program.set_point(1, second);
            assert!((program.exposure().seconds - seconds).abs() < 3e-5, "{}", program.exposure().seconds);
        }
        assert_eq!(Program { clocks: 1030, lines: 1011, ..Program::default() }.period(), 231_406);
    }
}
