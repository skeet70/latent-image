use std::collections::VecDeque;
use menu_engine::{
    block::RecordAddress,
    engine::{Effect, EngineResult, EngineServices, StageEvent, StageKind, StageNode, UiStateWord},
    frame::{MenuClass, MenuFrameSnapshot, NodeId, NodeType, RowToken, RowsPerPage},
    state::{EngineState, OpenNode, RowState},
    tree::{Availability, Node, NodeRef, NodeWord10, Remember, Row, RowChild, Tree, TreeIdentity, Values, Wrap, REGISTRY_SLOTS},
};
use menu_value as value;
use ordinary_application::{ApplicationTransport, Command, ControllerStep, Iteration, IterationPorts, QueueReceive,
    ReceivedInput, RenderEpoch, RendererRequestId, Work};
use ordinary_picker::{self as controller, picker::{self, PickerAction}};
use ordinary_render::{Invalidation, JoinError};
use render_commands::{SurfaceId, context::{OutputMode, SurfaceFrame}};
use xm1_lens_transport::{control_device::KeyPublication, control_types::{KeyEvent, KeyPublicationSink}};
use xm1_power_lifecycle::{
    record_task43_application::{ApplicationDispatcher, ApplicationGate, BufferedCount, EarlyApplicationBuffer, InstalledCallback, SequenceNumber},
    shutdown::{KernelStatus, QueueId, ServiceMessage, ShutdownRtos, TaskId, UiRouting},
};
use xm1_property_service::{PersistedPropertyWriteResult, PropertyWriteOutcome};
use xm1_sector_save::{NumberPair, FrameNumber, mounted_application::{MountedOrdinaryApplication, MountedPickerPort, PickerEntry}};
use xm1_settings_storage_core::{BodyOutcome, RequestOutcome, mirror::{NumberField, NumberFieldOutcome}};
use xm1_vendor_protocol::{filesystem_runtime::SectorIo, filesystem_worker::SectorFileWorker};
use super::{capture_fixture, settings::{self, Configuration, SIZE, ASPECT, TABLES}, save_fixture_support::SavedSelection};

#[path = "ordinary_render_fixture.rs"]
mod ordinary_render_fixture;
use ordinary_render_fixture::RenderFixture;

const CLASS: MenuClass = MenuClass::new(0xf6);
const PAGE: NodeRef = NodeRef::new(0);
const CHILD: NodeRef = NodeRef::new(1);
static PAGE_ROWS: [Row; 1] = [Row { token: RowToken::new(0xf6), child: RowChild::Node(CHILD) }];
static SIZE_ROWS: [Row; 2] = [Row { token: RowToken::new(1), child: RowChild::Leaf }, Row { token: RowToken::new(2), child: RowChild::Leaf }];
const fn node(class: MenuClass, parent: Option<NodeRef>, rows: &'static [Row]) -> Node {
    Node { id: NodeId::new(1), node_type: NodeType::new(0), class, rows_per_page: RowsPerPage::new(7), wrap: Wrap::Wraps,
        availability: Availability::Queried, remember: Remember::On, parent, word10: NodeWord10::new(0), values: Values::Rows(rows) }
}
static NODES: [Node; 2] = [node(MenuClass::new(5), None, &PAGE_ROWS), node(CLASS, Some(PAGE), &SIZE_ROWS)];
const fn registry() -> [Option<NodeRef>; REGISTRY_SLOTS] {
    let mut registry = [None; REGISTRY_SLOTS];
    registry[1] = Some(PAGE);
    registry
}
static TREE: Tree = Tree { nodes: &NODES, registry: registry(), identity: TreeIdentity([0; 32]) };
const PICKER: picker::PickerNode = picker::PickerNode { node: picker::NodeAddress(0x1040), property: picker::PropertyId(0xf6) };
fn event(kind: StageKind, id: u32) -> StageEvent { StageEvent { kind: kind.raw(), node: 1, id, extra: 0 } }

struct Transport { queue: VecDeque<[u8; 76]>, received: [u8; 76] }
impl Default for Transport {
    fn default() -> Self { Self { queue: VecDeque::new(), received: [0; 76] } }
}
impl ShutdownRtos for Transport {
    fn current_task(&mut self) -> TaskId { TaskId(99) }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
        assert_eq!(message.destination, QueueId(1));
        self.queue.push_back(message.payload.try_into().unwrap());
        Ok(())
    }
    fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { unreachable!() }
}
impl ApplicationTransport for Transport {
    fn receive_forever(&mut self) -> QueueReceive<'_> {
        let Some(record) = self.queue.pop_front() else { return QueueReceive::Blocked; };
        self.received = record;
        QueueReceive::Returned { status: 0, record: &self.received }
    }
}

#[derive(Default)]
struct Menu {
    applied: Option<value::ImageSizePair>,
    pending: Option<value::ImageSizePair>,
    posts: Vec<controller::ValuePost>,
    writes: Vec<(value::PropertyId, value::ChoiceCode, PersistedPropertyWriteResult)>,
    notifications: Vec<picker::NotifyCode>,
    effects: usize,
    reject_stage: bool,
}
impl EngineServices for Menu {
    fn perform(&mut self, _: &EngineState, effect: Effect) {
        assert!(!self.reject_stage, "refused metadata must not enter the menu engine");
        assert!(!matches!(effect, Effect::PropertyWrite { .. } | Effect::StoreBeyondBlock { .. }));
    }
    fn availability(&mut self, _: &EngineState, _: MenuClass, _: RowToken) -> RowState {
        assert!(!self.reject_stage);
        RowState::OFFERED
    }
    fn initial_row(&mut self, _: &EngineState, _: StageKind, _: StageNode, _: MenuClass) -> Option<RowToken> { None }
    fn memory_word(&mut self, address: u32) -> u32 { panic!("unexpected external word {address:#x}") }
    fn open_node(&mut self, record: RecordAddress) -> OpenNode { OpenNode::Record(record) }
    fn record_address(&mut self, node: OpenNode) -> RecordAddress {
        match node { OpenNode::Tree(node) => RecordAddress::new(0x1000 + 64 * node.index() as u32), OpenNode::Record(record) => record }
    }
    fn live_snapshot(&mut self, _: &EngineState) -> MenuFrameSnapshot { panic!("unexpected detached frame") }
    fn ui_state(&mut self) -> UiStateWord { UiStateWord::new(0) }
}
impl controller::NavigationServices for Menu {
    fn special_post(&mut self, _: StageEvent, _: Option<controller::Selection>, _: &EngineState) {}
    fn busy(&mut self) -> bool { self.pending.is_some() }
    fn router_continuation(&mut self, result: EngineResult) -> picker::RouterResult {
        assert_eq!(result, EngineResult::Accepted);
        picker::RouterResult(2)
    }
    fn notify(&mut self, code: picker::NotifyCode) { self.notifications.push(code); }
    fn read_word(&mut self, _: picker::WordCell) -> u32 { 0 }
    fn write_word(&mut self, _: picker::WordCell, _: u32) {}
}
impl controller::ImageConfigurationPort for Menu {
    fn value_effects(&mut self, commit: &value::Commit) {
        self.effects += 1;
        let new = commit.image_size.unwrap();
        if self.applied != Some(new) {
            assert!(self.pending.replace(new).is_none());
        }
    }
}
impl MountedPickerPort for Menu {
    fn initial_image_size_row(&mut self, _: &EngineState, _: StageKind, _: StageNode, opening: value::StoredImageSizePair) -> Option<RowToken> {
        assert!(self.applied.is_none());
        SIZE_ROWS.iter().find_map(|row| {
            let commit = value::resolve(&TABLES, TABLES.target(SIZE, value::RowToken::new(row.token.get()))).unwrap();
            let mut writes = commit.writes.iter();
            let matched = writes.next().unwrap().value == opening.size && writes.next().unwrap().value == opening.aspect;
            if matched { self.applied = commit.image_size; }
            matched.then_some(row.token)
        })
    }
    fn applied_image_size(&self) -> Option<value::ImageSizePair> { self.applied }
    fn value_allowed(&mut self, mode: controller::ValueMode, selection: controller::Selection) -> bool {
        selection.class == CLASS && mode == controller::ValueMode::Three
    }
    fn post_value(&mut self, post: controller::ValuePost) {
        assert!(!self.reject_stage);
        self.posts.push(post);
    }
    fn property_written(&mut self, id: value::PropertyId, choice: value::ChoiceCode, report: PersistedPropertyWriteResult) {
        assert_eq!(report.property.assignment, PropertyWriteOutcome::Assigned);
        assert_eq!(report.property.mirror, None);
        assert_eq!(report.body_refreshed, Some(RequestOutcome::success()));
        assert_eq!(report.body_written, Some(BodyOutcome::unchanged()));
        self.writes.push((id, choice, report));
    }
}

#[derive(Default)]
struct Ports {
    release_due: bool,
    requested: usize,
}
impl Ports {
    fn request(&mut self) -> RendererRequestId {
        self.requested += 1;
        RendererRequestId(17)
    }
}
impl IterationPorts<Menu> for Ports {
    fn initial_render(&mut self, _: &mut Menu, _: RenderEpoch) -> Option<RendererRequestId> { Some(self.request()) }
    fn held(&mut self) -> bool { false }
    fn service_pending(&mut self, menu: &mut Menu) -> bool {
        if !std::mem::take(&mut self.release_due) { return false; }
        menu.applied = Some(menu.pending.take().expect("external completion without pending configuration"));
        true
    }
    fn accept_received(&mut self, _: &ReceivedInput<'_>, _: bool) -> bool { true }
    fn normalize(&mut self, input: &ReceivedInput<'_>) -> Option<PickerAction> {
        // Fixture normalizer input; no recovered raw key mapping.
        match input.command { Command { raw: 0x42, argument: 77, .. } => Some(PickerAction::Down),
            Command { raw: 0x43, argument: 77, .. } => Some(PickerAction::Ok),
            Command { raw: 0x44, argument: 77, .. } => Some(PickerAction::Back), _ => None }
    }
    fn pump(&mut self, _: &mut Menu, _: RenderEpoch, _: Work) -> Option<RendererRequestId> { Some(self.request()) }
}
fn publication(command: u32) -> KeyPublication { KeyPublication { key: KeyEvent(command), argument: 77, data: [0x5a; 68] } }
fn acted(iteration: Iteration, expected: PickerAction) {
    assert!(matches!(iteration, Iteration::Pumped { work: Work::Accepted { held: false, controller: Some(ControllerStep { action, result: Ok(picker::Outcome::Result(picker::ActionResult(2))) }), .. }, .. } if action == expected));
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureCase { Configured, PreparedClose, Equal, BackRestore }

pub(super) fn apply<I: SectorIo>(storage: &mut settings::Storage<'_>, worker: &mut SectorFileWorker<'_, I>, capture_input: capture_fixture::Input<'_>, case: CaptureCase)
    -> (Option<SavedSelection>, Vec<(NumberField, NumberFieldOutcome)>) {
    let changed = matches!(case, CaptureCase::Configured | CaptureCase::PreparedClose);
    let restore = case == CaptureCase::BackRestore;
    let edited = changed || restore;
    settings::assert_capture(storage, 1);
    settings::frame_mode(storage, FrameNumber::Continuous);
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let mut ports = Ports::default();
    let dispatcher = || ApplicationDispatcher { callback: InstalledCallback::Default, routing: UiRouting::Other, first_request_task: TaskId(0),
        gate: ApplicationGate { issued: SequenceNumber(0), consumed: SequenceNumber(0) } };
    fn entry(tables: &value::ValueTables, picker: picker::PickerNode) -> PickerEntry<'_> {
        PickerEntry { tree: &TREE, tables, picker, open: event(StageKind::Open, 0), push: event(StageKind::Push, 0x1d) }
    }
    let bad_size = value::PropertyId::new(u16::MAX);
    let invalid_size = value::ValueTables::new(&[], &[], Some(value::ImageSizeRule { size_property: bad_size, aspect_property: ASPECT }));
    let invalid_aspect = value::ValueTables::new(&[], &[], Some(value::ImageSizeRule { size_property: SIZE, aspect_property: bad_size }));
    let missing_rule = value::ValueTables::new(&[], &[], None);
    let backing = *storage.backend_ref().live();
    let requests = settings::retained_requests(storage);
    for (tables, node) in [(&TABLES, picker::PickerNode { property: picker::PropertyId(1), ..PICKER }),
        (&invalid_size, picker::PickerNode { property: picker::PropertyId(bad_size.get()), ..PICKER }),
        (&invalid_aspect, PICKER), (&missing_rule, PICKER)] {
        let refused = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(tables, node),
            Menu { reject_stage: true, ..Menu::default() }, EarlyApplicationBuffer { slots: &mut history, count: &mut count },
            dispatcher(), Transport::default(), &mut ports);
        assert!(matches!(refused, Err(xm1_sector_save::mounted_application::EntryRefusal::WrongPicker)));
    }
    assert_eq!(storage.backend_ref().live(), &backing);
    assert_eq!(settings::retained_requests(storage), requests);
    assert_eq!(ports.requested, 0);
    let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER),
        Menu::default(), EarlyApplicationBuffer { slots: &mut history, count: &mut count },
        dispatcher(), Transport::default(), &mut ports).unwrap();
    app.install_default();
    assert_eq!(app.selection().unwrap().token, RowToken::new(1));
    let mut render = RenderFixture::new();
    let initial = render.queue(&mut app, OutputMode::PanelAndWide, 1);
    let [Some(panel), Some(wide)] = initial.batch().frames() else { panic!("missing initial paired output"); };
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
    assert_eq!(render.latch(&mut app, SurfaceId::Stage3), Ok(None));
    assert_eq!(app.ready(), None);
    assert_eq!(app.acknowledge_render_member(&mut render.renderer, SurfaceFrame { surface: SurfaceId::Osd, frame: wide.frame }), Err(JoinError::UnknownMember));
    let receipt = render.latch(&mut app, SurfaceId::Osd).unwrap().unwrap();
    assert_eq!((receipt.owner, receipt.epoch, receipt.id), (initial.request().owner, initial.request().epoch, initial.request().id));
    assert_eq!(app.ready(), Some(receipt.epoch));
    assert_eq!(app.acknowledge_render_member(&mut render.renderer, panel), Err(JoinError::NoPending));
    assert_eq!(app.profile_pair(), NumberPair { directory: 100, file: 7 });
    assert!(app.ready().is_some(), "read-only profile projection must preserve readiness");
    assert_eq!(app.configured_output().unwrap().dimensions(), (4896, 3264));
    if edited {
        capture_fixture::controls(&mut app, capture_input);
        app.publish_key(publication(0x42));
        assert_eq!(app.last_publication().unwrap().status, Ok(()));
        acted(app.step(&mut ports), PickerAction::Down);
        assert_eq!(app.selection().unwrap().token, RowToken::new(2));
        settings::assert_capture(app.settings(), 2);
        assert!(app.retained_port().pending.is_some());
        assert_eq!(app.configured_output().unwrap().dimensions(), (4896, 3264));
        let changed_output = render.queue(&mut app, OutputMode::Panel, 2);
        assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
        assert!(app.retained_port().pending.is_some());
        assert_eq!(render.latch(&mut app, SurfaceId::Osd).unwrap().unwrap().epoch, changed_output.request().epoch);
        assert_eq!(app.ready(), None, "render receipt does not release configuration");
        assert_eq!(app.configured_output().unwrap().dimensions(), (4896, 3264));
        app.publish_key(publication(0x82));
        assert_eq!(app.last_publication().unwrap().status, Ok(()));
        assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Accepted { held: false, controller: None, .. }, .. }));
        assert!(app.retained_port().pending.is_some());
        assert_eq!(app.configured_output().unwrap().dimensions(), (4896, 3264));
        let resumed = render.queue(&mut app, OutputMode::Panel, 2);
        assert_eq!(render.latch(&mut app, SurfaceId::Osd).unwrap().unwrap().epoch, resumed.request().epoch);
        capture_fixture::refused_projection(&mut app, capture_input, (4896, 3264));
        assert!(app.retained_port().pending.is_some());
        ports.release_due = true;
        assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Pending, .. }));
        assert!(app.retained_port().pending.is_none());
        assert_eq!(app.configured_output().unwrap().dimensions(), (4896, 2760));
        println!("mounted output projection: pending L16:9 primary admission saw applied L3:2 4896x3264; matched configuration release applied L16:9 4896x2760");
        let released = render.queue(&mut app, OutputMode::Panel, 2);
        assert_eq!(render.latch(&mut app, SurfaceId::Osd).unwrap().unwrap().epoch, released.request().epoch);
        assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
        assert_eq!(app.ready(), Some(released.request().epoch));
    }
    if restore {
        app.publish_key(publication(0x44));
        assert_eq!(app.last_publication().unwrap().status, Ok(()));
        acted(app.step(&mut ports), PickerAction::Back);
        settings::assert_capture(app.settings(), 1);
        assert!(app.retained_port().pending.is_some());
        assert_eq!(app.configured_output().unwrap().dimensions(), (4896, 2760));
        capture_fixture::refused_projection(&mut app, capture_input, (4896, 2760));
        ports.release_due = true;
        assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Pending, .. }));
        assert!(app.retained_port().pending.is_none());
        assert_eq!(app.configured_output().unwrap().dimensions(), (4896, 3264));
    } else {
        app.publish_key(publication(0x43));
        assert_eq!(app.last_publication().unwrap().status, Ok(()));
        acted(app.step(&mut ports), PickerAction::Ok);
    }
    assert_eq!(app.selection().unwrap().class, MenuClass::new(5));
    let parent_marker = if changed { 0x12 } else { 0x11 };
    let parent = render.queue(&mut app, OutputMode::PanelAndWide, parent_marker);
    assert_eq!(render.latch(&mut app, SurfaceId::Osd), Ok(None));
    assert_eq!(app.ready(), None);
    let receipt = render.latch(&mut app, SurfaceId::Stage3).unwrap().unwrap();
    assert_eq!(receipt.epoch, parent.request().epoch);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), Some(receipt.epoch));
    if restore {
        capture_fixture::refused_projection(&mut app, capture_input, (4896, 3264));
        println!("mounted BACK restore: primary admission after stored restore still saw L16:9 4896x2760; matched release admitted L3:2 4896x3264");
    }
    let expected_token = if changed { 2 } else { 1 };
    settings::assert_capture(app.settings(), expected_token);
    let menu = app.retained_port();
    let tokens: Vec<_> = menu.posts.iter().map(|post| post.token.get()).collect();
    assert_eq!(tokens, if edited { vec![1, 2] } else { vec![1] });
    let writes: Vec<_> = menu.writes.iter().map(|&(id, choice, _)| (id, choice.get())).collect();
    assert_eq!(writes, if restore { vec![(SIZE, 0), (ASPECT, 1), (SIZE, 0), (ASPECT, 2), (SIZE, 0), (ASPECT, 1)] }
        else if changed { vec![(SIZE, 0), (ASPECT, 1), (SIZE, 0), (ASPECT, 2)] } else { vec![(SIZE, 0), (ASPECT, 1)] });
    assert_eq!(menu.effects, tokens.len() + usize::from(restore));
    if !restore { assert!(menu.notifications.contains(&picker::NotifyCode(0x930))); }
    let mut reports = Vec::new();
    let saved = if case == CaptureCase::Configured {
        app.publish_key(publication(0x83));
        assert_eq!(app.last_publication().unwrap().status, Ok(()));
        assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Accepted { held: false, controller: None, .. }, .. }));
        let outstanding = render.queue(&mut app, OutputMode::PanelAndWide, parent_marker);
        assert_eq!(app.render_request(), Some(outstanding.request()));
        let saved = capture_fixture::save(&mut app, capture_input, |field, outcome| reports.push((field, outcome)));
        assert_eq!(saved.pair(), NumberPair { directory: 100, file: 8 });
        assert_eq!(saved.as_str(), "A:/DCIM/100_FUJI/DSCF0008.JPG");
        assert_eq!(app.profile_pair(), saved.pair());
        assert_eq!(render.latch(&mut app, SurfaceId::Osd), Err(JoinError::Invalidated(Invalidation::RequestChanged)));
        assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
        assert_eq!(app.ready(), None, "old renderer receipt cannot survive mutable mounted work");
        Some(saved)
    } else { None };
    render.detach_all();
    println!("mounted render: separately latched initial dual output; picker and parent presented actual projected menu/value; aggregate detachment drained both surfaces, stale numbering receipt={}", if case == CaptureCase::Configured { "refused" } else { "not-attempted" });
    let storage = app.into_storage();
    settings::assert_capture(storage, expected_token);
    println!("ordinary mounted actor: landed posts={tokens:?}, {} retained applied selection, independent configuration release/render receipt, same loaded settings/profile transferred for Close", if restore {"BACK"} else {"OK"});
    (saved, reports)
}
