use super::*;
use ordinary_application::{ApplicationTransport, Command, ControllerStep, Iteration, IterationPorts,
    OrdinaryApplication, PublicationResult, QueueReceive, ReceivedInput, RenderEpoch, RenderRequest,
    RendererAcknowledgement, RendererRequestId, Work, WorkEpoch};
use std::{cell::Cell, collections::VecDeque};
use xm1_lens_transport::{control_device::KeyPublication, control_types::{KeyEvent, KeyPublicationSink}};
use xm1_power_lifecycle::{
    record_task43_application::{ApplicationDispatcher, ApplicationGate, ApplicationMarker, BufferedCount,
        EarlyApplicationBuffer, HistoryReplay, InstalledCallback, SequenceNumber},
    shutdown::{KernelStatus, QueueId, RequestId, ServiceMessage, ShutdownRtos, TaskId, UiRouting},
    shutdown_receive::{receive_into, PayloadAddress, ReceiveDescriptor, ReceiveKernel, ReceivedHeader, ReceiveTimeout},
};

#[path = "ordinary_render_scenario.rs"]
mod ordinary_render_scenario;

const ARGUMENT: u32 = 0x11223344;
const RENDER_ID: RendererRequestId = RendererRequestId(17);

#[derive(Default)]
struct TransportInputs {
    fail_post_at: Cell<Option<usize>>,
    fail_receive: Cell<Option<KernelStatus>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Packet {
    header: ReceivedHeader,
    record: [u8; 76],
}

struct Transport<'a> {
    inputs: &'a TransportInputs,
    main: VecDeque<Packet>,
    loadtest: Vec<Packet>,
    post_attempts: usize,
    receives: usize,
    releases: usize,
    report: Option<KernelStatus>,
    descriptor: ReceiveDescriptor,
    retained: [u8; 76],
}
impl<'a> Transport<'a> {
    fn new(inputs: &'a TransportInputs) -> Self {
        Self { inputs, main: VecDeque::new(), loadtest: Vec::new(), post_attempts: 0,
            receives: 0, releases: 0, report: None, descriptor: ReceiveDescriptor::new(PayloadAddress(0)), retained: [0; 76] }
    }
}
impl ShutdownRtos for Transport<'_> {
    fn current_task(&mut self) -> TaskId { TaskId(99) }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
        self.post_attempts += 1;
        if self.inputs.fail_post_at.get() == Some(self.post_attempts) {
            self.inputs.fail_post_at.set(None);
            return Err(KernelStatus(-50));
        }
        let packet = Packet { header: ReceivedHeader { operation: message.operation, sender: message.sender,
            destination: message.destination }, record: message.payload.try_into().unwrap() };
        match message.destination {
            QueueId(1) => self.main.push_back(packet),
            QueueId(7) => self.loadtest.push(packet),
            queue => panic!("unexpected queue {queue:?}"),
        }
        Ok(())
    }
    fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { unreachable!() }
}
impl ReceiveKernel for Transport<'_> {
    type Block = ();
    fn receive(&mut self, queue: QueueId, timeout: ReceiveTimeout) -> Result<(), KernelStatus> {
        assert_eq!((queue, timeout), (QueueId(1), ReceiveTimeout::Forever));
        self.receives += 1;
        if let Some(status) = self.inputs.fail_receive.take() { return Err(status); }
        assert!(!self.main.is_empty());
        Ok(())
    }
    fn header(&self, _: ()) -> (ReceivedHeader, u32) { (self.main[0].header, 76) }
    unsafe fn copy_payload(&mut self, _: (), destination: PayloadAddress, length: u32) {
        assert_eq!((destination, length), (PayloadAddress(0), 76));
        self.retained.copy_from_slice(&self.main[0].record);
    }
    fn release(&mut self, queue: QueueId, _: ()) {
        assert_eq!(queue, QueueId(1));
        self.main.pop_front().unwrap();
        self.releases += 1;
    }
    fn report(&mut self, queue: QueueId, status: KernelStatus) {
        assert_eq!(queue, QueueId(1));
        self.report = Some(status);
    }
}
impl ApplicationTransport for Transport<'_> {
    fn receive_forever(&mut self) -> QueueReceive<'_> {
        if self.main.is_empty() && self.inputs.fail_receive.get().is_none() { return QueueReceive::Blocked; }
        let mut descriptor = self.descriptor;
        // The synthetic kernel resolves the descriptor token to its owned
        // fixed-size record; no pointer or target memory is accessed.
        let result = unsafe { receive_into(self, QueueId(1), &mut descriptor, ReceiveTimeout::Forever) };
        self.descriptor = descriptor;
        QueueReceive::Returned { status: result.err().map_or(0, |status| status.0 as u32), record: &self.retained }
    }
}

#[derive(Default)]
struct Renderer {
    outstanding: VecDeque<RenderRequest>,
    acknowledgements: VecDeque<RendererAcknowledgement>,
}
impl Renderer {
    fn request(&mut self, epoch: RenderEpoch) -> RendererRequestId {
        self.outstanding.push_back(RenderRequest { owner: epoch.owner, epoch: epoch.epoch, id: RENDER_ID });
        RENDER_ID
    }
    fn finish_next(&mut self) {
        let request = self.outstanding.pop_front().expect("renderer has outstanding work");
        self.acknowledgements.push_back(RendererAcknowledgement { owner: request.owner, epoch: request.epoch, id: request.id });
    }
    fn deliver(&mut self) -> RendererAcknowledgement {
        self.acknowledgements.pop_front().expect("renderer has completed work")
    }
    fn complete_next(&mut self) -> RendererAcknowledgement {
        self.finish_next();
        self.deliver()
    }
}

struct Ports {
    held: bool,
    release_due: bool,
    admit: bool,
    request_render: bool,
    pending_scans: usize,
    accepted: Vec<(Command, bool, [u8; 68])>,
    normalized: Vec<Command>,
    pumped: Vec<(WorkEpoch, Work)>,
    renderer: Renderer,
}
impl Ports {
    fn new() -> Self {
        Self { held: false, release_due: false, admit: true, request_render: true, pending_scans: 0,
            accepted: Vec::new(), normalized: Vec::new(), pumped: Vec::new(), renderer: Renderer::default() }
    }
}
impl IterationPorts<Services<'_, '_>> for Ports {
    fn initial_render(&mut self, _: &mut Services<'_, '_>, epoch: RenderEpoch) -> Option<RendererRequestId> {
        self.request_render.then(|| self.renderer.request(epoch))
    }
    fn held(&mut self) -> bool { self.held }
    fn service_pending(&mut self, settings: &mut Services<'_, '_>) -> bool {
        self.pending_scans += 1;
        if !core::mem::take(&mut self.release_due) { return false; }
        release(settings);
        true
    }
    fn accept_received(&mut self, input: &ReceivedInput<'_>, held: bool) -> bool {
        self.accepted.push((input.command, held, *input.payload));
        self.admit
    }
    fn normalize(&mut self, input: &ReceivedInput<'_>) -> Option<PickerAction> {
        self.normalized.push(input.command);
        // These selected actions are the fixture's retained-normalizer
        // input contract, not a recovered raw command-to-key mapping.
        match input.command {
            Command { raw: 0x42, base: 2, modifiers: 0x40, argument: ARGUMENT } => Some(PickerAction::Down),
            Command { raw: 0x43, base: 3, modifiers: 0x40, argument: ARGUMENT } => Some(PickerAction::Back),
            _ => None,
        }
    }
    fn pump(&mut self, _: &mut Services<'_, '_>, epoch: RenderEpoch, work: Work) -> Option<RendererRequestId> {
        self.pumped.push((epoch.epoch, work));
        self.request_render.then(|| self.renderer.request(epoch))
    }
}

fn initialized<'h, 'q, 's, 'b>(history: &'h mut [[u8; 76]; 64], count: &'h mut BufferedCount,
    inputs: &'q TransportInputs, storage: &'s mut SettingsStorage<'b, Backing>, routing: UiRouting, gate: ApplicationGate,
    ports: &mut impl IterationPorts<Services<'s, 'b>>)
    -> OrdinaryApplication<'h, Transport<'q>, Services<'s, 'b>> {
    let mut services = Services::new(storage);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut services, &mut state, &mut visit);
    OrdinaryApplication::from_initialized(EarlyApplicationBuffer { slots: history, count },
        ApplicationDispatcher { callback: InstalledCallback::Default, routing, first_request_task: TaskId(0), gate },
        Transport::new(inputs), services, &TREE, &TABLES, PICKER_NODE, state, visit, ports)
}
fn gate(issued: u32, consumed: u32) -> ApplicationGate {
    ApplicationGate { issued: SequenceNumber(issued), consumed: SequenceNumber(consumed) }
}
fn publication(command: u32, byte: u8) -> KeyPublication {
    KeyPublication { key: KeyEvent(command), argument: ARGUMENT, data: [byte; 68] }
}
fn command(raw: u32, base: u32, modifiers: u16) -> Command { Command { raw, base, modifiers, argument: ARGUMENT } }
fn accepted(raw: u32, base: u32, modifiers: u16, action: Option<PickerAction>) -> Work {
    Work::Accepted { command: command(raw, base, modifiers), held: false,
        controller: action.map(|action| ControllerStep { action, result: Ok(ACTED) }) }
}
fn pumped(iteration: Iteration, expected: Work) -> RenderRequest {
    let Iteration::Pumped { epoch, work, render: Some(request) } = iteration else { panic!("expected pumped render request: {iteration:?}"); };
    assert_eq!(work, expected);
    assert_eq!((request.epoch, request.id), (epoch, RENDER_ID));
    request
}
fn completed_pump(iteration: Iteration, expected: Work, ports: &mut Ports) -> RendererAcknowledgement {
    let request = pumped(iteration, expected);
    let ack = ports.renderer.complete_next();
    assert_eq!((ack.owner, ack.epoch, ack.id), (request.owner, request.epoch, request.id));
    ack
}
fn posted<Q: ApplicationTransport, S: controller::Services>(app: &mut OrdinaryApplication<'_, Q, S>, input: KeyPublication) {
    app.publish_key(input);
    assert_eq!(app.last_publication(), Some(PublicationResult { status: Ok(()), marker: None }));
}

#[test]
fn ordinary_input_drains_pending_work_and_restores_picker_before_current_render_ack() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    app.install_default();
    let initial = ports.renderer.complete_next();
    assert!(app.acknowledge_render(initial));
    assert_eq!(app.ready(), None);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), Some(initial.epoch));
    assert_eq!(ports.pending_scans, 1);
    assert!(ports.pumped.is_empty());

    let down = publication(0x42, 0xa1);
    posted(&mut app, down);
    assert_eq!(app.ready(), None);
    assert_eq!(app.transport().main[0].record, down.notification_payload());
    assert_eq!(app.transport().main[0].header, ReceivedHeader { operation: RequestId(0), sender: TaskId(99), destination: QueueId(1) });
    let changed = completed_pump(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)), &mut ports);
    assert_eq!(ports.pending_scans, 1, "resume the already blocked receive, not a new pending scan");
    assert_eq!(ports.accepted, [(command(0x42, 2, 0x40), false, [0xa1; 68])]);
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    assert_choice(app.settings().storage, 0, 2);
    assert!(app.settings().pending);
    assert!(!app.acknowledge_render(initial));
    assert!(app.acknowledge_render(changed));
    assert_eq!(app.ready(), None);

    posted(&mut app, publication(0x82, 0xb2));
    assert!(!app.acknowledge_render(changed));
    posted(&mut app, publication(0x43, 0xc3));
    ports.release_due = true;
    let drained = completed_pump(app.step(&mut ports), Work::Pending, &mut ports);
    assert_eq!((app.transport().receives, app.transport().releases, app.transport().main.len()), (1, 1, 2));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40)]);
    assert!(!app.settings().pending);
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    assert!(!app.acknowledge_render(changed));

    let released = completed_pump(app.step(&mut ports), accepted(0x82, 2, 0x80, None), &mut ports);
    assert_eq!(ports.accepted[1], (command(0x82, 2, 0x80), false, [0xb2; 68]));
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    let back = completed_pump(app.step(&mut ports), accepted(0x43, 3, 0x40, Some(PickerAction::Back)), &mut ports);
    assert_eq!(ports.accepted[2], (command(0x43, 3, 0x40), false, [0xc3; 68]));
    assert_eq!(app.selection(), Some(selected(MenuClass::new(5), 0xf6)));
    assert_choice(app.settings().storage, 0, 1);
    assert!(app.settings().events.contains(&Event::Notify(picker::NotifyCode(0x933), 0, 1)));
    assert!(app.settings().pending);
    assert!(app.acknowledge_render(back));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None, "the picker still has unserviced work");
    posted(&mut app, publication(0x83, 0xd4));
    ports.release_due = true;
    let back_released = completed_pump(app.step(&mut ports), accepted(0x83, 3, 0x80, None), &mut ports);
    assert!(ports.release_due && app.settings().pending);
    let last = completed_pump(app.step(&mut ports), Work::Pending, &mut ports);
    assert_eq!((app.transport().receives, app.transport().releases, app.transport().main.len()), (4, 4, 0));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40), command(0x82, 2, 0x80), command(0x43, 3, 0x40), command(0x83, 3, 0x80)]);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(ports.pumped.len(), 6);
    for stale in [initial, changed, drained, released, back, back_released] { assert!(!app.acknowledge_render(stale)); }
    assert!(!app.acknowledge_render(RendererAcknowledgement { id: RendererRequestId(18), ..last }));
    assert_eq!(app.ready(), None);
    assert!(app.acknowledge_render(last));
    assert_eq!(app.ready(), Some(last.epoch));
    assert_eq!(ports.accepted.len(), 4);

    inputs.fail_post_at.set(Some(app.transport().post_attempts + 1));
    app.publish_key(publication(0x82, 0xd4));
    assert_eq!(app.last_publication(), Some(PublicationResult { status: Err(KernelStatus(-50)), marker: None }));
    assert_eq!(app.ready(), None);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert!(!app.acknowledge_render(last));
    assert_eq!(app.ready(), None);

    posted(&mut app, publication(0x82, 0xe5));
    ports.request_render = false;
    assert!(matches!(app.step(&mut ports), Iteration::Pumped { work, render: None, .. }
        if work == accepted(0x82, 2, 0x80, None)));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
}

#[test]
fn early_history_replay_is_explicit_ordered_and_stops_without_resetting_history() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let inputs_in_order = [publication(0x42, 1), publication(0x82, 2), publication(0x43, 3)];
    let expected = inputs_in_order.map(|input| {
        let mut record = [0x5a; 76];
        record[..8].copy_from_slice(&input.notification_payload()[..8]);
        record
    });
    {
        let mut ports = Ports::new();
        let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
        for input in inputs_in_order { posted(&mut app, input); }
        assert_eq!(app.transport().post_attempts, 0);
        app.install_default();
        assert_eq!(app.transport().post_attempts, 0);
        inputs.fail_post_at.set(Some(2));
        let stopped = app.replay_history(|marker| panic!("unexpected marker {marker:?}")).unwrap();
        assert_eq!(stopped, HistoryReplay { attempted: 2, first_failure: Some(KernelStatus(-50)) });
        assert_eq!(stopped.source_status(), KernelStatus(0));
        assert_eq!(app.transport().main.iter().map(|packet| packet.record).collect::<Vec<_>>(), [expected[0]]);
        pumped(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)));
        assert_eq!(app.selection(), Some(selected(CLASS, 2)));
        ports.release_due = true;
        pumped(app.step(&mut ports), Work::Pending);
        let completed = app.replay_history(|_| unreachable!()).unwrap();
        assert_eq!(completed, HistoryReplay { attempted: 3, first_failure: None });
        assert_eq!(completed.source_status(), KernelStatus(0));
        assert_eq!(app.transport().main.iter().map(|packet| packet.record).collect::<Vec<_>>(),
            expected);
        assert_eq!(app.transport().post_attempts, 5);
        pumped(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)));
        assert_eq!(app.selection(), Some(selected(CLASS, 3)));
        ports.release_due = true;
        pumped(app.step(&mut ports), Work::Pending);
        pumped(app.step(&mut ports), accepted(0x82, 2, 0x80, None));
        pumped(app.step(&mut ports), accepted(0x43, 3, 0x40, Some(PickerAction::Back)));
        assert_eq!(app.selection(), Some(selected(MenuClass::new(5), 0xf6)));
        assert_choice(app.settings().storage, 0, 1);
        assert_eq!(ports.accepted, [
            (command(0x42, 2, 0x40), false, [0x5a; 68]),
            (command(0x42, 2, 0x40), false, [0x5a; 68]),
            (command(0x82, 2, 0x80), false, [0x5a; 68]),
            (command(0x43, 3, 0x40), false, [0x5a; 68]),
        ]);
        assert_eq!((app.transport().releases, app.transport().main.len()), (4, 0));
        assert_eq!(app.ready(), None);
    }
    assert_eq!(count, BufferedCount(3));
    assert_eq!(history[..3], expected);
    assert_eq!(history[3..], [[0x5a; 76]; 61]);
}

#[test]
fn readiness_requires_successful_current_history_replay_even_after_other_work_completes() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let early = publication(0x82, 1);
    history[0][..8].copy_from_slice(&early.notification_payload()[..8]);
    let mut count = BufferedCount(1);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    app.install_default();
    assert!(app.acknowledge_render(ports.renderer.complete_next()));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None, "installed callback and rendered view do not consume early history");

    assert_eq!(app.replay_history(|_| unreachable!()).unwrap(), HistoryReplay { attempted: 1, first_failure: None });
    let replay = completed_pump(app.step(&mut ports), accepted(0x82, 2, 0x80, None), &mut ports);
    assert!(app.acknowledge_render(replay));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), Some(replay.epoch));

    inputs.fail_post_at.set(Some(app.transport().post_attempts + 1));
    assert_eq!(app.replay_history(|_| unreachable!()).unwrap(), HistoryReplay { attempted: 1, first_failure: Some(KernelStatus(-50)) });
    posted(&mut app, publication(0x82, 2));
    let later = completed_pump(app.step(&mut ports), accepted(0x82, 2, 0x80, None), &mut ports);
    assert!(app.acknowledge_render(later));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None, "unrelated work cannot erase an unresolved replay failure");

    assert_eq!(app.replay_history(|_| unreachable!()).unwrap(), HistoryReplay { attempted: 1, first_failure: None });
    let recovered = completed_pump(app.step(&mut ports), accepted(0x82, 2, 0x80, None), &mut ports);
    assert!(app.acknowledge_render(recovered));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), Some(recovered.epoch));
}

#[test]
fn early_input_after_replay_before_install_requires_replaying_the_enlarged_history() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    posted(&mut app, publication(0x82, 1));
    assert!(!app.acknowledge_render(ports.renderer.complete_next()));
    assert_eq!(app.replay_history(|_| unreachable!()).unwrap(), HistoryReplay { attempted: 1, first_failure: None });
    posted(&mut app, publication(0x82, 2));
    app.install_default();
    let first = completed_pump(app.step(&mut ports), accepted(0x82, 2, 0x80, None), &mut ports);
    assert!(app.acknowledge_render(first));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
    assert_eq!(app.replay_history(|_| unreachable!()).unwrap(), HistoryReplay { attempted: 2, first_failure: None });
    let replayed_first = completed_pump(app.step(&mut ports), accepted(0x82, 2, 0x80, None), &mut ports);
    let replayed_second = completed_pump(app.step(&mut ports), accepted(0x82, 2, 0x80, None), &mut ports);
    assert!(!app.acknowledge_render(replayed_first));
    assert!(app.acknowledge_render(replayed_second));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), Some(replayed_second.epoch));
    assert_eq!(app.transport().releases, 3, "preserve explicit source replay; do not deduplicate or auto-retry");
}

#[test]
fn malformed_early_history_count_cannot_admit_readiness() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(65);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    app.install_default();
    assert!(app.acknowledge_render(ports.renderer.complete_next()));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
    assert_eq!(app.replay_history(|_| unreachable!()), Err(xm1_power_lifecycle::record_task43_application::InvalidHistoryCount(BufferedCount(65))));
    assert_eq!(app.transport().post_attempts, 0);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
}

#[test]
fn failed_receive_copies_stale_notification_accounting_but_never_accepts_or_replays_it() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(u32::MAX, u32::MAX), &mut ports);
    app.install_default();
    posted(&mut app, publication(0x82e, 0xb2));
    assert_eq!(app.gate(), gate(0, u32::MAX));
    app.publish_key(publication(0x82e, 0xc3));
    assert_eq!(app.last_publication(), Some(PublicationResult { status: Ok(()), marker: Some(ApplicationMarker::GateOccupied) }));
    assert_eq!(app.transport().main.len(), 1);
    assert!(!app.acknowledge_render(ports.renderer.complete_next()));
    let notification = completed_pump(app.step(&mut ports), accepted(0x82e, 0x82e, 0, None), &mut ports);
    assert_eq!(app.gate(), gate(0, 0));
    let previous = app.transport().retained;
    let descriptor = app.transport().descriptor;
    assert_eq!(ports.accepted, [(command(0x82e, 0x82e, 0), false, [0xb2; 68])]);
    assert!(app.acknowledge_render(notification));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), Some(notification.epoch));

    let input = publication(0x42, 0xd4);
    posted(&mut app, input);
    inputs.fail_receive.set(Some(KernelStatus(-18)));
    let failed = completed_pump(app.step(&mut ports), Work::ReceiveFailed((-18i32) as u32), &mut ports);
    assert_eq!(app.transport().report, Some(KernelStatus(-18)));
    assert_eq!(app.transport().retained, previous);
    assert_eq!(app.transport().descriptor, descriptor);
    assert_eq!((app.transport().receives, app.transport().releases), (2, 1));
    assert_eq!(app.transport().main[0].record, input.notification_payload());
    assert_eq!(app.gate(), gate(0, 1));
    assert_eq!(ports.accepted.len(), 1);
    assert_eq!(ports.normalized.len(), 1);
    assert_eq!(app.selection(), Some(selected(CLASS, L)));
    assert_choice(app.settings().storage, 0, 1);
    assert!(!app.acknowledge_render(notification));
    assert!(!app.acknowledge_render(failed));
    assert_eq!(app.ready(), None);

    let recovered = completed_pump(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)), &mut ports);
    assert_eq!(ports.accepted[1], (command(0x42, 2, 0x40), false, [0xd4; 68]));
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    assert_choice(app.settings().storage, 0, 2);
    ports.release_due = true;
    let current = completed_pump(app.step(&mut ports), Work::Pending, &mut ports);
    assert!(!app.acknowledge_render(recovered));
    assert!(app.acknowledge_render(current));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None, "do not repair the source's unequal notification gate");
}

#[test]
fn queue_seven_bypasses_occupied_notification_gate() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Primary, gate(5, 4), &mut ports);
    app.install_default();
    let notice = publication(0x82e, 0xa1);
    posted(&mut app, notice);
    assert!(app.transport().main.is_empty());
    assert_eq!(app.transport().loadtest[0].record, notice.notification_payload());
    assert_eq!(app.transport().loadtest[0].header.destination, QueueId(7));
    assert_eq!(app.gate(), gate(5, 4));
}

#[test]
fn held_receive_skips_real_pending_work_and_never_selects_ordinary_picker() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut ports = Ports::new();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0), &mut ports);
    app.install_default();
    posted(&mut app, publication(0x42, 0xa1));
    assert!(!app.acknowledge_render(ports.renderer.complete_next()));
    let changed = completed_pump(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)), &mut ports);
    assert!(app.settings().pending);
    ports.held = true;
    ports.release_due = true;
    posted(&mut app, publication(0x43, 0xb2));
    let rejected = completed_pump(app.step(&mut ports), Work::Rejected, &mut ports);
    assert_eq!(ports.pending_scans, 1);
    assert_eq!(ports.accepted[1], (command(0x43, 3, 0x40), true, [0xb2; 68]));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40)]);
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    assert!(app.settings().pending);
    assert!(ports.release_due);
    assert!(!app.acknowledge_render(changed));
    assert!(!app.acknowledge_render(rejected));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: true });
    assert_eq!(app.ready(), None);
    ports.held = false;
    posted(&mut app, publication(0x837, 0xc3));
    let held = completed_pump(app.step(&mut ports), Work::Accepted { command: command(0x837, 0x837, 0), held: true, controller: None }, &mut ports);
    assert_eq!(ports.pending_scans, 1, "the blocked receive retains its held admission");
    assert_eq!(ports.accepted[2], (command(0x837, 0x837, 0), true, [0xc3; 68]));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40)]);
    assert!(!app.acknowledge_render(held));
    assert!(app.settings().pending);
    let current = completed_pump(app.step(&mut ports), Work::Pending, &mut ports);
    assert!(!app.settings().pending);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(ports.pending_scans, 3);
    assert_eq!(app.ready(), None);
    assert!(app.acknowledge_render(current));
    assert_eq!(app.ready(), Some(current.epoch));
    ports.admit = false;
    posted(&mut app, publication(0x43, 0xd4));
    let refused = completed_pump(app.step(&mut ports), Work::Rejected, &mut ports);
    assert!(!app.acknowledge_render(current));
    assert!(!app.acknowledge_render(refused));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40)]);
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
}

#[test]
fn renderer_acknowledgements_are_bound_to_each_live_owner_and_reinitialization() {
    let mut banks_a = [0xa5; BANK_WINDOW];
    let mut previous_a = [0x5a; PREVIOUS_WINDOW];
    let mut storage_a = boot(&mut banks_a, &mut previous_a, seed());
    let mut history_a = [[0x5a; 76]; 64];
    let mut count_a = BufferedCount(0);
    let inputs_a = TransportInputs::default();
    let mut ports_a = Ports::new();
    let mut app_a = initialized(&mut history_a, &mut count_a, &inputs_a, &mut storage_a, UiRouting::Other, gate(0, 0), &mut ports_a);
    let mut banks_b = [0xb5; BANK_WINDOW];
    let mut previous_b = [0x6a; PREVIOUS_WINDOW];
    let mut storage_b = boot(&mut banks_b, &mut previous_b, seed());
    let mut history_b = [[0x6a; 76]; 64];
    let mut count_b = BufferedCount(0);
    let inputs_b = TransportInputs::default();
    let mut ports_b = Ports::new();
    let mut app_b = initialized(&mut history_b, &mut count_b, &inputs_b, &mut storage_b, UiRouting::Other, gate(0, 0), &mut ports_b);
    app_a.install_default();
    app_b.install_default();
    assert_eq!(app_a.step(&mut ports_a), Iteration::Blocked { held: false });
    assert_eq!(app_b.step(&mut ports_b), Iteration::Blocked { held: false });
    ports_a.renderer.finish_next();
    ports_b.renderer.finish_next();
    let initial_a = ports_a.renderer.deliver();
    let initial_b = ports_b.renderer.deliver();
    assert_eq!((initial_a.epoch, initial_a.id), (initial_b.epoch, initial_b.id));
    assert_ne!(initial_a.owner, initial_b.owner);
    assert!(!app_a.acknowledge_render(initial_b));
    assert!(!app_b.acknowledge_render(initial_a));
    assert_eq!((app_a.ready(), app_b.ready()), (None, None));
    assert!(app_a.acknowledge_render(initial_a));
    assert!(app_b.acknowledge_render(initial_b));
    assert_eq!((app_a.ready(), app_b.ready()), (Some(initial_a.epoch), Some(initial_b.epoch)));

    posted(&mut app_a, publication(0x82, 0xa1));
    posted(&mut app_b, publication(0x82, 0xb2));
    let work_a = pumped(app_a.step(&mut ports_a), accepted(0x82, 2, 0x80, None));
    let work_b = pumped(app_b.step(&mut ports_b), accepted(0x82, 2, 0x80, None));
    assert_eq!((work_a.epoch, work_a.id), (work_b.epoch, work_b.id));
    assert_ne!(work_a.owner, work_b.owner);
    assert_eq!(app_a.step(&mut ports_a), Iteration::Blocked { held: false });
    assert_eq!(app_b.step(&mut ports_b), Iteration::Blocked { held: false });
    ports_a.renderer.finish_next();
    ports_b.renderer.finish_next();
    let completed_a = ports_a.renderer.deliver();
    let completed_b = ports_b.renderer.deliver();
    assert!(!app_a.acknowledge_render(completed_b));
    assert!(!app_b.acknowledge_render(completed_a));
    assert_eq!((app_a.ready(), app_b.ready()), (None, None));
    assert!(app_a.acknowledge_render(completed_a));
    assert!(app_b.acknowledge_render(completed_b));
    assert_eq!((app_a.ready(), app_b.ready()), (Some(work_a.epoch), Some(work_b.epoch)));

    drop(app_a);
    let mut ports_replacement = Ports::new();
    let mut replacement = initialized(&mut history_a, &mut count_a, &inputs_a, &mut storage_a, UiRouting::Other, gate(0, 0), &mut ports_replacement);
    replacement.install_default();
    assert_eq!(replacement.step(&mut ports_replacement), Iteration::Blocked { held: false });
    ports_replacement.renderer.finish_next();
    let restarted = ports_replacement.renderer.deliver();
    assert_eq!((restarted.epoch, restarted.id), (initial_a.epoch, initial_a.id));
    assert_ne!(restarted.owner, initial_a.owner);
    assert_ne!(restarted.owner, initial_b.owner);
    assert!(!replacement.acknowledge_render(initial_a));
    assert!(!replacement.acknowledge_render(initial_b));
    assert_eq!(replacement.ready(), None);
    assert!(replacement.acknowledge_render(restarted));
    assert_eq!(replacement.ready(), Some(restarted.epoch));
}
