//! Direct ordinary quality policy, not a full picker or consumer-arm run.
use super::*;
use ordinary_picker::quality::{self, AdmissionRefusal, FileType, ModeCode, QualityRow};

const MODE: ModeCode = ModeCode(0x21);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AvailabilityCall { FileType(ModeCode, FileType), Parent }
struct Availability {
    raw: bool,
    both: bool,
    parent: RowState,
    calls: Vec<AvailabilityCall>,
}
impl Availability {
    fn ordinary() -> Self { Self { raw: true, both: true, parent: RowState::OFFERED, calls: Vec::new() } }
}
impl quality::Availability for Availability {
    fn file_type_available(&mut self, mode: ModeCode, file_type: FileType) -> bool {
        self.calls.push(AvailabilityCall::FileType(mode, file_type));
        match file_type { FileType::Raw => self.raw, FileType::Both => self.both, FileType::Jpeg => panic!("JPEG rows do not query file-type availability") }
    }
    fn parent_status(&mut self) -> RowState {
        self.calls.push(AvailabilityCall::Parent);
        self.parent
    }
}

#[test]
fn quality_row_status_matches_independent_file_type_and_parent_admission() {
    use AvailabilityCall::Parent;
    for (row, query) in [(QualityRow::Fine, None), (QualityRow::Normal, None), (QualityRow::FineRaw, Some(FileType::Both)), (QualityRow::NormalRaw, Some(FileType::Both)), (QualityRow::Raw, Some(FileType::Raw))] {
        for (raw, both) in [(true, false), (false, true), (true, true)] {
            let mut services = Availability { raw, both, ..Availability::ordinary() };
            let available = match query { Some(quality::FileType::Both) => both, Some(quality::FileType::Raw) => raw, None => true, _ => unreachable!() };
            assert_eq!(quality::row_status(MODE, row, &mut services), if available { RowState::OFFERED } else { RowState::HIDDEN });
            let mut expected = query.map(|file_type| vec![AvailabilityCall::FileType(MODE, file_type)]).unwrap_or_default();
            if available { expected.extend([Parent, Parent]); }
            assert_eq!(services.calls, expected);
        }
        let special = ModeCode(0x2c);
        let mut services = Availability::ordinary();
        assert_eq!(quality::row_status(special, row, &mut services), RowState::HIDDEN);
        assert_eq!(services.calls, query.map(|file_type| vec![AvailabilityCall::FileType(special, file_type)]).unwrap_or_default());
    }
    for (parent, expected, count) in [(RowState::OFFERED, RowState::OFFERED, 2), (RowState::VARIANT, RowState::DISABLED, 2), (RowState::DISABLED, RowState::DISABLED, 1), (RowState::HIDDEN, RowState::OFFERED, 2)] {
        let mut services = Availability { parent, ..Availability::ordinary() };
        assert_eq!(quality::row_status(MODE, QualityRow::Fine, &mut services), expected);
        assert_eq!(services.calls, vec![Parent; count]);
    }
    // Parent status 3 does not hide an individually queried quality row;
    // nevertheless, the parent navigation cannot produce an admitted post.
    let mut services = Availability::ordinary();
    assert_eq!(quality::admit(MODE, RowState::HIDDEN, QualityRow::Fine.token(), &mut services), Err(AdmissionRefusal::ParentUnavailable(RowState::HIDDEN)));
    assert!(services.calls.is_empty());
}

fn admitted(row: QualityRow) -> quality::AdmittedPost {
    let admitted = quality::admit(MODE, RowState::OFFERED, row.token(), &mut Availability::ordinary()).unwrap();
    assert_eq!((admitted.property(), admitted.token()), (QUALITY, row.token()));
    admitted
}

#[test]
fn quality_projection_emits_two_ordered_writes_for_each_admitted_row() {
    for (row, quality_code, file_type_code) in [(QualityRow::Fine, 0, 0), (QualityRow::Normal, 1, 0), (QualityRow::FineRaw, 2, 2), (QualityRow::NormalRaw, 3, 2), (QualityRow::Raw, 4, 1)] {
        let writes = quality::resolve_direct(&TABLES, admitted(row)).unwrap();
        assert_eq!(writes.writes(), &[
            value::PropertyWrite { property: QUALITY, value: value::ChoiceCode::new(quality_code) },
            value::PropertyWrite { property: FILE_TYPE, value: value::ChoiceCode::new(file_type_code) },
        ]);
    }
    // A synthetic non-identity table discriminates conversion from writing
    // a row or file-type code directly, including first-match behavior.
    static FILE_ROWS: &[value::ConversionRow] = &[
        quality_conversion(2, 1), quality_conversion(1, 1), quality_conversion(0, 0),
    ];
    static QUALITY_ROWS: &[value::ConversionRow] = &[
        quality_conversion(0, 1), quality_conversion(1, 0), quality_conversion(2, 1), quality_conversion(3, 0), quality_conversion(1, 1),
    ];
    static CONVERSIONS: &[(value::PropertyId, &[value::ConversionRow])] = &[(FILE_TYPE, FILE_ROWS), (QUALITY, QUALITY_ROWS)];
    let synthetic = value::ValueTables::new(CONVERSIONS, &[], None);
    assert_eq!(quality::resolve_direct(&synthetic, admitted(QualityRow::Raw)).unwrap().writes(), &[
        value::PropertyWrite { property: QUALITY, value: value::ChoiceCode::new(1) },
        value::PropertyWrite { property: FILE_TYPE, value: value::ChoiceCode::new(2) },
    ]);
}

fn seed_quality(storage: &mut SettingsStorage<'_, Backing>, quality_code: u32, file_type: u32) {
    for (property, stored) in [(QUALITY, quality_code), (FILE_TYPE, file_type)] {
        let result = write_persisted_property(storage, &configuration(), id(property.get() as u32), WriteValue::Value(ValueBits::new(stored)), SettingsBank::Active, ProfileSelection::Current);
        assert_eq!(result.property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(result.body_written, Some(storage::BodyOutcome::unchanged()));
    }
}
fn quality_apply(storage: &mut SettingsStorage<'_, Backing>, row: QualityRow, quality_code: u32, file_type: u32) {
    let mut services = Services::new(storage);
    let writes = quality::resolve_direct(&TABLES, admitted(row)).unwrap();
    writes.write_to(&mut services);
    successful(&services.reports);
    assert_eq!(services.events, [Event::Write(QUALITY, value::ChoiceCode::new(quality_code)), Event::Write(FILE_TYPE, value::ChoiceCode::new(file_type))]);
}
fn reopen_output(storage: &SettingsStorage<'_, Backing>, cached: OutputTuple) -> (OutputInput, Vec<Query>) {
    let mut input = empty_input();
    let mut mode = Mode::ordinary();
    capture::refresh_ordinary(&mut input, cached, &mut Committed(storage), &mut mode).unwrap();
    (input, mode.calls)
}

#[test]
fn jpeg_and_both_quality_transitions_survive_reopen_without_crossing_components() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    seed_quality(&mut storage, 0, 0);
    let mut persisted = storage.backend().clone();
    drop(storage);
    for (row, stored, effective, file_type) in [
        (QualityRow::FineRaw, 2, 1, 2), (QualityRow::Fine, 0, 1, 0),
        (QualityRow::FineRaw, 2, 1, 2), (QualityRow::NormalRaw, 3, 0, 2),
        (QualityRow::FineRaw, 2, 1, 2), (QualityRow::NormalRaw, 3, 0, 2),
        (QualityRow::Normal, 1, 0, 0), (QualityRow::NormalRaw, 3, 0, 2),
    ] {
        let mut banks = [0xa5; BANK_WINDOW];
        let mut previous = [0x5a; PREVIOUS_WINDOW];
        let mut storage = boot(&mut banks, &mut previous, persisted);
        quality_apply(&mut storage, row, stored, file_type);
        persisted = storage.backend().clone();
        drop(storage);
        let mut banks = [0xe1; BANK_WINDOW];
        let mut previous = [0x1e; PREVIOUS_WINDOW];
        let mut storage = boot(&mut banks, &mut previous, persisted);
        assert_eq!((live(&storage, QUALITY), live(&storage, FILE_TYPE)), (stored, file_type));
        assert_choice(&storage, 0, 1);
        let (input, _) = reopen_output(&storage, CACHED);
        assert_eq!(input.file_type, Code(file_type));
        assert_eq!(snapshot(&input), tuple(0, effective, 1));
        persisted = storage.backend().clone();
    }
}

#[test]
fn raw_from_normal_restores_cached_output_not_table_compression() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    seed_quality(&mut storage, 1, 0);
    let cached = tuple(2, 0, 3);
    let (normal, _) = reopen_output(&storage, cached);
    assert_eq!(snapshot(&normal), tuple(0, 0, 1));
    quality_apply(&mut storage, QualityRow::Raw, 4, 1);
    let persisted = storage.backend().clone();
    drop(storage);
    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let storage = boot(&mut banks, &mut previous, persisted);
    assert_eq!((live(&storage, QUALITY), live(&storage, FILE_TYPE)), (4, 1));
    let (raw, calls) = reopen_output(&storage, cached);
    assert_eq!(calls, [Query::Available(OutputProperty::Aspect, Code(1)), Query::Available(OutputProperty::Quality, Code(1)), Query::Available(OutputProperty::FileType, Code(1)), Query::Available(OutputProperty::Size, Code(2))]);
    assert_eq!(raw.file_type, Code(1));
    assert_eq!(snapshot(&raw), cached);
}

#[test]
fn unavailable_parent_mode_or_file_type_cannot_generate_post_or_write() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    seed_quality(&mut storage, 1, 0);
    let writes_before = storage.backend().body_writes;
    let body = storage.backend().body;
    for (mode, navigation, row, mut services, expected) in [
        (MODE, RowState::DISABLED, QualityRow::Fine, Availability::ordinary(), AdmissionRefusal::ParentUnavailable(RowState::DISABLED)),
        (MODE, RowState::HIDDEN, QualityRow::Fine, Availability::ordinary(), AdmissionRefusal::ParentUnavailable(RowState::HIDDEN)),
        (MODE, RowState::VARIANT, QualityRow::Fine, Availability { parent: RowState::VARIANT, ..Availability::ordinary() }, AdmissionRefusal::RowUnavailable(RowState::DISABLED)),
        (ModeCode(0x2c), RowState::OFFERED, QualityRow::Fine, Availability::ordinary(), AdmissionRefusal::RowUnavailable(RowState::HIDDEN)),
        (MODE, RowState::OFFERED, QualityRow::Raw, Availability { raw: false, ..Availability::ordinary() }, AdmissionRefusal::RowUnavailable(RowState::HIDDEN)),
        (MODE, RowState::OFFERED, QualityRow::FineRaw, Availability { both: false, ..Availability::ordinary() }, AdmissionRefusal::RowUnavailable(RowState::HIDDEN)),
    ] {
        let result = quality::admit(mode, navigation, row.token(), &mut services).map(|post| {
            let mut writer = Services::new(&mut storage);
            quality::resolve_direct(&TABLES, post).unwrap().write_to(&mut writer);
            writer.events
        });
        assert_eq!(result, Err(expected));
    }
    assert_eq!(quality::admit(MODE, RowState::OFFERED, value::RowToken::new(5), &mut Availability::ordinary()), Err(AdmissionRefusal::UnofferedRow(value::RowToken::new(5))));
    assert_eq!(storage.backend().body_writes, writes_before);
    assert_eq!(storage.backend().body, body);
    let persisted = storage.backend().clone();
    drop(storage);
    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let storage = boot(&mut banks, &mut previous, persisted);
    assert_eq!((live(&storage, QUALITY), live(&storage, FILE_TYPE)), (1, 0));
}

struct RefuseSecond<'s, 'a> {
    inner: Services<'s, 'a>,
    refusal: RequestOutcome,
}
impl value::Settings for RefuseSecond<'_, '_> {
    fn write(&mut self, property: value::PropertyId, code: value::ChoiceCode) {
        if property == FILE_TYPE { self.inner.storage.backend().body_written.request = self.refusal; }
        value::Settings::write(&mut self.inner, property, code);
    }
}

#[test]
fn second_quality_assignment_refusal_keeps_first_persisted_and_second_live_only() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    seed_quality(&mut storage, 1, 0);
    let refusal = RequestOutcome { underlying: BackingStatus::Refused(DeviceStatus(-11)), mapped: RequestStatus::Failed, reported: true };
    {
        let mut writer = RefuseSecond { inner: Services::new(&mut storage), refusal };
        quality::resolve_direct(&TABLES, admitted(QualityRow::Raw)).unwrap().write_to(&mut writer);
        assert_eq!(writer.inner.events, [Event::Write(QUALITY, value::ChoiceCode::new(4)), Event::Write(FILE_TYPE, value::ChoiceCode::new(1))]);
        let reports = &writer.inner.reports;
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(reports[0].body_written, Some(storage::BodyOutcome::unchanged()));
        assert_eq!(reports[1].property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(reports[1].body_written.unwrap().request, refusal);
        assert_eq!((live(writer.inner.storage, QUALITY), live(writer.inner.storage, FILE_TYPE)), (4, 1));
    }
    let persisted = storage.backend().clone();
    drop(storage);
    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let storage = boot(&mut banks, &mut previous, persisted);
    assert_eq!((live(&storage, QUALITY), live(&storage, FILE_TYPE)), (4, 0));
    let (input, _) = reopen_output(&storage, tuple(2, 0, 3));
    assert_eq!(input.file_type, Code(0));
    assert_eq!(snapshot(&input), tuple(0, 1, 1));
}
