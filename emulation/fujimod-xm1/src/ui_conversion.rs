//! The retained engine's declared UI conversion and scene scaler at FFF47000
//! (`emulator/image_parameter_devices.py`, `native/src/raster.rs`,
//! `native/src/scene_device.rs`, `native/src/scene_scaler.rs`). A selector-one
//! generation started by command 3 is one YYCbCr-to-ABGR job. A selector-zero
//! generation started by command 1, which SR+ programs from `0x00ef2bc4`, is one
//! nearest-sample copy of 16-bit units under a centered positive-diagonal Q16
//! transform (`xm1-150-declared-scene-opaque16-nearest-unmeasured`). Each
//! completes one tick later with IRQ 67. Both are declared contracts, not
//! measured silicon behaviour.

use fujimod_emulator_devices::bus::InterruptLine;
use fujimod_emulator_devices::{Cx, Device};
use fujimod_emulator_exr2_plan::Adapter;
use fujimod_emulator_devices::graph::Mapping;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const IMPLEMENTATION: &str = "xm1-declared-ui-conversion";
const BASE: u64 = 0xfff4_7000;
const WINDOW_BYTES: u64 = 0x84;
const MAX_OUTPUT_BYTES: usize = 64 << 20;

const CONTROL: u64 = 0x00;
const COMMAND: u64 = 0x04;
const SELECTOR: u64 = 0x08;
const SOURCE: u64 = 0x10;
const SOURCE_STRIDE: u64 = 0x14;
const SOURCE_GEOMETRY: u64 = 0x18;
const DESTINATION: u64 = 0x20;
const DESTINATION_STRIDE: u64 = 0x24;
const DESTINATION_GEOMETRY: u64 = 0x28;
const WINDOW: u64 = 0x2c;
const AFFINE_FIRST: u64 = 0x40;
const AFFINE_LAST: u64 = 0x64;
const AUXILIARY: u64 = 0x70;
const STATUS: u64 = 0x74;
const ACKNOWLEDGE: u64 = 0x78;
const MASK: u64 = 0x7c;
const ALPHA: u64 = 0x80;

const START: u64 = 3;
const SOFTWARE_BLOCK_32: u32 = 1;
const COMPLETION_MASK: u32 = 0x1301;
const OPAQUE: u32 = 255;
const SUCCESS: u64 = 1;

const SCENE_START: u64 = 1;
const SCENE_SELECTOR: u32 = 0;
const SCENE_MASK: u32 = 0x1001;
/// The scene generation's descriptor words in `scene_scaler.rs` order.
const SCENE_WORDS: [u64; 17] = [
    SOURCE, SOURCE_STRIDE, SOURCE_GEOMETRY, DESTINATION, DESTINATION_STRIDE, DESTINATION_GEOMETRY, WINDOW,
    0x40, 0x44, 0x48, 0x4c, 0x50, 0x54, 0x58, 0x5c, 0x60, 0x64,
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    #[default]
    Idle,
    Programming,
    Active,
    CompletedLatched,
    Acknowledged,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Options {
    irq: InterruptLine,
    ram_bytes: u64,
}

/// One conversion's checked extents, in physical DRAM offsets and pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Conversion {
    source: u64,
    destination: u64,
    width: usize,
    height: usize,
    stride: usize,
}

impl Conversion {
    fn run(self, cx: &mut Cx<'_>) -> Result<(), String> {
        let pitch = 2 * self.stride;
        let mut output = vec![0u8; 4 * self.width * self.height];
        let mut row = vec![0u8; 2 * self.width];
        for (index, line) in output.chunks_exact_mut(4 * self.width).enumerate() {
            cx.ram_read(self.source + (index * pitch) as u64, &mut row)?;
            convert_row(&row, line);
        }
        cx.ram_write(self.destination, &output)
    }
}

/// A 16-bit-unit raster: DRAM offset, row stride and extent in units.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Raster {
    address: u64,
    stride: usize,
    width: usize,
    height: usize,
}

impl Raster {
    fn parse(address: u32, stride: u32, geometry: u32) -> Result<Self, String> {
        let (width, height) = ((geometry & 0xffff) as usize, (geometry >> 16) as usize);
        if !(0x4000..0x2000_0000).contains(&address) || address % 16 != 0 || geometry & !0x1fff_1fff != 0
            || width == 0 || height == 0 || width % 8 != 0 || (stride as usize) < width || stride >= 0x8000 || stride % 8 != 0
        {
            return Err("scene raster requires a 16-aligned DRAM address, 8-aligned 13-bit geometry and a bounded stride".into());
        }
        Ok(Self { address: u64::from(address), stride: stride as usize, width, height })
    }

    fn bytes(self) -> usize {
        2 * (self.stride * (self.height - 1) + self.width)
    }

    fn end(self) -> u64 {
        self.address + self.bytes() as u64
    }

    fn center(self, word: u32) -> Result<(i64, i64), String> {
        let (x, y) = ((word & 0xffff) as usize, (word >> 16) as usize);
        if word & !0x1fff_1fff != 0 || x >= self.width || y >= self.height {
            return Err("scene center lies outside its raster".into());
        }
        Ok((x as i64, y as i64))
    }
}

/// One scene scaling: destination unit `(x, y)` takes the source unit nearest
/// `source_center + (destination - destination_center) * scale / 0x10000`, clamped to the source edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct ScenePlan {
    source: Raster,
    destination: Raster,
    source_center: (i64, i64),
    destination_center: (i64, i64),
    horizontal_scale: i64,
    vertical_scale: i64,
}

impl ScenePlan {
    fn new(words: [u32; 17], ram_bytes: u64) -> Result<Self, String> {
        if words[6] != 0 || [8, 9, 10, 11, 13, 14].into_iter().any(|index| words[index] != 0)
            || !(1..0x20000).contains(&words[7]) || !(1..0x20000).contains(&words[12])
        {
            return Err("scene scaling admits positive diagonal Q16 rates with zero window and cross terms".into());
        }
        let source = Raster::parse(words[0], words[1], words[2])?;
        let destination = Raster::parse(words[3], words[4], words[5])?;
        if destination.bytes() > MAX_OUTPUT_BYTES {
            return Err("scene output exceeds the declared 64 MiB limit".into());
        }
        if source.end() > ram_bytes || destination.end() > ram_bytes
            || source.address < destination.end() && destination.address < source.end()
        {
            return Err("scene source and destination must be disjoint DRAM spans".into());
        }
        Ok(Self {
            source,
            destination,
            source_center: source.center(words[15])?,
            destination_center: destination.center(words[16])?,
            horizontal_scale: i64::from(words[12]),
            vertical_scale: i64::from(words[7]),
        })
    }

    /// Fills `destination`, the destination span, from `source`, the source span; row padding is unchanged.
    fn raster(&self, source: &[u8], destination: &mut [u8]) {
        let sample = |coordinate: usize, origin: i64, target: i64, scale: i64, length: usize| {
            let fixed = (origin << 16) + (coordinate as i64 - target) * scale;
            ((fixed + 0x8000).div_euclid(0x10000)).clamp(0, length as i64 - 1) as usize
        };
        for y in 0..self.destination.height {
            let source_y = sample(y, self.source_center.1, self.destination_center.1, self.vertical_scale, self.source.height);
            for x in 0..self.destination.width {
                let source_x = sample(x, self.source_center.0, self.destination_center.0, self.horizontal_scale, self.source.width);
                let from = 2 * (source_y * self.source.stride + source_x);
                let to = 2 * (y * self.destination.stride + x);
                destination[to..to + 2].copy_from_slice(&source[from..from + 2]);
            }
        }
    }

    fn run(self, cx: &mut Cx<'_>) -> Result<(), String> {
        let mut source = vec![0u8; self.source.bytes()];
        let mut destination = vec![0u8; self.destination.bytes()];
        cx.ram_read(self.source.address, &mut source)?;
        cx.ram_read(self.destination.address, &mut destination)?;
        self.raster(&source, &mut destination);
        cx.ram_write(self.destination.address, &destination)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Work {
    Convert(Conversion),
    Scale(ScenePlan),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Job {
    work: Work,
    core: usize,
    due: u64,
}

pub struct UiConversion {
    irq: InterruptLine,
    ram_bytes: u64,
    phase: Phase,
    reset_seen: bool,
    programming: BTreeMap<u64, u32>,
    job: Option<Job>,
}

impl UiConversion {
    fn new(options: Options) -> Result<Self, String> {
        if options.ram_bytes == 0 {
            return Err("declared UI conversion requires DRAM".into());
        }
        Ok(Self { irq: options.irq, ram_bytes: options.ram_bytes, phase: Phase::Idle, reset_seen: false, programming: BTreeMap::new(), job: None })
    }

    fn field(&self, register: u64) -> Result<u32, String> {
        self.programming.get(&register).copied().ok_or_else(|| format!("register {register:#x} is not programmed"))
    }

    /// Whether the open generation selected scene scaling.
    fn scene(&self) -> bool {
        self.programming.get(&SELECTOR) == Some(&SCENE_SELECTOR)
    }

    /// Checks one complete conversion generation against the contract.
    fn conversion(&self) -> Result<Work, String> {
        let exact = [(SELECTOR, SOFTWARE_BLOCK_32), (WINDOW, 0), (AUXILIARY, 0), (MASK, COMPLETION_MASK), (ALPHA, OPAQUE)];
        for (register, value) in exact {
            if self.field(register)? != value {
                return Err(format!("register {register:#x} differs from its declared value"));
            }
        }
        let address = |register| {
            let value = u64::from(self.field(register)?);
            if value % 16 != 0 {
                return Err("UI physical address must be 16-aligned".to_owned());
            }
            Ok(value)
        };
        let stride = |register| {
            let value = self.field(register)? as usize;
            if value == 0 || value >= 1 << 15 || value % 16 != 0 {
                return Err("UI pixel stride must be positive, 16-aligned and 15-bit".to_owned());
            }
            Ok(value)
        };
        let geometry = |register| {
            let word = self.field(register)?;
            let (width, height) = ((word & 0xffff) as usize, (word >> 16) as usize);
            if width == 0 || width >= 1 << 13 || width % 16 != 0 || height == 0 || height >= 1 << 13 || height % 8 != 0 {
                return Err("UI geometry requires 13-bit positive 16/8-aligned dimensions".to_owned());
            }
            Ok((width, height))
        };
        let (source, destination) = (address(SOURCE)?, address(DESTINATION)?);
        let (width, height) = geometry(SOURCE_GEOMETRY)?;
        let source_stride = stride(SOURCE_STRIDE)?;
        if geometry(DESTINATION_GEOMETRY)? != (width, height) || stride(DESTINATION_STRIDE)? != width || source_stride < width {
            return Err("UI conversion requires identity geometry and bounded row strides".into());
        }
        let source_bytes = (2 * source_stride * (height - 1) + 2 * width) as u64;
        let destination_bytes = 4 * width * height;
        if destination_bytes > MAX_OUTPUT_BYTES {
            return Err("UI output exceeds the declared 64 MiB limit".into());
        }
        let destination_end = destination + destination_bytes as u64;
        let source_end = source + source_bytes;
        if source_end > self.ram_bytes || destination_end > self.ram_bytes {
            return Err("UI conversion extents must lie in physical DRAM".into());
        }
        if source < destination_end && destination < source_end {
            return Err("UI conversion source and destination must be disjoint".into());
        }
        Ok(Work::Convert(Conversion { source, destination, width, height, stride: source_stride }))
    }

    /// Checks one complete scene generation against the contract.
    fn scaling(&self) -> Result<Work, String> {
        if !self.scene() || self.field(AUXILIARY)? != 0 || self.field(ACKNOWLEDGE)? != SCENE_MASK || self.field(MASK)? != SCENE_MASK {
            return Err("scene start requires selector zero, zero auxiliary flags, the 0x1001 clear and mask".into());
        }
        let mut words = [0; 17];
        for (word, register) in words.iter_mut().zip(SCENE_WORDS) {
            *word = self.field(register)?;
        }
        ScenePlan::new(words, self.ram_bytes).map(Work::Scale)
    }

    fn complete(&mut self, cx: &mut Cx<'_>) {
        let Some(job) = self.job.filter(|job| self.phase == Phase::Active && cx.now() >= job.due) else {
            return;
        };
        let published = match job.work {
            Work::Convert(conversion) => conversion.run(cx),
            Work::Scale(plan) => plan.run(cx),
        };
        if let Err(error) = published {
            cx.fail(error);
            return;
        }
        self.job = None;
        self.phase = Phase::CompletedLatched;
        let raised = match self.irq {
            InterruptLine::Core { core, line } => cx.raise_irq(core, line),
            InterruptLine::Shared(line) => {
                cx.set_irq(line, true);
                Ok(())
            }
        };
        if let Err(error) = raised {
            cx.fail(error);
        }
    }
}

/// Stock CPU-fallback coefficients, signed division toward zero, `[255, B, G, R]` bytes.
fn convert_row(source: &[u8], output: &mut [u8]) {
    for (pair, pixels) in source.chunks_exact(4).zip(output.chunks_exact_mut(8)) {
        let u = i32::from(pair[2]) - 128;
        let v = i32::from(pair[3]) - 128;
        let blue = 177_200 * u;
        let green = -34_414 * u - 71_414 * v;
        let red = 140_200 * v;
        for (luma, pixel) in [pair[0], pair[1]].into_iter().zip(pixels.chunks_exact_mut(4)) {
            let y = 100_000 * i32::from(luma);
            pixel[0] = 255;
            pixel[1] = ((y + blue) / 100_000).clamp(0, 255) as u8;
            pixel[2] = ((y + green) / 100_000).clamp(0, 255) as u8;
            pixel[3] = ((y + red) / 100_000).clamp(0, 255) as u8;
        }
    }
}

impl Device for UiConversion {
    fujimod_emulator_devices::checkpoint_fields!(phase: Phase, reset_seen: bool, programming: BTreeMap<u64, u32>, job: Option<Job>);

    fn fingerprint(&self) -> Result<serde_json::Value, String> {
        serde_json::to_value((self.phase, self.reset_seen, &self.programming, self.job)).map_err(|e| e.to_string())
    }

    fn name(&self) -> &'static str {
        "xm1-declared-ui-conversion"
    }

    fn read(&mut self, cx: &mut Cx<'_>, address: u64, size: u8) -> u64 {
        self.advance(cx);
        let register = address.wrapping_sub(BASE);
        if size == 4 && self.scene() && matches!(register, STATUS | ACKNOWLEDGE) {
            return u64::from(self.phase == Phase::CompletedLatched);
        }
        if size != 4 || register != STATUS || self.phase != Phase::CompletedLatched {
            cx.unsupported("declared UI conversion status is readable only after completion");
            return 0;
        }
        SUCCESS
    }

    fn write(&mut self, cx: &mut Cx<'_>, address: u64, size: u8, value: u64) {
        self.advance(cx);
        let register = address.wrapping_sub(BASE);
        if size != 4 || register > ALPHA || value > u64::from(u32::MAX) {
            cx.unsupported("declared UI conversion takes aligned 32-bit words");
            return;
        }
        let value32 = value as u32;
        if self.phase == Phase::Active {
            cx.fail("declared UI conversion: active programming cannot change");
            return;
        }
        match register {
            CONTROL => {
                let masked = self.programming.get(&MASK).copied().unwrap_or(0) == 0;
                if value != 0 || !(self.phase == Phase::Idle || self.phase == Phase::Acknowledged && (masked || self.scene())) {
                    cx.fail("declared UI conversion: reset requires idle or acknowledged mask-zero cleanup");
                    return;
                }
                *self = Self { irq: self.irq, ram_bytes: self.ram_bytes, phase: Phase::Idle, reset_seen: true, programming: BTreeMap::new(), job: None };
            }
            COMMAND => {
                let work = match value {
                    START if self.phase == Phase::Programming => self.conversion(),
                    SCENE_START if self.phase == Phase::Programming => self.scaling(),
                    _ => {
                        cx.fail("declared UI conversion: start requires one fresh complete programming generation");
                        return;
                    }
                };
                match work {
                    Ok(work) => {
                        let job = Job { work, core: cx.cpu, due: cx.now() + 1 };
                        cx.schedule(job.due, 0);
                        self.job = Some(job);
                        self.phase = Phase::Active;
                    }
                    Err(error) => cx.fail(format!("declared UI conversion: {error}")),
                }
            }
            ACKNOWLEDGE if self.scene() => match self.phase {
                Phase::Programming if value32 == SCENE_MASK => {
                    self.programming.insert(ACKNOWLEDGE, value32);
                }
                Phase::CompletedLatched if value32 & 1 != 0 && value32 & !SCENE_MASK == 0 => self.phase = Phase::Acknowledged,
                _ => cx.fail("declared UI conversion: scene acknowledgement is outside its generation"),
            },
            ACKNOWLEDGE => {
                if value != SUCCESS || self.phase != Phase::CompletedLatched {
                    cx.fail("declared UI conversion: acknowledgement requires the completed latch");
                    return;
                }
                self.phase = Phase::Acknowledged;
            }
            _ if self.phase == Phase::Acknowledged => {
                if register != MASK || value != 0 {
                    cx.fail("declared UI conversion: acknowledged cleanup requires mask zero");
                    return;
                }
                self.programming.insert(MASK, 0);
            }
            _ if self.phase == Phase::CompletedLatched => {
                cx.fail("declared UI conversion: completed programming requires acknowledgement");
            }
            SELECTOR | SOURCE | SOURCE_STRIDE | SOURCE_GEOMETRY | DESTINATION | DESTINATION_STRIDE
            | DESTINATION_GEOMETRY | WINDOW | AUXILIARY | MASK | ALPHA => {
                if self.phase == Phase::Idle && register == MASK && value == 0 {
                    return;
                }
                if !self.reset_seen {
                    cx.fail("declared UI conversion: programming requires an idle-zero generation");
                    return;
                }
                self.programming.insert(register, value32);
                self.phase = Phase::Programming;
            }
            AFFINE_FIRST..=AFFINE_LAST if register % 4 == 0 && self.scene() => {
                self.programming.insert(register, value32);
            }
            _ => cx.unsupported("declared UI conversion: unobserved register"),
        }
    }

    fn event(&mut self, cx: &mut Cx<'_>, _token: u64) {
        self.complete(cx);
    }

    fn advance(&mut self, cx: &mut Cx<'_>) {
        self.complete(cx);
    }

    fn next_deadline(&self, now: u64) -> Option<u64> {
        self.job.filter(|_| self.phase == Phase::Active).map(|job| job.due.max(now))
    }
}

/// Builds the declared UI conversion over its FFF47000 window.
pub fn construct(name: &str, spec: &Adapter, windows: &[Mapping]) -> Result<Box<dyn Device>, String> {
    if windows.len() != 1 || windows[0].base != BASE || windows[0].size < WINDOW_BYTES {
        return Err(format!("{name} requires the FFF47000 register window"));
    }
    let options: Options = serde_json::from_value(spec.options.clone()).map_err(|e| format!("{name}: {e}"))?;
    Ok(Box::new(UiConversion::new(options)?))
}

#[cfg(test)]
mod tests {
    use super::{convert_row, ScenePlan};

    const DRAM: u64 = 0x2000_0000;

    #[test]
    fn black_and_white_pairs_convert_to_opaque_abgr() {
        let mut output = [0x55; 8];
        convert_row(&[0, 255, 128, 128], &mut output);
        assert_eq!(output, [255, 0, 0, 0, 255, 255, 255, 255]);
    }

    #[test]
    fn saturated_chroma_clamps_each_channel() {
        let mut output = [0; 8];
        convert_row(&[128, 128, 255, 0], &mut output);
        assert_eq!(output[..4], [255, 255, 175, 0]);
    }

    /// 16x8 units at stride 24 scaled into 8x4 units at stride 16.
    fn descriptor() -> [u32; 17] {
        [0x10000, 24, 0x0008_0010, 0x20000, 16, 0x0004_0008, 0, 0x1ffff, 0, 0, 0, 0, 0x1ffff, 0, 0, 0, 0]
    }

    fn input() -> Vec<u8> {
        let mut bytes = vec![0xcc; 368];
        for y in 0..8 {
            for x in 0..16 {
                let unit = (0x1234 + 100 * y + 3 * x) as u16;
                bytes[48 * y + 2 * x..48 * y + 2 * x + 2].copy_from_slice(&unit.to_le_bytes());
            }
        }
        bytes
    }

    #[test]
    fn nearest_scene_scale_keeps_sixteen_bit_units_and_row_padding() {
        let plan = ScenePlan::new(descriptor(), DRAM).unwrap();
        let mut output = vec![0xa5; 112];
        plan.raster(&input(), &mut output);
        let golden = [
            [4660u16, 4666, 4672, 4678, 4684, 4690, 4696, 4702],
            [4860, 4866, 4872, 4878, 4884, 4890, 4896, 4902],
            [5060, 5066, 5072, 5078, 5084, 5090, 5096, 5102],
            [5260, 5266, 5272, 5278, 5284, 5290, 5296, 5302],
        ];
        for (row, units) in golden.iter().enumerate() {
            for (column, unit) in units.iter().enumerate() {
                assert_eq!(output[32 * row + 2 * column..32 * row + 2 * column + 2], unit.to_le_bytes());
            }
            if row != 3 {
                assert_eq!(output[32 * row + 16..32 * row + 32], [0xa5; 16]);
            }
        }
    }

    #[test]
    fn centered_scene_scale_clamps_samples_outside_the_source() {
        let mut words = descriptor();
        words[7] = 0x10000;
        words[12] = 0x10000;
        words[16] = 0x0003_0007;
        let plan = ScenePlan::new(words, DRAM).unwrap();
        let mut output = vec![0xa5; 112];
        plan.raster(&input(), &mut output);
        for row in 0..4 {
            assert_eq!(output[32 * row..32 * row + 16], [0x34, 0x12].repeat(8));
        }
    }

    #[test]
    fn scene_descriptor_refuses_overlap_unknown_transform_and_unbounded_geometry() {
        for (index, value) in [(0, 0x10001), (3, 0x10000), (6, 1), (7, 0),
            (7, 0x20000), (8, 1), (9, 1), (10, 1), (11, 1), (12, 0), (12, 0x20000), (13, 1), (14, 1),
            (1, 8), (2, 0), (2, 0x2000_0010), (4, 7), (15, 16), (16, 8),
            (3, 0x1fff_fff0)]
        {
            let mut words = descriptor();
            words[index] = value;
            assert!(ScenePlan::new(words, DRAM).is_err(), "word {index} = {value:#x}");
        }
    }
}
