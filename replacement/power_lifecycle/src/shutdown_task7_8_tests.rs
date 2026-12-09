use super::*;

#[derive(Default)]
struct Queue {
    messages: std::vec::Vec<(RequestId, TaskId, QueueId, std::vec::Vec<u8>)>,
}
impl ShutdownRtos for Queue {
    fn current_task(&mut self) -> TaskId { TaskId(7) }
    fn post(&mut self, message: ServiceMessage<'_>) -> Result<(), KernelStatus> {
        self.messages.push((message.operation, message.sender, message.destination, message.payload.to_vec()));
        Ok(())
    }
    fn set_event_flag(&mut self, _: u32, _: u32) -> Result<(), KernelStatus> { unreachable!() }
}

#[test]
fn task7_request_copies_callback_word_and_explicit_sender() {
    let mut queue = Queue::default();
    assert_eq!(task7_shutdown(&mut queue, TaskId(2), UsbCompletionWord(0x12345678)), Ok(()));
    assert_eq!(queue.messages, [(RequestId(0x1701), TaskId(2), QueueId(7), std::vec![0x78, 0x56, 0x34, 0x12])]);
}

#[test]
fn usb_release_forwards_every_residue_byte_without_editing_it() {
    let residue = core::array::from_fn(|index| index as u8 ^ 0x97);
    let mut queue = Queue::default();
    assert_eq!(request_usb_release(&mut queue, &residue), Ok(()));
    assert_eq!(queue.messages, [(RequestId(0x3401), TaskId(7), QueueId(36), residue.to_vec())]);
}

#[test]
fn actual_release_acknowledgement_posts_empty_b401_to_task7() {
    let mut queue = Queue::default();
    assert_eq!(usb_release_acknowledged(&mut queue), Ok(()));
    assert_eq!(queue.messages, [(RequestId(0xb401), TaskId(7), QueueId(7), std::vec![])]);
}

#[test]
fn retained_task8_callback_and_teardown_keep_their_original_order_and_statuses() {
    use crate::primitives::{PoolBlock, QueueDiagnostic, QueueId as Q, ReceivePoll, StorageSlot};
    use std::cell::RefCell;
    type Trace = RefCell<std::vec::Vec<&'static str>>;
    struct Task<'a> { trace: &'a Trace, ready: u32, operation: RequestId, word: u32, unregister: i32, stop: i32 }
    impl Task8Shutdown for Task<'_> {
        fn readiness(&mut self) -> Task8Readiness { self.trace.borrow_mut().push("ready"); Task8Readiness(self.ready) }
        fn operation(&mut self) -> RequestId { self.trace.borrow_mut().push("operation"); self.operation }
        fn clear_operation(&mut self) { self.trace.borrow_mut().push("clear operation"); }
        fn clear_configuration_runtime(&mut self) { self.trace.borrow_mut().push("clear config"); }
        fn registry_handle(&mut self) -> RegistryHandle { self.trace.borrow_mut().push("registry"); RegistryHandle(1) }
        fn unregister(&mut self, handle: RegistryHandle) -> ServiceStatus {
            assert_eq!(handle, RegistryHandle(1));
            self.trace.borrow_mut().push("unregister"); ServiceStatus(self.unregister)
        }
        fn clear_readiness(&mut self) { self.trace.borrow_mut().push("clear ready"); self.ready = 0; }
        fn completion(&mut self) -> Task8CompletionWord { self.trace.borrow_mut().push("read callback"); Task8CompletionWord(self.word) }
        fn invoke_completion(&mut self, word: Task8CompletionWord) {
            assert_eq!(self.ready, 0);
            assert_eq!(word, Task8CompletionWord(self.word));
            self.trace.borrow_mut().push("invoke callback");
        }
        fn stop_task8(&mut self) -> ServiceStatus { self.trace.borrow_mut().push("stop"); ServiceStatus(self.stop) }
    }
    struct Queues<'a>(&'a Trace, i32);
    impl QueueRtos for Queues<'_> {
        fn receive_poll(&mut self, queue: Q) -> ReceivePoll {
            assert_eq!(queue.slot(), 8); self.0.borrow_mut().push("poll"); ReceivePoll::Stopped(ServiceStatus(0))
        }
        fn release_block(&mut self, _: Q, _: PoolBlock) -> ServiceStatus { unreachable!() }
        fn delete_pool(&mut self, _: Q) -> ServiceStatus { self.0.borrow_mut().push("delete pool"); ServiceStatus(0) }
        fn delete_queue(&mut self, _: Q) -> ServiceStatus { self.0.borrow_mut().push("delete queue"); ServiceStatus(self.1) }
    }
    struct Storage<'a>(&'a Trace);
    impl QueueStorage for Storage<'_> {
        fn release_storage(&mut self, slot: StorageSlot) -> ServiceStatus {
            assert!(matches!(slot, StorageSlot(7) | StorageSlot(127)));
            self.0.borrow_mut().push("release storage"); ServiceStatus(0)
        }
        fn clear_active(&mut self, _: Q) { self.0.borrow_mut().push("clear active"); }
        fn diagnostic(&mut self, operation: QueueDiagnostic, queue: u32, status: ServiceStatus) {
            assert_eq!((operation, queue, status), (QueueDiagnostic::Delete, 8, ServiceStatus(-72)));
            self.0.borrow_mut().push("diagnostic");
        }
        fn record_error(&mut self, status: ServiceStatus) { assert_eq!(status, ServiceStatus(-72)); self.0.borrow_mut().push("error"); }
    }
    let before = ["ready", "operation", "clear operation", "clear config", "registry", "unregister"];
    let queue = ["poll", "delete pool", "release storage", "release storage", "clear active", "delete queue"];
    for (ready, operation, word, unregister, delete, stop, expected_status) in [
        (0, 0x1801, 9, 0, 0, 0, 0), (1, 0x1802, 9, 0, 0, 0, 0),
        (1, 0x1801, 9, -71, 0, 0, -71),
        (1, 0x1801, 0, 0, 0, 0, 0), (1, 0x1801, 9, 0, 0, 0, 0),
        (1, 0x1801, 9, 0, -72, 0, -255), (1, 0x1801, 9, 0, 0, -73, -255),
    ] {
        let trace = Trace::default();
        let mut task = Task { trace: &trace, ready, operation: RequestId(operation), word, unregister, stop };
        let actual = consume_task8_shutdown(&mut task, &mut Queues(&trace, delete), &mut Storage(&trace));
        assert_eq!(actual, ServiceStatus(expected_status));
        let mut expected = before.to_vec();
        if ready != 1 { expected.truncate(1); }
        else if operation != 0x1801 { expected.truncate(2); }
        else if unregister == 0 {
            expected.extend(["clear ready", "read callback"]);
            if word != 0 { expected.push("invoke callback"); }
            expected.extend(queue);
            if delete == 0 { expected.push("stop"); }
            else { expected.extend(["diagnostic", "error"]); }
        }
        assert_eq!(*trace.borrow(), expected);
    }
}
