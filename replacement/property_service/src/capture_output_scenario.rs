//! The ordinary output consumer reads the reopened property store, not the
//! preceding IMAGE SIZE Commit or its retained-effect submission.

use super::*;
use capture_output_settings::{self as capture, EffectiveCode as Code, OutputField, OutputInput, OutputProperty, OutputTuple};

#[path = "quality_scenario.rs"]
mod quality_scenario;

// The same first-match conversion table API used by the menu commit, now
// projected in the opposite direction (Stored -> Effective).
struct Committed<'s, 'a>(&'s SettingsStorage<'a, Backing>);
impl capture::EffectiveSettings for Committed<'_, '_> {
    fn effective(&mut self, property: OutputProperty) -> Option<Code> {
        let property = value::PropertyId::new(property.property_id());
        let raw = live(self.0, property);
        value::convert(TABLES.conversion(property)?, raw, value::ConversionMode::Stored, value::Column::Effective)
            .map(|code| Code(code.get()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Query {
    Available(OutputProperty, Code),
    Preferred(OutputProperty),
}
struct Mode {
    accepts_size: bool,
    preferred_size: Option<Code>,
    calls: Vec<Query>,
}
impl Mode {
    fn ordinary() -> Self { Self { accepts_size: true, preferred_size: None, calls: Vec::new() } }
}
impl capture::ModeAvailability for Mode {
    fn available(&mut self, property: OutputProperty, candidate: Code) -> bool {
        self.calls.push(Query::Available(property, candidate));
        property != OutputProperty::Size || self.accepts_size
    }
    fn preferred(&mut self, property: OutputProperty) -> Option<Code> {
        self.calls.push(Query::Preferred(property));
        assert_eq!(property, OutputProperty::Size);
        self.preferred_size
    }
}
const fn tuple(size: u32, quality: u32, aspect: u32) -> OutputTuple {
    OutputTuple { size: Code(size), quality: Code(quality), aspect: Code(aspect) }
}
const CACHED: OutputTuple = tuple(2, 1, 3);
fn empty_input() -> OutputInput { OutputInput { output: tuple(8, 9, 10), file_type: Code(11) } }

fn seed_quality_and_file_type(storage: &mut SettingsStorage<'_, Backing>, file_type: u32) {
    // Ordinary stored fields only: the IMAGE QUALITY composite menu consumer
    // is still retained. NORMAL's stored code 1 projects to effective 0.
    for (property, stored) in [(QUALITY, 1), (FILE_TYPE, file_type)] {
        let result = write_persisted_property(storage, &configuration(), id(property.get() as u32), WriteValue::Value(ValueBits::new(stored)), SettingsBank::Active, ProfileSelection::Current);
        assert_eq!(result.property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(result.body_written, Some(storage::BodyOutcome::unchanged()));
        assert_eq!(live(storage, property), stored);
    }
}
fn apply_size(storage: &mut SettingsStorage<'_, Backing>, token: u32) -> Result<Vec<PersistedPropertyWriteResult>, value::Refusal> {
    let mut services = Services::new(storage);
    controller::consume_value(&TABLES, controller::ValuePost { property: SIZE, token: value::RowToken::new(token) }, &mut services)?;
    Ok(services.reports)
}
fn refresh(storage: &SettingsStorage<'_, Backing>, input: &mut OutputInput, mode: &mut Mode) {
    capture::refresh_ordinary(input, CACHED, &mut Committed(storage), mode).unwrap();
}
fn snapshot(input: &OutputInput) -> OutputTuple {
    let mut saved = tuple(20, 21, 22);
    let mut written = Vec::new();
    capture::snapshot_output(|field| input.output.read(field), |field, code| {
        written.push(field);
        saved.write(field, code);
    });
    assert_eq!(written, [OutputField::Size, OutputField::Quality, OutputField::Aspect]);
    saved
}

#[test]
fn aspect_only_commit_reopens_as_capture_output_with_file_type_policy() {
    for file_type in [0, 1] {
        let mut banks = [0xa5; BANK_WINDOW];
        let mut previous = [0x5a; PREVIOUS_WINDOW];
        let mut storage = boot(&mut banks, &mut previous, seed());
        seed_quality_and_file_type(&mut storage, file_type);
        assert_choice(&storage, 0, 1);
        successful(&apply_size(&mut storage, 2).unwrap());
        assert_choice(&storage, 0, 2);
        assert_eq!(live(&storage, QUALITY), 1);
        assert_eq!(live(&storage, FILE_TYPE), file_type);
        let persisted = storage.backend().clone();
        drop(storage);

        let mut banks = [0xe1; BANK_WINDOW];
        let mut previous = [0x1e; PREVIOUS_WINDOW];
        let storage = boot(&mut banks, &mut previous, persisted);
        assert_choice(&storage, 0, 2);
        assert_eq!(live(&storage, QUALITY), 1);
        let mut input = empty_input();
        let mut mode = Mode::ordinary();
        refresh(&storage, &mut input, &mut mode);
        let expected = if file_type == 1 { CACHED } else { tuple(0, 0, 2) };
        assert_eq!(input, OutputInput { output: expected, file_type: Code(file_type) });
        assert_eq!(mode.calls, [
            Query::Available(OutputProperty::Aspect, Code(2)),
            Query::Available(OutputProperty::Quality, Code(0)),
            Query::Available(OutputProperty::FileType, Code(file_type)),
            Query::Available(OutputProperty::Size, expected.size),
        ]);
        assert_eq!(snapshot(&input), expected);

        // Refreshing the same committed values does not change the working
        // tuple, and snapshots remain independent of the menu's retained cells.
        mode.calls.clear();
        refresh(&storage, &mut input, &mut mode);
        assert_eq!(snapshot(&input), expected);
    }
}

#[test]
fn capture_size_availability_runs_after_raw_cache_restore() {
    for file_type in [0, 1] {
        let mut banks = [0xa5; BANK_WINDOW];
        let mut previous = [0x5a; PREVIOUS_WINDOW];
        let mut storage = boot(&mut banks, &mut previous, seed());
        seed_quality_and_file_type(&mut storage, file_type);
        successful(&apply_size(&mut storage, 2).unwrap());
        let persisted = storage.backend().clone();
        drop(storage);
        let mut banks = [0xe1; BANK_WINDOW];
        let mut previous = [0x1e; PREVIOUS_WINDOW];
        let storage = boot(&mut banks, &mut previous, persisted);
        for preferred_size in [Some(Code(1)), None] {
            let mut mode = Mode { accepts_size: false, preferred_size, calls: Vec::new() };
            let mut input = empty_input();
            refresh(&storage, &mut input, &mut mode);
            let candidate = if file_type == 1 { CACHED.size } else { Code(0) };
            assert_eq!(&mode.calls[3..], [Query::Available(OutputProperty::Size, candidate), Query::Preferred(OutputProperty::Size)]);
            let expected = if file_type == 1 { tuple(preferred_size.unwrap_or(CACHED.size).0, 1, 3) }
                else { tuple(preferred_size.unwrap_or(Code(8)).0, 0, 2) };
            assert_eq!(snapshot(&input), expected);
            assert_choice(&storage, 0, 2);
        }
    }
}

#[test]
fn unchanged_and_rejected_menu_values_keep_reopened_output() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    seed_quality_and_file_type(&mut storage, 0);
    let body = storage.backend().body;
    successful(&apply_size(&mut storage, L).unwrap());
    assert_eq!(storage.backend().body, body);
    let writes_before = storage.backend().body_writes;
    assert_eq!(apply_size(&mut storage, 12), Err(value::Refusal::UnofferedRow(value::RowToken::new(12))));
    assert_eq!(storage.backend().body_writes, writes_before);
    assert_eq!(storage.backend().body, body);
    let persisted = storage.backend().clone();
    drop(storage);
    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let storage = boot(&mut banks, &mut previous, persisted);
    let mut input = empty_input();
    refresh(&storage, &mut input, &mut Mode::ordinary());
    assert_eq!(snapshot(&input), tuple(0, 0, 1));
}

#[test]
fn refused_body_write_does_not_feed_new_aspect_to_reopened_capture() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    seed_quality_and_file_type(&mut storage, 0);
    let body = storage.backend().body;
    let refused = RequestOutcome { underlying: BackingStatus::Refused(DeviceStatus(-11)), mapped: RequestStatus::Failed, reported: true };
    storage.backend().body_written.request = refused;
    let reports = apply_size(&mut storage, 2).unwrap();
    assert_eq!(reports.len(), 2);
    for report in reports {
        assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(report.body_written.unwrap().request, refused);
    }
    assert_choice(&storage, 0, 2);
    assert_eq!(storage.backend().body, body);
    let persisted = storage.backend().clone();
    drop(storage);

    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let storage = boot(&mut banks, &mut previous, persisted);
    assert_choice(&storage, 0, 1);
    let mut input = empty_input();
    refresh(&storage, &mut input, &mut Mode::ordinary());
    assert_eq!(snapshot(&input), tuple(0, 0, 1));
}
