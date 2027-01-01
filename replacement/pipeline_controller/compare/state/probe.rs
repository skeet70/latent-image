//! Stock's settings entries and the third operation's beside the port's, call after call from the same controller state.
#![no_std]
#![allow(static_mut_refs)]

mod channel;
mod ports;
mod record;

use channel::{Action, Request};
use xm1_saclac_profile_geometry::controller::display::Picture;
use ports::{Ram, StockPorts};
use record::Calls;
use xm1_saclac_profile_geometry::{
    controller::ProfileGeometry,
    profile::Profiles,
    stock::{Parameters, StatusSnapshot, StockTables},
};

const STATE: *mut State = 0x1698a34 as *mut State;
const STATE_WORDS: usize = (0x169cefc - 0x1698a34) / 4;
type State = [u32; STATE_WORDS];
/// The state of the geometry service.
const SERVICE: *mut Service = 0x4171_7764 as *mut Service;
const SERVICE_WORDS: usize = 0xd8 / 4;
type Service = [u32; SERVICE_WORDS];
/// Stock's list of the faces of the last search, which only 0xeede5c uses; the port returns the list.
const FACE_LIST: core::ops::Range<usize> = (0x169b4dc - 0x1698a34) / 4..(0x169b8f0 - 0x1698a34) / 4;

/// The value is the address of stock's entry. The judge writes it.
#[allow(dead_code)]
#[repr(u32)]
#[derive(Clone, Copy, Eq, PartialEq)]
enum Entry {
    /// Writes the geometry service's state from the record; no entry of stock's.
    SetService = 1,
    Parameters = 0xed8b2c,
    Status = 0xed8b6c,
    StartThird = 0xed9f54,
    UpdateThird = 0xeda1f4,
    StopThirdAfterFrame = 0xeda3c8,
    StopThird = 0xeda448,
    CompleteThirdFrame = 0xedb25c,
    StartPrimary = 0xedb630,
    StopPrimary = 0xed8d20,
    CompletePrimary = 0xed84cc,
    BeginFrame = 0xed8634,
    Initialize = 0xed87b0,
    Open = 0xed8a38,
    Close = 0xed8a98,
    StartController = 0xedbcf0,
    StopController = 0xedbaf4,
    Terminate = 0xed89b0,
    StartDisplay = 0xed9040,
    ChangeDisplay = 0xed9378,
    StopDisplayAfterFrame = 0xed9474,
    StopDisplay = 0xed9514,
    CompleteFirstPicture = 0xed848c,
    CompleteSecondPicture = 0xed844c,
    PlacePicture = 0xeeb888,
    ShowPicture = 0xeeb75c,
    ArmTracking = 0xedb51c,
    SecondScanSize = 0xed95b4,
    SetSelection = 0xed8bac,
    StartReadoutPair = 0xed9af0,
    StopReadoutPair = 0xed9edc,
    CompleteReadoutPicture = 0xed826c,
    WatchDisplay = 0xeeb7c0,
    ForgetDisplay = 0xeeb83c,
    PrepareDisplay = 0xed95cc,
    StartPreparedDisplay = 0xed98d4,
    SetLevelGrid = 0xeece1c,
    SetLightLevel = 0xeece40,
    ArmFaceSearch = 0xeece64,
    SearchFaces = 0xeed7e4,
    StillSearchLevels = 0xeed6f0,
    CompleteFaceSearch = 0xeede5c,
    CancelFaceSearch = 0xeececc,
    CompleteCancel = 0xeebb28,
    AspectSum = 0xedb140,
    LevelReached = 0xedb19c,
    LimitClass = 0xedb208,
    LineLength = 0xef68bc,
    WindowScale = 0xedb0bc,
    QuadSelection = 0xedb9fc,
    EnabledQuad = 0xedba78,
    RecordDecade = 0xef74d0,
    LevelPairFor = 0xef7570,
    RecordMode = 0xef7d1c,
    SummarizeStatistics = 0xedb05c,
    HoldOutput = 0xee40e8,
    ReleaseOutput = 0xee4128,
    ReadParameters = 0xed8af4,
    ReadStatus = 0xed8b10,
    SensorMode = 0xedb590,
    CommitDisplay = 0xeeb5b4,
    BeginDisplay = 0xed9864,
    ResetFaces = 0xeecddc,
    ShutDownFaces = 0xeecd94,
    PeakActive = 0xee9728,
    RaiseOperations = 0xef8b78,
    LowerOperations = 0xef8bc0,
    SetAuxiliary = 0xee8bc0,
    HoldFlashLine = 0xee8c18,
    RequestLine = 0xed8048,
    PlaceWindows = 0xeda9c4,
    PlaceConfigured = 0xedb160,
    SetFilterLevel = 0xedadf0,
    ResetServices = 0xeecbf4,
    OffRatio = 0xeec168,
    StartGeometry = 0xeeccc0,
    StartFaces = 0xeecc34,
    StopScannedAfterFrame = 0xed94f4,
    StopScanned = 0xed9594,
    WhiteBalance = 0xedb574,
    BlockExtent = 0xed8dc0,
    TrackFaces = 0xeecf78,
}

impl Entry {
    const fn action(self) -> Option<Action> {
        match self {
            Entry::Parameters | Entry::Status => None,
            Entry::StartThird => Some(Action::Start),
            Entry::UpdateThird => Some(Action::Update),
            Entry::StopThirdAfterFrame => Some(Action::StopAfterFrame),
            Entry::StopThird => Some(Action::Stop),
            Entry::CompleteThirdFrame => Some(Action::CompleteFrame),
            Entry::StartPrimary => Some(Action::StartPrimary),
            Entry::StopPrimary => Some(Action::StopPrimary),
            Entry::CompletePrimary => Some(Action::CompletePrimary),
            Entry::BeginFrame => Some(Action::BeginFrame),
            Entry::Initialize => Some(Action::Initialize),
            Entry::Open => Some(Action::Open),
            Entry::Close => Some(Action::Close),
            Entry::StartController => Some(Action::StartController),
            Entry::StopController => Some(Action::StopController),
            Entry::Terminate => Some(Action::Terminate),
            Entry::StartDisplay => Some(Action::StartDisplay),
            Entry::ChangeDisplay => Some(Action::ChangeDisplay),
            Entry::StopDisplayAfterFrame => Some(Action::StopDisplayAfterFrame),
            Entry::StopDisplay => Some(Action::StopDisplay),
            Entry::CompleteFirstPicture => Some(Action::CompletePicture(Picture::First)),
            Entry::CompleteSecondPicture => Some(Action::CompletePicture(Picture::Second)),
            Entry::PlacePicture => Some(Action::PlacePicture),
            Entry::ShowPicture => Some(Action::ShowPicture),
            Entry::ArmTracking => Some(Action::ArmTracking),
            Entry::SecondScanSize => Some(Action::SecondScanSize),
            Entry::SetSelection => Some(Action::SetSelection),
            Entry::StartReadoutPair => Some(Action::StartReadoutPair),
            Entry::StopReadoutPair => Some(Action::StopReadoutPair),
            Entry::CompleteReadoutPicture => Some(Action::CompleteReadoutPicture),
            Entry::WatchDisplay => Some(Action::WatchDisplay),
            Entry::ForgetDisplay => Some(Action::ForgetDisplay),
            Entry::PrepareDisplay => Some(Action::PrepareDisplay),
            Entry::StartPreparedDisplay => Some(Action::StartPreparedDisplay),
            Entry::SetService => None,
            Entry::SetLevelGrid => Some(Action::SetLevelGrid),
            Entry::SetLightLevel => Some(Action::SetLightLevel),
            Entry::ArmFaceSearch => Some(Action::ArmFaceSearch),
            Entry::SearchFaces => Some(Action::SearchFaces),
            Entry::StillSearchLevels => Some(Action::StillSearchLevels),
            Entry::CompleteFaceSearch => Some(Action::CompleteFaceSearch),
            Entry::CancelFaceSearch => Some(Action::CancelFaceSearch),
            Entry::CompleteCancel => Some(Action::CompleteCancel),
            Entry::AspectSum => Some(Action::AspectSum),
            Entry::LevelReached => Some(Action::LevelReached),
            Entry::LimitClass => Some(Action::LimitClass),
            Entry::LineLength => Some(Action::LineLength),
            Entry::WindowScale => Some(Action::WindowScale),
            Entry::QuadSelection => Some(Action::QuadSelection),
            Entry::EnabledQuad => Some(Action::EnabledQuad),
            Entry::RecordDecade => Some(Action::RecordDecade),
            Entry::LevelPairFor => Some(Action::LevelPairFor),
            Entry::RecordMode => Some(Action::RecordMode),
            Entry::SummarizeStatistics => Some(Action::SummarizeStatistics),
            Entry::HoldOutput => Some(Action::HoldOutput),
            Entry::ReleaseOutput => Some(Action::ReleaseOutput),
            Entry::ReadParameters => Some(Action::ReadParameters),
            Entry::ReadStatus => Some(Action::ReadStatus),
            Entry::SensorMode => Some(Action::SensorMode),
            Entry::CommitDisplay => Some(Action::CommitDisplay),
            Entry::BeginDisplay => Some(Action::BeginDisplay),
            Entry::ResetFaces => Some(Action::ResetFaces),
            Entry::ShutDownFaces => Some(Action::ShutDownFaces),
            Entry::PeakActive => Some(Action::PeakActive),
            Entry::RaiseOperations => Some(Action::RaiseOperations),
            Entry::LowerOperations => Some(Action::LowerOperations),
            Entry::SetAuxiliary => Some(Action::SetAuxiliary),
            Entry::HoldFlashLine => Some(Action::HoldFlashLine),
            Entry::RequestLine => Some(Action::RequestLine),
            Entry::PlaceWindows => Some(Action::PlaceWindows),
            Entry::PlaceConfigured => Some(Action::PlaceConfigured),
            Entry::SetFilterLevel => Some(Action::SetFilterLevel),
            Entry::ResetServices => Some(Action::ResetServices),
            Entry::OffRatio => Some(Action::OffRatio),
            Entry::StartGeometry => Some(Action::StartGeometry),
            Entry::StartFaces => Some(Action::StartFaces),
            Entry::StopScannedAfterFrame => Some(Action::StopScannedAfterFrame),
            Entry::StopScanned => Some(Action::StopScanned),
            Entry::WhiteBalance => Some(Action::WhiteBalance),
            Entry::BlockExtent => Some(Action::BlockExtent),
            Entry::TrackFaces => Some(Action::TrackFaces),
        }
    }
}

const RECORD_BYTES: usize = 0x12c;

#[repr(C, align(4))]
pub struct Record([u8; RECORD_BYTES]);

const _: () = assert!(size_of::<Request>() == RECORD_BYTES);

impl Record {
    fn request(&self) -> &Request { unsafe { &*(self as *const Self).cast() } }

    fn first<const N: usize>(&self) -> [u8; N] {
        let mut bytes = [0; N];
        bytes.copy_from_slice(&self.0[..N]);
        bytes
    }
}

#[repr(C)]
pub struct Step {
    entry: Entry,
    refused: u32,
    record: Record,
}

#[repr(C)]
pub struct Report {
    steps: u32,
    different: u32,
    outgoing: u32,
    /// The first step with a difference.
    step: u32,
    /// Byte offset in the state, or `IN_CALLS` plus the word's number in the calls.
    place: u32,
    stock: u32,
    owned: u32,
    /// Refused starts, checked against the intended difference and not against stock.
    refusals: u32,
    /// What stock achieved in each step: `record::effects` and `CHANGED_STATE`.
    effects: [u32; MOST_STEPS],
}

const MOST_STEPS: usize = 64;
const CHANGED_STATE: u32 = 0x20;

const IN_CALLS: usize = 0x10_0000;
const IN_REFUSAL: usize = 0x20_0000;
const IN_SERVICE: usize = 0x30_0000;

#[no_mangle]
pub static mut XM1_REPORT: Report = Report { steps: 0, different: 0, outgoing: 0, step: 0, place: 0, stock: 0, owned: 0, refusals: 0, effects: [0; MOST_STEPS] };

static mut BEFORE: State = [0; STATE_WORDS];
static mut AFTER_STOCK: State = [0; STATE_WORDS];
static mut SERVICE_BEFORE: Service = [0; SERVICE_WORDS];
static mut SERVICE_AFTER_STOCK: Service = [0; SERVICE_WORDS];
static mut CALLS_OF_STOCK: Calls = Calls::NONE;

#[no_mangle]
#[inline(never)]
extern "C" fn xm1_owned(entry: Entry, record: &Record) {
    if let Some(action) = entry.action() {
        return channel::on_port(action, record.request());
    }
    let mut controller = ProfileGeometry::new(Ram, StockPorts, Profiles::new(StockTables));
    let _ = match entry {
        Entry::Parameters => controller.apply_parameters(&Parameters::from_bytes(record.first())),
        _ => controller.apply_status(&StatusSnapshot::from_bytes(record.first())),
    };
}

fn words(calls: &Calls) -> &[u32] { unsafe { core::slice::from_raw_parts((calls as *const Calls).cast(), size_of::<Calls>() / 4) } }

/// The place and both values of the first word that differs.
fn difference(stock: &[u32], owned: &[u32]) -> Option<(usize, u32, u32)> {
    stock.iter().zip(owned).enumerate().find(|(_, (a, b))| a != b).map(|(index, (a, b))| (index, *a, *b))
}

/// Leaves the state as stock's last step left it.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare(steps: *const Step, count: u32) {
    let report = &mut XM1_REPORT;
    for index in 0..count {
        let step = &*steps.add(index as usize);
        if step.entry == Entry::SetService {
            SERVICE.write(core::mem::transmute(step.record.first::<{ 4 * SERVICE_WORDS }>()));
            report.steps += 1;
            continue;
        }
        BEFORE = STATE.read();
        SERVICE_BEFORE = SERVICE.read();
        record::begin(step.refused);
        match step.entry.action() {
            Some(action) => channel::on_stock(action, step.record.request()),
            None => {
                let stock: extern "C" fn(*const Record) -> u32 = core::mem::transmute(step.entry as usize);
                stock(&step.record);
            }
        }
        AFTER_STOCK = STATE.read();
        SERVICE_AFTER_STOCK = SERVICE.read();
        CALLS_OF_STOCK = *record::made();
        if let Some(effects) = report.effects.get_mut(index as usize) {
            let changed = difference(&BEFORE, &AFTER_STOCK).or(difference(&SERVICE_BEFORE, &SERVICE_AFTER_STOCK)).is_some();
            *effects = record::effects() | if changed { CHANGED_STATE } else { 0 };
        }

        STATE.write(BEFORE);
        SERVICE.write(SERVICE_BEFORE);
        let refusal = step.entry.action().and_then(|action| channel::refusal_holds(action, step.record.request(), step.refused));
        let found = match refusal {
            Some(true) => None,
            Some(false) => Some((IN_REFUSAL, 0, record::returned_code())),
            None => {
                STATE.write(BEFORE);
                record::begin(step.refused);
                xm1_owned(step.entry, &step.record);
                let (state, list_end) = (&*STATE, FACE_LIST.end);
                let below = difference(&AFTER_STOCK[..FACE_LIST.start], &state[..FACE_LIST.start]).map(|(word, a, b)| (word * 4, a, b));
                let above = difference(&AFTER_STOCK[list_end..], &state[list_end..]).map(|(word, a, b)| ((word + list_end) * 4, a, b));
                let in_service = difference(&SERVICE_AFTER_STOCK, &*SERVICE).map(|(word, a, b)| (word * 4 + IN_SERVICE, a, b));
                below.or(above).or(in_service).or(difference(words(&CALLS_OF_STOCK), words(record::made())).map(|(word, a, b)| (word + IN_CALLS, a, b)))
            }
        };
        report.refusals += refusal.is_some() as u32;
        if let Some((place, stock, owned)) = found {
            if report.different == 0 {
                (report.step, report.place, report.stock, report.owned) = (index, place as u32, stock, owned);
            }
            report.different += 1;
        }
        report.outgoing += CALLS_OF_STOCK.count;
        report.steps += 1;
        STATE.write(AFTER_STOCK);
        SERVICE.write(SERVICE_AFTER_STOCK);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { record::unexpected() }
