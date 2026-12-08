extern crate std;

use super::{ApplicationDispatcher, ApplicationGate, ApplicationMarker, BufferedCount, EarlyApplicationBuffer, InstalledCallback, SequenceNumber};
use crate::shutdown::{KernelStatus, QueueId, RequestId, ServiceMessage, ShutdownRtos, TaskId, UiRouting};
use crate::shutdown_receive::{receive_into, PayloadAddress, ReceiveDescriptor, ReceiveKernel, ReceivedHeader, ReceiveTimeout};
use crate::ui_events::{self, EventRecord};
use std::vec::Vec;

struct Queue {
    messages: Vec<(u16, u8, Vec<u8>)>,
    failure: Option<KernelStatus>,
    receive_failure: Option<KernelStatus>,
    received_record: [u8; 76],
    receives: usize,
    releases: usize,
    report: Option<KernelStatus>,
    task: TaskId,
    task_after_post: Option<TaskId>,
}

impl Queue {
    fn new() -> Self {
        Self {
            messages: Vec::new(), failure: None, receive_failure: None,
            received_record: [0; 76], receives: 0, releases: 0, report: None,
            task: TaskId(17), task_after_post: None,
        }
    }
}

impl ShutdownRtos for Queue {
    fn current_task(&mut self) -> TaskId { self.task }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
        if let Some(task) = self.task_after_post.take() { self.task = task; }
        if let Some(status) = self.failure.take() { return Err(status); }
        self.messages.push((message.operation.0, message.destination.0, message.payload.to_vec()));
        Ok(())
    }
    fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { unreachable!() }
}

impl ReceiveKernel for Queue {
    type Block = ();

    fn receive(&mut self, queue: QueueId, timeout: ReceiveTimeout) -> Result<(), KernelStatus> {
        assert_eq!(queue, QueueId(1));
        assert_eq!(timeout, ReceiveTimeout::Forever);
        self.receives += 1;
        if let Some(status) = self.receive_failure.take() { return Err(status); }
        assert!(!self.messages.is_empty());
        Ok(())
    }

    fn header(&self, _: ()) -> (ReceivedHeader, u32) {
        let (operation, destination, payload) = &self.messages[0];
        (ReceivedHeader { operation: RequestId(*operation), destination: QueueId(*destination), sender: TaskId(17) }, payload.len() as u32)
    }

    unsafe fn copy_payload(&mut self, _: (), destination: PayloadAddress, length: u32) {
        assert_eq!(destination, PayloadAddress(0));
        self.received_record[..length as usize].copy_from_slice(&self.messages[0].2);
    }

    fn release(&mut self, queue: QueueId, _: ()) {
        assert_eq!(queue, QueueId(1));
        self.messages.remove(0);
        self.releases += 1;
    }

    fn report(&mut self, queue: QueueId, status: KernelStatus) {
        assert_eq!(queue, QueueId(1));
        self.report = Some(status);
    }
}

fn record(event: u32) -> [u8; 76] {
    let mut result = [0xa5; 76];
    result[..4].copy_from_slice(&event.to_le_bytes());
    result[4..8].copy_from_slice(&0x11223344u32.to_le_bytes());
    for (index, byte) in result[8..].iter_mut().enumerate() {
        *byte = (event as u8).wrapping_add(index as u8);
    }
    result
}

fn dispatcher(routing: UiRouting) -> ApplicationDispatcher {
    ApplicationDispatcher {
        callback: InstalledCallback::Default,
        routing,
        first_request_task: TaskId(0),
        gate: ApplicationGate { issued: SequenceNumber(0), consumed: SequenceNumber(0) },
    }
}

#[test]
fn buffered_records_preserve_unwritten_slot_bytes() {
    let mut slots = [[0x5a; 76]; 64];
    let mut count = BufferedCount(0);
    let input = record(0x502);
    let mut buffer = EarlyApplicationBuffer { slots: &mut slots, count: &mut count };
    assert_eq!(buffer.dispatch(&input, |_| unreachable!()), Ok(()));
    assert_eq!(buffer.count.0, 1);
    assert_eq!(&buffer.slots[0][..8], &input[..8]);
    assert_eq!(&buffer.slots[0][8..], &[0x5a; 68]);
    assert_eq!(buffer.slots[1], [0x5a; 76]);
}

#[test]
fn full_early_buffer_reports_error_without_overwriting_records() {
    let mut slots = [[0x5a; 76]; 64];
    let mut count = BufferedCount(64);
    let mut marker = None;
    let mut buffer = EarlyApplicationBuffer { slots: &mut slots, count: &mut count };
    assert_eq!(buffer.dispatch(&record(0x502), |value| marker = Some(value)), Err(KernelStatus(-63)));
    assert_eq!(marker, Some(ApplicationMarker::EarlyBufferFull));
    assert_eq!(buffer.count.0, 64);
    assert_eq!(buffer.slots, &[[0x5a; 76]; 64]);
}

#[test]
fn active_dispatch_routes_and_copies_the_complete_record() {
    let mut queue = Queue::new();
    let mut application = dispatcher(UiRouting::Primary);
    let input = record(0x502);
    assert_eq!(application.dispatch(&mut queue, &input, |_| unreachable!()), Ok(()));
    assert_eq!(queue.messages, [(0, 7, input.to_vec())]);
    assert_eq!(application.first_request_task, TaskId(0));
}

#[test]
fn diagnostic_first_task_is_saved_after_queue_failure() {
    let mut queue = Queue::new();
    queue.failure = Some(KernelStatus(-50));
    queue.task_after_post = Some(TaskId(18));
    let mut application = dispatcher(UiRouting::Other);
    assert_eq!(application.dispatch(&mut queue, &record(0x91b), |_| unreachable!()), Err(KernelStatus(-50)));
    assert!(queue.messages.is_empty());
    assert_eq!(application.first_request_task, TaskId(18));
}

#[test]
fn occupied_gate_reports_without_publishing_or_advancing_sequence() {
    let mut queue = Queue::new();
    let mut application = dispatcher(UiRouting::Other);
    application.gate.issued = SequenceNumber(1);
    let mut marker = None;
    assert_eq!(application.dispatch(&mut queue, &record(0x82e), |value| marker = Some(value)), Ok(()));
    assert_eq!(marker, Some(ApplicationMarker::GateOccupied));
    assert!(queue.messages.is_empty());
    assert_eq!(application.gate.issued, SequenceNumber(1));
}

#[test]
fn primary_notifications_bypass_the_queue_one_gate() {
    let mut queue = Queue::new();
    let mut application = dispatcher(UiRouting::Primary);
    application.gate.issued = SequenceNumber(1);
    let input = record(0x82e);
    assert_eq!(application.dispatch(&mut queue, &input, |_| unreachable!()), Ok(()));
    assert_eq!(queue.messages, [(0, 7, input.to_vec())]);
    assert_eq!(application.gate.issued, SequenceNumber(1));
    assert_eq!(application.gate.consumed, SequenceNumber(0));
}

struct Delivery {
    application: ApplicationDispatcher,
    queue: Queue,
    descriptor: ReceiveDescriptor,
    output: EventRecord,
    raw_status: Option<u32>,
}

impl Delivery {
    fn new() -> Self {
        Self {
            application: dispatcher(UiRouting::Other),
            queue: Queue::new(),
            descriptor: ReceiveDescriptor::new(PayloadAddress(0)),
            output: EventRecord { command: 0, argument: 0, payload: [0; 68] },
            raw_status: None,
        }
    }

    fn post(&mut self, command: u32) {
        self.application.dispatch(&mut self.queue, &record(command), |_| unreachable!()).unwrap();
    }

    fn receive(&mut self) -> u32 {
        let queue = &mut self.queue;
        let descriptor = &mut self.descriptor;
        let status = ui_events::receive_blocking(move || {
            // The mock kernel resolves this descriptor's payload token to its owned record.
            let result = unsafe { receive_into(queue, QueueId(1), descriptor, ReceiveTimeout::Forever) };
            (result.err().map_or(0, |status| status.0 as u32), &queue.received_record)
        }, &mut self.output, &mut self.application.gate.consumed.0);
        self.raw_status = Some(status);
        status
    }
}

#[test]
fn down_and_release_deliver_the_same_base_with_distinct_modifiers() {
    let mut delivery = Delivery::new();
    delivery.post(0x42);
    delivery.post(0x82);
    for (command, modifiers) in [(0x42, 0x40), (0x82, 0x80)] {
        assert!(ui_events::dispatch(&mut delivery, false, |_| false, Delivery::receive, |delivery, held| {
            assert!(!held);
            assert_eq!(delivery.output.command, command);
            assert_eq!(delivery.output.argument, 0x11223344);
            assert_eq!(delivery.output.payload, record(command)[8..]);
            assert_eq!(ui_events::low_command(delivery.output.command), Some((2, modifiers)));
            true
        }));
    }
    assert_eq!(delivery.queue.releases, 2);
    assert!(delivery.queue.messages.is_empty());
    assert_eq!(delivery.application.gate.consumed, SequenceNumber(0));
}

#[test]
fn consumed_notification_reopens_the_gate_even_across_sequence_wrap() {
    let mut delivery = Delivery::new();
    delivery.application.gate = ApplicationGate { issued: SequenceNumber(u32::MAX), consumed: SequenceNumber(u32::MAX) };
    delivery.post(0x82e);
    let mut marker = None;
    delivery.application.dispatch(&mut delivery.queue, &record(0x82e), |value| marker = Some(value)).unwrap();
    assert_eq!(marker, Some(ApplicationMarker::GateOccupied));
    assert_eq!(delivery.queue.messages.len(), 1);

    assert!(ui_events::dispatch(&mut delivery, false, |_| false, Delivery::receive, |delivery, _| {
        assert_eq!(delivery.output.command, 0x82e);
        assert_eq!(ui_events::low_command(delivery.output.command), None);
        true
    }));
    assert_eq!(delivery.application.gate.consumed, SequenceNumber(0));
    delivery.post(0x82e);
    assert_eq!(delivery.application.gate.issued, SequenceNumber(1));
    assert_eq!(delivery.queue.messages.len(), 1);
    assert_eq!(delivery.queue.releases, 1);
}

#[test]
fn failed_receive_copies_persistent_words_without_acceptance_or_packet_release() {
    let mut delivery = Delivery::new();
    delivery.post(0x82e);
    assert_eq!(delivery.receive(), 0);
    let previous = delivery.output.clone();
    assert_eq!(previous.command, 0x82e);
    assert_eq!(previous.argument, 0x11223344);
    assert_eq!(previous.payload, record(0x82e)[8..]);
    let descriptor = delivery.descriptor;
    let record = delivery.queue.received_record;
    delivery.post(0x42);
    delivery.output = EventRecord { command: 0, argument: 0, payload: [0; 68] };
    delivery.queue.receive_failure = Some(KernelStatus(-18));

    assert!(!ui_events::dispatch(&mut delivery, true, |_| panic!("held must skip pending"), Delivery::receive, |_, _| panic!("failed receive accepted")));
    assert_eq!(delivery.raw_status, Some((-18i32) as u32));
    assert_eq!(delivery.queue.report, Some(KernelStatus(-18)));
    assert_eq!(delivery.descriptor, descriptor);
    assert_eq!(delivery.queue.received_record, record);
    assert_eq!(delivery.output, previous);
    assert_eq!(delivery.application.gate.consumed, SequenceNumber(2));
    assert_eq!(delivery.queue.releases, 1);
    assert_eq!(delivery.queue.messages, [(0, 1, self::record(0x42).to_vec())]);
}

#[test]
fn pending_only_leaves_input_and_notification_unconsumed() {
    let mut delivery = Delivery::new();
    delivery.post(0x82e);
    let previous = delivery.output.clone();
    assert!(ui_events::dispatch(&mut delivery, false, |_| true, Delivery::receive, |_, _| panic!("pending is not received input")));
    assert_eq!(delivery.raw_status, None);
    assert_eq!(delivery.queue.receives, 0);
    assert_eq!(delivery.queue.releases, 0);
    assert_eq!(delivery.queue.messages.len(), 1);
    assert_eq!(delivery.output, previous);
    assert_eq!(delivery.application.gate.consumed, SequenceNumber(0));
}

#[test]
fn held_receive_bypasses_pending_and_reaches_held_acceptance() {
    let mut delivery = Delivery::new();
    delivery.post(0x837);
    assert!(!ui_events::dispatch(&mut delivery, true, |_| panic!("held must skip pending"), Delivery::receive, |delivery, held| {
        assert!(held);
        assert_eq!(delivery.output.command, 0x837);
        false
    }));
    assert_eq!(delivery.queue.releases, 1);
}
