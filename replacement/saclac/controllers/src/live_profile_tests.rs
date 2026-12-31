use crate::layers::*;
use crate::live_profile::*;
use crate::live_view::{Application, Condition, Effect, MotionSetting, ReplyStatus, RestoreOptions, StopMode, StopReason, ViewRequest};
use crate::replies::{Replies, ReplyCommand as R, Values};
use std::{vec, vec::Vec};
use xm1_saclac_interface::{
    stock, Command, CommandKind as K, Completion as C, CompletionStatus, ImgDc, ImgDcOperation as Op, ImgDcRequest, RecordHandle,
};
use xm1_saclac_profile_geometry::stock::{Parameters, StatusSnapshot};

#[derive(Clone, Debug, Eq, PartialEq)]
enum Seen {
    Write(Field, u32),
    Block(Block, Vec<u32>),
    Applied(AppliedProfile),
    Descriptor(u32),
    DescriptorPair(u32, u32),
    OwnerNotified,
    Flag(GeometryFlag, bool),
    ResetSelection,
    Hold(bool),
    Claim,
    Publish(Publication),
    DisplayReset,
    ApplyParameters(Parameters),
    ApplyStatus(StatusSnapshot),
    Convert,
    BeginRecordMode,
    EndRecordMode,
    RangeUpdate,
    ClearCalculations,
    TakeOffset,
    Request(Op, Vec<u8>, Vec<C>),
    Reply(R, i32, Vec<u32>),
}

#[derive(Default)]
struct Fake {
    fields: Vec<(Field, u32)>,
    changes: Vec<Change>,
    blocks: Vec<(Block, Vec<u32>)>,
    outgrown: Vec<GeometryCheck>,
    refuse: bool,
    alternate: bool,
    lens_follows: bool,
    record_mode_disabled: bool,
    record_mode_available: bool,
    values: ConfigurationValues,
    seen: Vec<Seen>,
}

impl Fake {
    fn with(fields: &[(Field, u32)]) -> Self { Self { fields: fields.to_vec(), ..Self::default() } }
    fn field(&self, field: Field) -> u32 {
        self.fields.iter().rev().find(|(known, _)| *known == field).map_or(0, |(_, value)| *value)
    }
    fn take(&mut self) -> Vec<Seen> { core::mem::take(&mut self.seen) }
    fn requests(&self) -> Vec<(Op, Vec<u8>, Vec<C>)> {
        self.seen.iter().filter_map(|seen| match seen {
            Seen::Request(op, bytes, completions) => Some((*op, bytes.clone(), completions.clone())),
            _ => None,
        }).collect()
    }
}

impl ProfileRecord for Fake {
    fn read(&mut self, record: RecordHandle, field: Field) -> u32 { assert_eq!(record, self::record()); self.field(field) }
    fn write(&mut self, _: RecordHandle, field: Field, value: u32) {
        self.fields.push((field, value));
        self.seen.push(Seen::Write(field, value));
    }
    fn changed(&mut self, _: RecordHandle, change: Change) -> bool { self.changes.contains(&change) }
    fn read_block(&mut self, _: RecordHandle, block: Block, out: &mut [u32]) {
        if let Some((_, words)) = self.blocks.iter().find(|(known, _)| *known == block) {
            out.copy_from_slice(&words[..out.len()]);
        }
    }
    fn write_block(&mut self, _: RecordHandle, block: Block, words: &[u32]) { self.seen.push(Seen::Block(block, words.to_vec())) }
    fn mark_applied(&mut self, _: RecordHandle, profile: AppliedProfile) { self.seen.push(Seen::Applied(profile)) }
    fn select_descriptor(&mut self, _: RecordHandle, descriptor: u32) { self.seen.push(Seen::Descriptor(descriptor)) }
    fn set_descriptor_pair(&mut self, _: RecordHandle, first: u32, second: u32) { self.seen.push(Seen::DescriptorPair(first, second)) }
    fn notify_selection_owner(&mut self, _: RecordHandle) { self.seen.push(Seen::OwnerNotified) }
    fn halt_unknown_sender(&mut self, sender: UnknownSender) -> ! { std::panic::panic_any(sender) }
}

impl Geometry for Fake {
    fn value(&mut self, _: RecordHandle, value: GeometryValue) -> u32 {
        match value {
            GeometryValue::StartValue => 0x51,
            GeometryValue::SelectionMode => 0x40,
            GeometryValue::Adjustment => 0x77,
            GeometryValue::ScanSelection => 0x5c,
            GeometryValue::Format => 0x5f,
        }
    }
    fn motion(&mut self) -> u32 { 9 }
    fn outgrown(&mut self, _: RecordHandle, check: GeometryCheck) -> bool { self.outgrown.contains(&check) }
    fn admits(&mut self, _: u32, _: u32) -> bool { !self.refuse }
    fn set(&mut self, flag: GeometryFlag, on: bool) { self.seen.push(Seen::Flag(flag, on)) }
    fn alternate(&mut self) -> bool { self.alternate }
    fn lens_follows(&mut self) -> bool { self.lens_follows }
    fn reset_selection(&mut self) { self.seen.push(Seen::ResetSelection) }
}

impl Configuration for Fake {
    fn hold(&mut self, held: bool) { self.seen.push(Seen::Hold(held)) }
    fn claim_selection(&mut self) { self.seen.push(Seen::Claim) }
    fn publish(&mut self, _: RecordHandle, publication: Publication) { self.seen.push(Seen::Publish(publication)) }
    fn search_property(&mut self) -> u32 { 0 }
    fn combine_lens_pair(&mut self, first: u32, second: u32, third: u32) -> u32 { first + second + third }
}

impl DisplayRecords for Fake {
    fn reset(&mut self) { self.seen.push(Seen::DisplayReset) }
    fn parameters(&mut self) -> Parameters { Parameters::from_bytes([0; Parameters::BYTES]) }
    fn status(&mut self) -> StatusSnapshot { StatusSnapshot::from_bytes([0; StatusSnapshot::BYTES]) }
    fn apply_parameters(&mut self, parameters: &Parameters) { self.seen.push(Seen::ApplyParameters(*parameters)) }
    fn apply_status(&mut self, status: &StatusSnapshot) { self.seen.push(Seen::ApplyStatus(*status)) }
}

impl LensControl for Fake {
    fn overridden(&mut self, _: LensProbe) -> bool { panic!("the live view reads no lens probe") }
    fn value(&mut self) -> u32 { panic!("the live view reads no lens value") }
    fn position(&mut self) -> u32 { 0x1234 }
    fn mode_index(&mut self) -> u32 { panic!("the live view reads no mode index") }
    fn reference(&mut self) -> u32 { panic!("the live view reads no lens reference") }
    fn step(&mut self) -> u32 { panic!("the live view reads no lens step") }
    fn channel(&mut self) -> (u32, u16) { panic!("the live view reads no lens channel fraction") }
    fn third_notice(&mut self) -> u32 { panic!("the live view reads no lens notice") }
    fn configured_channel(&mut self) -> u32 { 0x11 }
}

impl MirrorSources for Fake {
    fn capture_window(&mut self, mode: u32, ratio: u32) -> Option<[u32; 2]> { (mode != 0).then_some([mode, ratio]) }
    fn collapse_index(&mut self, index: u32) -> u32 { index + 1 }
    fn linearize(&mut self, value: u32) -> u32 { value.wrapping_add(2) }
}

impl RecordMode for Fake {
    fn initialize(&mut self) -> bool { !self.record_mode_disabled }
    fn available(&mut self, channel: RecordChannel) -> bool {
        assert_eq!(channel, RecordChannel::LiveView);
        self.record_mode_available
    }
    fn begin(&mut self, channel: RecordChannel) {
        assert_eq!(channel, RecordChannel::LiveView);
        self.seen.push(Seen::BeginRecordMode)
    }
    fn finish(&mut self) { self.seen.push(Seen::EndRecordMode) }
}

impl SharedHelpers for Fake {
    fn update_selection_range(&mut self, _: RecordHandle) { self.seen.push(Seen::RangeUpdate) }
    fn clear_calculations(&mut self) { self.seen.push(Seen::ClearCalculations) }
    fn searched_lens_pair(&mut self, _: RecordHandle) -> u32 { 500 }
    fn convert_resource(&mut self, _: RecordHandle) { self.seen.push(Seen::Convert) }
}

impl Pipeline for Fake {
    fn stop_queried(&mut self) -> bool { true }
}

impl ConfigurationSource for Fake {
    fn values(&mut self, _: RecordHandle) -> ConfigurationValues { self.values }
    fn take_offset(&mut self, _: RecordHandle) -> u16 { self.seen.push(Seen::TakeOffset); 0x0102 }
}

impl ImgDc for Fake {
    type Error = ();
    fn request(&mut self, request: ImgDcRequest<'_>) -> Result<(), ()> {
        self.seen.push(Seen::Request(request.operation, request.parameters.bytes().to_vec(), request.completions.to_vec()));
        Ok(())
    }
}

impl Replies for Fake {
    fn reply(&mut self, command: R, status: CompletionStatus, values: Values<'_>) {
        let Values::Words(words) = values else { panic!("the live view's replies carry words") };
        self.seen.push(Seen::Reply(command, status.0, words.to_vec()))
    }
}

impl Layers for Fake {
    type Profile = Self;
    type Geometry = Self;
    type Configuration = Self;
    type Display = Self;
    type RecordMode = Self;
    type Helpers = Self;
    type Pipeline = Self;
    type Source = Self;
    type ImgDc = Self;
    type Replies = Self;
    type Lens = Self;
    type Sources = Self;
    fn profile(&mut self) -> &mut Self { self }
    fn geometry(&mut self) -> &mut Self { self }
    fn configuration(&mut self) -> &mut Self { self }
    fn display(&mut self) -> &mut Self { self }
    fn record_mode(&mut self) -> &mut Self { self }
    fn helpers(&mut self) -> &mut Self { self }
    fn pipeline(&mut self) -> &mut Self { self }
    fn source(&mut self) -> &mut Self { self }
    fn imgdc(&mut self) -> &mut Self { self }
    fn replies(&mut self) -> &mut Self { self }
    fn lens(&mut self) -> &mut Self { self }
    fn mirror_sources(&mut self) -> &mut Self { self }
}

fn record() -> RecordHandle { stock::record_handle_from_a2(0x16a0_0490) }

fn command(kind: K, words: &[u32]) -> (K, Vec<u8>) {
    (kind, words.iter().flat_map(|word| word.to_le_bytes()).collect())
}

fn entered((kind, bytes): &(K, Vec<u8>)) -> Command<'_> { Command { kind: *kind, parameters: stock::parameters(bytes) } }

fn words(bytes: &[u8]) -> Vec<u32> {
    bytes.chunks_exact(4).map(|chunk| u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]])).collect()
}

#[test]
fn view_start_carries_the_start_value_and_whether_it_is_measured() {
    let mut fake = Fake::default();
    LiveProfile::new().view(ViewRequest::Start { measured: true }, record(), &mut fake);
    let requests = fake.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, Op::Request13);
    assert_eq!(words(&requests[0].1)[1..], [0x51, 1]);
    assert_eq!(requests[0].2, vec![C::Image3f]);
}

#[test]
fn restore_and_refresh_share_the_restart_request_with_their_own_words() {
    let mut fake = Fake::with(&[(Field::RefreshValue, 0x44)]);
    let mut live = LiveProfile::new();
    live.view(ViewRequest::Restore(RestoreOptions { first: true, second: false, negative: true }), record(), &mut fake);
    live.view(ViewRequest::Refresh(MotionSetting(5)), record(), &mut fake);
    let requests = fake.requests();
    assert_eq!(requests.iter().map(|request| request.0).collect::<Vec<_>>(), vec![Op::Request16, Op::Request16]);
    assert_eq!(words(&requests[0].1)[1..], [0, 0, 0x8000_0001]);
    assert_eq!(words(&requests[1].1)[1..], [0x44, 5, 3]);
    assert!(requests.iter().all(|request| request.2 == vec![C::Image40]));
}

#[test]
fn view_stop_records_the_pipeline_query_and_sends_the_stop_mode() {
    let mut fake = Fake::default();
    let mut live = LiveProfile::new();
    for mode in [StopMode::Plain, StopMode::Secondary, StopMode::SecondaryNegative] {
        live.view(ViewRequest::Stop(mode), record(), &mut fake);
    }
    assert!(fake.seen.contains(&Seen::Write(Field::StopQueried, 1)));
    let modes: Vec<u32> = fake.requests().iter().map(|request| words(&request.1)[1]).collect();
    assert_eq!(modes, vec![0, 1, 6]);
    assert!(fake.requests().iter().all(|request| request.0 == Op::Request27 && request.2 == vec![C::Image42]));
}

#[test]
fn suspend_marks_the_suspension_block_only_when_the_selection_callback_is_armed() {
    let mut idle = Fake::default();
    LiveProfile::new().view(ViewRequest::Suspend, record(), &mut idle);
    assert!(!idle.seen.iter().any(|seen| matches!(seen, Seen::Block(..))));

    let mut armed = Fake::with(&[(Field::SelectionCallbackArmed, 1)]);
    armed.blocks.push((Block::Suspension, (0..19).collect()));
    LiveProfile::new().view(ViewRequest::Suspend, record(), &mut armed);
    let mut marked: Vec<u32> = (0..19).collect();
    marked[17] = 4;
    assert_eq!(armed.seen[0], Seen::Block(Block::Suspension, marked));
    assert_eq!(armed.requests()[0].0, Op::Request28);
}

#[test]
fn resume_resets_the_selection_buffers_unless_the_profile_is_selected() {
    let mut unselected = Fake::default();
    LiveProfile::new().view(ViewRequest::Resume, record(), &mut unselected);
    assert!(matches!(unselected.seen[0], Seen::Request(Op::Request29, _, _)));
    assert_eq!(unselected.seen[1], Seen::ResetSelection);

    let mut selected = Fake::with(&[(Field::Selection, 1)]);
    LiveProfile::new().view(ViewRequest::Resume, record(), &mut selected);
    assert_eq!(selected.seen.len(), 1);
}

#[test]
fn adjustment_carries_the_selection_word_only_when_asked() {
    let mut fake = Fake::with(&[(Field::ViewActive, 1), (Field::SelectionPending, 2), (Field::AdjustmentFirst, 7), (Field::AdjustmentSecond, 8)]);
    let mut live = LiveProfile::new();
    live.view(ViewRequest::Adjust { selection: true }, record(), &mut fake);
    live.view(ViewRequest::Adjust { selection: false }, record(), &mut fake);
    let requests = fake.requests();
    assert_eq!(words(&requests[0].1)[1..], [3, 0x40, 7, 8]);
    assert_eq!(words(&requests[1].1)[1..], [0, 0x40, 7, 8]);
    assert!(requests.iter().all(|request| request.0 == Op::Request34 && request.1.len() == 20 && request.2 == vec![C::Image63]));
}

#[test]
fn window_request_carries_the_window_word() {
    let mut fake = Fake::default();
    LiveProfile::new().view(ViewRequest::Window(0x1234), record(), &mut fake);
    let requests = fake.requests();
    assert_eq!((requests[0].0, words(&requests[0].1)[1], requests[0].2.clone()), (Op::Request18, 0x1234, vec![C::Image65]));
}

#[test]
fn configuration_lays_out_the_profile_values_and_the_preparation_it_follows() {
    let mut fake = Fake::with(&[(Field::Selection, 1), (Field::ViewMode, 3), (Field::ViewLocked, 1), (Field::SelectionNotifies, 1), (Field::ViewActive, 1)]);
    fake.values = ConfigurationValues {
        head: [1, 2, 3],
        group: ValueGroup { first: 0x10, seventh: 0x20, eleventh: 0x30, ..ValueGroup::default() },
        converted: [0x111, 0x222],
        properties: [0xa, 0xb, 0xc, 0xd],
        classes: [9, 2],
        restarts: 0x99,
        ..ConfigurationValues::default()
    };
    let mut live = LiveProfile::new();
    let primary = command(K::Command02, &[0, 0, 0, 2, 0]);
    live.prepare(Some(entered(&primary)), record(), &mut fake);
    fake.take();
    live.view(ViewRequest::Configure(MotionSetting(0)), record(), &mut fake);
    let requests = fake.requests();
    let (operation, bytes, completions) = &requests[0];
    assert_eq!((*operation, bytes.len()), (Op::Request26, 232));
    assert_eq!(completions, &vec![C::Image41, C::Accessor4a, C::Accessor4b]);
    let payload = words(bytes);
    assert_eq!(payload[3..7], [1, 1, 2, 3]);
    assert_eq!(payload[0x44 / 4], 3);
    assert_eq!((payload[0x48 / 4], payload[0x6c / 4]), (0x10, 0x10));
    assert_eq!((bytes[0x90], bytes[0x91], bytes[0x9e], bytes[0x9f]), (16, 16, 7, 7));
    assert_eq!(u16::from_le_bytes([bytes[0xa0], bytes[0xa1]]), 0xb);
    assert_eq!(u16::from_le_bytes([bytes[0xa2], bytes[0xa3]]), 0xa);
    assert_eq!(payload[0xa8 / 4], 0x0222_0111);
    assert_eq!(payload[0xb0 / 4], 0x40);
    assert_eq!((bytes[0xc9], bytes[0xca]), (6, 2));
    assert_eq!(payload[0xd0 / 4], 1);
    assert_eq!(u16::from_le_bytes([bytes[0xd8], bytes[0xd9]]), 0x0102);
    assert_eq!((bytes[0xda], bytes[0xdc], bytes[0xdd], bytes[0xdf]), (9, 1, 3, 0));
    assert_eq!(payload[0xe4 / 4], 0x99);
    assert!(fake.seen.contains(&Seen::Flag(GeometryFlag::Configuring, true)));
    let applied: Vec<_> = fake.seen.iter().filter(|seen| matches!(seen, Seen::ApplyParameters(_) | Seen::ApplyStatus(_))).collect();
    assert_eq!(applied.len(), 2, "the configuration mirrors both display records");
}

#[test]
fn primary_preparation_asks_for_the_live_sequence_when_its_fourth_word_is_zero() {
    let mut fake = Fake::default();
    let mut live = LiveProfile::new();
    let preparation = live.prepare(Some(entered(&command(K::Command02, &[0, 0, 0, 0, 0]))), record(), &mut fake);
    assert!(preparation.sequence);
    let seen = fake.take();
    assert_eq!(seen[..3], [Seen::Claim, Seen::DisplayReset, Seen::RangeUpdate]);
    assert!(seen.contains(&Seen::Write(Field::PreparationSecond, 1)));
    assert!(seen.contains(&Seen::ResetSelection));
    assert!(seen.contains(&Seen::Write(Field::PendingOutput, 0)));

    let preparation = live.prepare(Some(entered(&command(K::Command02, &[0, 0, 0, 2, 0]))), record(), &mut fake);
    assert!(!preparation.sequence);
    assert!(!fake.take().contains(&Seen::ResetSelection));
}

#[test]
fn the_capture_command_sets_the_adjustment_flag_and_the_release_clears_it() {
    // 0xfa7ff8's only two call sites: the capture command (FUN_00f308d4 case 9) sets the
    // adjustment block's +0x48 flag at 0xf30bfc and the release command (case 10) clears it
    // at 0xf30c08 (`id5.dis:843828-843831`). Root's `GeometryFlag::Capture` is that flag.
    let mut fake = Fake::default();
    let mut live = LiveProfile::new();
    live.prepare(Some(entered(&command(K::Command09, &[]))), record(), &mut fake);
    let seen = fake.take();
    assert_eq!(seen.iter().filter(|seen| matches!(seen, Seen::Flag(GeometryFlag::Capture, _))).count(), 1);
    assert!(seen.contains(&Seen::Flag(GeometryFlag::Capture, true)));
    assert!(seen.contains(&Seen::Flag(GeometryFlag::Alternate, false)));

    live.prepare(Some(entered(&command(K::Command0a, &[]))), record(), &mut fake);
    assert_eq!(fake.take(), vec![Seen::Flag(GeometryFlag::Capture, false)]);
}

#[test]
fn autofocus_preparation_stops_with_the_first_changed_group_in_order() {
    let mut fake = Fake::default();
    fake.changes = vec![Change::StopFour, Change::StopFive];
    let preparation = LiveProfile::new().prepare(Some(entered(&command(K::Autofocus, &[]))), record(), &mut fake);
    assert!(matches!(preparation.stop, StopReason::Change(code) if code.get() == 5));
}

#[test]
fn command22_preparation_with_its_change_flag_stops_without_touching_the_modes() {
    let mut fake = Fake::default();
    let preparation = LiveProfile::new().prepare(Some(entered(&command(K::Command22, &[0, 1]))), record(), &mut fake);
    assert!(matches!(preparation.stop, StopReason::Change(code) if code.get() == 2));
    assert!(fake.take().is_empty());
}

#[test]
fn preparation_without_a_command_leaves_the_default_modes() {
    let mut fake = Fake::default();
    LiveProfile::new().prepare(None, record(), &mut fake);
    assert_eq!(fake.take(), vec![
        Seen::Write(Field::PreparationFirst, 2), Seen::Write(Field::PreparationSecond, 2), Seen::Write(Field::PreparationThird, 1),
    ]);
}

#[test]
fn command17_is_refused_restarts_or_applies_and_reports_its_selection() {
    let mut live = LiveProfile::new();
    let mut refusing = Fake { refuse: true, ..Fake::default() };
    let change = command(K::Command17, &[0xdefa04, 2, 1, 0x10, 0, 0, 0, 0, 5, 6]);
    assert_eq!(live.apply(entered(&change), record(), &mut refusing), Application::Refused);

    let mut fake = Fake { outgrown: vec![GeometryCheck::Command17], ..Fake::default() };
    let selecting = command(K::Command17, &[0xdefa04, 1, 1, 0x10, 0, 0, 0, 0, 5, 6]);
    assert_eq!(live.apply(entered(&selecting), record(), &mut fake), Application::Applied);
    assert!(fake.seen.contains(&Seen::Write(Field::Command17First, 0x10)));
    assert!(live.condition(Condition::SelectionActive, None, record(), &mut fake));

    let clearing = command(K::Command17, &[0xdefa04, 2, 0, 0, 0, 0, 0, 0, 0, 0]);
    let mut fresh = Fake { outgrown: vec![GeometryCheck::Command17], ..Fake::default() };
    assert_eq!(live.apply(entered(&clearing), record(), &mut fresh), Application::Restart);
    assert!(!live.condition(Condition::SelectionActive, None, record(), &mut fresh));
}

/// Applies a Command17 that sets every selection bit, and returns the words it wrote to words
/// 3, 6, 8 and 9's cells.
fn selection_cells(words: [u32; 10]) -> [u32; 4] {
    let mut fake = Fake::default();
    LiveProfile::new().apply(entered(&command(K::Command17, &words)), record(), &mut fake);
    [Field::Command17First, Field::Command17Fourth, Field::Command17Fifth, Field::Command17Sixth].map(|field| fake.field(field))
}

const VECTORS: [u32; 7] = [0xe59ff018; 7];

#[test]
fn the_reccont_sender_defines_every_callback_word() {
    assert_eq!(selection_cells([0xdefa04, 0x2f, 0x2f, 0xdef72c, 4, 5, 0xdef700, 7, 0xdef6c4, 0xdefa30]), [0xdef72c, 0xdef700, 0xdef6c4, 0xdefa30]);
}

#[test]
fn the_cleared_sender_leaves_word_9_undefined() {
    assert_eq!(selection_cells([0xdc26d4, 0x2f, 0x2f, 0, 0, 0, 0, 0, 0, 0x01e0_4c20]), [0; 4]);
}

#[test]
fn the_null_source_sender_defines_none_of_words_3_to_9() {
    let mut words = [0xdc2694, 0x2f, 0x2f, 0, 0, 0, 0, 0, 0, 0];
    words[3..].copy_from_slice(&VECTORS);
    assert_eq!(selection_cells(words), [0; 4]);
}

#[test]
fn an_undefined_word_is_none_where_the_same_word_from_a_defining_sender_is_kept() {
    let mut words = [0xdefa04, 0x2f, 0x2f, 0, 0, 0, 0, 0, 0, 0];
    words[3..].copy_from_slice(&VECTORS);
    assert_eq!(selection_cells(words), [0xe59ff018; 4]);
    words[0] = 0xdc2694;
    assert_eq!(selection_cells(words), [0; 4]);
}

#[test]
fn a_command17_from_an_unknown_sender_halts_with_its_word_0_before_writing() {
    let mut fake = Fake::default();
    let unknown = command(K::Command17, &[0xc17, 0x2f, 0x2f, 1, 2, 3, 4, 5, 6, 7]);
    let halted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| LiveProfile::new().apply(entered(&unknown), record(), &mut fake)));
    assert_eq!(halted.err().and_then(|payload| payload.downcast::<UnknownSender>().ok()).map(|sender| *sender), Some(UnknownSender(0xc17)));
    assert_eq!(fake.take(), vec![]);
}

#[test]
fn prepare_parameters_set_or_clear_the_enabled_flags() {
    let mut fake = Fake::with(&[(Field::SelectionEnables, 0b1100)]);
    let prepare = command(K::Prepare, &[0, 0b0011, 0b0001, 7, 8]);
    assert_eq!(LiveProfile::new().apply(entered(&prepare), record(), &mut fake), Application::Applied);
    assert_eq!(fake.take(), vec![
        Seen::Write(Field::SelectionEnables, 0b0011),
        Seen::Write(Field::SelectionFlags, 0b1101),
        Seen::Write(Field::PrepareFirst, 7),
        Seen::Write(Field::PrepareSecond, 8),
    ]);
}

#[test]
fn profile_commands_restart_the_view_as_their_geometry_requires() {
    let mut live = LiveProfile::new();
    let mut fake = Fake::default();
    assert_eq!(live.apply(entered(&command(K::Command21, &[0, 4])), record(), &mut fake), Application::Restart);
    assert_eq!(live.apply(entered(&command(K::Command20, &[0, 4])), record(), &mut fake), Application::Applied);
    let mut locked = Fake::with(&[(Field::ViewMode, 3)]);
    assert_eq!(live.apply(entered(&command(K::Command23, &[0, 1, 2])), record(), &mut locked), Application::Restart);
    assert_eq!(locked.take()[..2], [Seen::Write(Field::SelectionTaken, 1), Seen::Write(Field::Command23Second, 2)]);
}

#[test]
fn primary_and_secondary_profiles_replace_the_selection_and_record_which_applied() {
    let mut live = LiveProfile::new();
    let mut fake = Fake::default();
    live.apply(entered(&command(K::Command02, &[0, 0, 0xffff_ffff])), record(), &mut fake);
    let seen = fake.take();
    assert_eq!(seen[0], Seen::Applied(AppliedProfile::Primary));
    assert!(matches!(seen[1..], [Seen::ApplyParameters(_), Seen::ApplyStatus(_)]));
    assert!(live.condition(Condition::PrimaryApplied, None, record(), &mut fake));
    live.apply(entered(&command(K::Command03, &[0, 0, 0, 9])), record(), &mut fake);
    assert_eq!(fake.take(), vec![Seen::Applied(AppliedProfile::Secondary), Seen::Descriptor(9)]);
    assert!(!live.condition(Condition::PrimaryApplied, None, record(), &mut fake));
}

#[test]
fn command1d_restarts_when_the_view_mode_and_the_requested_mode_agree() {
    let mut live = LiveProfile::new();
    for (view_mode, requested, restart) in [(3, 3, true), (3, 1, false), (1, 3, false), (1, 1, true)] {
        let mut fake = Fake::with(&[(Field::ViewMode, view_mode)]);
        let change = command(K::Command1d, &[0, requested]);
        assert_eq!(live.condition(Condition::Command1dRestart, Some(entered(&change)), record(), &mut fake), restart);
    }
    let mut forced = Fake::with(&[(Field::Command1dRestarts, 1)]);
    assert!(live.condition(Condition::Command1dRestart, None, record(), &mut forced));
}

#[test]
fn direct_start_is_refused_only_in_the_locked_third_view_mode() {
    let mut live = LiveProfile::new();
    assert!(live.condition(Condition::DirectStart, None, record(), &mut Fake::with(&[(Field::ViewMode, 3)])));
    assert!(!live.condition(Condition::DirectStart, None, record(), &mut Fake::with(&[(Field::ViewMode, 3), (Field::ViewLocked, 1)])));
}

#[test]
fn record_mode_begins_only_when_it_initializes_and_its_channel_is_available() {
    let mut live = LiveProfile::new();
    let mut disabled = Fake { record_mode_disabled: true, record_mode_available: true, ..Fake::default() };
    live.effect(Effect::BeginRecordMode, record(), &mut disabled);
    assert!(disabled.take().is_empty());
    let mut unavailable = Fake::default();
    live.effect(Effect::BeginRecordMode, record(), &mut unavailable);
    assert!(unavailable.take().is_empty());
    let mut idle = Fake { record_mode_available: true, ..Fake::default() };
    live.effect(Effect::BeginRecordMode, record(), &mut idle);
    live.effect(Effect::FinishRecordMode, record(), &mut idle);
    assert_eq!(idle.take(), vec![Seen::BeginRecordMode, Seen::EndRecordMode]);
}

#[test]
fn statistics_preparation_sets_and_clears_the_first_selection_flag() {
    let mut live = LiveProfile::new();
    let mut fake = Fake::with(&[(Field::SelectionFlags, 0b110)]);
    live.effect(Effect::StatisticsPreparation(true), record(), &mut fake);
    live.effect(Effect::StatisticsPreparation(false), record(), &mut fake);
    assert_eq!(fake.take(), vec![Seen::Write(Field::SelectionFlags, 0b111), Seen::Write(Field::SelectionFlags, 0b110)]);
}

#[test]
fn autofocus_change_decided_by_the_view_mode_restarts_only_in_mode_three() {
    let mut live = LiveProfile::new();
    let autofocus = command(K::Autofocus, &[]);
    let mut third = Fake { changes: vec![Change::ModeDecides], ..Fake::with(&[(Field::ViewMode, 3)]) };
    assert_eq!(live.apply(entered(&autofocus), record(), &mut third), Application::Restart);
    let mut first = Fake { changes: vec![Change::ModeDecides], ..Fake::default() };
    assert_eq!(live.apply(entered(&autofocus), record(), &mut first), Application::Applied);
}

#[test]
fn autofocus_area_change_restarts_unless_the_profile_is_selected() {
    let mut live = LiveProfile::new();
    let autofocus = command(K::Autofocus, &[]);
    let mut unselected = Fake { changes: vec![Change::AutofocusArea], ..Fake::default() };
    assert_eq!(live.apply(entered(&autofocus), record(), &mut unselected), Application::Restart);
    let mut selected = Fake { changes: vec![Change::AutofocusArea], ..Fake::with(&[(Field::Selection, 1)]) };
    assert_eq!(live.apply(entered(&autofocus), record(), &mut selected), Application::Applied);
}

#[test]
fn autofocus_change_that_outgrows_the_view_restarts_it_without_mirroring() {
    let mut fake = Fake { changes: vec![Change::Geometry, Change::Shift], outgrown: vec![GeometryCheck::Autofocus], ..Fake::default() };
    let autofocus = command(K::Autofocus, &[]);
    assert_eq!(LiveProfile::new().apply(entered(&autofocus), record(), &mut fake), Application::Restart);
    let seen = fake.take();
    assert!(!seen.iter().any(|seen| matches!(seen, Seen::ApplyParameters(_) | Seen::ApplyStatus(_))));
    assert!(seen.contains(&Seen::Publish(Publication::Window)));
}

#[test]
fn autofocus_change_kept_running_mirrors_and_publishes_what_changed() {
    let mut fake = Fake { changes: vec![Change::SelectionMode, Change::Shift], ..Fake::default() };
    let autofocus = command(K::Autofocus, &[]);
    assert_eq!(LiveProfile::new().apply(entered(&autofocus), record(), &mut fake), Application::Applied);
    let seen = fake.take();
    let [Seen::ApplyStatus(status)] = seen.iter().filter(|seen| matches!(seen, Seen::ApplyParameters(_) | Seen::ApplyStatus(_))).cloned().collect::<Vec<_>>()[..] else {
        panic!("one status mirror: {seen:?}")
    };
    assert_eq!((status.processing_option(), status.format(), status.query_mode()), (0x40, 0x5f, 0));
    let published: Vec<_> = seen.iter().filter_map(|seen| match seen { Seen::Publish(p) => Some(*p), _ => None }).collect();
    assert_eq!(published, vec![Publication::SelectionMode, Publication::Position, Publication::Range]);
    assert!(seen.contains(&Seen::Write(Field::AutofocusRelease, 0)));
}

#[test]
fn autofocus_lens_range_change_rewrites_both_lens_slots_when_the_pair_moved() {
    let mut parameters = vec![0u32; 40];
    parameters[38] = 10;
    let autofocus = command(K::Autofocus, &parameters);
    let mut moved = Fake { changes: vec![Change::LensRange], lens_follows: true, ..Fake::with(&[(Field::LensRange, 100)]) };
    moved.blocks.push((Block::Lens(LensSlot::Current), vec![1, 2]));
    LiveProfile::new().apply(entered(&autofocus), record(), &mut moved);
    let seen = moved.take();
    assert!(seen.contains(&Seen::Block(Block::Lens(LensSlot::Current), vec![10, 120])));
    assert!(seen.contains(&Seen::Block(Block::Lens(LensSlot::Next), vec![10, 120])));

    let mut held = Fake { changes: vec![Change::LensRange], lens_follows: true, ..Fake::with(&[(Field::LensRange, 13)]) };
    held.blocks.push((Block::Lens(LensSlot::Current), vec![1, 2]));
    LiveProfile::new().apply(entered(&autofocus), record(), &mut held);
    assert!(!held.take().iter().any(|seen| matches!(seen, Seen::Block(Block::Lens(_), _))));
}

fn replied(command: Option<K>, status: ReplyStatus, fake: &mut Fake) -> Vec<Seen> {
    LiveProfile::new().reply(command, status, record(), fake);
    fake.take()
}

#[test]
fn finished_commands_are_answered_through_their_own_reply_with_the_outcome() {
    for (kind, answered) in [
        (K::HalfRelease, R::HalfRelease),
        (K::Command1d, R::Command1d),
        (K::Command1e, R::Command1e),
        (K::Command20, R::Command20),
        (K::Command21, R::Command21),
        (K::Command22, R::Command22),
        (K::Command23, R::Command23),
        (K::Prepare26, R::Prepare26),
        (K::Command29, R::Command29),
    ] {
        let mut fake = Fake::default();
        assert_eq!(replied(Some(kind), ReplyStatus::Accepted, &mut fake), vec![Seen::Reply(answered, 0, vec![])]);
        assert_eq!(replied(Some(kind), ReplyStatus::Rejected, &mut fake), vec![Seen::Reply(answered, 21, vec![])]);
    }
}

#[test]
fn prepare_is_answered_with_the_selection_flags() {
    let mut fake = Fake::with(&[(Field::SelectionFlags, 0b101)]);
    assert_eq!(replied(Some(K::Prepare), ReplyStatus::Accepted, &mut fake), vec![Seen::Reply(R::Prepare, 0, vec![0b101])]);
}

#[test]
fn capture_changes_are_answered_through_command09() {
    let mut fake = Fake::default();
    for status in [ReplyStatus::Accepted, ReplyStatus::Rejected] {
        assert_eq!(replied(Some(K::Command09), status, &mut fake), vec![Seen::Reply(R::Command09, 15, vec![0])]);
    }
    assert_eq!(replied(Some(K::Command0a), ReplyStatus::Accepted, &mut fake), vec![Seen::Reply(R::Command09, 0, vec![0])]);
    assert_eq!(replied(Some(K::Command0a), ReplyStatus::Rejected, &mut fake), vec![Seen::Reply(R::Command09, 21, vec![0])]);
}

fn focus_blocks() -> Fake {
    let mut fake = Fake::default();
    fake.blocks = vec![
        (Block::Release, vec![0x40; 33]),
        (Block::FocusConfirmation, vec![0x80; 8]),
        (Block::MeasuredWindow, vec![0x50; 5]),
        (Block::FocusHistory, vec![0x20; 20]),
    ];
    fake
}

fn cleared(block: Block, length: usize, indices: &[usize], fill: u32) -> Seen {
    let mut words = vec![fill; length];
    indices.iter().for_each(|&index| words[index] = 0);
    Seen::Block(block, words)
}

fn focus_cleared() -> Vec<Seen> {
    vec![
        cleared(Block::Release, 33, &[1, 24], 0x40),
        cleared(Block::FocusConfirmation, 8, &[0], 0x80),
        cleared(Block::MeasuredWindow, 5, &[3], 0x50),
    ]
}

#[test]
fn secondary_profile_and_autofocus_clear_focus_state_without_an_answer() {
    let mut fake = focus_blocks();
    let mut expected = focus_cleared();
    expected.push(cleared(Block::FocusHistory, 20, &[0, 1], 0x20));
    assert_eq!(replied(Some(K::Command03), ReplyStatus::Accepted, &mut fake), expected);
    assert_eq!(replied(Some(K::Autofocus), ReplyStatus::Accepted, &mut fake), vec![cleared(Block::FocusHistory, 20, &[0], 0x20)]);
}

#[test]
fn command17_clears_focus_state_when_nothing_stays_selected() {
    let mut fake = focus_blocks();
    let mut expected = focus_cleared();
    expected.push(cleared(Block::FocusHistory, 20, &[0], 0x20));
    expected.push(cleared(Block::FocusHistory, 20, &[0, 1], 0x20));
    expected.push(Seen::Reply(R::Command17, 0, vec![]));
    assert_eq!(replied(Some(K::Command17), ReplyStatus::Accepted, &mut fake), expected);

    let mut selected = Fake { fields: vec![(Field::Command17Selection, 2)], ..focus_blocks() };
    assert_eq!(replied(Some(K::Command17), ReplyStatus::Accepted, &mut selected), vec![Seen::Reply(R::Command17, 0, vec![])]);
}

#[test]
fn rejected_command17_is_answered_with_its_own_status_and_clears_nothing() {
    let mut fake = focus_blocks();
    assert_eq!(replied(Some(K::Command17), ReplyStatus::Rejected, &mut fake), vec![Seen::Reply(R::Command17, -96, vec![])]);
}

#[test]
fn commands_the_live_view_does_not_answer_and_no_command_leave_no_trace() {
    let mut fake = focus_blocks();
    for command in [None, Some(K::Command02), Some(K::Command11), Some(K::Command1f), Some(K::Command13)] {
        assert_eq!(replied(command, ReplyStatus::Accepted, &mut fake), vec![]);
    }
}

fn applied(seen: &[Seen]) -> (Option<Parameters>, Option<StatusSnapshot>) {
    let parameters = seen.iter().find_map(|seen| match seen { Seen::ApplyParameters(parameters) => Some(*parameters), _ => None });
    let status = seen.iter().find_map(|seen| match seen { Seen::ApplyStatus(status) => Some(*status), _ => None });
    (parameters, status)
}

#[test]
fn the_primary_profile_is_mirrored_into_both_display_records() {
    let mut fake = Fake::with(&[
        (Field::FormatRatio, 0x0003_0004),
        (Field::Selection, 1),
        (Field::ExposureFirst, 0x21),
        (Field::ExposureSecond, 0x22),
        (Field::FormatMode, 6),
        (Field::ExposureSixth, 0x26),
        (Field::ExposureSeventh, 0x27),
        (Field::ExposureEighth, 0x28),
        (Field::DisplayStatusByte, 0x1a0),
        (Field::DisplayMode, 0x38),
        (Field::DisplayModeFirst, 0x3c),
        (Field::DisplayModeSecond, 0x40),
        (Field::DisplayModeByte, 0xff),
        (Field::DisplayScanIndex, 0xc0),
    ]);
    let mut live = LiveProfile::new();
    live.apply(entered(&command(K::Command02, &[0, 0, 0xffff_ffff])), record(), &mut fake);
    let (Some(parameters), Some(status)) = applied(&fake.seen) else { panic!("{:?}", fake.seen) };
    assert_eq!(parameters.format_ratio(), [4, 3]);
    assert_eq!((parameters.mode(), parameters.mode_first(), parameters.mode_second(), parameters.mode_byte()), (0x38, 0x3c, 0x40, -1));
    assert_eq!((status.output_mode(), status.processing_option(), status.geometry_enabled(), status.geometry_kind()), (1, 0x40, 0x21, 0x22));
    assert_eq!(status.dimensions(), [6, 0x0003_0004]);
    assert_eq!((status.scan_selection(), status.query_mode(), status.format(), status.record_kinds()), (0x5c, 0x26, 0x5f, [0x27, 0x28]));
    assert_eq!((status.at_a0(), status.scan_index()), (0xa0, 0xc0));
}

#[test]
fn the_view_configuration_is_mirrored_with_the_lens_and_the_profile() {
    let mut fake = Fake::with(&[(Field::DisplayOutput, 0x2c), (Field::Command1dRestarts, 0xb0), (Field::PreparationRestorable, 1)]);
    fake.values.group = ValueGroup { first: 0x100, fifth: 7, sixth: 0xfffe, seventh: 5, eighth: 0xffff, ..ValueGroup::default() };
    fake.values.restorable = 1;
    fake.values.level = 0x0130;
    fake.values.windows = [[1, 2, 3], [4, 5, 6]];
    fake.values.converted = [0x10, 0x20];
    LiveProfile::new().view(ViewRequest::Configure(MotionSetting(0)), record(), &mut fake);
    let (Some(parameters), Some(status)) = applied(&fake.seen) else { panic!("{:?}", fake.seen) };
    assert_eq!((parameters.profile_word(), parameters.limit(), parameters.secondary_limit()), (0x130, -2, 5));
    assert_eq!((parameters.index(), parameters.index_scale(), parameters.mode_shift()), (8, 0x11, 0x1234));
    assert_eq!((parameters.area(), parameters.format_ratio(), parameters.quad_mode(), parameters.output()), ([1, 2, 3], [0x10, 0x20], 1, 0x2c));
    assert_eq!((status.area(), status.processing_option(), status.rate()), ([4, 5, 6], 0x40, 1));
    assert_eq!(status.dimensions(), [0, 0], "no capture window in format mode 0");
    assert_eq!((status.first_of(), status.multiple()), (0xb0, 1));
}

#[test]
fn range_and_output_changes_mirror_one_record_each() {
    let autofocus = command(K::Autofocus, &[]);
    let mut range = Fake { changes: vec![Change::Range], ..Fake::with(&[(Field::CaptureSecond, 0x7c)]) };
    LiveProfile::new().apply(entered(&autofocus), record(), &mut range);
    assert!(matches!(applied(&range.seen), (None, Some(status)) if status.range() == 0x7c));
    let mut output = Fake { changes: vec![Change::Output], ..Fake::with(&[(Field::DisplayOutput, 0x2c)]) };
    LiveProfile::new().apply(entered(&autofocus), record(), &mut output);
    assert!(matches!(applied(&output.seen), (Some(parameters), None) if parameters.output() == 0x2c));
}
