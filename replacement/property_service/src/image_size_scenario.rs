//! Portable IMAGE SIZE route, using the controller-100 consumer and
//! controller-75 picker. E-MENU-VALUE-CHANGED-SELECTION-150 binds the ordered
//! value-open, value-change, value-key-pending and value-release segments.
//! The retained pipeline port is driven by independent fixture inputs.
//! The size/aspect properties feed the retained image-configuration/output
//! pipeline, not an owned size-to-JPEG-dimensions contract; 4896x3264 and
//! 3456x2304 remain observations, not predictions of this scenario.

use super::*;
use crate::{write_persisted_property, PersistedPropertyWriteResult};
use menu_engine::{
    block::RecordAddress,
    engine::{Effect, EngineResult, EngineServices, Notify, StageEvent, StageKind, StageNode, UiStateWord},
    frame::{MenuClass, MenuFrameSnapshot, NodeId, NodeType, RowToken, RowsPerPage},
    state::{EngineState, OpenNode, RowState},
    tree::{Availability, Node, NodeRef, NodeWord10, Remember, Row, RowChild, Tree, TreeIdentity, Values, Wrap, REGISTRY_SLOTS},
};
use menu_value as value;
use ordinary_picker::{self as controller, picker::{self, PickerAction}};
use storage::{PreviousUpdate, mirror::{BackingStatus, DeviceStatus, RequestStatus}};

#[path = "capture_output_scenario.rs"]
mod capture_output_scenario;

#[path = "ordinary_readiness_scenario.rs"]
mod ordinary_readiness_scenario;

const SIZE: value::PropertyId = value::PropertyId::new(0xf6);
const ASPECT: value::PropertyId = value::PropertyId::new(0xf9);
const QUALITY: value::PropertyId = value::PropertyId::new(0xfa);
const FILE_TYPE: value::PropertyId = value::PropertyId::new(0x1d);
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
// The quality table's non-identity effective column is recorded in
// reports/custom-settings.md §7; the file-type component in
// reports/settings-byte-map-150.md.
const fn quality_conversion(stored: u32, effective: u32) -> value::ConversionRow {
    value::ConversionRow {
        stored: value::ChoiceCode::new(stored),
        column1: value::ChoiceCode::new(0x7fff_fffe),
        effective: value::ChoiceCode::new(effective),
    }
}
static CONVERSIONS: &[(value::PropertyId, &[value::ConversionRow])] = &[
    (FILE_TYPE, &[conversion(0), conversion(1), conversion(2)]),
    (SIZE, &[conversion(0), conversion(1), conversion(2)]),
    (ASPECT, &[conversion(1), conversion(2), conversion(3)]),
    (QUALITY, &[quality_conversion(0, 1), quality_conversion(1, 0), quality_conversion(2, 1), quality_conversion(3, 0), quality_conversion(4, 1)]),
];
const TOKENS: [u32; 9] = [1, 2, 3, 5, 6, 7, 9, 10, 11];
const fn pairs() -> [(value::RowToken, value::ImageSizePair); 12] {
    let mut out = [(value::RowToken::new(0), value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(0) }); 12];
    let mut i = 0;
    while i < out.len() {
        let token = i as u32;
        out[i] = (value::RowToken::new(token), value::ImageSizePair { size: value::SizeCode::new(token / 4), aspect: value::AspectCode::new(token % 4) });
        i += 1;
    }
    out
}
static PAIRS: [(value::RowToken, value::ImageSizePair); 12] = pairs();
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
static NODES: [Node; 3] = [node(MenuClass::new(5), None, &PAGE_ROWS), node(CLASS, Some(PAGE), &PICKER_ROWS),
    node(CLASS, Some(PAGE), &PICKER_ROWS)];
const fn registry() -> [Option<NodeRef>; REGISTRY_SLOTS] {
    let mut registry = [None; REGISTRY_SLOTS];
    registry[1] = Some(PAGE);
    registry
}
static TREE: Tree = Tree { nodes: &NODES, registry: registry(), identity: TreeIdentity([0; 32]) };

fn live(storage: &SettingsStorage<'_, Backing>, property: value::PropertyId) -> u32 {
    read_property(storage, &configuration(), id(property.get() as u32), SettingsBank::Active, ReadMode::Live, ProfileSelection::Current).get()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Event {
    Engine(Notify),
    Special(u32, u32, Option<controller::Selection>),
    Eligibility(controller::ValueMode, controller::Selection),
    Post(controller::ValuePost),
    Dispatch(controller::ValuePost),
    ValueReturned,
    Write(value::PropertyId, value::ChoiceCode),
    Submit(value::ImageSizePair),
    Completed,
    Callback,
    Reply,
    Released,
    Routed(EngineResult),
    Notify(picker::NotifyCode, u32, u32),
    Word(picker::WordCell, u32),
}

struct Services<'s, 'a> {
    storage: &'s mut SettingsStorage<'a, Backing>,
    events: Vec<Event>,
    reports: Vec<PersistedPropertyWriteResult>,
    working: [value::ChoiceCode; 3],
    applied: [value::ChoiceCode; 3],
    pending: bool,
    rows: RowState,
    row_overrides: &'static [(RowToken, RowState)],
    allowed: Option<controller::ValueMode>,
    router: picker::RouterResult,
}
impl<'s, 'a> Services<'s, 'a> {
    fn new(storage: &'s mut SettingsStorage<'a, Backing>) -> Self {
        Self::with_initial_configuration(storage, 0, 1)
    }

    // Synthetic initialized working/applied samples, not inferred from stored codes.
    fn with_initial_configuration(storage: &'s mut SettingsStorage<'a, Backing>, size: u32, aspect: u32) -> Self {
        let cells = [value::ChoiceCode::new(size), value::ChoiceCode::new(aspect), value::ChoiceCode::new(0)];
        Self { storage, events: Vec::new(), reports: Vec::new(), working: cells, applied: cells,
            pending: false, rows: RowState::OFFERED, row_overrides: &[], allowed: Some(controller::ValueMode::Three), router: picker::RouterResult(2) }
    }

    // The fixture receives these inputs separately, never as a consequence of
    // the key or property result. Only the token release clears the busy gate.
    fn signal(&mut self, event: Event) {
        assert!(self.pending);
        assert!(matches!(event, Event::Completed | Event::Callback | Event::Reply | Event::Released));
        self.events.push(event);
        if event == Event::Released {
            self.applied = self.working;
            self.pending = false;
        }
    }
}
impl EngineServices for Services<'_, '_> {
    fn perform(&mut self, _: &EngineState, effect: Effect) {
        match effect {
            Effect::Notify(notification) => self.events.push(Event::Engine(notification)),
            Effect::PropertyWrite { .. } | Effect::StoreBeyondBlock { .. } => panic!("unexpected engine effect {effect:?}"),
            _ => {}
        }
    }
    fn availability(&mut self, _: &EngineState, class: MenuClass, token: RowToken) -> RowState {
        if class == CLASS {
            if let Some((_, state)) = self.row_overrides.iter().find(|(row, _)| *row == token) { return *state; }
        }
        self.rows
    }
    fn initial_row(&mut self, _: &EngineState, _: StageKind, _: StageNode, class: MenuClass) -> Option<RowToken> {
        if class != CLASS { return None; }
        let pair = value::ImageSizePair { size: value::SizeCode::new(self.working[0].get()), aspect: value::AspectCode::new(self.working[1].get()) };
        TABLES.image_size_token(pair).map(|token| RowToken::new(token.get()))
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
impl value::Settings for Services<'_, '_> {
    fn write(&mut self, property: value::PropertyId, choice: value::ChoiceCode) {
        self.events.push(Event::Write(property, choice));
        self.reports.push(write_persisted_property(self.storage, &configuration(), id(property.get() as u32), WriteValue::Value(ValueBits::new(choice.get())), SettingsBank::Active, ProfileSelection::Current));
    }
}
impl controller::ImageConfigurationPort for Services<'_, '_> {
    fn value_effects(&mut self, commit: &value::Commit) {
        // Synthetic retained-effect port: the third cell and display mode are
        // fixed by the fixture. This is not a 0x4010 payload builder.
        let pair = commit.image_size.unwrap();
        self.working[0] = value::ChoiceCode::new(pair.size.get());
        self.working[1] = value::ChoiceCode::new(pair.aspect.get());
        if commit.retained.iter().any(|effect| effect == value::RetainedEffect::SizeFamilyChangeMarker)
            && value::cells_differ(self.working, self.applied) {
            assert!(!self.pending);
            self.events.push(Event::Submit(pair));
            self.pending = true;
        }
    }
}
impl controller::NavigationServices for Services<'_, '_> {
    fn special_post(&mut self, event: StageEvent, previous: Option<controller::Selection>, _: &EngineState) {
        self.events.push(Event::Special(event.kind, event.id, previous));
    }
    fn busy(&mut self) -> bool { self.pending }
    fn router_continuation(&mut self, result: EngineResult) -> picker::RouterResult {
        self.events.push(Event::Routed(result));
        self.router
    }
    fn notify(&mut self, code: picker::NotifyCode) {
        // Independent property read at the actual renderer notification boundary.
        self.events.push(Event::Notify(code, live(self.storage, SIZE), live(self.storage, ASPECT)));
    }
    fn read_word(&mut self, _: picker::WordCell) -> u32 { 0 }
    fn write_word(&mut self, cell: picker::WordCell, word: u32) { self.events.push(Event::Word(cell, word)); }
}
impl controller::Services for Services<'_, '_> {
    fn read_live(&mut self, property: value::PropertyId) -> value::ChoiceCode {
        value::ChoiceCode::new(live(self.storage, property))
    }
    // Injected controller policy: exercises query ordering and refusal independently of the mounted 0xf6 rule.
    fn value_allowed(&mut self, mode: controller::ValueMode, selection: controller::Selection) -> bool {
        self.events.push(Event::Eligibility(mode, selection));
        selection.class == CLASS && self.allowed == Some(mode)
    }
    fn post_value(&mut self, post: controller::ValuePost) { self.events.push(Event::Post(post)); }
    fn dispatch_value(&mut self, post: controller::ValuePost) -> Result<(), value::Refusal> {
        self.events.push(Event::Dispatch(post));
        controller::consume_value(&TABLES, post, self)?;
        self.events.push(Event::ValueReturned);
        Ok(())
    }
}

const PICKER_NODE: picker::PickerNode = picker::PickerNode { node: picker::NodeAddress(0x1040), property: picker::PropertyId(0xf6) };

fn stage(services: &mut Services<'_, '_>, state: &mut EngineState, visit: &mut controller::ImageSizeVisit, kind: StageKind, id: u32) -> Result<EngineResult, controller::Fault> {
    controller::consume_stage(&TREE, state, visit, StageEvent { kind: kind.raw(), node: 1, id, extra: 0 }, &TABLES, services)
}
fn key(services: &mut Services<'_, '_>, state: &mut EngineState, visit: &mut controller::ImageSizeVisit, action: PickerAction) -> picker::Outcome {
    controller::run_picker(action, &PICKER_NODE, &TREE, state, visit, &TABLES, services).unwrap()
}
fn highlight(state: &EngineState) -> u32 {
    assert_eq!(state.node, OpenNode::Tree(PICKER));
    TREE.node(PICKER).unwrap().values.token(state.live.cursor.get() as usize).unwrap().get()
}
fn open(services: &mut Services<'_, '_>, state: &mut EngineState, visit: &mut controller::ImageSizeVisit) {
    assert_eq!(stage(services, state, visit, StageKind::Open, 0), Ok(EngineResult::Accepted));
    assert_eq!(stage(services, state, visit, StageKind::Push, 0x1d), Ok(EngineResult::Accepted));
}

fn release(services: &mut Services<'_, '_>) {
    for input in [Event::Completed, Event::Callback, Event::Reply, Event::Released] { services.signal(input); }
}
fn assert_choice(storage: &SettingsStorage<'_, Backing>, size: u32, aspect: u32) {
    assert_eq!((live(storage, SIZE), live(storage, ASPECT)), (size, aspect));
}
fn seed() -> Backing {
    let mut banks = [0x66; BANK_WINDOW];
    let mut previous = [0; PREVIOUS_WINDOW];
    let mut storage = SettingsStorage::adopt(&mut banks, PreviousValues::adopt(&mut previous), backend());
    storage.write(SettingsBank::Active, Field::<PropertyValue<0xf6>>::property().unwrap(), PropertyValue::new(0), PreviousUpdate::None);
    storage.write(SettingsBank::Active, Field::<PropertyValue<0xf9>>::property().unwrap(), PropertyValue::new(1), PreviousUpdate::None);
    storage.write(SettingsBank::Active, Field::<PropertyValue<0xfa>>::property().unwrap(), PropertyValue::new(0), PreviousUpdate::None);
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

fn notification(kind: StageKind, id: u32, class: MenuClass) -> Event {
    Event::Engine(Notify { kind, node: StageNode::new(1), id: menu_engine::engine::StageId::new(id), class })
}
fn selected(class: MenuClass, token: u32) -> controller::Selection {
    controller::Selection { class, token: RowToken::new(token) }
}
fn post(token: u32) -> Event {
    Event::Post(controller::ValuePost { property: SIZE, token: value::RowToken::new(token) })
}
fn dispatch(token: u32) -> Event {
    Event::Dispatch(controller::ValuePost { property: SIZE, token: value::RowToken::new(token) })
}
fn successful(reports: &[PersistedPropertyWriteResult]) {
    assert_eq!(reports.len(), 2);
    for report in reports {
        assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(report.body_refreshed, Some(RequestOutcome::success()));
        assert_eq!(report.body_written, Some(storage::BodyOutcome::unchanged()));
    }
}
const ACTED: picker::Outcome = picker::Outcome::Result(picker::ActionResult(2));
const BUSY: picker::Outcome = picker::Outcome::Result(picker::ActionResult(0));

#[test]
fn image_size_changed_down_and_pending_ok_or_back() {
    for (action, id, code) in [(PickerAction::Ok, 0x1d, 0x930), (PickerAction::Back, 0x1a, 0x933)] {
        let mut banks = [0xa5; BANK_WINDOW];
        let mut previous = [0x5a; PREVIOUS_WINDOW];
        let mut storage = boot(&mut banks, &mut previous, seed());
        let mut services = Services::new(&mut storage);
        let mut state = EngineState::EMPTY;
        let mut visit = controller::ImageSizeVisit::default();
        assert_eq!(stage(&mut services, &mut state, &mut visit, StageKind::Open, 0), Ok(EngineResult::Accepted));
        services.events.clear();
        assert_eq!(stage(&mut services, &mut state, &mut visit, StageKind::Push, 0x1d), Ok(EngineResult::Accepted));
        // The value-open receipt has Push notification followed by value apply,
        // but no configuration submission. A landing is itself a value post.
        assert_eq!(services.events, [
            notification(StageKind::Push, 0x1d, MenuClass::new(5)),
            Event::Special(0xe, 0x1d, Some(selected(MenuClass::new(5), 0xf6))),
            Event::Eligibility(controller::ValueMode::Three, selected(CLASS, L)),
            post(L), dispatch(L), Event::Write(SIZE, value::ChoiceCode::new(0)), Event::Write(ASPECT, value::ChoiceCode::new(1)),
            Event::ValueReturned,
        ]);
        successful(&services.reports);
        assert_eq!(services.storage.backend().body_writes, 2);
        assert_eq!(highlight(&state), L);
        assert!(!services.pending);
        services.events.clear();
        services.reports.clear();

        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Down), ACTED);
        // Value-change's reported property arguments are size 0, aspect 2
        // (full-system-emulation.md, Passive IMAGE SIZE command localization).
        // The gate receipt orders Notify, ValueApplied, Submitted/Received.
        assert_eq!(services.events, [
            notification(StageKind::MoveDown, 0x1d, CLASS),
            Event::Special(4, 1, Some(selected(CLASS, L))),
            Event::Eligibility(controller::ValueMode::Three, selected(CLASS, 2)),
            post(2), dispatch(2), Event::Write(SIZE, value::ChoiceCode::new(0)), Event::Write(ASPECT, value::ChoiceCode::new(2)),
            Event::Submit(value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(2) }),
            Event::ValueReturned,
            Event::Routed(EngineResult::Accepted),
        ]);
        successful(&services.reports);
        assert_eq!(services.storage.backend().body_writes, 4);
        assert_eq!(highlight(&state), 2);
        assert_choice(services.storage, 0, 2);
        let pending = state;
        services.events.clear();
        for key_while_pending in [action, PickerAction::Down] {
            assert_eq!(key(&mut services, &mut state, &mut visit, key_while_pending), BUSY);
            assert_eq!(state, pending);
        }
        assert!(services.events.is_empty());
        assert_eq!(services.storage.backend().body_writes, 4);
        for input in [Event::Completed, Event::Callback, Event::Reply] {
            services.signal(input);
            assert_eq!(key(&mut services, &mut state, &mut visit, action), BUSY);
            assert_eq!(state, pending);
        }
        services.signal(Event::Released);
        // Release alone cannot process either ignored key.
        assert_eq!(services.events, [Event::Completed, Event::Callback, Event::Reply, Event::Released]);
        assert_eq!(state, pending);
        assert_eq!(services.storage.backend().body_writes, 4);
        assert_choice(services.storage, 0, 2);
        assert_eq!(key(&mut services, &mut state, &mut visit, action), ACTED);
        assert_eq!(&services.events[4..7], [
            notification(StageKind::Pop, id, CLASS),
            Event::Special(0xf, id, Some(selected(CLASS, 2))),
            Event::Routed(EngineResult::Accepted),
        ]);
        assert_eq!(state.node, OpenNode::Tree(PAGE));
        if action == PickerAction::Back {
            assert_eq!(&services.events[7..], [
                Event::Write(SIZE, value::ChoiceCode::new(0)),
                Event::Write(ASPECT, value::ChoiceCode::new(1)),
                Event::Submit(value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(1) }),
                Event::Notify(picker::NotifyCode(code), 0, 1),
                Event::Word(picker::WordCell::NotifyFlag, 1),
            ]);
            successful(&services.reports[2..]);
            assert_eq!(services.storage.backend().body_writes, 6);
            assert_choice(services.storage, 0, 1);
            release(&mut services);
            assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Back), picker::Outcome::Decline);
            assert_eq!(services.storage.backend().body_writes, 6);
        } else {
            assert_eq!(&services.events[7..], [
                Event::Notify(picker::NotifyCode(code), 0, 2),
                Event::Word(picker::WordCell::NotifyFlag, 1),
            ]);
            assert_eq!(services.reports.len(), 2);
            assert_eq!(services.storage.backend().body_writes, 4);
            assert_choice(services.storage, 0, 2);
        }
    }
}

#[test]
fn image_size_complete_cycle_wraps_in_both_directions() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut services = Services::new(&mut storage);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut services, &mut state, &mut visit);
    assert_eq!(highlight(&state), L);

    // L 3:2 -> S 1:1, then one complete descending cycle back to L 3:2.
    let steps = [
        (PickerAction::Up, 11, 2, 3),
        (PickerAction::Down, 1, 0, 1),
        (PickerAction::Down, 2, 0, 2),
        (PickerAction::Down, 3, 0, 3),
        (PickerAction::Down, 5, 1, 1),
        (PickerAction::Down, 6, 1, 2),
        (PickerAction::Down, 7, 1, 3),
        (PickerAction::Down, 9, 2, 1),
        (PickerAction::Down, 10, 2, 2),
        (PickerAction::Down, 11, 2, 3),
        (PickerAction::Down, 1, 0, 1),
    ];
    for (action, token, size, aspect) in steps {
        assert_eq!(key(&mut services, &mut state, &mut visit, action), ACTED);
        assert_eq!(highlight(&state), token);
        assert_choice(services.storage, size, aspect);
        release(&mut services);
    }
}

#[test]
fn image_size_visit_back_or_ok_reopens_only_its_pair_and_preserves_unrelated_edit() {
    for (action, expected_size, expected_token) in [(PickerAction::Back, 0, L), (PickerAction::Ok, 1, M), (PickerAction::Left, 1, M)] {
        let mut banks = [0xa5; BANK_WINDOW];
        let mut previous = [0x5a; PREVIOUS_WINDOW];
        let mut storage = boot(&mut banks, &mut previous, seed());
        let mut state = EngineState::EMPTY;
        let mut visit = controller::ImageSizeVisit::default();
        {
            let mut services = Services::new(&mut storage);
            open(&mut services, &mut state, &mut visit);
            assert_eq!(highlight(&state), L);
            for token in [2, 3, M] {
                assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Down), ACTED);
                assert_eq!(highlight(&state), token);
                release(&mut services);
                if token == 2 {
                    assert_eq!(live(services.storage, QUALITY), 0);
                    value::Settings::write(&mut services, QUALITY, value::ChoiceCode::new(1));
                    assert_eq!(live(services.storage, QUALITY), 1);
                }
            }
            assert_choice(services.storage, 1, 1);
            services.events.clear();
            services.reports.clear();
            assert_eq!(key(&mut services, &mut state, &mut visit, action), ACTED);
            assert_eq!(state.node, OpenNode::Tree(PAGE));
            assert_choice(services.storage, expected_size, 1);
            assert_eq!(live(services.storage, QUALITY), 1);
            if action == PickerAction::Back {
                successful(&services.reports);
                assert_eq!(&services.events[3..], [
                    Event::Write(SIZE, value::ChoiceCode::new(0)),
                    Event::Write(ASPECT, value::ChoiceCode::new(1)),
                    Event::Submit(value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(1) }),
                    Event::Notify(picker::NotifyCode(0x933), 0, 1),
                    Event::Word(picker::WordCell::NotifyFlag, 1),
                ]);
                release(&mut services);
            } else {
                assert!(services.reports.is_empty());
                assert_eq!(&services.events[3..], [
                    Event::Notify(picker::NotifyCode(0x930), 1, 1),
                    Event::Word(picker::WordCell::NotifyFlag, 1),
                ]);
                assert!(!services.pending);
            }
            assert_eq!(stage(&mut services, &mut state, &mut visit, StageKind::Push, 0x1d), Ok(EngineResult::Accepted));
            assert_eq!(highlight(&state), expected_token);
        }
        let persisted = storage.backend().clone();
        drop(storage);
        let mut banks = [0xe1; BANK_WINDOW];
        let mut previous = [0x1e; PREVIOUS_WINDOW];
        let mut storage = boot(&mut banks, &mut previous, persisted);
        assert_choice(&storage, expected_size, 1);
        assert_eq!(live(&storage, QUALITY), 1);
        let mut state = EngineState::EMPTY;
        let mut visit = controller::ImageSizeVisit::default();
        open(&mut Services::with_initial_configuration(&mut storage, expected_size, 1), &mut state, &mut visit);
        assert_eq!(highlight(&state), expected_token);
    }
}

#[test]
fn image_size_completed_change_with_failed_storage_reloads_l() {
    let backing = seed();
    let original_body = backing.body;
    let refused = RequestOutcome { underlying: BackingStatus::Refused(DeviceStatus(-11)), mapped: RequestStatus::Failed, reported: true };
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, backing);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    {
        let mut services = Services::new(&mut storage);
        open(&mut services, &mut state, &mut visit);
        services.reports.clear();
        services.storage.backend().body_written.request = refused;
        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Down), ACTED);
        assert_eq!(services.reports.len(), 2);
        for report in &services.reports {
            assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
            assert_eq!(report.body_refreshed, Some(RequestOutcome::success()));
            assert_eq!(report.body_written.unwrap().request, refused);
        }
        assert_choice(services.storage, 0, 2);
        release(&mut services);
        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Ok), ACTED);
        assert_eq!(services.storage.backend().body, original_body);
    }
    let persisted = storage.backend().clone();
    drop(storage);
    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, persisted);
    assert_choice(&storage, 0, 1);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut Services::new(&mut storage), &mut state, &mut visit);
    assert_eq!(highlight(&state), L);
}

#[test]
fn refused_backing_restore_restores_live_pair_but_cold_reopens_changed_pair() {
    let refused = RequestOutcome { underlying: BackingStatus::Refused(DeviceStatus(-11)), mapped: RequestStatus::Failed, reported: true };
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    {
        let mut services = Services::new(&mut storage);
        open(&mut services, &mut state, &mut visit);
        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Down), ACTED);
        release(&mut services);
        assert_choice(services.storage, 0, 2);
        let changed_body = services.storage.backend().body;
        services.reports.clear();
        services.events.clear();
        services.storage.backend().body_written.request = refused;
        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Back), ACTED);
        assert_choice(services.storage, 0, 1);
        assert_eq!(services.reports.len(), 2);
        for report in &services.reports {
            assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
            assert_eq!(report.body_refreshed, Some(RequestOutcome::success()));
            assert_eq!(report.body_written.unwrap().request, refused);
        }
        assert_eq!(services.storage.backend().body, changed_body);
        assert_eq!(&services.events[5..], [
            Event::Submit(value::ImageSizePair { size: value::SizeCode::new(0), aspect: value::AspectCode::new(1) }),
            Event::Notify(picker::NotifyCode(0x933), 0, 1),
            Event::Word(picker::WordCell::NotifyFlag, 1),
        ]);
        release(&mut services);
    }
    let persisted = storage.backend().clone();
    drop(storage);
    let mut banks = [0xe1; BANK_WINDOW];
    let mut previous = [0x1e; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, persisted);
    assert_choice(&storage, 0, 2);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut Services::with_initial_configuration(&mut storage, 0, 2), &mut state, &mut visit);
    assert_eq!(highlight(&state), 2);
}

#[test]
fn refused_picker_or_direct_stage_exit_never_restores_a_previous_visit() {
    for direct in [false, true] {
        let mut banks = [0xa5; BANK_WINDOW];
        let mut previous = [0x5a; PREVIOUS_WINDOW];
        let mut storage = boot(&mut banks, &mut previous, seed());
        let mut state = EngineState::EMPTY;
        let mut visit = controller::ImageSizeVisit::default();
        let mut services = Services::new(&mut storage);
        open(&mut services, &mut state, &mut visit);
        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Down), ACTED);
        release(&mut services);
        services.reports.clear();
        services.events.clear();
        let writes_before = services.storage.backend().body_writes;
        if direct {
            assert_eq!(stage(&mut services, &mut state, &mut visit, StageKind::Pop, 0x1a), Ok(EngineResult::Accepted));
        } else {
            services.router = picker::RouterResult(0);
            assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Back), BUSY);
            assert_eq!(services.events.last(), Some(&Event::Routed(EngineResult::Accepted)));
            services.router = picker::RouterResult(2);
        }
        assert_eq!(state.node, OpenNode::Tree(PAGE));
        assert!(services.reports.is_empty());
        assert_eq!(services.storage.backend().body_writes, writes_before);
        assert!(!services.pending);
        assert_choice(services.storage, 0, 2);
        // The next visit takes the actual live pair (0,2), not the previous
        // opening pair (0,1), and its accepted BACK restores only that pair.
        assert_eq!(stage(&mut services, &mut state, &mut visit, StageKind::Push, 0x1d), Ok(EngineResult::Accepted));
        assert_eq!(highlight(&state), 2);
        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Down), ACTED);
        assert_eq!(highlight(&state), 3);
        release(&mut services);
        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Back), ACTED);
        assert_choice(services.storage, 0, 2);
        release(&mut services);
    }
}

#[test]
fn each_visit_uses_current_chooser_cells_and_leaves_unoffered_tokens_to_the_engine() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut services = Services::new(&mut storage);
    services.allowed = None; // No landed value post: stored and applied stay fixed across visits.
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    assert_eq!(stage(&mut services, &mut state, &mut visit, StageKind::Open, 0), Ok(EngineResult::Accepted));
    for (size, aspect, expected) in [(2, 3, 11), (2, 0, L), (1, 1, M)] {
        services.working[0] = value::ChoiceCode::new(size);
        services.working[1] = value::ChoiceCode::new(aspect);
        assert_eq!(stage(&mut services, &mut state, &mut visit, StageKind::Push, 0x1d), Ok(EngineResult::Accepted));
        assert_eq!(highlight(&state), expected); // Token 8 exists, but is absent from this nine-row menu.
        assert_eq!(state.live.scroll.get() > 0, expected == 11);
        assert_eq!(visit.opening_pair(&TREE, &state, &TABLES), Some(value::StoredImageSizePair {
            size: value::ChoiceCode::new(0), aspect: value::ChoiceCode::new(1),
        }));
        assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Back), ACTED);
    }
    assert_choice(services.storage, 0, 1);
    assert!(services.reports.is_empty() && !services.pending);
}

#[test]
fn rejected_stage_restores_block_before_any_value_post() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut services = Services::new(&mut storage);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut services, &mut state, &mut visit);
    let checkpoint = state;
    let writes_before = services.storage.backend().body_writes;
    services.events.clear();
    services.reports.clear();
    services.rows = RowState::HIDDEN;
    // Open of the parent with no selectable rows partly changes engine state,
    // then rejects. Controller 100 restores the previous working block.
    assert_eq!(stage(&mut services, &mut state, &mut visit, StageKind::Open, 0), Ok(EngineResult::Rejected));
    assert_eq!(state, checkpoint);
    assert!(services.events.is_empty());
    assert!(services.reports.is_empty());
    assert_eq!(services.storage.backend().body_writes, writes_before);
}

#[test]
fn value_post_honors_ordered_eligibility_queries() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut services = Services::new(&mut storage);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut services, &mut state, &mut visit);
    services.events.clear();
    services.reports.clear();
    services.allowed = None;
    assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Down), ACTED);
    assert_eq!(highlight(&state), 2);
    assert_eq!(services.events, [
        notification(StageKind::MoveDown, 0x1d, CLASS),
        Event::Special(4, 1, Some(selected(CLASS, L))),
        Event::Eligibility(controller::ValueMode::Three, selected(CLASS, 2)),
        Event::Eligibility(controller::ValueMode::Two, selected(CLASS, 2)),
        Event::Eligibility(controller::ValueMode::One, selected(CLASS, 2)),
        Event::Routed(EngineResult::Accepted),
    ]);
    assert_eq!(services.reports.len(), 0);
    assert_choice(services.storage, 0, 1);
    assert_eq!(key(&mut services, &mut state, &mut visit, PickerAction::Back), ACTED);
    assert!(services.reports.is_empty());
    assert!(!services.pending);
}

#[test]
fn unresolved_opening_pair_refuses_back_before_renderer_notification() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    // The stored field can contain an unrepresented size code; it is not
    // an offered IMAGE SIZE row and must not be fabricated into a commit.
    storage.write(SettingsBank::Active, Field::<PropertyValue<0xf6>>::property().unwrap(), PropertyValue::new(3), PreviousUpdate::None);
    assert_eq!(live(&storage, SIZE), 3);
    let mut services = Services::with_initial_configuration(&mut storage, 3, 1);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut services, &mut state, &mut visit);
    assert_eq!(highlight(&state), L);
    assert_choice(services.storage, 0, 1);
    release(&mut services);
    services.events.clear();
    services.reports.clear();
    assert_eq!(
        controller::run_picker(PickerAction::Back, &PICKER_NODE, &TREE, &mut state, &mut visit, &TABLES, &mut services),
        Err(controller::Fault::Value(value::Refusal::NoConversion { property: SIZE, value: 3, mode: value::ConversionMode::Stored })),
    );
    assert_eq!(state.node, OpenNode::Tree(PAGE));
    assert_eq!(services.events, [
        notification(StageKind::Pop, 0x1a, CLASS),
        Event::Special(0xf, 0x1a, Some(selected(CLASS, L))),
        Event::Routed(EngineResult::Accepted),
    ]);
    assert!(services.reports.is_empty());
    assert!(!services.pending);
    assert_choice(services.storage, 0, 1);
}
