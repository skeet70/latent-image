use super::*;
use ordinary_application::{ApplicationTransport, Command, ControllerStep, Iteration, IterationPorts,
    OrdinaryApplication, PublicationResult, QueueReceive, ReceivedInput, RenderRequest, RendererRequestId, Work, WorkEpoch};
use std::{cell::Cell, collections::VecDeque};
use xm1_lens_transport::{control_device::KeyPublication, control_types::{KeyEvent, KeyPublicationSink}};
use xm1_power_lifecycle::{
    record_task43_application::{ApplicationDispatcher, ApplicationGate, ApplicationMarker, BufferedCount,
        EarlyApplicationBuffer, HistoryReplay, InstalledCallback, SequenceNumber},
    shutdown::{KernelStatus, QueueId, RequestId, ServiceMessage, ShutdownRtos, TaskId, UiRouting},
    shutdown_receive::{receive_into, PayloadAddress, ReceiveDescriptor, ReceiveKernel, ReceivedHeader, ReceiveTimeout},
};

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

struct Ports {
    held: bool,
    release_due: bool,
    admit: bool,
    request_render: bool,
    pending_scans: usize,
    accepted: Vec<(Command, bool, [u8; 68])>,
    normalized: Vec<Command>,
    pumped: Vec<(WorkEpoch, Work)>,
}
impl Ports {
    fn new() -> Self {
        Self { held: false, release_due: false, admit: true, request_render: true, pending_scans: 0,
            accepted: Vec::new(), normalized: Vec::new(), pumped: Vec::new() }
    }
}
impl IterationPorts<Services<'_, '_>> for Ports {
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
    fn pump(&mut self, _: &mut Services<'_, '_>, epoch: WorkEpoch, work: Work) -> Option<RendererRequestId> {
        self.pumped.push((epoch, work));
        self.request_render.then_some(RENDER_ID)
    }
}

fn initialized<'h, 'q, 's, 'b>(history: &'h mut [[u8; 76]; 64], count: &'h mut BufferedCount,
    inputs: &'q TransportInputs, storage: &'s mut SettingsStorage<'b, Backing>, routing: UiRouting, gate: ApplicationGate)
    -> OrdinaryApplication<'h, Transport<'q>, Services<'s, 'b>> {
    let mut services = Services::new(storage);
    let mut state = EngineState::EMPTY;
    let mut visit = controller::ImageSizeVisit::default();
    open(&mut services, &mut state, &mut visit);
    OrdinaryApplication::from_initialized(EarlyApplicationBuffer { slots: history, count },
        ApplicationDispatcher { callback: InstalledCallback::Default, routing, first_request_task: TaskId(0), gate },
        Transport::new(inputs), services, &TREE, &TABLES, PICKER_NODE, state, visit, Some(RENDER_ID))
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
    assert_eq!(request, RenderRequest { epoch, id: RENDER_ID });
    request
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
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0));
    let mut ports = Ports::new();
    app.install_default();
    let initial = app.render_request().unwrap();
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
    let changed = pumped(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)));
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
    let drained = pumped(app.step(&mut ports), Work::Pending);
    assert_eq!((app.transport().receives, app.transport().releases, app.transport().main.len()), (1, 1, 2));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40)]);
    assert!(!app.settings().pending);
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    assert!(!app.acknowledge_render(changed));

    let released = pumped(app.step(&mut ports), accepted(0x82, 2, 0x80, None));
    assert_eq!(ports.accepted[1], (command(0x82, 2, 0x80), false, [0xb2; 68]));
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    let back = pumped(app.step(&mut ports), accepted(0x43, 3, 0x40, Some(PickerAction::Back)));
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
    let back_released = pumped(app.step(&mut ports), accepted(0x83, 3, 0x80, None));
    assert!(ports.release_due && app.settings().pending);
    let last = pumped(app.step(&mut ports), Work::Pending);
    assert_eq!((app.transport().receives, app.transport().releases, app.transport().main.len()), (4, 4, 0));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40), command(0x82, 2, 0x80), command(0x43, 3, 0x40), command(0x83, 3, 0x80)]);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(ports.pumped.len(), 6);
    for stale in [initial, changed, drained, released, back, back_released] { assert!(!app.acknowledge_render(stale)); }
    assert!(!app.acknowledge_render(RenderRequest { id: RendererRequestId(18), ..last }));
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
        let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0));
        for input in inputs_in_order { posted(&mut app, input); }
        assert_eq!(app.transport().post_attempts, 0);
        app.install_default();
        assert_eq!(app.transport().post_attempts, 0);
        inputs.fail_post_at.set(Some(2));
        let stopped = app.replay_history(|marker| panic!("unexpected marker {marker:?}")).unwrap();
        assert_eq!(stopped, HistoryReplay { attempted: 2, first_failure: Some(KernelStatus(-50)) });
        assert_eq!(stopped.source_status(), KernelStatus(0));
        assert_eq!(app.transport().main.iter().map(|packet| packet.record).collect::<Vec<_>>(), [expected[0]]);
        let mut ports = Ports::new();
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
fn failed_receive_copies_stale_notification_accounting_but_never_accepts_or_replays_it() {
    let mut banks = [0xa5; BANK_WINDOW];
    let mut previous = [0x5a; PREVIOUS_WINDOW];
    let mut storage = boot(&mut banks, &mut previous, seed());
    let mut history = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let inputs = TransportInputs::default();
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(u32::MAX, u32::MAX));
    let mut ports = Ports::new();
    app.install_default();
    posted(&mut app, publication(0x82e, 0xb2));
    assert_eq!(app.gate(), gate(0, u32::MAX));
    app.publish_key(publication(0x82e, 0xc3));
    assert_eq!(app.last_publication(), Some(PublicationResult { status: Ok(()), marker: Some(ApplicationMarker::GateOccupied) }));
    assert_eq!(app.transport().main.len(), 1);
    let notification = pumped(app.step(&mut ports), accepted(0x82e, 0x82e, 0, None));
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
    let failed = pumped(app.step(&mut ports), Work::ReceiveFailed((-18i32) as u32));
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

    let recovered = pumped(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)));
    assert_eq!(ports.accepted[1], (command(0x42, 2, 0x40), false, [0xd4; 68]));
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    assert_choice(app.settings().storage, 0, 2);
    ports.release_due = true;
    let current = pumped(app.step(&mut ports), Work::Pending);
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
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Primary, gate(5, 4));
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
    let mut app = initialized(&mut history, &mut count, &inputs, &mut storage, UiRouting::Other, gate(0, 0));
    let mut ports = Ports::new();
    app.install_default();
    posted(&mut app, publication(0x42, 0xa1));
    let changed = pumped(app.step(&mut ports), accepted(0x42, 2, 0x40, Some(PickerAction::Down)));
    assert!(app.settings().pending);
    ports.held = true;
    ports.release_due = true;
    posted(&mut app, publication(0x43, 0xb2));
    let rejected = pumped(app.step(&mut ports), Work::Rejected);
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
    let held = pumped(app.step(&mut ports), Work::Accepted { command: command(0x837, 0x837, 0), held: true, controller: None });
    assert_eq!(ports.pending_scans, 1, "the blocked receive retains its held admission");
    assert_eq!(ports.accepted[2], (command(0x837, 0x837, 0), true, [0xc3; 68]));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40)]);
    assert!(!app.acknowledge_render(held));
    assert!(app.settings().pending);
    let current = pumped(app.step(&mut ports), Work::Pending);
    assert!(!app.settings().pending);
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(ports.pending_scans, 3);
    assert_eq!(app.ready(), None);
    assert!(app.acknowledge_render(current));
    assert_eq!(app.ready(), Some(current.epoch));
    ports.admit = false;
    posted(&mut app, publication(0x43, 0xd4));
    let refused = pumped(app.step(&mut ports), Work::Rejected);
    assert!(!app.acknowledge_render(current));
    assert!(!app.acknowledge_render(refused));
    assert_eq!(ports.normalized, [command(0x42, 2, 0x40)]);
    assert_eq!(app.selection(), Some(selected(CLASS, 2)));
    assert_eq!(app.step(&mut ports), Iteration::Blocked { held: false });
    assert_eq!(app.ready(), None);
}
