//! Host scenario for E-BODY-B-STOCK-SHOOTING-150. The ordinary controller and
//! its pipeline acknowledgement are retained; the fixture supplies explicit
//! confirmation at the value-dispatch boundary, not a replacement key handler.
//! The size/aspect properties feed the retained image-configuration/output
//! pipeline, not an owned size-to-JPEG-dimensions contract; 4896x3264 and
//! 3456x2304 remain observations, not predictions of this scenario.

use super::*;
use crate::{write_persisted_property, PersistedPropertyWriteResult};
use menu_engine::{
    block::RecordAddress,
    engine::{apply, Effect, EngineResult, EngineServices, StageEvent, StageKind, StageNode, UiStateWord},
    frame::{MenuClass, MenuFrameSnapshot, NodeId, NodeType, RowToken, RowsPerPage},
    state::{EngineState, OpenNode, RowState},
    tree::{Availability, Node, NodeRef, NodeWord10, Remember, Row, RowChild, Tree, TreeIdentity, Values, Wrap, REGISTRY_SLOTS},
};
use menu_value as value;
use storage::{PreviousUpdate, mirror::{BackingStatus, DeviceStatus, RequestStatus}};

const SIZE: value::PropertyId = value::PropertyId::new(0xf6);
const ASPECT: value::PropertyId = value::PropertyId::new(0xf9);
const L: u32 = 1;
const M: u32 = 5;
const PAGE: NodeRef = NodeRef::new(0);
const PICKER: NodeRef = NodeRef::new(1);
const CLASS: MenuClass = MenuClass::new(0xf6);

// Synthetic subset of the source-bound conversion interface. The offered
// tokens/labels are recorded in reports/custom-settings.fields.json and the
// pair/identity law is also covered by menu_value's own tests. No image bytes.
const fn conversion(code: u32) -> value::ConversionRow {
    let code = value::ChoiceCode::new(code);
    value::ConversionRow { stored: code, column1: code, effective: code }
}
static CONVERSIONS: &[(value::PropertyId, &[value::ConversionRow])] = &[
    (SIZE, &[conversion(0), conversion(1), conversion(2)]),
    (ASPECT, &[conversion(1), conversion(2), conversion(3)]),
];
const TOKENS: [u32; 9] = [1, 2, 3, 5, 6, 7, 9, 10, 11];
const fn pairs() -> [(value::RowToken, value::ImageSizePair); 9] {
    let mut out = [(value::RowToken::new(0), value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(0) }); 9];
    let mut i = 0;
    while i < TOKENS.len() {
        let token = TOKENS[i];
        out[i] = (value::RowToken::new(token), value::ImageSizePair { size: value::SizeCode::new(token / 4), aspect: value::AspectCode::new(token % 4) });
        i += 1;
    }
    out
}
static PAIRS: [(value::RowToken, value::ImageSizePair); 9] = pairs();
static TABLES: value::ValueTables = value::ValueTables::new(CONVERSIONS, &PAIRS, Some(value::ImageSizeRule { size_property: SIZE, aspect_property: ASPECT }));

const fn rows() -> [Row; 9] {
    let mut out = [Row { token: RowToken::new(0), child: RowChild::Leaf }; 9];
    let mut i = 0;
    while i < TOKENS.len() {
        out[i].token = RowToken::new(TOKENS[i]);
        i += 1;
    }
    out
}
static PAGE_ROWS: [Row; 1] = [Row { token: RowToken::new(0xf6), child: RowChild::Node(PICKER) }];
static PICKER_ROWS: [Row; 9] = rows();
const fn node(class: MenuClass, parent: Option<NodeRef>, rows: &'static [Row]) -> Node {
    Node { id: NodeId::new(1), node_type: NodeType::new(0), class, rows_per_page: RowsPerPage::new(7), wrap: Wrap::Wraps,
        availability: Availability::Queried, remember: Remember::On, parent, word10: NodeWord10::new(0), values: Values::Rows(rows) }
}
static NODES: [Node; 2] = [node(MenuClass::new(5), None, &PAGE_ROWS), node(CLASS, Some(PAGE), &PICKER_ROWS)];
const fn registry() -> [Option<NodeRef>; REGISTRY_SLOTS] {
    let mut registry = [None; REGISTRY_SLOTS];
    registry[1] = Some(PAGE);
    registry
}
static TREE: Tree = Tree { nodes: &NODES, registry: registry(), identity: TreeIdentity([0; 32]) };

fn live(storage: &SettingsStorage<'_, Backing>, property: value::PropertyId) -> u32 {
    read_property(storage, &configuration(), id(property.get() as u32), SettingsBank::Active, ReadMode::Live, ProfileSelection::Current).get()
}
fn resolved(token: u32) -> value::Commit {
    value::resolve(&TABLES, TABLES.target(SIZE, value::RowToken::new(token))).unwrap()
}

// The retained initial-row callback is a service boundary. In this scenario
// its answer is derived from the actual reloaded properties, not a second
// committed-selection variable or the last highlighted row.
struct Services<'s, 'a>(&'s SettingsStorage<'a, Backing>);
impl EngineServices for Services<'_, '_> {
    fn perform(&mut self, _: &EngineState, effect: Effect) {
        assert!(!matches!(effect, Effect::PropertyWrite { .. } | Effect::StoreBeyondBlock { .. }));
    }
    fn availability(&mut self, _: &EngineState, _: MenuClass, _: RowToken) -> RowState { RowState::OFFERED }
    fn initial_row(&mut self, _: &EngineState, _: StageKind, _: StageNode, class: MenuClass) -> Option<RowToken> {
        if class != CLASS { return None; }
        TOKENS.iter().copied().find(|&token| resolved(token).writes.iter().all(|write| live(self.0, write.property) == write.value.get())).map(RowToken::new)
    }
    fn memory_word(&mut self, address: u32) -> u32 { panic!("unexpected external word {address:#x}") }
    fn open_node(&mut self, record: RecordAddress) -> OpenNode { OpenNode::Record(record) }
    fn record_address(&mut self, node: OpenNode) -> RecordAddress {
        match node {
            OpenNode::Tree(node) => RecordAddress::new(0x1000 + 64 * node.index() as u32),
            OpenNode::Record(record) => record,
        }
    }
    fn live_snapshot(&mut self, _: &EngineState) -> MenuFrameSnapshot { panic!("unexpected detached frame") }
    fn ui_state(&mut self) -> UiStateWord { UiStateWord::new(0) }
}
fn stage(storage: &SettingsStorage<'_, Backing>, state: &mut EngineState, kind: StageKind, id: u32) {
    assert_eq!(apply(&TREE, state, StageEvent { kind: kind.raw(), node: 1, id, extra: 0 }, &mut Services(storage)), Ok(EngineResult::Accepted));
}
fn highlight(state: &EngineState) -> u32 {
    assert_eq!(state.node, OpenNode::Tree(PICKER));
    TREE.node(PICKER).unwrap().values.token(state.live.cursor.get() as usize).unwrap().get()
}
fn open(storage: &SettingsStorage<'_, Backing>, state: &mut EngineState) {
    stage(storage, state, StageKind::Open, 0);
    stage(storage, state, StageKind::Push, 0x1d);
}
fn move_to_m(storage: &SettingsStorage<'_, Backing>, state: &mut EngineState) {
    assert_eq!(highlight(state), L);
    // For move events the third stage word is a step count, not a notification ID.
    for _ in 0..3 { stage(storage, state, StageKind::MoveDown, 1); }
    assert_eq!(highlight(state), M);
    assert_eq!(state.last_move.token.get(), M);
}
fn pop(storage: &SettingsStorage<'_, Backing>, state: &mut EngineState) {
    stage(storage, state, StageKind::Pop, 0x1a);
    assert_eq!(state.node, OpenNode::Tree(PAGE));
}

// Use exactly the owned value commit's Settings interface. The device adapter
// discards property reports; the portable wrapper retains them for this caller.
struct ReportedSettings<'s, 'a> {
    storage: &'s mut SettingsStorage<'a, Backing>,
    reports: Vec<PersistedPropertyWriteResult>,
}
impl value::Settings for ReportedSettings<'_, '_> {
    fn write(&mut self, property: value::PropertyId, choice: value::ChoiceCode) {
        self.reports.push(write_persisted_property(self.storage, &configuration(), id(property.get() as u32), WriteValue::Value(ValueBits::new(choice.get())), SettingsBank::Active, ProfileSelection::Current));
    }
}
fn confirm(storage: &mut SettingsStorage<'_, Backing>, state: &EngineState) -> Vec<PersistedPropertyWriteResult> {
    let mut settings = ReportedSettings { storage, reports: Vec::new() };
    let commit = resolved(highlight(state));
    commit.write_to(&mut settings);
    // The retained display/change-marker/pipeline actions are not simulated.
    settings.reports
}
fn assert_choice(storage: &SettingsStorage<'_, Backing>, size: u32) {
    assert_eq!((live(storage, SIZE), live(storage, ASPECT)), (size, 1));
}
fn seed() -> Backing {
    let mut banks = [0x66; BANK_WINDOW];
    let mut previous = [0; PREVIOUS_WINDOW];
    let mut storage = SettingsStorage::adopt(&mut banks, PreviousValues::adopt(&mut previous), backend());
    storage.write(SettingsBank::Active, Field::<PropertyValue<0xf6>>::property().unwrap(), PropertyValue::new(0), PreviousUpdate::None);
    storage.write(SettingsBank::Active, Field::<PropertyValue<0xf9>>::property().unwrap(), PropertyValue::new(1), PreviousUpdate::None);
    storage.write_active_body();
    let mut backing = storage.backend().clone();
    backing.body_writes = 0;
    backing
}
fn boot<'a>(banks: &'a mut [u8; BANK_WINDOW], previous: &'a mut [u8; PREVIOUS_WINDOW], backing: Backing) -> SettingsStorage<'a, Backing> {
    let mut storage = SettingsStorage::adopt(banks, PreviousValues::adopt(previous), backing);
    let outcome = storage.initialize(&configuration(), |_| panic!("unexpected startup resave"));
    assert_eq!(outcome.requests, [RequestOutcome::success(); 9]);
    storage
}

#[test]
fn image_size_cancel_confirm_and_restart() {
    let backing = seed();
    let original_body = backing.body;
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, backing);
    let mut state = EngineState::EMPTY;
    open(&storage, &mut state);
    move_to_m(&storage, &mut state);
    assert_choice(&storage, 0);
    pop(&storage, &mut state); // BACK: no value dispatch.
    assert_eq!(storage.backend().body, original_body);
    assert_eq!(storage.backend().body_writes, 0);
    stage(&storage, &mut state, StageKind::Push, 0x1d);
    move_to_m(&storage, &mut state); // reopens L, not remembered M
    assert_choice(&storage, 0);

    let reports = confirm(&mut storage, &state); // MENU/OK dispatch boundary.
    assert_eq!(reports.len(), 2);
    for report in reports {
        assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(report.body_refreshed, Some(RequestOutcome::success()));
        assert_eq!(report.body_written, Some(storage::BodyOutcome::unchanged()));
    }
    assert_choice(&storage, 1);
    assert_eq!(storage.backend().body_writes, 2);
    assert_ne!(storage.backend().body, original_body);
    pop(&storage, &mut state);
    stage(&storage, &mut state, StageKind::Push, 0x1d);
    assert_eq!(highlight(&state), M);

    let persisted = storage.backend().clone();
    drop(storage);
    // Restart discards all RAM, including cursor and previous-image windows.
    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let storage = boot(&mut banks, &mut previous, persisted);
    assert_choice(&storage, 1);
    let mut state = EngineState::EMPTY;
    open(&storage, &mut state);
    assert_eq!(highlight(&state), M);
}

#[test]
fn image_size_failed_storage_write_does_not_survive_restart() {
    let mut backing = seed();
    let original_body = backing.body;
    let refused = RequestOutcome { underlying: BackingStatus::Refused(DeviceStatus(-11)), mapped: RequestStatus::Failed, reported: true };
    backing.body_written.request = refused;
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, backing);
    let mut state = EngineState::EMPTY;
    open(&storage, &mut state);
    move_to_m(&storage, &mut state);
    let reports = confirm(&mut storage, &state);
    assert_eq!(reports.len(), 2);
    for report in reports {
        // An assigned property is not evidence of a successful body write.
        assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(report.body_refreshed, Some(RequestOutcome::success()));
        assert_eq!(report.body_written.unwrap().request, refused);
    }
    assert_eq!(storage.backend().body_writes, 2);
    // The aspect write reloaded the old body after the size write failed.
    assert_choice(&storage, 0);
    assert_eq!(storage.backend().body, original_body);
    let persisted = storage.backend().clone();
    drop(storage);
    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let storage = boot(&mut banks, &mut previous, persisted);
    assert_choice(&storage, 0);
    let mut state = EngineState::EMPTY;
    open(&storage, &mut state);
    assert_eq!(highlight(&state), L);
}
