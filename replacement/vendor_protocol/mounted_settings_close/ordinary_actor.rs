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
use ordinary_render::{Invalidation, JoinError, OrdinaryRenderer};
use render_commands::{SurfaceId, context::{GraphicsContext, OutputMode}, publisher::{CloseState, SubmissionError}};
use xm1_lens_transport::{control_device::KeyPublication, control_types::{KeyEvent, KeyPublicationSink}};
use xm1_power_lifecycle::{
    capture_output_settings::EffectiveCode,
    record_task43_application::{ApplicationDispatcher, ApplicationGate, BufferedCount, EarlyApplicationBuffer, InstalledCallback, SequenceNumber},
    shutdown::{KernelStatus, QueueId, ServiceMessage, ShutdownRtos, TaskId, UiRouting},
};
use xm1_property_service::{PersistedPropertyWriteResult, PropertyWriteOutcome};
use xm1_sector_save::{NumberPair, FrameNumber, mounted_application::{AppliedQuality, MountedOrdinaryApplication, MountedPickerPort, PickerEntry, RetirementBlocker, DetachmentError, EntryRefusal, RejectedEntry}};
use xm1_settings_storage_core::{BodyOutcome, RequestOutcome, mirror::{NumberField, NumberFieldOutcome}};
use xm1_vendor_protocol::{filesystem_runtime::SectorIo, filesystem_worker::SectorFileWorker};
use super::{capture_fixture, settings::{self, Configuration, SIZE, ASPECT, QUALITY, FILE_TYPE, TABLES}, save_fixture_support::SavedSelection};

#[path = "ordinary_render_fixture.rs"]
mod ordinary_render_fixture;
use ordinary_render_fixture::RenderFixture;
#[path = "menu_pixels.rs"]
mod menu_pixels;
use menu_pixels::ExpectedMenu;
#[path = "quality_prepared_fixture.rs"]
pub(super) mod quality_prepared_fixture;
#[path = "movie_frame_fixture.rs"]
pub(super) mod movie_frame_fixture;

const CLASS: MenuClass = MenuClass::new(0xf6);
const PAGE: NodeRef = NodeRef::new(0);
const CHILD: NodeRef = NodeRef::new(1);
static PAGE_ROWS: [Row; 1] = [Row { token: RowToken::new(0xf6), child: RowChild::Node(CHILD) }];
static SIZE_ROWS: [Row; 2] = [Row { token: RowToken::new(1), child: RowChild::Leaf }, Row { token: RowToken::new(2), child: RowChild::Leaf }];
static CPU_SIZE_ROWS: [Row; 1] = [Row { token: RowToken::new(11), child: RowChild::Leaf }];
const fn node(class: MenuClass, parent: Option<NodeRef>, rows: &'static [Row]) -> Node {
    Node { id: NodeId::new(1), node_type: NodeType::new(0), class, rows_per_page: RowsPerPage::new(7), wrap: Wrap::Wraps,
        availability: Availability::Queried, remember: Remember::On, parent, word10: NodeWord10::new(0), values: Values::Rows(rows) }
}
static NODES: [Node; 2] = [node(MenuClass::new(5), None, &PAGE_ROWS), node(CLASS, Some(PAGE), &SIZE_ROWS)];
static CPU_NODES: [Node; 2] = [node(MenuClass::new(5), None, &PAGE_ROWS), node(CLASS, Some(PAGE), &CPU_SIZE_ROWS)];
const fn registry() -> [Option<NodeRef>; REGISTRY_SLOTS] {
    let mut registry = [None; REGISTRY_SLOTS];
    registry[1] = Some(PAGE);
    registry
}
static TREE: Tree = Tree { nodes: &NODES, registry: registry(), identity: TreeIdentity([0; 32]) };
static CPU_TREE: Tree = Tree { nodes: &CPU_NODES, registry: registry(), identity: TreeIdentity([1; 32]) };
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

struct QualityLane {
    applied: Option<AppliedQuality>,
    pending: Option<AppliedQuality>,
    quality_write: Option<value::ChoiceCode>,
}
impl Default for QualityLane {
    fn default() -> Self {
        // Independently supplied initial NORMAL/JPEG application for the
        // existing initialized ordinary host fixtures.
        Self { applied: Some(AppliedQuality { quality: EffectiveCode(0), file_type: EffectiveCode(0) }), pending: None, quality_write: None }
    }
}

struct Menu {
    working: Option<value::ImageSizePair>,
    applied: Option<value::ImageSizePair>,
    pending: Option<value::ImageSizePair>,
    quality: QualityLane,
    posts: Vec<controller::ValuePost>,
    writes: Vec<(value::PropertyId, value::ChoiceCode, PersistedPropertyWriteResult)>,
    notifications: Vec<picker::NotifyCode>,
    effects: usize,
    row_override: Option<(MenuClass, RowToken, RowState)>,
    reject_stage: bool,
}
fn size_pair(size: u32, aspect: u32) -> value::ImageSizePair {
    value::ImageSizePair { size: value::SizeCode::new(size), aspect: value::AspectCode::new(aspect) }
}
impl Default for Menu {
    fn default() -> Self {
        // Explicit initialized fixture inputs; neither comes from a settings read or cursor lookup.
        Self { working: Some(size_pair(0, 1)), applied: Some(size_pair(0, 1)), pending: None,
            quality: QualityLane::default(), posts: Vec::new(), writes: Vec::new(), notifications: Vec::new(),
            effects: 0, row_override: None, reject_stage: false }
    }
}
impl EngineServices for Menu {
    fn perform(&mut self, _: &EngineState, effect: Effect) {
        assert!(!self.reject_stage, "refused metadata must not enter the menu engine");
        assert!(!matches!(effect, Effect::PropertyWrite { .. } | Effect::StoreBeyondBlock { .. }));
    }
    fn availability(&mut self, _: &EngineState, class: MenuClass, token: RowToken) -> RowState {
        assert!(!self.reject_stage);
        self.row_override.filter(|&(c, t, _)| (c, t) == (class, token)).map_or(RowState::OFFERED, |(_, _, state)| state)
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
    fn busy(&mut self) -> bool { self.pending.is_some() || self.quality.pending.is_some() }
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
        self.working = Some(new);
        if self.applied != Some(new) {
            assert!(self.pending.replace(new).is_none());
        }
    }
}
impl MountedPickerPort for Menu {
    fn image_size_chooser_pair(&self) -> Option<value::ImageSizePair> { self.working }
    fn applied_image_size(&self) -> Option<value::ImageSizePair> { self.applied }
    fn applied_quality(&self) -> Option<AppliedQuality> { self.quality.applied }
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
        // Retained independent configuration owner sees the actual ordered
        // assignments. A write queues a candidate; only service_pending's
        // separate matched release event changes the effective snapshot.
        if id == QUALITY {
            assert!(self.quality.quality_write.replace(choice).is_none());
        } else if id == FILE_TYPE {
            let quality = self.quality.quality_write.take().expect("quality before file type");
            let project = |id, code: value::ChoiceCode| EffectiveCode(value::convert(TABLES.conversion(id).unwrap(),
                code.get(), value::ConversionMode::Stored, value::Column::Effective).unwrap().get());
            assert!(self.quality.pending.replace(AppliedQuality { quality: project(QUALITY, quality), file_type: project(FILE_TYPE, choice) }).is_none());
        }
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
        match (menu.pending.take(), menu.quality.pending.take()) {
            (Some(size), None) => menu.applied = Some(size),
            (None, Some(quality)) => menu.quality.applied = Some(quality),
            _ => panic!("external completion without exactly one pending configuration"),
        }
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

fn dispatcher() -> ApplicationDispatcher {
    ApplicationDispatcher { callback: InstalledCallback::Default, routing: UiRouting::Other, first_request_task: TaskId(0),
        gate: ApplicationGate { issued: SequenceNumber(0), consumed: SequenceNumber(0) } }
}
fn entry(tables: &value::ValueTables, picker: picker::PickerNode) -> PickerEntry<'_> {
    PickerEntry { tree: &TREE, tables, picker, open: event(StageKind::Open, 0), push: event(StageKind::Push, 0x1d) }
}

fn chooser_control<I: SectorIo>(storage: &mut settings::Prepared<'_>, worker: &mut SectorFileWorker<'_, I>) {
    settings::assert_capture(storage, 1);
    let chosen = size_pair(0, 2);
    let applied = size_pair(2, 3);
    let menu = Menu { working: Some(chosen), applied: Some(applied), ..Menu::default() };
    let mut history = [[0; 76]; 64];
    let mut count = BufferedCount(0);
    let mut ports = Ports::default();
    let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER),
        menu, EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
        OrdinaryRenderer::new(GraphicsContext::new()), &mut ports).unwrap();
    app.install_default();
    assert_eq!(app.selection().unwrap().token, RowToken::new(2));
    settings::assert_capture(app.settings(), 2); // The landed post writes, but is not a release.
    assert_eq!(app.retained_port().pending, Some(chosen));
    assert_eq!(app.retained_port().applied, Some(applied));
    ports.release_due = true;
    assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Pending, .. }));
    app.publish_key(publication(0x44));
    acted(app.step(&mut ports), PickerAction::Back);
    settings::assert_capture(app.settings(), 1); // BACK restores stored, not chosen or applied.
    assert_eq!(app.retained_port().pending, Some(size_pair(0, 1)));
    assert_eq!(app.retained_port().applied, Some(chosen));
    ports.release_due = true;
    assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Pending, .. }));
    assert_eq!(app.retained_port().applied, Some(size_pair(0, 1)));
    app.begin_retirement().try_finish().unwrap_or_else(|_| panic!("empty chooser control must retire"));
}

fn retirement_controls<I: SectorIo>(storage: &mut settings::Prepared<'_>, worker: &mut SectorFileWorker<'_, I>)
    -> ([&'static mut [u8]; 2], [&'static mut [u8]; 2]) {
    use ordinary_render_fixture::blocked;
    let original = storage as *mut _;
    chooser_control(storage, worker);
    for unavailable in [RowState::HIDDEN, RowState::DISABLED] {
        let mut history = [[0; 76]; 64];
        let mut count = BufferedCount(0);
        let mut ports = Ports::default();
        let menu = Menu { working: Some(size_pair(0, 2)), row_override: Some((CLASS, RowToken::new(2), unavailable)), ..Menu::default() };
        let app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER),
            menu, EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
            OrdinaryRenderer::new(GraphicsContext::new()), &mut ports).unwrap();
        // Mode 3 admits the landed token, not the unavailable chooser candidate.
        assert_eq!(app.selection().unwrap().token, RowToken::new(1));
        assert_eq!(app.retained_port().posts, [controller::ValuePost { property: SIZE, token: value::RowToken::new(1) }]);
        assert!(app.retained_port().pending.is_none());
        let retired = app.begin_retirement();
        assert_eq!(retired.close_state(), CloseState::Released);
        let returned = retired.try_finish().unwrap_or_else(|_| panic!("genuinely empty admission must retire"));
        assert_eq!(returned as *mut _, original);
    }
    // A distinct mounted owner is created for every case. The same
    // returned buffers and numerical context ID are deliberately reused.
    let mut buffers = RenderFixture::control_panel_buffers();
    for prior in [None, Some(false), Some(true)] {
        let original_buffers = buffers.each_ref().map(|buffer| buffer.as_ptr());
        let (renderer, old_frame, picker, reason) = match prior {
            None => {
                let (_, renderer) = RenderFixture::panel_only(buffers);
                (renderer, None, picker::PickerNode { property: picker::PropertyId(1), ..PICKER }, EntryRefusal::WrongPicker)
            }
            Some(latched) => {
                let (renderer, frame) = RenderFixture::panel_inflight(buffers, latched);
                (renderer, Some(frame), PICKER, EntryRefusal::RendererNotFresh)
            }
        };
        let mut history = [[0; 76]; 64];
        let mut count = BufferedCount(0);
        let mut ports = Ports::default();
        let before = *storage.backend_ref().live();
        let retained = settings::retained_requests(storage);
        let refusal = match MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, picker),
            Menu { reject_stage: true, ..Menu::default() }, EarlyApplicationBuffer { slots: &mut history, count: &mut count },
            dispatcher(), Transport::default(), renderer, &mut ports) {
            Err(refusal) => refusal,
            Ok(_) => panic!("invalid picker or previously used graphics admitted"),
        };
        assert_eq!(refusal.reason, reason);
        assert_eq!(ports.requested, 0);
        assert_eq!(storage.backend_ref().live(), &before);
        assert_eq!(settings::retained_requests(storage), retained);
        let mut renderer = refusal.renderer;
        match old_frame {
            None => {
                assert!(renderer.is_fresh());
                assert_eq!(renderer.close(), CloseState::Released);
            }
            Some(frame) => {
                assert!(!renderer.is_fresh());
                assert_eq!(renderer.close(), CloseState::Pending);
                assert!(renderer.release(frame.surface).is_err());
                // The original presenter, not a newly admitted mounted
                // owner, supplies the matching detachment.
                assert_eq!(renderer.acknowledge_detached_member(frame), Ok(CloseState::Released));
            }
        }
        buffers = renderer.release(SurfaceId::Osd).unwrap();
        assert_eq!(buffers.each_ref().map(|buffer| buffer.as_ptr()), original_buffers);
    }
    println!("mounted retirement admission controls: wrong picker returned original installed buffers; prior queued and latched graphics refused and original presenter retained detachment ownership");
    let mut foreign: Option<xm1_sector_save::mounted_application::SurfaceAttachment> = None;
    // First draw nothing on one installed surface, then present/reject/
    // uncertain-submit the first frame on genuinely separate admissions.
    for (draw, mode) in [(false, None), (true, None), (true, Some(SubmissionError::Rejected(()))), (true, Some(SubmissionError::Uncertain(())))] {
        let mut history = [[0; 76]; 64];
        let mut count = BufferedCount(0);
        let mut ports = Ports::default();
        let (mut render, renderer) = RenderFixture::panel_only(buffers);
        let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER),
            Menu::default(), EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
            renderer, &mut ports).unwrap();
        app.install_default();
        let attachment = if !draw { None } else { Some(match mode {
            None => {
                render.queue(&mut app, OutputMode::Panel, ExpectedMenu::Picker32);
                assert!(render.latch(&mut app, SurfaceId::Osd).unwrap().is_some());
                render.attached(SurfaceId::Osd)
            }
            Some(result) => render.submit_panel_control(&mut app, result),
        }) };
        let mut retiring = app.begin_retirement();
        assert!(retiring.reclaim(SurfaceId::Stage3).is_err());
        if !draw || mode == Some(SubmissionError::Rejected(())) {
            assert_eq!(retiring.close_state(), CloseState::Released);
            if let Some(attachment) = attachment { assert!(retiring.acknowledge_detached(SurfaceId::Osd, attachment).is_err()); }
        } else {
            let attachment = attachment.unwrap();
            if mode.is_none() { assert_eq!(retiring.drain_state(), render_commands::publisher::DrainState::Drained); }
            assert_eq!(retiring.close_state(), CloseState::Pending);
            retiring = blocked(retiring, RetirementBlocker::GraphicsPending);
            if let Some(foreign) = foreign {
                assert_eq!(attachment.member(), foreign.member(), "actual equal numeric frame identity across owners");
                assert_eq!(retiring.acknowledge_detached(SurfaceId::Osd, foreign), Err(DetachmentError::ForeignOwner));
                retiring = blocked(retiring, RetirementBlocker::GraphicsPending);
                // A late latch event is distinct from detachment. The
                // retired owner has no frame-acknowledgement operation.
                assert_eq!(render.late_latch(SurfaceId::Osd), attachment);
                retiring = blocked(retiring, RetirementBlocker::GraphicsPending);
            }
            let genuine = render.detach(SurfaceId::Osd);
            assert_eq!(genuine, attachment);
            assert_eq!(retiring.acknowledge_detached(SurfaceId::Osd, genuine), Ok(CloseState::Released));
            assert!(retiring.acknowledge_detached(SurfaceId::Osd, genuine).is_err());
            if mode.is_none() { foreign = Some(genuine); }
        }
        buffers = retiring.reclaim(SurfaceId::Osd).unwrap();
        let returned = retiring.try_finish().unwrap_or_else(|_| panic!("one real surface retired"));
        assert_eq!(returned as *mut _, original);
    }
    for newer_uncertain in [false, true] {
        let mut history = [[0; 76]; 64];
        let mut count = BufferedCount(0);
        let mut ports = Ports::default();
        let (mut render, renderer) = RenderFixture::panel_only(buffers);
        let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER),
            Menu::default(), EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
            renderer, &mut ports).unwrap();
        app.install_default();
        render.queue(&mut app, OutputMode::Panel, ExpectedMenu::Picker32);
        assert!(render.latch(&mut app, SurfaceId::Osd).unwrap().is_some());
        // The presenter actually detaches F1, but that report is delayed.
        // The lower publisher still considers F1 scanning.
        let delayed = render.detach(SurfaceId::Osd);
        app.publish_key(publication(0x83));
        assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Accepted { held: false, controller: None, .. }, .. }));
        let latest = if newer_uncertain {
            render.submit_panel_control(&mut app, SubmissionError::Uncertain(()))
        } else {
            render.queue(&mut app, OutputMode::Panel, ExpectedMenu::Picker32);
            render.attached(SurfaceId::Osd)
        };
        assert_eq!(latest.member().frame.context(), delayed.member().frame.context());
        assert!(latest.member().frame.sequence() > delayed.member().frame.sequence());
        let mut retiring = blocked(app.begin_retirement(), RetirementBlocker::GraphicsPending);
        assert_eq!(retiring.acknowledge_detached(SurfaceId::Osd, delayed),
            Err(DetachmentError::Graphics(render_commands::context::ContextError::UnknownMember)));
        assert!(retiring.reclaim(SurfaceId::Osd).is_err());
        retiring = blocked(retiring, RetirementBlocker::GraphicsPending);
        let genuine = render.detach(SurfaceId::Osd);
        assert_eq!(genuine, latest);
        assert_eq!(retiring.acknowledge_detached(SurfaceId::Osd, genuine), Ok(CloseState::Released));
        buffers = retiring.reclaim(SurfaceId::Osd).unwrap();
        let returned = retiring.try_finish().unwrap_or_else(|_| panic!("latest attachment detached"));
        assert_eq!(returned as *mut _, original);
        println!("mounted retirement overlap: delayed F1 scanning detach refused with newer {} F2; only actual F2 detach released", if newer_uncertain {"uncertain"} else {"submitted"});
    }
    // Reuse the exact two surfaces and numeric context/sequence values for
    // a fresh mounted owner, while the first presenter's receipts survive.
    let mut wide_buffers = RenderFixture::wide_buffers();
    let mut old_attachments: Option<[xm1_sector_save::mounted_application::SurfaceAttachment; 2]> = None;
    for _ in 0..2 {
        let mut history = [[0; 76]; 64];
        let mut count = BufferedCount(0);
        let mut ports = Ports::default();
        let (mut render, renderer) = RenderFixture::dual(buffers, wide_buffers);
        let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER),
            Menu::default(), EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
            renderer, &mut ports).unwrap();
        app.install_default();
        let output = render.queue(&mut app, OutputMode::PanelAndWide, ExpectedMenu::Picker32);
        let panel = render.attached(SurfaceId::Osd);
        let wide = render.attached(SurfaceId::Stage3);
        assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
        if let Some([old_panel, old_wide]) = old_attachments {
            assert_eq!(panel.member(), old_panel.member());
            assert_eq!(wide.member(), old_wide.member());
            assert_ne!(panel, old_panel);
            assert_ne!(wide, old_wide);
            assert_eq!(app.acknowledge_render_member(old_panel), Err(JoinError::ForeignOwner));
            assert_eq!(app.ready(), None);
            assert_eq!(render.latch(&mut app, SurfaceId::Osd), Ok(None));
            assert_eq!(app.acknowledge_render_member(old_wide), Err(JoinError::ForeignOwner));
            assert_eq!(app.ready(), None);
        } else {
            assert_eq!(render.latch(&mut app, SurfaceId::Osd), Ok(None));
        }
        let receipt = render.latch(&mut app, SurfaceId::Stage3).unwrap().unwrap();
        assert_eq!(receipt.owner, output.request().owner);
        assert_eq!(receipt.epoch, output.request().epoch);
        assert_eq!(receipt.id, output.request().id);
        assert_eq!(app.ready(), Some(receipt.epoch));
        assert_eq!(app.acknowledge_render_member(wide), Err(JoinError::NoPending));
        old_attachments = Some([panel, wide]);
        let mut retiring = blocked(app.begin_retirement(), RetirementBlocker::GraphicsPending);
        assert_eq!(retiring.acknowledge_detached(SurfaceId::Osd, render.detach(SurfaceId::Osd)), Ok(CloseState::Pending));
        assert_eq!(retiring.acknowledge_detached(SurfaceId::Stage3, render.detach(SurfaceId::Stage3)), Ok(CloseState::Released));
        buffers = retiring.reclaim(SurfaceId::Osd).unwrap();
        wide_buffers = retiring.reclaim(SurfaceId::Stage3).unwrap();
        let returned = retiring.try_finish().unwrap_or_else(|_| panic!("both actual surfaces retired"));
        assert_eq!(returned as *mut _, original);
    }
    println!("mounted render latch identity: previous-owner equal numeric panel and wide receipts refused before readiness; actual both member latches complete once");
    println!("mounted retirement controls: actual empty and unrendered installed admission, one-output detach, first rejected free, first uncertain withheld then matching detach; late latch and foreign equal context+sequence cannot retire");
    (buffers, wide_buffers)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CaptureCase { Configured, PreparedClose, Equal, BackRestore, Unresolved }

pub(super) fn apply<'s, 'a, I: SectorIo>(storage: &'s mut settings::Prepared<'a>, worker: &mut SectorFileWorker<'_, I>,
    capture_input: capture_fixture::Input<'_>, case: CaptureCase, check_retirement_controls: bool)
    -> Option<(&'s mut settings::Prepared<'a>, Option<SavedSelection>, Vec<(NumberField, NumberFieldOutcome)>)> {
    let changed = matches!(case, CaptureCase::Configured | CaptureCase::PreparedClose | CaptureCase::Unresolved);
    let restore = case == CaptureCase::BackRestore;
    let edited = changed || restore;
    settings::assert_capture(storage, 1);
    settings::frame_mode(storage, FrameNumber::Continuous);
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let mut ports = Ports::default();
    let original = storage as *mut _;
    let reused = check_retirement_controls.then(|| retirement_controls(storage, worker));
    let bad_size = value::PropertyId::new(u16::MAX);
    let invalid_size = value::ValueTables::new(&[], &[], Some(value::ImageSizeRule { size_property: bad_size, aspect_property: ASPECT }));
    let invalid_aspect = value::ValueTables::new(&[], &[], Some(value::ImageSizeRule { size_property: SIZE, aspect_property: bad_size }));
    let relabelled = value::ValueTables::new(&[], &[], Some(value::ImageSizeRule { size_property: QUALITY, aspect_property: ASPECT }));
    let missing_rule = value::ValueTables::new(&[], &[], None);
    let backing = *storage.backend_ref().live();
    let requests = settings::retained_requests(storage);
    for (tables, node) in [(&TABLES, picker::PickerNode { property: picker::PropertyId(1), ..PICKER }),
        (&invalid_size, picker::PickerNode { property: picker::PropertyId(bad_size.get()), ..PICKER }),
        (&relabelled, picker::PickerNode { property: picker::PropertyId(QUALITY.get()), ..PICKER }),
        (&invalid_aspect, PICKER), (&missing_rule, PICKER)] {
        let refused = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(tables, node),
            Menu { reject_stage: true, ..Menu::default() }, EarlyApplicationBuffer { slots: &mut history, count: &mut count },
            dispatcher(), Transport::default(), OrdinaryRenderer::new(GraphicsContext::new()), &mut ports);
        assert!(matches!(refused, Err(RejectedEntry { reason: EntryRefusal::WrongPicker, .. })));
    }
    let hidden_parent = Menu { row_override: Some((MenuClass::new(5), RowToken::new(0xf6), RowState::HIDDEN)), ..Menu::default() };
    let refused = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER),
        hidden_parent, EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
        OrdinaryRenderer::new(GraphicsContext::new()), &mut ports);
    assert!(matches!(refused, Err(RejectedEntry { reason: EntryRefusal::Rejected(StageKind::Open), .. })));
    drop(refused);
    assert_eq!(storage.backend_ref().live(), &backing);
    assert_eq!(settings::retained_requests(storage), requests);
    assert_eq!(ports.requested, 0);
    let (mut render, renderer) = match reused {
        Some((panel, wide)) => RenderFixture::dual(panel, wide),
        None => RenderFixture::new(),
    };
    let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry(&TABLES, PICKER),
        Menu::default(), EarlyApplicationBuffer { slots: &mut history, count: &mut count },
        dispatcher(), Transport::default(), renderer, &mut ports).unwrap();
    assert_eq!(app.startup_report().load.unwrap().requests, [xm1_settings_storage_core::RequestOutcome::success(); 9]);
    app.install_default();
    assert_eq!(app.selection().unwrap().token, RowToken::new(1));
    let initial = render.queue(&mut app, OutputMode::PanelAndWide, ExpectedMenu::Picker32);
    assert!(initial.batch().frames().iter().all(Option::is_some));
    let stale = render.attached(SurfaceId::Osd);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
    assert_eq!(render.latch(&mut app, SurfaceId::Stage3), Ok(None));
    assert_eq!(app.ready(), None);
    let receipt = render.latch(&mut app, SurfaceId::Osd).unwrap().unwrap();
    assert_eq!((receipt.owner, receipt.epoch, receipt.id), (initial.request().owner, initial.request().epoch, initial.request().id));
    assert_eq!(app.ready(), Some(receipt.epoch));
    assert_eq!(app.acknowledge_render_member(stale), Err(JoinError::NoPending));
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
        let changed_output = render.queue(&mut app, OutputMode::Panel, ExpectedMenu::Picker169);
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
        let resumed = render.queue(&mut app, OutputMode::Panel, ExpectedMenu::Picker169);
        assert_eq!(render.latch(&mut app, SurfaceId::Osd).unwrap().unwrap().epoch, resumed.request().epoch);
        capture_fixture::refused_projection(&mut app, capture_input, (4896, 3264));
        assert!(app.retained_port().pending.is_some());
        ports.release_due = true;
        assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Pending, .. }));
        assert!(app.retained_port().pending.is_none());
        assert_eq!(app.configured_output().unwrap().dimensions(), (4896, 2760));
        println!("mounted output projection: pending L16:9 primary admission saw applied L3:2 4896x3264; matched configuration release applied L16:9 4896x2760");
        let released = render.queue(&mut app, OutputMode::Panel, ExpectedMenu::Picker169);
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
    let parent_view = if changed { ExpectedMenu::Parent169 } else { ExpectedMenu::Parent32 };
    let parent = render.queue(&mut app, OutputMode::PanelAndWide, parent_view);
    assert_eq!(app.acknowledge_render_member(stale), Err(JoinError::UnknownMember));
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
    let saved = if matches!(case, CaptureCase::Configured | CaptureCase::Unresolved) {
        app.publish_key(publication(0x83));
        assert_eq!(app.last_publication().unwrap().status, Ok(()));
        assert!(matches!(app.step(&mut ports), Iteration::Pumped { work: Work::Accepted { held: false, controller: None, .. }, .. }));
        let outstanding = render.queue(&mut app, OutputMode::PanelAndWide, parent_view);
        assert_eq!(app.render_request(), Some(outstanding.request()));
        let saved = if case == CaptureCase::Configured {
            let saved = capture_fixture::save(&mut app, capture_input, |field, outcome| reports.push((field, outcome)));
            assert_eq!(saved.pair(), NumberPair { directory: 100, file: 8 });
            assert_eq!(saved.as_str(), "A:/DCIM/100_FUJI/DSCF0008.JPG");
            assert_eq!(app.profile_pair(), saved.pair());
            Some(saved)
        } else {
            capture_fixture::unresolved(&mut app, capture_input);
            assert_eq!(app.profile_pair(), NumberPair { directory: 100, file: 7 });
            None
        };
        assert_eq!(render.latch(&mut app, SurfaceId::Osd), Err(JoinError::Invalidated(Invalidation::RequestChanged)));
        assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
        assert_eq!(app.ready(), None, "old renderer receipt cannot survive mutable mounted work");
        saved
    } else { None };
    let first = if case == CaptureCase::Configured { SurfaceId::Stage3 } else { SurfaceId::Osd };
    let retiring = render.detach_all(app.begin_retirement(), first, stale);
    if case == CaptureCase::Unresolved {
        let retiring = ordinary_render_fixture::blocked(retiring, RetirementBlocker::NumberedSaveOutstanding);
        assert_eq!(retiring.close_state(), CloseState::Released);
        let _still_owned = ordinary_render_fixture::blocked(retiring, RetirementBlocker::NumberedSaveOutstanding);
        assert!(reports.is_empty());
        println!("mounted retirement unresolved: actual aggregate Released but same numbered-save worker remains outstanding; repeated finish refused, no settings handback to Close");
        return None;
    }
    let storage = retiring.try_finish().unwrap_or_else(|_| panic!("genuine aggregate detach must retire a quiescent mount"));
    assert_eq!(storage as *mut _, original);
    println!("mounted render: separately latched initial dual output; picker and parent presented actual projected menu/value; aggregate detachment drained both surfaces, stale numbering receipt={}", if case == CaptureCase::Configured { "refused" } else { "not-attempted" });
    settings::assert_capture(storage, expected_token);
    println!("ordinary mounted actor: landed posts={tokens:?}, {} retained applied selection, independent configuration release/render receipt, same loaded settings/profile transferred for Close", if restore {"BACK"} else {"OK"});
    Some((storage, saved, reports))
}

pub(super) fn cpu_jpeg<I: SectorIo>(storage: &mut settings::Prepared<'_>, worker: &mut SectorFileWorker<'_, I>, rgb: &[u8]) -> [Vec<u8>; 2] {
    use ordinary_picker::quality::QualityRow;
    use xm1_sector_save::capture_save::ordinary::cpu_jpeg::Rgb8;
    use quality_prepared_fixture::{store, release, selected, photo_path, present, retire_photo};
    use xm1_selected_jpeg::{decode_admitted_jpeg, Limits};
    use xm1_vendor_protocol::{filesystem_worker::PlaybackDispatchOwner, playback_browse::PhotoSource};
    let source = Rgb8::checked(rgb, 1664, 1664).unwrap();
    let original = storage as *mut _;
    assert_eq!([settings::read(storage, SIZE), settings::read(storage, ASPECT),
        settings::read(storage, QUALITY), settings::read(storage, FILE_TYPE)], [2,3,1,0]);
    settings::frame_mode(storage, FrameNumber::Continuous);
    let before = *storage.backend_ref().live();
    capture_fixture::cpu::refuse_external(&mut settings::frame_application(worker, storage), source);
    assert_eq!(storage.backend_ref().live(), &before);
    let mut history = [[0; 76]; 64];
    let mut count = BufferedCount(0);
    let mut ports = Ports::default();
    let (_, renderer) = RenderFixture::new();
    let issuer = PlaybackDispatchOwner::new();
    let entry = PickerEntry { tree: &CPU_TREE, ..entry(&TABLES, PICKER) };
    let mut app = MountedOrdinaryApplication::open_picker(storage, worker, &Configuration, entry,
        Menu { working: Some(size_pair(2, 3)), applied: Some(size_pair(2, 3)), ..Menu::default() },
        EarlyApplicationBuffer { slots: &mut history, count: &mut count }, dispatcher(), Transport::default(),
        renderer, &mut ports).unwrap();
    app.install_default();
    assert_eq!(app.selection().unwrap().token, RowToken::new(11));
    assert_eq!(app.configured_output().unwrap().dimensions(), (1664, 1664));
    selected(&mut app, 7, 1);
    capture_fixture::cpu::controls(&mut app, source);
    selected(&mut app, 7, 1);
    store(&mut app, QualityRow::Fine, 0, 0);
    assert_eq!(app.configured_output().unwrap().input().output.quality, EffectiveCode(0));
    let normal = capture_fixture::cpu::save(&mut app, source, 8);
    selected(&mut app, 8, 1);
    let normal_path = photo_path(8, "JPG");
    let normal_photo = app.render_selected_photo(&normal_path, PhotoSource::Full, OutputMode::PanelAndWide, render_commands::raster::OrientationPolicy::Metadata, |member|
        decode_admitted_jpeg(member, &issuer, Limits::default(), |_| true)).unwrap();
    assert_eq!((normal_photo.identity().path, normal_photo.identity().object.file(), normal_photo.identity().dimensions),
        (normal_path, 8, (1664, 1664)));
    let normal_attachments = present(&mut app, &normal_photo, |member, pixels| verify_cpu_raster(rgb, member.surface, pixels));
    release(&mut app, &mut ports, 1, 0);
    assert_eq!(app.configured_output().unwrap().input().output.quality, EffectiveCode(1));
    let fine = capture_fixture::cpu::save(&mut app, source, 9);
    selected(&mut app, 9, 1);
    let fine_path = photo_path(9, "JPG");
    let fine_photo = app.render_selected_photo(&fine_path, PhotoSource::Full, OutputMode::PanelAndWide, render_commands::raster::OrientationPolicy::Metadata, |member|
        decode_admitted_jpeg(member, &issuer, Limits::default(), |_| true)).unwrap();
    assert_eq!((fine_photo.identity().path, fine_photo.identity().object.file(), fine_photo.identity().dimensions),
        (fine_path, 9, (1664, 1664)));
    assert_eq!(app.acknowledge_photo_member(&normal_photo, normal_attachments[0]), Err(JoinError::BatchMismatch));
    let fine_attachments = present(&mut app, &fine_photo, |member, pixels| verify_cpu_raster(rgb, member.surface, pixels));
    assert_ne!(normal, fine);
    let returned = retire_photo(app, fine_attachments);
    assert_eq!(returned as *mut _, original);
    println!("CPU JPEG configured quality: stored F before release still software N75; matched release software F90 on identical exact-size RGB8");
    println!("CPU JPEG mounted round trip: two actual configured captures, exact selected JPGs, four interior color patches and opaque square containment on each logical surface; earlier batch rejected, both current attachments retired");
    [normal, fine]
}

fn verify_cpu_raster(source: &[u8], surface: SurfaceId, pixels: &[u8]) {
    // Independent flat-quadrant oracle, not an expectation generated by the
    // production decoder/scaler. Same loss bound as the external FFmpeg check.
    let (width, height) = surface.dimensions();
    let pillar = (width - height) / 2;
    for row in pixels.chunks_exact(width * 4) {
        assert!(row[..pillar * 4].chunks_exact(4).all(|pixel| pixel == [0,0,0,255]));
        assert!(row[(width-pillar)*4..].chunks_exact(4).all(|pixel| pixel == [0,0,0,255]));
    }
    for (source_x, output_x) in [(416, pillar + height / 4), (1248, pillar + 3 * height / 4)] {
        for (source_y, output_y) in [(416, height / 4), (1248, 3 * height / 4)] {
            let start = (source_y * 1664 + source_x) * 3;
            let expected = &source[start..start+3];
            for y in output_y-4..output_y+4 {
                for x in output_x-4..output_x+4 {
                    let pixel = &pixels[(y * width + x)*4..][..4];
                    assert!(pixel[..3].iter().zip(expected).all(|(a,b)| a.abs_diff(*b) <= 6),
                        "{surface:?} ({x},{y}): {pixel:?} != {expected:?}");
                }
            }
        }
    }
}
