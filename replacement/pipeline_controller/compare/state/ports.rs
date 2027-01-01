//! The port's calls out, each made to stock's own entry with stock's arguments.

use core::mem::transmute;

use xm1_pipeline_controller::face_tracking::{FaceTracker, TrackedPicture, TrackingWork};
use xm1_saclac_config::{
    compiled::{store_four, store_nine, CompiledScan},
    scan::{self, Part},
    stock::{StockCompiledScan, StockMemory, StockScanBlocks, StockScanLibrary},
};
use xm1_saclac_interface::{pipeline::FormatPayload, stock::pipeline::format_block};
use xm1_saclac_profile_geometry::{
    controller::{display::Picture, Operation},
    face_search::{SearchLevels, SearchRequest},
    geometry::{AreaQuery, GeometryStart},
    memory::{Location, Memory},
    ports::*,
    profile::{PipelineGroup, ProfileHandle, QuadGroup, Rectangle},
    stock::{
        areas::{query_bytes, TransitionAreas, AREAS, TRANSITION_AREA_BYTES},
        layout, statistics,
    },
};

use crate::record::unexpected;

#[derive(Clone, Copy)]
pub struct Ram;

impl Memory for Ram {
    fn read_u8(&self, at: Location) -> u8 { unsafe { (layout::address(at) as *const u8).read_volatile() } }
    fn read_u16(&self, at: Location) -> u16 { unsafe { (layout::address(at) as *const u16).read_volatile() } }
    fn read_u32(&self, at: Location) -> u32 { unsafe { (layout::address(at) as *const u32).read_volatile() } }
    fn write_u8(&mut self, at: Location, value: u8) { unsafe { (layout::address(at) as *mut u8).write_volatile(value) } }
    fn write_u16(&mut self, at: Location, value: u16) { unsafe { (layout::address(at) as *mut u16).write_volatile(value) } }
    fn write_u32(&mut self, at: Location, value: u32) { unsafe { (layout::address(at) as *mut u32).write_volatile(value) } }
}

/// No entry called here takes more than ten words.
fn call<const N: usize>(entry: usize, given: [u32; N]) -> u32 {
    let mut a = [0; 10];
    a[..N].copy_from_slice(&given);
    let entry: extern "C" fn(u32, u32, u32, u32, u32, u32, u32, u32, u32, u32) -> u32 = unsafe { transmute(entry) };
    entry(a[0], a[1], a[2], a[3], a[4], a[5], a[6], a[7], a[8], a[9])
}

fn at(location: Location) -> u32 { layout::address(location) as u32 }

fn halves<const N: usize>(from: Location) -> [u16; N] { core::array::from_fn(|index| Ram.read_u16(from.plus(2 * index as u16))) }

fn to<T>(value: &mut T) -> u32 { value as *mut T as u32 }

pub struct StockPorts;

impl Configuration for StockPorts {
    fn byte(&mut self, offset: ConfigOffset) -> u8 { call(0x69f8fc, [offset.0]) as u8 }
    fn halfword(&mut self, offset: ConfigOffset) -> u16 { call(0x69fec8, [offset.0]) as u16 }
    fn signed_halfword(&mut self, offset: ConfigOffset) -> i16 { call(0x69ff7c, [offset.0]) as i16 }
    fn collapse_index(&mut self, value: u32) -> u32 { call(0x746834, [value]) }
    fn transform(&mut self, value: u32, scale: u32) -> u16 { call(0x7468b8, [value, scale]) as u16 }
    fn split_index(&mut self) -> u8 { call(0x74677c, []) as u8 }
}

impl Pipeline for StockPorts {
    fn stop(&mut self, channel: PipelineChannel, stages: Stages) -> bool { call(0xd9f504, [channel.0, stages.0]) == 0 }
    fn release(&mut self, channel: PipelineChannel, stages: Stages) { call(0xd9ef3c, [channel.0, stages.0]); }
    fn settle(&mut self) { call(0xd9f0a0, []); }
    fn release_capture_hardware(&mut self) { call(0xd5d27c, []); }
    fn release_configuration_hardware(&mut self, holder: ConfigurationHolder) { call(0xd5d268, [holder.0]); }
    fn enable(&mut self, channel: PipelineChannel, stages: Stages, payloads: Location) -> bool { call(0xd9f7c0, [channel.0, stages.0, at(payloads)]) == 0 }
    fn disable(&mut self, channel: PipelineChannel, stages: Stages) -> bool { call(0xd9f7d8, [channel.0, stages.0]) == 0 }
    fn apply(&mut self, channel: PipelineChannel, stages: Stages, payloads: Location) -> bool { call(0xd9f828, [channel.0, stages.0, at(payloads)]) == 0 }
    fn configure(&mut self, channel: PipelineChannel, stages: Stages, records: Location) -> bool { call(0xd9fd54, [channel.0, stages.0, at(records)]) == 0 }
    fn restore_stages(&mut self, configuration: Location, stages: Stages) { call(0xd5e1f4, [at(configuration), stages.0]); }
    fn point_statistics(&mut self, channel: PipelineChannel, stages: Stages, destinations: &StatisticsDestinations) {
        let mut record = statistics::destination_record(destinations);
        call(0xda035c, [channel.0, stages.0, to(&mut record), 0]);
    }
    fn collect_statistics(&mut self, channel: PipelineChannel, stages: Stages, into: Location) { call(0xd9ffe8, [channel.0, stages.0 << 4, at(into)]); }
}

/// The record of 0xdaba08.
#[repr(C)]
#[derive(Default)]
struct PrimaryRecord {
    entries: u32,
    count: u16,
    offsets: [u16; 3],
    option: u32,
    windowed: u32,
    window: [u32; 4],
    scale: u32,
    offset: u32,
}

/// The record of 0xdab900.
#[repr(C)]
#[derive(Default)]
struct SecondaryRecord {
    halves: [u16; 2],
    value: u32,
    extra: u32,
    windowed: u32,
    window: [u32; 4],
    origin: u32,
}

fn sides(r: Rectangle) -> [u32; 4] { [r.top, r.left, r.width, r.height] }

impl StagePayloads for StockPorts {
    fn mode_payload(&mut self, r: &ModeRequest, into: Location) -> Stages {
        Stages(call(0xda0ab0, [r.group.0, r.index_scale as u32, r.index as u32, r.shift as u32, r.mode as u32, at(r.first), at(r.second), r.mode_byte as u32, at(into)]))
    }
    fn tertiary_payload(&mut self, group: PipelineGroup, index_scale: u8, index: u8, into: Location) -> Stages {
        Stages(call(0xda09f4, [group.0, index_scale as u32, index as u32, at(into)]))
    }
    fn set_format(&mut self, payload: &FormatPayload) -> bool { call(0xda027c, [2, 4, to(&mut Aligned(format_block(payload)))]) == 0 }
    fn quad_selection_offset(&mut self, group: PipelineGroup) -> Option<ConfigOffset> {
        let key = call(0xdabb38, [group.0, 0, to(&mut 0u32)]);
        (key != 0).then_some(ConfigOffset(key))
    }
    fn quad_gains(&mut self, group: QuadGroup, limit: i16, base_only: bool) -> [u16; 4] {
        let mut gains = Aligned([0u16; 4]);
        call(0xdab6f8, [group.0, 0, limit as u32, base_only as u32, to(&mut gains)]);
        gains.0
    }
    fn quad_area_scale(&mut self, area: u32) -> u32 { call(0xda1acc, [area]) }
    fn quad_area_limit(&mut self) -> u16 { call(0xda1af8, []) as u16 }
    fn primary_payload(&mut self, group: PipelineGroup, window: Option<PrimaryWindow>) -> Option<PrimaryPayload> {
        let mut record = PrimaryRecord::default();
        if let Some(PrimaryWindow { rectangle, offset, scale }) = window {
            (record.windowed, record.window, record.scale, record.offset) = (1, sides(rectangle), scale, offset);
        }
        (call(0xdaba08, [group.0, to(&mut record)]) == 1).then_some(PrimaryPayload {
            entries: record.entries,
            count: record.count,
            first_offset: record.offsets[0],
            second_offset: record.offsets[1],
            option: record.option,
        })
    }
    fn secondary_payload(&mut self, group: PipelineGroup, window: Option<SecondaryWindow>) -> Option<SecondaryPayload> {
        let mut record = SecondaryRecord::default();
        if let Some(SecondaryWindow { rectangle, origin }) = window {
            (record.windowed, record.window, record.origin) = (1, sides(rectangle), origin);
        }
        (call(0xdab900, [group.0, to(&mut record)]) == 1).then_some(SecondaryPayload {
            first: record.halves[0],
            second: record.halves[1],
            value: record.value,
            extra: record.extra,
        })
    }
    fn has_windowed_payload(&mut self, group: PipelineGroup) -> bool { call(0xdabbac, [group.0]) != 0 }
}

#[repr(C, align(4))]
struct Aligned<T>(T);

const SCAN_TO_CONFIGURATION: u32 = 0x1260;
const COMPILED_BEFORE_OUTPUT: [Part; 2] = [Part::Geometry, Part::Second];
const COMPILED_AFTER_OUTPUT: [Part; 14] = [
    Part::Window,
    Part::Fourth,
    Part::Fifth,
    Part::Sixth,
    Part::Eighth,
    Part::Ninth,
    Part::Tenth,
    Part::Eleventh,
    Part::Twelfth,
    Part::Pair,
    Part::Sixteenth,
    Part::Seventeenth,
    Part::Eighteenth,
    Part::Nineteenth,
];

fn scan_block(scan: u32) -> StockScanBlocks { StockScanBlocks { configuration: scan, request: scan + SCAN_TO_CONFIGURATION, memory: StockMemory } }

/// The compiled scan of the pipeline configuration at `configuration`.
fn compiled(configuration: u32) -> StockCompiledScan { StockCompiledScan { address: configuration, memory: StockMemory } }

/// The settings the port writes itself; the others are stock's setters.
fn set_scan(scan: u32, setting: ScanSetting) {
    use ScanSetting::*;
    let mut block = scan_block(scan);
    match setting {
        RateCompanion(v) => return block.set_ec(v),
        RecordProcessing(v) => return block.set_140(v),
        RecordProcessingSecond(v) => return block.set_144(v != 0),
        Channel(v) => return block.set_11a(v as u8),
        ChannelCode(v) => return block.set_13c(v),
        Dimensions(v) => return block.set_148(v),
        WhiteBalance(v) => return scan::set_window(&mut block, v),
        RecordProcessingThird(v) => return block.set_1dc(v),
        _ => {}
    }
        let (entry, value) = match setting {
            ProcessingOption(v) => (0xd783ec, v),
            OutputMode(v) => (0xd7910c, v),
            ScanOption(v) => (0xd7912c, v as u32),
            GeometryKind(v) => (0xd78af0, v),
            Toggle(v) => (0xd785e0, v),
            QueryKind(v) => (0xd78a6c, v),
            Format(v) => (0xd78a80, v),
            Code(v) => (0xd78660, v),
            QueryMode(v) => (0xd77f7c, v),
            PrimaryRecordKind(v) => (0xd77fec, v),
            SecondaryRecordKind(v) => (0xd7805c, v),
            GeometryEnabled(v) => (0xd78508, v),
            FormatCompanion(v) => (0xd78538, v),
            OffsetSum(v) => (0xd78070, v),
            OffsetSumLow(v) => {
                call(0xd786ac, [scan, 0, v as u32]);
                return;
            }
            ScanRate(v) => (0xd78db8, v),
            Limit(v) => {
                call(0xd787b8, [scan, 0, v as u32]);
                return;
            }
            Fixed(v) => (0xd785a8, v),
            LimitTenths(v) => (0xd78f80, v as u32),
            Rate(v) => (0xd78f9c, v as u32),
            Byte70(v) => (0xd78eec, v as u32),
            ProcessingLevel(v) => (0xd790f8, v),
            AreaPresent(v) => (0xd79344, v as u32),
            FirstOf(v) => (0xd792e4, v),
            Split(v) => (0xd79324, v),
            Multiple(v) => (0xd79304, v as u32),
            OutputLevel(v) => (0xd78fb8, v),
            _ => unexpected(),
        };
        call(entry, [scan, value]);
}

impl ScanConfiguration for StockPorts {
    fn set(&mut self, scan: Location, setting: ScanSetting) { set_scan(at(scan), setting) }
    fn clear_scan(&mut self, scan: Location) { scan::clear(&mut scan_block(at(scan))) }
    fn default_scan(&mut self, scan: Location) { scan_block(at(scan)).set_defaults(&mut StockScanLibrary) }
    fn channel_code(&mut self, channel: u32, codes: &'static [u16; 10]) -> u16 { call(0xd5dce8, [channel, codes.as_ptr() as u32]) as u16 }
    fn export_scan(&mut self, _: Location, _: ScanExport, _: StockData) { unexpected() }
    fn compile_scan_configuration(&mut self, output_kind: u8) {
        let mut block = scan_block(at(layout::policy::SCAN));
        for part in COMPILED_BEFORE_OUTPUT {
            scan::apply(part, &mut block, &mut StockScanLibrary);
        }
        compiled(at(layout::policy::CONFIGURATION)).set_output_kind(output_kind);
        for part in COMPILED_AFTER_OUTPUT {
            scan::apply(part, &mut block, &mut StockScanLibrary);
        }
    }
    fn apply_selection(&mut self, selection: Location, configuration: Location) {
        let mut scan = compiled(at(configuration));
        scan.set_wide_table(&halves(selection));
        scan.set_long_table(&halves(selection.plus(56)));
        store_nine(&mut scan, halves(selection.plus(100)));
        store_four(&mut scan, halves(selection.plus(118)));
    }
    fn attach_scan_configuration(&mut self, configuration: Location, stages: Stages) { call(0xd5e1d4, [at(configuration), stages.0]); }
    fn rate_code(&mut self, offset_sum: u32) -> u32 { call(0x772ff8, [offset_sum]) }
    fn limit_tenths(&mut self, limit: i16) -> u16 {
        let mut tenths = 0u16;
        call(0x10065fc, [limit as u32, to(&mut tenths)]);
        tenths
    }
    fn output_level(&mut self) -> u32 { call(0x1004618, []) }
    fn channel_count(&mut self) -> u8 { call(0x747b50, []) as u8 }
}

const fn unit_number(unit: HandlerUnit) -> u32 {
    match unit {
        HandlerUnit::First => 0,
        HandlerUnit::Second => 1,
    }
}

impl DisplayPorts for StockPorts {
    fn choose_scan_stages(&mut self, scan: Location, first: u32) { call(0xd77a48, [at(scan), first, 1]); }
    fn compile_scan(&mut self, scan: Location, configuration: Location) { call(0xd5da2c, [at(configuration), at(scan)]); }
    fn set_output_kind(&mut self, configuration: Location, kind: u8) { compiled(at(configuration)).set_output_kind(kind) }
    fn take_scan_hardware(&mut self, holder: ConfigurationHolder) { call(0xd5d244, [holder.0]); }
    fn watch_display(&mut self, handler: StockCode) -> Option<DisplayWatch> {
        let mut handle = 0;
        let taken = call(0x6c7318, [to(&mut [handler.0, 1, 2, 0]), to(&mut handle)]) == 0;
        let handle = unsafe { (&raw const handle).read_volatile() };
        taken.then_some(DisplayWatch(handle))
    }
    fn forget_display(&mut self, watch: DisplayWatch) -> bool { call(0x6c75f0, [watch.0]) == 0 }
    fn picture_completion(&self, picture: Picture) -> StockCode {
        match picture {
            Picture::First => StockCode(0xed848c),
            Picture::Second => StockCode(0xed844c),
        }
    }
    fn deliver_display_frame(&mut self, callback: StockCode, frame: &DisplayFrame) {
        call(callback.0 as usize, [0, frame.buffer.0, at(frame.description)]);
    }
}

impl SwitchPorts for StockPorts {
    fn forget_pipeline(&mut self) { call(0xd9ed60, []); }
}

impl PrimaryPorts for StockPorts {
    fn point_raw_frame(&mut self, channel: PipelineChannel, buffer: StockData, bytes: u32, record: Location) {
        call(0xda035c, [channel.0, 0x80, to(&mut [buffer.0, bytes]), at(record)]);
        call(0xda03fc, [channel.0, 0x80, at(record)]);
    }
    fn deliver_primary_frame(&mut self, callback: StockCode, frame: &PrimaryFrame) {
        call(callback.0 as usize, [0, frame.buffer.0, at(frame.size), at(frame.phase), frame.top_excess]);
    }
}

const ALIGNMENT_BLOCK_WORDS: usize = 14;

const fn ratio_code(ratio: PairRatio) -> u32 {
    match ratio {
        PairRatio::One => 0,
        PairRatio::Two => 1,
        PairRatio::Four => 2,
        PairRatio::Eight => 3,
    }
}

impl CaptureControls for StockPorts {
    fn set_filter_level(&mut self, channel: PipelineChannel, level: u8) -> bool { call(0xd9fc84, [channel.0, level as u32]) == 0 }
    fn set_pin_mode(&mut self, pin: u32, mode: u32) { call(0x741c7c, [pin, mode]); }
    fn set_line_request(&mut self, request: LineRequest) {
        let mut record = [request.line as u32 | (request.enabled as u32) << 24, request.fields as u32];
        call(0x6d0f6c, [to(&mut record)]);
    }
}

impl ChannelPorts for StockPorts {
    fn acquire(&mut self, channel: PipelineChannel, stages: Stages) -> bool { call(0xd9edac, [channel.0, stages.0]) == 0 }
    fn set_alignment(&mut self, alignment: &SensorAlignment) -> bool {
        let mut block = [0u32; ALIGNMENT_BLOCK_WORDS];
        block[3] = alignment.phase[0] as u32 | (alignment.phase[1] as u32) << 8;
        block[4..8].copy_from_slice(&[ratio_code(alignment.rows), ratio_code(alignment.columns), 1, 0]);
        call(0xda027c, [2, 2, to(&mut block)]) == 0
    }
    fn read_filter(&mut self, channel: PipelineChannel, into: Location) { call(0xd9fce8, [channel.0, at(into)]); }
    fn write_filter(&mut self, channel: PipelineChannel, from: Location) -> bool { call(0xd9fbc4, [channel.0, at(from)]) == 0 }
    fn set_filter_count(&mut self, channel: PipelineChannel, kind: u32, limit: u16) -> bool { call(0xda0320, [channel.0, to(&mut [kind, limit as u32])]) == 0 }
    fn start_stages(&mut self, channel: PipelineChannel, stages: Stages, record: Location) -> bool { call(0xd9f0b0, [channel.0, stages.0, at(record), 0]) == 0 }
    fn frame_completion(&self, operation: Operation) -> StockCode {
        match operation {
            Operation::Primary => StockCode(0xed84cc),
            Operation::Third => StockCode(0xedb25c),
            Operation::Second => StockCode(0xed826c),
            _ => unexpected(),
        }
    }
    fn deliver_third_frame(&mut self, callback: StockCode, frame: &ThirdFrame) {
        call(callback.0 as usize, [0, frame.buffer.0, frame.results.map_or(0, at), frame.quad_companion as u32]);
    }
    fn enter_critical(&mut self) -> Critical { Critical(call(0x7235d8, [])) }
    fn leave_critical(&mut self, entered: Critical) { call(0x7236b0, [entered.0]); }
    fn light_source_gains(&mut self, selector: u8, limit: i16) -> [u16; 3] {
        let mut gains = Aligned([0u16; 3]);
        call(0xef3434, [selector as u32, limit as u32, to(&mut gains)]);
        gains.0
    }
    fn default_scan_object(&mut self, scan: &mut ScanObject) { scan_block(to(scan)).set_defaults(&mut StockScanLibrary) }
    fn set_on(&mut self, scan: &mut ScanObject, setting: PolicySetting) {
        let scan = to(scan);
        match setting {
            PolicySetting::Shared(setting) => set_scan(scan, setting),
            PolicySetting::Tenths(tenths) => { call(0xd78f4c, [scan, tenths as u32]); }
            PolicySetting::TenthsFraction(fraction) => { call(0xd78f68, [scan, fraction as u32]); }
            PolicySetting::Defaults => { call(0xd79194, [scan]); }
            PolicySetting::Stages => { call(0xd77a48, [scan, 15, 1]); }
        }
    }
    fn submit_scan_object(&mut self, scan: &mut ScanObject, kind: u8) {
        let configuration = at(layout::policy::CONFIGURATION);
        call(0xd5da2c, [configuration, to(scan)]);
        let [holder, stages] = [0xd8, 0x14c].map(|offset| unsafe { scan.0.as_ptr().add(offset / 4).read_volatile() });
        compiled(configuration).set_output_kind(kind);
        call(0xd5d244, [holder]);
        call(0xd5e1d4, [configuration, stages]);
        call(0xd5e1f4, [configuration, stages]);
    }
}

/// The record of 0x6e3744.
#[repr(C)]
struct RadialRecord {
    points: [u32; 31],
    scales: [u16; 2],
    bounds: [u16; 2],
    gains: [u16; 2],
    shift: u16,
}

impl RadialGeometry for StockPorts {
    fn radial_model(&mut self, points: &[u32; 31]) -> RadialModel {
        let mut model = RadialModel::default();
        call(0x6e3b0c, [points.as_ptr() as u32, to(&mut model.0)]);
        model
    }
    fn fit_compact(&mut self, clocks: (u32, u32), model: &RadialModel, table: &mut RadialBuffer) -> bool {
        let RadialBuffer { points, scales, bounds, gains, shift } = *table;
        let mut record = RadialRecord { points, scales, bounds, gains, shift };
        let fitted = call(0x6e3744, [clocks.0, clocks.1, model.0.as_ptr() as u32, 1, to(&mut record)]) != 0;
        let RadialRecord { points, scales, bounds, gains, shift } = record;
        *table = RadialBuffer { points, scales, bounds, gains, shift };
        fitted
    }
    fn radial_bound(&mut self, clocks: (u32, u32)) -> u16 {
        let mut bound = 0u16;
        call(0x6e3488, [clocks.0, clocks.1, to(&mut bound)]);
        bound
    }
    fn radial_centre(&mut self, model: &mut RadialModel) -> u32 { call(0x6e3400, [to(&mut model.0)]) }
    fn radial_extent(&mut self, clocks: (u32, u32), centre: u32, bound: u16, gain: u16) -> u16 {
        let mut extent = 0u16;
        call(0x6e35f4, [clocks.0, clocks.1, centre, bound as u32, gain as u32, to(&mut extent)]);
        extent
    }
    fn radial_table(&mut self, clocks: (u32, u32), pair: [u32; 2], model: &RadialModel, extent: u16, scales: [u16; 2], gain: u16) -> u16 {
        let mut shift = 0u16;
        call(0x6e384c, [clocks.0, clocks.1, pair[1], pair[0], model.0.as_ptr() as u32, extent as u32, scales[0] as u32, scales[1] as u32, gain as u32, to(&mut shift)]);
        shift
    }
}

fn rectangle(entry: usize, profile: ProfileHandle) -> Rectangle {
    let mut r = [0u32; 4];
    call(entry, [profile.0, to(&mut r)]);
    Rectangle { top: r[0], left: r[1], width: r[2], height: r[3] }
}

impl Retained for StockPorts {
    fn limit_triplet(&mut self, triplet: [u16; 3]) -> [u16; 3] {
        let (mut given, mut limited) = (Aligned(triplet), Aligned([0u16; 3]));
        call(0xef4bf4, [to(&mut given), to(&mut limited), 0]);
        limited.0
    }
    fn expanded_rectangle(&mut self, profile: ProfileHandle) -> Rectangle { rectangle(0xef54fc, profile) }
    fn configured_rectangle(&mut self, profile: ProfileHandle) -> Rectangle { rectangle(0xef5190, profile) }
    fn relative_rectangle(&mut self, profile: ProfileHandle, relative: bool) -> Rectangle {
        let mut r = [0u32; 4];
        call(0xef5d44, [profile.0, relative as u32, to(&mut r)]);
        Rectangle { top: r[0], left: r[1], width: r[2], height: r[3] }
    }
    fn encode_thresholds(&mut self, first: i16, second: i16) -> u32 { call(0xef743c, [first as u32, second as u32]) }
    fn converted_decade(&mut self, selection: u32) -> i32 { call(0xef74e4, [selection]) as i32 }
    fn statistics_offset(&mut self, region: StatisticsRegion) -> u32 {
        let mut offset = 0u32;
        call(0xedae88, [region.0, to(&mut offset)]);
        offset
    }
    fn selection_limit(&mut self) -> u32 { call(0xeea014, []) }
    fn profile_factors(&mut self, selection: u32) -> [u16; 2] {
        let mut factors = Aligned([0u16; 2]);
        call(0xef4274, [selection, to(&mut factors)]);
        factors.0
    }
    fn calibration_factors(&mut self, first: u32, second: u32) -> [u16; 3] {
        let mut factors = Aligned([0u16; 3]);
        call(0xef3f04, [first, second, to(&mut factors)]);
        factors.0
    }
    fn configured_decade(&mut self, offset: u8) -> i16 { call(0xef74ac, [offset as u32]) as i16 }
    fn decode_level(&mut self, encoded: u32) -> u8 { call(0xef73e4, [encoded]) as u8 }
}

fn label(at: usize, most: usize, into: &mut [u8]) -> usize {
    let text = unsafe { core::slice::from_raw_parts(at as *const u8, most) };
    let length = text.iter().position(|&byte| byte == 0).unwrap_or(most).min(into.len());
    into[..length].copy_from_slice(&text[..length]);
    length
}

impl DiagnosticLabels for StockPorts {
    fn profile_label(&mut self, profile: ProfileHandle, into: &mut [u8]) -> usize {
        let index = unsafe { ((0xeeb3a8 + profile.0) as *const u8).read() };
        label(0xeeb460 + 9 * index as usize, 9, into)
    }
    fn feature_label(&mut self, feature: u8, into: &mut [u8]) -> usize { label(0xeeb3d0 + 12 * feature as usize, 12, into) }
    fn fixed_label(&mut self, into: &mut [u8]) -> usize { label(0xeeb2c4, 12, into) }
    fn rate_separator(&mut self, into: &mut [u8]) -> usize { label(0xeeb2d0, 4, into) }
    fn rate_suffix(&mut self, into: &mut [u8]) -> usize { label(0xeeb2d4, 4, into) }
}

impl ConfiguredRate for StockPorts {
    fn configured_rate(&mut self) -> u16 { call(0x1007ce0, []) as u16 }
}

impl LensValues for StockPorts {
    fn lens_value(&mut self, index: u32) -> i16 { call(0x772f28, [index]) as i16 }
}

impl Handlers for StockPorts {
    fn attach(&mut self, unit: HandlerUnit) -> Result<u32, u32> {
        let mut handle = 0u32;
        match call(0x7411c4, [unit_number(unit), 0xed8634, 2, to(&mut handle)]) {
            0 => Ok(unsafe { (&raw const handle).read_volatile() }),
            code => Err(code),
        }
    }
    fn detach(&mut self, unit: HandlerUnit, handle: u32) -> u32 { call(0x74140c, [unit_number(unit), handle]) }
    fn notify_stopped(&mut self, _: Operation, callback: StockCode) { call(callback.0 as usize, [1, 0, 0, 0, 0]); }
}

impl DumpRegions for StockPorts {
    fn reserve_region(&mut self, region: u32, address: u32, bytes: u32) { call(0x75e6d8, [region, address, bytes]); }
    fn register_region(&mut self, region: u32, address: u32, bytes: u32) { call(0x75e704, [region, address, bytes]); }
    fn release_region(&mut self, region: u32) { call(0x75e6f0, [region]); }
}

impl StatisticsMemory for StockPorts {
    fn statistics_word(&mut self, buffer: StatisticsBuffer, offset: u32) -> u32 { unsafe { ((buffer.0 + offset) as *const u32).read_volatile() } }
    /// Assembly, since an address of 0 is undefined in Rust.
    fn low_word(&mut self, at: LowAddress) -> u32 {
        let word;
        unsafe { core::arch::asm!("ldr {word}, [{at}]", at = in(reg) at.0 as u32, word = out(reg) word) };
        word
    }
}

impl DeviceRegisters for StockPorts {
    fn register(&mut self, _: Register) -> u32 { unexpected() }
}

impl FrameDumps for StockPorts {
    fn write_dump(&mut self, _: DumpBuffer, _: u32, _: &[u8]) { unexpected() }
    fn dump_policy(&mut self, _: DumpBuffer, _: PolicyDump, _: Location) { unexpected() }
}

impl GeometryService for StockPorts {
    fn start_geometry(&mut self, start: &GeometryStart, callback: StockCode) -> bool {
        call(0x106631c, [to(&mut [start.mode, start.selection, start.kind]), callback.0]) == 0
    }
    fn stop_geometry(&mut self) -> bool { call(0x106637c, []) == 0 }
    fn query_areas(&mut self, code: u32, query: &AreaQuery) -> AreaAnswer {
        let mut answer = Aligned([0u8; ANSWER_BYTES]);
        let mut asked = Aligned(query_bytes(query));
        match call(0x106638c, [code, to(&mut asked), to(&mut answer)]) as i32 {
            0 => {
                let bytes = &answer.0;
                let areas = core::array::from_fn(|area| core::array::from_fn(|at| bytes[4 + area * TRANSITION_AREA_BYTES + at]));
                AreaAnswer::Areas(TransitionAreas { count: bytes[0], areas })
            }
            NO_AREAS => AreaAnswer::Empty,
            _ => AreaAnswer::Refused,
        }
    }
    fn notify_geometry(&mut self, callback: StockCode, status: i32) { call(callback.0 as usize, [status as u32]); }
}

const NO_AREAS: i32 = -11;
const ANSWER_BYTES: usize = 4 + AREAS * TRANSITION_AREA_BYTES;

impl FaceTracker for StockPorts {
    fn track_faces(&mut self, picture: &TrackedPicture, areas: &TransitionAreas, work: &TrackingWork) -> bool {
        let mut block = [0u8; ANSWER_BYTES];
        block[0] = areas.count;
        block[4..].copy_from_slice(areas.areas.as_flattened());
        call(0x10663d0, [to(&mut picture.words()), block.as_ptr() as u32, work.option, work.buffer.0]) == 0
    }
}

impl FaceServiceControl for StockPorts {
    fn start_faces(&mut self, kind: u32, callback: StockCode) -> bool { call(0x10663e0, [kind, callback.0]) == 0 }
    fn shut_down_faces(&mut self) -> bool { call(0x106635c, []) == 0 }
}

impl FacePorts for StockPorts {
    fn search_faces(&mut self, request: &SearchRequest) -> bool {
        let SearchLevels { gain, first_threshold, second_threshold } = request.levels;
        let mut block = [request.still as u32, request.faces_known as u32, 0, second_threshold as u32, 0];
        let size = request.size[0] as u32 | (request.size[1] as u32) << 16;
        let mut picture = [request.buffer.0, 0, size, gain as u32 | (first_threshold as u32) << 16];
        call(0x106636c, [to(&mut block), to(&mut picture), 0xeede5c]) == 0
    }
    fn cancel_face_search(&mut self) -> bool { call(0x106639c, [0xeebb28]) == 0 }
    fn deliver_face_search(&mut self, callback: StockCode, status: u32) { call(callback.0 as usize, [0, status]); }
    fn face_adjustment(&mut self, paired: bool, record_kind: u32, row: u32, adjustment: u32) -> i16 {
        call(0xf5f2d8, [paired as u32, record_kind, row, adjustment]) as i16
    }
    fn grid_level(&mut self, grid: StockData, index: u32) -> i16 { unsafe { ((grid.0 + 2 * index) as *const i16).read_volatile() } }
}

impl OutputRoutes for StockPorts {
    fn set_requested_level(&mut self, _: u32, _: u32) -> i32 { unexpected() }
}

impl Interface for StockPorts {
    fn read_adc_byte(&mut self, channel: u32) -> AdcReading {
        let mut value = Aligned([0u8; 4]);
        let status = call(0x741ee0, [channel, to(&mut value)]);
        AdcReading { status, value: unsafe { (&raw const value.0[0]).read_volatile() } }
    }
    fn wait_ticks(&mut self, _: u32) { unexpected() }
    fn configure_task(&mut self, task: u32, priority: u32) -> i32 { call(0x723a14, [task, priority]) as i32 }
}

impl PeakService for StockPorts {
    fn read_selection(&mut self) { unexpected() }
    fn notify_return(&mut self) { unexpected() }
    fn state(&mut self) -> u32 {
        let mut state = 0u32;
        call(0x6b7820, [to(&mut state)]);
        unsafe { (&raw const state).read_volatile() }
    }
}

impl ProfileResources for StockPorts {
    fn resource_byte(&mut self, _: u32) -> u8 { unexpected() }
}

impl DisplayDriver for StockPorts {
    fn write_selected_quad(&mut self, channel: u32, values: Location) -> bool { call(0x6cfed0, [channel, at(values)]) == 0 }
    fn write_selected_channel(&mut self, channel: u32, value: Location) -> bool { call(0x6cfe14, [channel, at(value)]) == 0 }
    fn apply_scale_layout(&mut self, layout: Location) -> bool { call(0x6d0000, [at(layout)]) == 0 }
    fn graphic_service(&mut self, value: u32) -> bool { call(0x6d1b24, [value]) == 0 }
    fn update_configuration_bits(&mut self, value: u32) -> bool { call(0x6cffbc, [value]) == 0 }
    fn forward_selection(&mut self, value: Location) -> bool { call(0x6d0244, [at(value)]) == 0 }
    fn apply_selected(&mut self, value: u32) -> bool { call(0x6d1520, [value]) == 0 }
    fn set_selected_colour(&mut self, rgb: u32) { call(0x6d0ee4, [rgb]); }
    fn forward_selected_value(&mut self, value: u32) -> bool { call(0x6d01bc, [value]) == 0 }
    fn on_selected_event(&mut self, callback: StockCode) -> bool { call(0x6cfcf4, [callback.0]) == 0 }
}

impl DumpFiles for StockPorts {
    fn next_file_name(&mut self, _: Location) { unexpected() }
    fn copy_text(&mut self, _: Location, _: Location) { unexpected() }
    fn append_text(&mut self, _: Location, _: &'static [u8]) { unexpected() }
    fn open_file(&mut self, _: FileCompletion, _: Location) -> u32 { unexpected() }
    fn write_file(&mut self, _: FileCompletion, _: u32, _: u32, _: StockData) { unexpected() }
    fn close_file(&mut self, _: FileCompletion, _: u32) { unexpected() }
    fn finish_file(&mut self, _: FileCompletion, _: u32) { unexpected() }
    fn read_file_numbers(&mut self, _: StockData) { unexpected() }
}
