//! The entries of the operations, the frame handler and the controller's own states, called on stock and on the port.

use core::mem::transmute;

use xm1_pipeline_controller::{block_extent::block_extent, face_tracking::{track_faces, TrackedPicture, TrackedSize, TrackingWork}};
use xm1_saclac_profile_geometry::{
    controller::{
        channel::{Parts, ThirdRecords},
        display::{Picture, PictureBuffers},
        given_windows::GivenWindows,
        live_picture::LivePicture,
        primary::{CropMode, RawRequest},
        queries::QuadSelection,
        rectangles::Band,
        statistics::{SummaryAreas, SummaryRequest},
        status_code,
        windows::{Grid, GridKind},
        ProfileGeometry, Refusal,
    },
    face_search::{FaceExposure, FacePicture},
    ports::{StatisticsBuffer, StockCode, StockData},
    profile::{ProfileHandle, Profiles},
    record_mode::RecordChannel,
    services::{ExtendedOperations, LevelPair},
    stock::{
        areas::{Area, AreaList, AREAS, AREA_BYTES, AREA_LIST_BYTES},
        statistics::{write_summary, RECORD_BYTES},
        Parameters, StatusSnapshot, StockTables,
    },
};

use crate::{
    ports::{Ram, StockPorts},
    record,
};

const RAW_BYTES: usize = 56;
const SELECTION_BYTES: usize = 126;
/// The shot record before a summary, and the one that takes it.
static UNWRITTEN: [u8; RECORD_BYTES] = [0x5a; RECORD_BYTES];
static mut SUMMARIZED: Aligned<[u8; RECORD_BYTES]> = Aligned([0; RECORD_BYTES]);

fn unwritten() -> &'static mut [u8; RECORD_BYTES] {
    let record = unsafe { &mut (*(&raw mut SUMMARIZED)).0 };
    record.copy_from_slice(&UNWRITTEN);
    record
}
const REQUEST_WORDS: usize = 11;

#[repr(C, align(4))]
struct Aligned<T>(T);

/// For the primary operation `parts` is the crop mode and `extended` starts with the raw frame's request. For the display
/// `buffers` holds the addresses of the two pictures and `extended` starts with the live picture's place.
#[repr(C)]
pub struct Request {
    parts: u32,
    payloads: u32,
    /// Bits 0 to 3 name the records that are handed over.
    present: u32,
    tracked: u32,
    completion: u32,
    buffers: [u32; 2],
    unused: u32,
    compact: [u8; 10],
    padding: [u8; 2],
    extended: [u8; 68],
    record: [u8; 24],
    fixed: [u8; 164],
}

impl Request {
    fn has(&self, index: u32) -> bool { self.present >> index & 1 != 0 }

    /// One of the 24-byte records of 0xeda9c4 from `at`: width, height, top and left as words, both gaps, both counts.
    fn window(&self, at: usize) -> Grid {
        let bytes = [self.extended.as_slice(), &self.record, &self.fixed];
        let byte = |offset: usize| bytes.iter().copied().flatten().nth(at + offset).copied().unwrap_or(0);
        let half = |offset: usize| u16::from_le_bytes([byte(offset), byte(offset + 1)]);
        Grid { column_width: half(0), row_height: half(4), top: half(8), left: half(12), row_gap: half(16), column_gap: half(18), rows: byte(20), columns: byte(21) }
    }

    fn given_windows(&self) -> GivenWindows {
        let grid = |bit: u32, at: usize| self.has_part(bit).then(|| self.window(at));
        let band = |bit: u32, at: usize, by_columns: bool| {
            grid(bit, at).map(|grid| Band { top: grid.top, height: grid.row_height, left: grid.left, width: grid.column_width, step: if by_columns { grid.columns } else { grid.rows } })
        };
        GivenWindows {
            grids: [(GridKind::Extended, grid(0, 16)), (GridKind::Compact, grid(1, 64)), (GridKind::Record, grid(5, 88))].map(|(kind, grid)| grid.map(|grid| (kind, grid))),
            tracked: grid(7, 40),
            rectangles: [band(2, 112, false), band(3, 136, false), band(4, 160, true)],
        }
    }

    fn has_part(&self, bit: u32) -> bool { self.parts >> bit & 1 != 0 }

    fn area(&self) -> [u32; 3] { [self.payloads, self.present, self.tracked] }

    fn pair(&self) -> [u8; 2] { [self.parts as u8, self.payloads as u8] }

    fn extended_word(&self, index: usize) -> u32 { u32::from_le_bytes(core::array::from_fn(|byte| self.extended[4 * index + byte])) }

    /// The summary's request as stock reads it: `parts` has bits for the buffer, the areas, a measured summary and the
    /// copy of the first half; `extended` holds ten area words, then three echoed ones.
    fn summary_words(&self) -> [u32; REQUEST_WORDS] {
        let [first, second, third] = [10, 11, 12].map(|index| self.extended_word(index));
        [self.tracked & 0xff, 0, 0, first, second, third, self.parts >> 2 & 1, 0, 0, self.buffers[0], self.buffers[1]]
    }

    fn pictures(&self) -> PictureBuffers { self.buffers.map(|address| (address != 0).then_some(StockData(address))) }

    fn place(&self) -> LivePicture {
        let half = |at: usize| u16::from_le_bytes([self.extended[at], self.extended[at + 1]]);
        let word = |at: usize| half(at) as u32 | (half(at + 2) as u32) << 16;
        LivePicture {
            buffer: StockData(word(0)),
            lines: word(4),
            samples: word(8),
            hidden_lines: [half(12), half(14)],
            hidden_samples: [half(16), half(18)],
            shown_lines: word(20),
            shown_samples: word(24),
            origin: [word(28), word(32)],
            mirrored: [word(36) != 0, word(40) != 0],
            graphic: word(44) != 0,
            first_line: half(52),
        }
    }

    fn snapshot(&self) -> [u8; StatusSnapshot::BYTES] {
        let mut bytes = [0; StatusSnapshot::BYTES];
        bytes.copy_from_slice(unsafe { core::slice::from_raw_parts((self as *const Self).cast(), StatusSnapshot::BYTES) });
        bytes
    }

    fn selection(&self) -> [u8; SELECTION_BYTES] {
        let mut bytes = [0; SELECTION_BYTES];
        bytes.copy_from_slice(&self.fixed[..SELECTION_BYTES]);
        bytes
    }

    fn extended_words<const N: usize>(&self) -> [u32; N] {
        core::array::from_fn(|index| u32::from_le_bytes(core::array::from_fn(|byte| self.extended[4 * index + byte])))
    }

    fn face_exposure(&self) -> FaceExposure {
        FaceExposure { record_kind: self.parts, plain_still: self.payloads != 0, profile: ProfileHandle(self.present), adjustment: self.tracked }
    }

    fn face_picture(&self) -> FacePicture {
        let [width, height, scale_across, scale_down] = self.extended_words();
        FacePicture { buffer: StockData(self.buffers[0]), size: [width, height], window_scale: [scale_across, scale_down] }
    }

    fn raw(&self) -> RawRequest {
        let mut bytes = [0; RAW_BYTES];
        bytes.copy_from_slice(&self.extended[..RAW_BYTES]);
        RawRequest(bytes)
    }

    fn records(&self) -> ThirdRecords<'_> {
        ThirdRecords {
            compact: self.has(0).then_some(&self.compact),
            extended: self.has(1).then_some(&self.extended),
            record: self.has(2).then_some(&self.record),
            fixed: self.has(3).then_some(&self.fixed),
        }
    }

    fn addresses(&self) -> [u32; 4] {
        let records = self.records();
        let address = |bytes: Option<*const u8>| bytes.map_or(0, |at| at as u32);
        [
            address(records.compact.map(|bytes| bytes.as_ptr())),
            address(records.extended.map(|bytes| bytes.as_ptr())),
            address(records.record.map(|bytes| bytes.as_ptr())),
            address(records.fixed.map(|bytes| bytes.as_ptr())),
        ]
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Action {
    Start,
    Update,
    StopAfterFrame,
    Stop,
    CompleteFrame,
    StartPrimary,
    StopPrimary,
    CompletePrimary,
    BeginFrame,
    Initialize,
    Open,
    Close,
    StartController,
    StopController,
    Terminate,
    StartDisplay,
    ChangeDisplay,
    StopDisplayAfterFrame,
    StopDisplay,
    CompletePicture(Picture),
    PlacePicture,
    ShowPicture,
    ArmTracking,
    SecondScanSize,
    SetSelection,
    StartReadoutPair,
    StopReadoutPair,
    CompleteReadoutPicture,
    WatchDisplay,
    ForgetDisplay,
    PrepareDisplay,
    StartPreparedDisplay,
    SetLevelGrid,
    SetLightLevel,
    ArmFaceSearch,
    SearchFaces,
    StillSearchLevels,
    CompleteFaceSearch,
    CancelFaceSearch,
    CompleteCancel,
    AspectSum,
    LevelReached,
    LimitClass,
    LineLength,
    WindowScale,
    QuadSelection,
    EnabledQuad,
    RecordDecade,
    LevelPairFor,
    RecordMode,
    SummarizeStatistics,
    HoldOutput,
    ReleaseOutput,
    ReadParameters,
    ReadStatus,
    SensorMode,
    CommitDisplay,
    BeginDisplay,
    ResetFaces,
    ShutDownFaces,
    PeakActive,
    RaiseOperations,
    LowerOperations,
    SetAuxiliary,
    HoldFlashLine,
    RequestLine,
    PlaceWindows,
    PlaceConfigured,
    SetFilterLevel,
    ResetServices,
    OffRatio,
    StartGeometry,
    StartFaces,
    StopScannedAfterFrame,
    StopScanned,
    WhiteBalance,
    BlockExtent,
    TrackFaces,
}

/// The runner's stack holds 8 KiB.
static mut DRAWN_AREAS: AreaList = AreaList { count: 0, areas: [Area([0; AREA_BYTES]); AREAS] };
static mut STOCK_AREAS: Aligned<[u8; AREA_LIST_BYTES]> = Aligned([0; AREA_LIST_BYTES]);

/// An area list of `count` areas whose bytes are drawn from `seed`.
fn drawn_areas(count: u32, seed: u32) -> &'static AreaList {
    let list = unsafe { &mut *(&raw mut DRAWN_AREAS) };
    list.count = count;
    let mut drawn = seed;
    for byte in list.areas.iter_mut().flat_map(|area| &mut area.0) {
        drawn = drawn.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        *byte = (drawn >> 16) as u8;
    }
    list
}

fn answered(value: u32) { record::bytes(&value.to_le_bytes(), &[0; 4]); }

/// The parts of stock's 24-byte record that 0xeed6f0 writes.
const STILL_RECORD_BYTES: usize = 24;

const REFUSED: u32 = 0x86;

/// The states of the operation and of the channel or stages it runs, and the mark of a change that is under way.
fn standing(action: Action) -> [u32; 3] {
    let places: [usize; 3] = match action {
        Action::StartPrimary => [0x4, 0x4, 0xac4],
        Action::StartDisplay | Action::PrepareDisplay | Action::StartPreparedDisplay | Action::BeginDisplay => [0x100, 0x2fc, 0xabc],
        Action::StartReadoutPair => [0x300, 0x4fc, 0xabc],
        _ => [0x500, 0x84c, 0xac4],
    };
    places.map(|offset| unsafe { ((0x1698a50 + offset) as *const u32).read_volatile() })
}

fn running(action: Action, request: &Request) -> [u32; 3] {
    let stages = |lowest: u32| (request.buffers[0] != 0) as u32 * lowest | (request.buffers[1] != 0) as u32 * lowest * 2;
    let second = match action {
        Action::StartDisplay | Action::BeginDisplay => stages(0x100),
        Action::StartReadoutPair => stages(0x400),
        Action::PrepareDisplay => 0,
        _ => 1,
    };
    [1, second, 0]
}

/// The intended difference: a refused start reports it, leaves nothing running and lets the next start succeed. `None`
/// when the refused call was none that a start needs. For a prepared pair the next start is not tried.
pub fn refusal_holds(action: Action, request: &Request, refused: u32) -> Option<bool> {
    if refused == 0 || !matches!(action, Action::Start | Action::StartPrimary | Action::StartDisplay | Action::StartReadoutPair | Action::PrepareDisplay | Action::StartPreparedDisplay | Action::BeginDisplay) {
        return None;
    }
    record::begin(refused);
    on_port(action, request);
    if !record::start_refused() {
        return None;
    }
    let start_was_the_refused = record::made().made[refused as usize - 1].entry == record::Entry::Start;
    let reported = record::returned_code() == REFUSED && standing(action) == [0; 3] && record::started() == start_was_the_refused;
    if action == Action::StartPreparedDisplay {
        return Some(reported);
    }
    record::begin(0);
    on_port(action, request);
    Some(reported && record::returned_code() == 0 && standing(action) == running(action, request))
}

type Entry = extern "C" fn(u32, u32, u32, u32, u32, u32, u32, u32) -> u32;

pub fn on_stock(action: Action, request: &Request) {
    let enter = |at: usize| -> Entry { unsafe { transmute(at) } };
    let [compact, extended, rectangles, fixed] = request.addresses();
    let code = match action {
        Action::Start => enter(0xed9f54)(request.parts, request.payloads, compact, extended, rectangles, fixed, request.completion, 0),
        Action::Update => {
            let flags = [0u32, request.tracked << 7];
            enter(0xeda1f4)(flags.as_ptr() as u32, compact, extended, rectangles, fixed, 0, 0, 0)
        }
        Action::StopAfterFrame => enter(0xeda3c8)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::Stop => enter(0xeda448)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::CompleteFrame => {
            enter(0xedb25c)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::StartPrimary => enter(0xedb630)(request.parts, 0, request.extended.as_ptr() as u32, request.completion, 0, 0, 0, 0),
        Action::StopPrimary => enter(0xed8d20)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::CompletePrimary => {
            enter(0xed84cc)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::BeginFrame => {
            enter(0xed8634)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::Initialize => {
            enter(0xed87b0)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::Open => enter(0xed8a38)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::Close => enter(0xed8a98)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::StartController => enter(0xedbcf0)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::StopController => enter(0xedbaf4)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::Terminate => enter(0xed89b0)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::StartDisplay => enter(0xed9040)(request.buffers[0], request.buffers[1], request.completion, 0, 0, 0, 0, 0),
        Action::ChangeDisplay => enter(0xed9378)(request.buffers[0], request.buffers[1], 0, 0, 0, 0, 0, 0),
        Action::StopDisplayAfterFrame => enter(0xed9474)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::StopDisplay => enter(0xed9514)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::CompletePicture(picture) => {
            enter(match picture {
                Picture::First => 0xed848c,
                Picture::Second => 0xed844c,
            })(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::PlacePicture => enter(0xeeb888)(request.extended.as_ptr() as u32, &mut 0u32 as *mut u32 as u32, 0, 0, 0, 0, 0, 0),
        Action::ShowPicture => enter(0xeeb75c)(request.parts & 1, 0, 0, 0, 0, 0, 0, 0),
        Action::ArmTracking => {
            let mut snapshot = Aligned(request.snapshot());
            enter(0xedb51c)(&mut snapshot as *mut _ as u32, request.parts & 1, 0, 0, 0, 0, 0, 0);
            record::bytes(&snapshot.0, &request.snapshot());
            0
        }
        Action::SecondScanSize => {
            let mut size = Aligned([0u8; 8]);
            enter(0xed95b4)(&mut size as *mut _ as u32, 0, 0, 0, 0, 0, 0, 0);
            record::bytes(&size.0, &[0; 8]);
            0
        }
        Action::SetSelection => enter(0xed8bac)(request.fixed.as_ptr() as u32, 0, 0, 0, 0, 0, 0, 0),
        Action::StartReadoutPair => {
            let mut asked = [0u32; 14];
            asked[..3].copy_from_slice(&[request.buffers[0], request.buffers[1], request.parts & 0xff]);
            enter(0xed9af0)(asked.as_ptr() as u32, request.completion, 0, 0, 0, 0, 0, 0)
        }
        Action::StopReadoutPair => enter(0xed9edc)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::CompleteReadoutPicture => {
            enter(0xed826c)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::WatchDisplay => enter(0xeeb7c0)(request.parts, 0, 0, 0, 0, 0, 0, 0),
        Action::ForgetDisplay => enter(0xeeb83c)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::PrepareDisplay => enter(0xed95cc)(request.buffers[0], request.buffers[1], request.completion, 0, 0, 0, 0, 0),
        Action::StartPreparedDisplay => enter(0xed98d4)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::SetLevelGrid => enter(0xeece1c)(request.buffers[0], 0, 0, 0, 0, 0, 0, 0),
        Action::SetLightLevel => enter(0xeece40)(request.parts, 0, 0, 0, 0, 0, 0, 0),
        Action::ArmFaceSearch => enter(0xeece64)(request.parts, request.payloads, request.completion, 0, 0, 0, 0, 0),
        Action::SearchFaces => {
            let words = request.extended_words::<4>();
            let [size, scale] = [&words[..2], &words[2..]].map(|pair| pair.as_ptr() as u32);
            enter(0xeed7e4)(request.parts, request.payloads, request.buffers[0], size, request.present, request.tracked, scale, 0)
        }
        Action::StillSearchLevels => {
            let mut left = Aligned([0u8; STILL_RECORD_BYTES]);
            let code = enter(0xeed6f0)(&mut left as *mut _ as u32, request.parts, request.payloads, request.present, request.tracked, 0, 0, 0);
            record::bytes(&left.0, &[0; STILL_RECORD_BYTES]);
            code
        }
        Action::CompleteFaceSearch => {
            enter(0xeede5c)(request.parts, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::CancelFaceSearch => enter(0xeececc)(request.completion, 0, 0, 0, 0, 0, 0, 0),
        Action::CompleteCancel => {
            enter(0xeebb28)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::AspectSum => {
            answered(enter(0xedb140)(request.parts, request.payloads, request.present, 0, 0, 0, 0, 0));
            0
        }
        Action::LevelReached => {
            // The flag, then the reading.
            let mut left = Aligned([request.parts as u8, 0, 0, 0]);
            let flag = left.0.as_mut_ptr();
            enter(0xedb19c)(flag as u32, flag as u32 + 1, 0, 0, 0, 0, 0, 0);
            answered(u32::from_le_bytes(left.0));
            0
        }
        Action::LimitClass => {
            answered(enter(0xedb208)(request.parts, request.payloads, request.present, 0, 0, 0, 0, 0));
            0
        }
        Action::LineLength => {
            answered(enter(0xef68bc)(request.parts, 0, 0, 0, 0, 0, 0, 0));
            0
        }
        Action::WindowScale => {
            let (area, mut scale) = (request.area(), [0u32; 2]);
            enter(0xedb0bc)(request.parts, 0, 0, area.as_ptr() as u32, scale.as_mut_ptr() as u32, 0, 0, 0);
            answered(scale[0]);
            answered(scale[1]);
            0
        }
        Action::QuadSelection => {
            answered(enter(0xedb9fc)(request.payloads as i16 as u32, request.parts, 0, 0, 0, 0, 0, 0));
            0
        }
        Action::EnabledQuad => {
            let mut quad = [0u32; 4];
            enter(0xedba78)(request.payloads as i16 as u32, request.parts, quad.as_mut_ptr() as u32, 0, 0, 0, 0, 0);
            quad.into_iter().for_each(answered);
            0
        }
        Action::RecordDecade => {
            let pair = Aligned(request.pair());
            answered(enter(0xef74d0)(pair.0.as_ptr() as u32, 0, 0, 0, 0, 0, 0, 0));
            0
        }
        Action::LevelPairFor => {
            let mut pair = Aligned([0u8; 4]);
            enter(0xef7570)(request.parts, request.payloads, pair.0.as_mut_ptr() as u32, 0, 0, 0, 0, 0);
            answered(u32::from_le_bytes(pair.0));
            0
        }
        Action::RecordMode => {
            answered(enter(0xef7d1c)(request.parts, 0, 0, 0, 0, 0, 0, 0));
            0
        }
        Action::SummarizeStatistics => {
            let (summarized, mut parameters) = (unwritten(), Aligned([0u8; Parameters::BYTES]));
            let words = request.summary_words();
            let given = |bit: u32, address: u32| if request.parts >> bit & 1 != 0 { address } else { 0 };
            enter(0xed8af4)(&mut parameters as *mut _ as u32, 0, 0, 0, 0, 0, 0, 0);
            let code = enter(0xedb05c)(
                summarized.as_mut_ptr() as u32,
                &parameters as *const _ as u32,
                given(0, request.payloads),
                0,
                given(1, request.extended.as_ptr() as u32),
                request.parts >> 3 & 1,
                words.as_ptr() as u32,
                0,
            );
            record::bytes(summarized, &UNWRITTEN);
            code
        }
        Action::HoldOutput => enter(0xee40e8)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::ReleaseOutput => enter(0xee4128)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::ReadParameters => {
            let mut left = Aligned([0u8; Parameters::BYTES]);
            enter(0xed8af4)(&mut left as *mut _ as u32, 0, 0, 0, 0, 0, 0, 0);
            record::bytes(&left.0, &[0; Parameters::BYTES]);
            0
        }
        Action::ReadStatus => {
            let mut left = Aligned([0u8; StatusSnapshot::BYTES]);
            enter(0xed8b10)(&mut left as *mut _ as u32, 0, 0, 0, 0, 0, 0, 0);
            record::bytes(&left.0, &[0; StatusSnapshot::BYTES]);
            0
        }
        Action::SensorMode => {
            answered(enter(0xedb590)(0, 0, 0, 0, 0, 0, 0, 0));
            0
        }
        Action::CommitDisplay => enter(0xeeb5b4)(request.parts, 0, 0, 0, 0, 0, 0, 0),
        Action::BeginDisplay => enter(0xed9864)(request.buffers[0], request.buffers[1], request.completion, request.parts, 0, 0, 0, 0),
        Action::ResetFaces => enter(0xeecddc)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::ShutDownFaces => enter(0xeecd94)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::PeakActive => {
            let mut active = 0u32;
            enter(0xee9728)(&mut active as *mut u32 as u32, 0, 0, 0, 0, 0, 0, 0);
            answered(unsafe { (&raw const active).read_volatile() });
            0
        }
        Action::RaiseOperations => {
            enter(0xef8b78)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::LowerOperations => {
            enter(0xef8bc0)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::SetAuxiliary => {
            enter(0xee8bc0)(request.parts, 0, 0, 0, 0, 0, 0, 0);
            answered(enter(0xee8be4)(0, 0, 0, 0, 0, 0, 0, 0));
            0
        }
        Action::HoldFlashLine => {
            enter(0xee8c18)(request.parts, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::RequestLine => {
            enter(0xed8048)(request.parts, request.payloads, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::PlaceWindows => (enter(0xeda9c4)(request.parts, request.extended.as_ptr() as u32, 0, 0, 0, 0, 0, 0) != 0) as u32 * REFUSED,
        Action::PlaceConfigured => (enter(0xedb160)(0, 0, 0, 0, 0, 0, 0, 0) != 0) as u32 * REFUSED,
        Action::SetFilterLevel => enter(0xedadf0)(request.parts, request.payloads as i16 as u32, 0, 0, 0, 0, 0, 0),
        Action::StartGeometry => enter(0xeeccc0)(request.parts, request.payloads, request.present, request.completion, 0, 0, 0, 0),
        Action::StartFaces => enter(0xeecc34)(request.completion, request.present, 0, 0, 0, 0, 0, 0),
        Action::StopScannedAfterFrame => enter(0xed94f4)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::StopScanned => enter(0xed9594)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::TrackFaces => {
            let areas = drawn_areas(request.parts, request.payloads);
            let list = unsafe { &mut *(&raw mut STOCK_AREAS) };
            list.0[..4].copy_from_slice(&areas.count.to_le_bytes());
            for (bytes, area) in list.0[4..].chunks_exact_mut(AREA_BYTES).zip(&areas.areas) {
                bytes.copy_from_slice(&area.0);
            }
            enter(0xeecf78)(list as *const _ as u32, request.completion, request.buffers.as_ptr() as u32, request.present, request.tracked, 0, 0, 0)
        }
        Action::BlockExtent => {
            let mut size = [0u32; 2];
            answered(enter(0xed8dc0)(request.buffers.as_ptr() as u32, request.parts, request.payloads, &mut size as *mut _ as u32, 0, 0, 0, 0));
            for word in &size {
                answered(unsafe { (word as *const u32).read_volatile() });
            }
            0
        }
        Action::WhiteBalance => {
            let mut left = Aligned([0u8; 6]);
            enter(0xedb574)(&mut left as *mut _ as u32, 0, 0, 0, 0, 0, 0, 0);
            record::bytes(&left.0, &[0; 6]);
            0
        }
        Action::OffRatio => {
            answered(enter(0xeec168)(request.parts, 0, 0, 0, 0, 0, 0, 0));
            0
        }
        Action::ResetServices => {
            enter(0xeeb55c)(0, 0, 0, 0, 0, 0, 0, 0);
            enter(0xeecbf4)(0, 0, 0, 0, 0, 0, 0, 0)
        }
    };
    record::returned(code);
}

pub fn on_port(action: Action, request: &Request) {
    let mut controller = ProfileGeometry::new(Ram, StockPorts, Profiles::new(StockTables));
    let status = match action {
        Action::Start => controller.start_third(Parts(request.parts), request.payloads == 1, &request.records(), StockCode(request.completion)),
        Action::Update => controller.update_third(request.tracked != 0, &request.records()),
        Action::StopAfterFrame => controller.stop_third_after_frame(),
        Action::Stop => controller.stop_third(),
        Action::CompleteFrame => {
            controller.complete_third_frame();
            Ok(())
        }
        Action::StartPrimary => controller.start_primary(CropMode(request.parts), &request.raw(), StockCode(request.completion)),
        Action::StopPrimary => controller.stop_primary_after_frame(),
        Action::CompletePrimary => {
            controller.complete_primary_frame();
            Ok(())
        }
        Action::BeginFrame => {
            controller.handle_frame();
            Ok(())
        }
        Action::Initialize => {
            controller.initialize();
            Ok(())
        }
        Action::Open => controller.open(),
        Action::Close => controller.close(),
        Action::StartController => return record::returned(controller.start().map_or_else(|refusal| refusal.code(), |()| 0)),
        Action::StopController => return record::returned(controller.stop().map_or_else(|refusal| refusal.code(), |()| 0)),
        Action::Terminate => controller.terminate(),
        Action::StartDisplay => controller.start_display(&request.pictures(), StockCode(request.completion)),
        Action::ChangeDisplay => controller.change_display(&request.pictures()),
        Action::StopDisplayAfterFrame => controller.stop_display_after_frame(),
        Action::StopDisplay => controller.stop_display(),
        Action::CompletePicture(picture) => {
            controller.complete_picture(picture);
            Ok(())
        }
        Action::PlacePicture => controller.place_live_picture(&request.place()),
        Action::ShowPicture => {
            controller.show_live_picture(request.parts & 1 == 0);
            Ok(())
        }
        Action::ArmTracking => {
            let mut snapshot = StatusSnapshot::from_bytes(request.snapshot());
            controller.arm_tracking(&mut snapshot, request.parts & 1 != 0);
            record::bytes(snapshot.bytes(), &request.snapshot());
            Ok(())
        }
        Action::SecondScanSize => {
            let [lines, samples] = controller.second_scan_size().map(u32::to_le_bytes);
            let mut bytes = [0; 8];
            bytes[..4].copy_from_slice(&lines);
            bytes[4..].copy_from_slice(&samples);
            record::bytes(&bytes, &[0; 8]);
            Ok(())
        }
        Action::SetSelection => {
            controller.set_selection(&request.selection());
            Ok(())
        }
        Action::StartReadoutPair => controller.start_readout_pair(&request.pictures(), request.parts as u8, StockCode(request.completion)),
        Action::StopReadoutPair => controller.stop_readout_pair_after_frame(),
        Action::CompleteReadoutPicture => {
            controller.complete_readout_picture();
            Ok(())
        }
        Action::WatchDisplay => controller.watch_display(StockCode(request.parts)),
        Action::ForgetDisplay => controller.forget_display(),
        Action::PrepareDisplay => controller.prepare_display(&request.pictures(), StockCode(request.completion)),
        Action::StartPreparedDisplay => controller.start_prepared_display(),
        Action::SetLevelGrid => {
            controller.set_level_grid(StockData(request.buffers[0]));
            Ok(())
        }
        Action::SetLightLevel => {
            controller.set_light_level(request.parts as i16);
            Ok(())
        }
        Action::ArmFaceSearch => controller.arm_face_search(request.parts, request.payloads, StockCode(request.completion)),
        Action::SearchFaces => controller.search_faces(&request.face_exposure(), &request.face_picture()),
        Action::StillSearchLevels => {
            let (levels, faces_known) = controller.still_search_levels(&request.face_exposure());
            let mut left = [0; STILL_RECORD_BYTES];
            left[0] = 1;
            left[4] = faces_known as u8;
            left[8] = levels.second_threshold;
            left[18..20].copy_from_slice(&levels.gain.to_le_bytes());
            left[20] = levels.first_threshold;
            record::bytes(&left, &[0; STILL_RECORD_BYTES]);
            Ok(())
        }
        Action::CompleteFaceSearch => {
            controller.complete_face_search(request.parts);
            Ok(())
        }
        Action::CancelFaceSearch => controller.cancel_face_search(StockCode(request.completion)),
        Action::CompleteCancel => {
            controller.complete_cancel();
            Ok(())
        }
        Action::AspectSum => {
            answered(controller.aspect_sum(ProfileHandle(request.parts), request.payloads as i16, request.present as i16) as i32 as u32);
            Ok(())
        }
        Action::LevelReached => {
            let (level, reached) = controller.level_reached();
            answered(reached as u32 | (level as u32) << 8);
            Ok(())
        }
        Action::LimitClass => {
            answered(controller.limit_class(request.parts, request.payloads as i16, request.present as i16));
            Ok(())
        }
        Action::LineLength => {
            answered(controller.line_length(request.parts).unwrap_or_else(|| record::unexpected()));
            Ok(())
        }
        Action::WindowScale => {
            controller.window_scale(ProfileHandle(request.parts), request.area()).into_iter().for_each(answered);
            Ok(())
        }
        Action::QuadSelection => {
            answered(match controller.quad_selection_of(ProfileHandle(request.parts)) {
                QuadSelection::Off => 0,
                QuadSelection::Gains => 1,
                QuadSelection::Area => 2,
            });
            Ok(())
        }
        Action::EnabledQuad => {
            controller.enabled_quad(request.payloads as i16, ProfileHandle(request.parts)).into_iter().for_each(|value| answered(value as u32));
            Ok(())
        }
        Action::RecordDecade => {
            answered(controller.record_decade(LevelPair(request.pair())) as i32 as u32);
            Ok(())
        }
        Action::LevelPairFor => {
            let [first, second] = controller.level_pair(request.parts, request.payloads).0;
            answered(first as u32 | (second as u32) << 8);
            Ok(())
        }
        Action::RecordMode => {
            answered(controller.record_mode_available(RecordChannel(request.parts)) as u32);
            Ok(())
        }
        Action::SummarizeStatistics => {
            let summarized = unwritten();
            let area = |first: usize| [request.extended_word(first), request.extended_word(first + 1)];
            let areas = SummaryAreas { minimum: area(2), level: area(4), quadrant: area(8) };
            let summary = controller.statistics_summary(
                &controller.parameters(),
                request.has_part(0).then_some(StatisticsBuffer(request.payloads)),
                request.has_part(1).then_some(&areas),
                &SummaryRequest {
                    tag: request.tracked as u8,
                    echoed: [10, 11, 12].map(|index| request.extended_word(index)),
                    measured: request.has_part(2),
                    references: request.buffers.map(StatisticsBuffer),
                },
            );
            write_summary(summarized, summary.as_ref(), request.has_part(3));
            record::bytes(summarized, &UNWRITTEN);
            Ok(())
        }
        Action::HoldOutput => controller.hold_output_stage(),
        Action::ReleaseOutput => {
            controller.release_output_stage();
            Ok(())
        }
        Action::ReadParameters => {
            record::bytes(controller.parameters().bytes(), &[0; Parameters::BYTES]);
            Ok(())
        }
        Action::ReadStatus => {
            record::bytes(controller.status_snapshot().bytes(), &[0; StatusSnapshot::BYTES]);
            Ok(())
        }
        Action::SensorMode => {
            answered(controller.sensor_mode().0);
            Ok(())
        }
        Action::CommitDisplay => controller.apply_display_configuration(StockCode(request.parts)),
        Action::BeginDisplay => controller.begin_display(&request.pictures(), StockCode(request.completion), request.parts),
        Action::ResetFaces => controller.reset_geometry(),
        Action::ShutDownFaces => controller.shut_down_faces(),
        Action::PeakActive => {
            answered(controller.peak_active() as u32);
            Ok(())
        }
        Action::RaiseOperations => {
            controller.configure_extended_operations(ExtendedOperations::Primary);
            Ok(())
        }
        Action::LowerOperations => {
            controller.configure_extended_operations(ExtendedOperations::Secondary);
            Ok(())
        }
        Action::SetAuxiliary => {
            controller.set_auxiliary_setting(request.parts);
            answered(controller.auxiliary_setting());
            Ok(())
        }
        Action::HoldFlashLine => {
            controller.hold_flash_line(request.parts != 0);
            Ok(())
        }
        Action::RequestLine => {
            controller.request_display_line((request.parts == 1).then_some(request.payloads as u16));
            Ok(())
        }
        Action::PlaceWindows => controller.place_windows(&request.given_windows()),
        Action::PlaceConfigured => controller.place_configured_rectangles(),
        Action::SetFilterLevel => controller.set_filter_level(request.parts, request.payloads as i16),
        Action::StartGeometry => controller.start_geometry(request.parts, request.payloads, request.present, StockCode(request.completion)),
        Action::StartFaces => controller.start_faces(StockCode(request.completion), request.present),
        Action::StopScannedAfterFrame => controller.stop_scanned_display_after_frame(),
        Action::StopScanned => controller.stop_scanned_display(),
        Action::TrackFaces => match TrackedSize::of(request.buffers[1], request.buffers[0]) {
            Some(size) => track_faces(
                &mut Ram,
                &mut StockPorts,
                drawn_areas(request.parts, request.payloads),
                &TrackedPicture { buffer: StockData(request.completion), size },
                &TrackingWork { option: request.present, buffer: StockData(request.tracked) },
            ),
            None => Err(Refusal::BadArgument),
        },
        Action::BlockExtent => {
            if let Some(extent) = block_extent(&mut controller, request.buffers, request.parts, request.payloads) {
                answered(extent.bytes);
                extent.size.into_iter().for_each(answered);
            }
            Ok(())
        }
        Action::WhiteBalance => {
            let mut left = [0u8; 6];
            for (bytes, value) in left.chunks_exact_mut(2).zip(controller.white_balance()) {
                bytes.copy_from_slice(&value.to_le_bytes());
            }
            record::bytes(&left, &[0; 6]);
            Ok(())
        }
        Action::OffRatio => {
            answered(controller.off_ratio(ProfileHandle(request.parts)) as u32);
            Ok(())
        }
        Action::ResetServices => {
            controller.reset_services();
            Ok(())
        }
    };
    record::returned(status_code(status));
}
