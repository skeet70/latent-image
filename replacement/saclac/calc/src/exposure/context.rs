//! The exposure context: what the shot binds for one exposure, the record snapshot the engine
//! evaluates, the selection bank, the requests built for calc, and the results other saclac
//! modules read back.

use xm1_saclac_shared::{in_place::{elements, fill}, place_field, place_fields};
use xm1_saclac_interface::calc::SharedAddress;
use xm1_saclac_interface::exposure::{CorrectionRequest, EvaluationRequest};
use xm1_saclac_interface::RecordHandle;

use crate::policy::ExposureMode;
use crate::selection::SelectionBank;
use crate::stock::record::UNBOUND;
use crate::stock::shared::{CURVE_POINTS, LEVEL_CURVES, SUBJECT_POINTS};

pub const SUBJECTS: usize = 10;
pub const SUBJECT_DETAIL_BYTES: usize = 100;
pub const SUMMARY_WORDS: usize = 10;
pub const EVALUATION_AREAS: usize = 8;

/// Calc reads subject lists in place in this layout.
#[repr(C)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Subject {
    pub id: u32,
    pub detail: [u8; SUBJECT_DETAIL_BYTES],
}

impl Default for Subject {
    fn default() -> Self { Self { id: 0, detail: [0; SUBJECT_DETAIL_BYTES] } }
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SubjectList {
    pub count: u32,
    pub entries: [Subject; SUBJECTS],
}

impl SubjectList {
    pub fn listed(&self) -> &[Subject] { &self.entries[..(self.count as usize).min(SUBJECTS)] }
}

/// What the shot binds before the engine prepares its tables.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Binding {
    /// The half-press mask; the live exposure binds 1.
    pub mask: u32,
    /// The half-press mode; the live exposure binds 4.
    pub mode: u32,
    pub exposure_mode: ExposureMode,
    /// The client's dump frame the engine fills when one is named.
    pub frame: Option<SharedAddress>,
    pub lens_reference: u32,
    pub source: u32,
    pub option: u32,
    /// The record whose focus result and adjustment tables the snapshot takes.
    pub snapshot_record: Option<RecordHandle>,
    /// The record every other profile read uses.
    pub record: Option<RecordHandle>,
    pub subjects: SubjectList,
    pub summary: [u32; SUMMARY_WORDS],
    /// The half press's refinement pass: profile policies that a suppression flag disables read 0.
    pub refinement_pass: bool,
    /// The live sequence's exposure rather than a half press's.
    pub live: bool,
}

impl Binding {
    /// The handle profile reads use; an unbound context reads the selected record.
    pub fn record_handle(&self) -> RecordHandle { self.record.unwrap_or(UNBOUND) }

    pub fn snapshot_handle(&self) -> RecordHandle { self.snapshot_record.unwrap_or(UNBOUND) }
}

/// The levels the evaluation starts from.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Levels {
    pub target: i16,
    pub start: i16,
    pub measured: u16,
    pub curve: u32,
    /// The measured level was zero and the target took its place.
    pub unmeasured: bool,
    pub policy: u32,
}

/// The record's focus result fields the engine reads.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct FocusResult {
    pub reference: u32,
    pub valid: u32,
    pub lens: u32,
    pub terms: [u16; 6],
    pub limit: i16,
    /// Nonzero: the program starts no lower than the snapshot's offset (0xf64a1c).
    pub pinned: u32,
    pub level_tables: Option<SharedAddress>,
    pub subject_levels: Option<SharedAddress>,
    pub level_bias: i16,
    pub level_classes: Option<SharedAddress>,
    /// The statistics block the focus result names (+0x48).
    pub statistics: Option<SharedAddress>,
    pub weights: [u16; 5],
    pub lens_detail: u32,
    pub levels: [i16; 5],
    pub extent: u32,
    pub adjustment: [u32; 3],
    pub adjustment_kind: u16,
    pub subject_count: u32,
    pub adjustment_level: i16,
}

/// The record taken at preparation: its focus result, judged against the bound lens reference,
/// and its adjustment tables.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Snapshot {
    /// The focus result's valid word when it was taken at the bound lens reference, else 0.
    pub valid: u32,
    pub extent: u32,
    pub offset: i16,
    pub focus: FocusResult,
    pub bounds: [i16; 4],
    /// The record's subjects; `focus.subject_levels` names one level per listed subject.
    pub subjects: SubjectList,
    pub table_words: [u32; 10],
    pub table_block: [u32; 20],
    pub limits: [i16; 6],
    pub limit_word: u32,
}

/// What set the program's start level.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum StartBound {
    /// The configured margin above the low end, or the ceiling.
    #[default]
    Margin,
    Floor,
    /// The snapshot's offset.
    Pinned,
}

impl StartBound {
    /// The word the dump frame records.
    pub const fn code(self) -> u32 {
        match self {
            Self::Margin => 0,
            Self::Floor => 1,
            Self::Pinned => 2,
        }
    }
}

/// The program's level range and its division into steps; `first..=last` are the 1-based steps
/// the evaluation spans.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct CandidateSpan {
    pub first: u8,
    pub last: u8,
    pub low: i16,
    pub high: i16,
    pub start: i16,
    pub end: i16,
    pub first_step: i16,
    pub step: i16,
    pub bound: StartBound,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ExposureStep {
    /// 0-based.
    pub index: u8,
    pub position: i16,
    /// What is left of the configured offset after the steps so far.
    pub offset: i16,
    /// The level before `converted`.
    pub level: i16,
    pub profile: u32,
    /// The next step's profile.
    pub next_profile: u32,
    pub lens_step: u32,
    /// `level` converted for `profile`.
    pub converted: u16,
    pub extended: bool,
}

pub const PROGRAM_STEPS: usize = 8;

/// One step of the span as the image task measures it.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct EvaluationArea {
    pub profile: u32,
    pub next_profile: u32,
    pub lens_step: u32,
    pub converted: u16,
    /// The step's offset above the target level.
    pub level: u16,
    pub extended: bool,
}

/// The adjustment the second evaluation path settled on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Adjustment {
    pub level: u16,
    pub state: u32,
    /// The adjustment path's code for its state and step count: 0 to 7 (0xf6b7f4).
    pub code: u8,
}

/// What the shot's exposure step and its calculation step read back from the engine.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Outcome {
    /// The scene admits a subject treatment (0xfa672c), and admits the first (0xfa66d4).
    pub treated: bool,
    pub first_treatment: bool,
    /// The adjustment path replaces the evaluation's conclusion.
    pub adjusting: bool,
    /// The snapshot's focus result stands for the current record (0xf6b890).
    pub focus_reused: bool,
}

/// The correction tables a primary exposure of a record with header byte 0x63 leaves for the
/// next exposure of another mode, and the start level they were raised to (0xf6a7c0..0xf6a88c).
/// Preparation keeps them.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SavedTables {
    pub curves: [[u16; CURVE_POINTS]; LEVEL_CURVES],
    pub subjects: [[u16; SUBJECT_POINTS]; LEVEL_CURVES],
    pub start: i16,
}

impl Default for SavedTables {
    fn default() -> Self { Self { curves: [[0; CURVE_POINTS]; LEVEL_CURVES], subjects: [[0; SUBJECT_POINTS]; LEVEL_CURVES], start: 0 } }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(test, derive(Default))]
pub struct ExposureContext {
    pub binding: Binding,
    pub levels: Levels,
    pub outcome: Outcome,
    pub snapshot: Snapshot,
    pub span: CandidateSpan,
    pub program: [ExposureStep; PROGRAM_STEPS],
    pub areas: [EvaluationArea; EVALUATION_AREAS],
    pub selection: SelectionBank,
    /// The last evaluation request built for calc (0x3c00).
    pub evaluation: EvaluationRequest,
    pub correction: CorrectionRequest,
    pub adjustment: Adjustment,
    pub saved: SavedTables,
    /// The record's metered level relative to the lens (0xf61c70..0xf61cb8).
    pub metered_level: i16,
}

// Passing an option to `fill` can copy its unspecified inactive payload.
fn initialize_absent_addresses<const N: usize>(
    slot: &mut core::mem::MaybeUninit<[Option<SharedAddress>; N]>,
) {
    for address in elements(slot) {
        address.write(None);
    }
}

impl ExposureContext {
    #[allow(unsafe_code)]
    pub fn initialize(slot: &mut core::mem::MaybeUninit<Self>) {
        let _ = |value: &Self| { let Self { binding: _, levels: _, outcome: _, snapshot: _, span: _, program: _, areas: _, selection: _, evaluation: _, correction: _, adjustment: _, saved: _, metered_level: _ } = value; };
        unsafe {
            let initialize_subjects = |slot: &mut core::mem::MaybeUninit<SubjectList>| {
                place_fields!(slot; count = 0);
                for item in elements(place_field!(slot, entries)) {
                    place_fields!(item; id = 0);
                    fill(place_field!(item, detail), 0);
                }
            };
            place_fields!(slot; metered_level = 0);
            {
                let slot = place_field!(slot, binding);
                place_fields!(slot;
                    mask = 0, mode = 0, exposure_mode = ExposureMode(0), frame = None, lens_reference = 0, source = 0,
                    option = 0, snapshot_record = None, record = None, refinement_pass = false, live = false,
                );
                initialize_subjects(place_field!(slot, subjects));
                fill(place_field!(slot, summary), 0);
            }
            {
                let slot = place_field!(slot, levels);
                place_fields!(slot; target = 0, start = 0, measured = 0, curve = 0, unmeasured = false, policy = 0);
            }
            {
                let slot = place_field!(slot, outcome);
                place_fields!(slot; treated = false, first_treatment = false, adjusting = false, focus_reused = false);
            }
            {
                let slot = place_field!(slot, snapshot);
                place_fields!(slot; valid = 0, extent = 0, offset = 0, limit_word = 0);
                {
                    let slot = place_field!(slot, focus);
                    place_fields!(slot;
                        reference = 0, valid = 0, lens = 0, limit = 0, pinned = 0, level_tables = None,
                        subject_levels = None, level_bias = 0, level_classes = None, statistics = None, lens_detail = 0,
                        extent = 0, adjustment_kind = 0, subject_count = 0, adjustment_level = 0,
                    );
                    fill(place_field!(slot, terms), 0);
                    fill(place_field!(slot, weights), 0);
                    fill(place_field!(slot, levels), 0);
                    fill(place_field!(slot, adjustment), 0);
                }
                fill(place_field!(slot, bounds), 0);
                initialize_subjects(place_field!(slot, subjects));
                fill(place_field!(slot, table_words), 0);
                fill(place_field!(slot, table_block), 0);
                fill(place_field!(slot, limits), 0);
            }
            {
                let slot = place_field!(slot, span);
                place_fields!(slot;
                    first = 0, last = 0, low = 0, high = 0, start = 0, end = 0, first_step = 0, step = 0,
                    bound = StartBound::Margin,
                );
            }
            for item in elements(place_field!(slot, program)) {
                place_fields!(item;
                    index = 0, position = 0, offset = 0, level = 0, profile = 0, next_profile = 0, lens_step = 0,
                    converted = 0, extended = false,
                );
            }
            for item in elements(place_field!(slot, areas)) {
                place_fields!(item; profile = 0, next_profile = 0, lens_step = 0, converted = 0, level = 0, extended = false);
            }
            {
                let slot = place_field!(slot, selection);
                place_fields!(slot; count = 0, filled = 0, first = 0, reference_level = 0, highest_below = 0, any_range = false);
                for item in elements(place_field!(slot, candidates)) {
                    place_fields!(item; value = 0, level = 0, state = 0);
                }
                {
                    let slot = place_field!(slot, expected);
                    place_fields!(slot; lowest = 0, highest = 0);
                }
                for item in elements(place_field!(slot, rows)) {
                    place_fields!(item; enabled = false, phase = crate::selection::RowPhase::Idle, slot = None);
                    {
                        let slot = place_field!(item, measurement);
                        place_fields!(slot; reply = 0);
                        for row in elements(place_field!(slot, pairs)) {
                            fill(row, 0);
                        }
                        fill(place_field!(slot, statistics), 0);
                    }
                }
                for item in elements(place_field!(slot, columns)) {
                    place_fields!(item; count = 0);
                    for row in elements(place_field!(item, regions)) {
                        fill(row, 0);
                    }
                }
                {
                    let slot = place_field!(slot, first_limits);
                    place_fields!(slot; lowest = false, highest = false);
                }
                {
                    let slot = place_field!(slot, second_limits);
                    place_fields!(slot; lowest = false, highest = false);
                }
            }
            {
                let slot = place_field!(slot, evaluation);
                place_fields!(slot;
                    row = 0, row_buffer = None, after_reference = false, value = 0, lower_value = 0,
                    tolerance_above = 0, tolerance_below = 0, floor = 0, direction = 0, column_count = 0,
                    column_regions = None, column_buffer = None, next_profile = 0, level_classes = None, frame = None,
                    selection_flags = None,
                );
                for row in elements(place_field!(slot, measured)) {
                    fill(row, 0);
                }
                fill(place_field!(slot, statistics), 0);
                fill(place_field!(slot, rates), 0);
                fill(place_field!(slot, dimensions), 0);
                initialize_absent_addresses(place_field!(slot, level_curves));
                initialize_absent_addresses(place_field!(slot, subject_curves));
            }
            {
                let slot = place_field!(slot, correction);
                place_fields!(slot;
                    style = 0, measurement_selection = 0, selection_kind = 0, selection_flags = 0, record_kind = 0,
                    record_44 = 0, focus_class = 0, record_32 = 0, record_3e = 0, variant = 0, lens_reference = 0,
                    selection_auxiliary = 0, image_word = 0, rate = 0, list_byte = 0, list_word = 0, start = 0,
                    start_above_target = 0, reference_offset = 0, curve_table = 0, rate_setting = 0, reference = 0,
                    second_step = false, treated = false, first_treatment = false, subjects = None, summary = None,
                    header_61 = 0, header_47 = 0, unmeasured = false, record_20 = 0, frame = None,
                );
                fill(place_field!(slot, list_words), 0);
                initialize_absent_addresses(place_field!(slot, level_curves));
                fill(place_field!(slot, ratio), 0);
                initialize_absent_addresses(place_field!(slot, subject_curves));
                initialize_absent_addresses(place_field!(slot, buffers));
            }
            {
                let slot = place_field!(slot, adjustment);
                place_fields!(slot; level = 0, state = 0, code = 0);
            }
            {
                let slot = place_field!(slot, saved);
                place_fields!(slot; start = 0);
                for row in elements(place_field!(slot, curves)) {
                    fill(row, 0);
                }
                for row in elements(place_field!(slot, subjects)) {
                    fill(row, 0);
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
#[allow(unsafe_code)]
fn initialize_exposure_context_over_nonzero_storage() {
    let mut slot = core::mem::MaybeUninit::<ExposureContext>::uninit();
    unsafe { slot.as_mut_ptr().write_bytes(0xa5, 1) };
    ExposureContext::initialize(&mut slot);
    assert_eq!(unsafe { slot.assume_init_ref() }, &ExposureContext::default());
}
