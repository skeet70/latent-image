use std::{cell::RefCell, collections::VecDeque};
use xm1_power_lifecycle::{audio_release::{self as audio, AudioCallbacks, AudioDevice, AudioOperations, AudioPhase, AudioQueue, AudioState,
    CodecRegister, CodecStatus, CodecWord, ReleaseCommand, ReleaseDispatch, ReleaseMessage, SerialHandle},
    primitives::{PoolBlock, QueueDiagnostic, QueueId, QueueRtos, QueueStorage, ReceivePoll, ServiceStatus, StorageSlot},
    shutdown::{CompletionFlag, KernelStatus}};
use xm1_rtos_objects::{self as objects, block::FlagWaitSession, layout::{GuestAddress, Task, TaskState}, sim::Sim,
    Domain, EntryDomain, FlagAttributes, FlagCreate, FlagId, FlagSlot, MatchMode, OutWord, Pattern, TaskSlot, Timeout, WantedMask};
use audio::executor::{self, Action, DelayTicks, ExecutorDiagnostic, ExecutorIo, ExecutorMemory, ExecutorMode, NodeAddress, OperationHandle, OperationNode, OperationSlot, SlotState};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Registration(());
struct State { phase: AudioPhase, completion: Option<Registration> }
impl AudioState<Registration> for State {
    fn phase(&self) -> AudioPhase { self.phase }
    fn set_phase(&mut self, phase: AudioPhase) { self.phase = phase; }
    fn completion(&self) -> Option<Registration> { self.completion }
    fn set_completion(&mut self, completion: Option<Registration>) { self.completion = completion; }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Event {
    Post(ReleaseCommand), Receive(ReleaseCommand), Drain(PoolBlock), ReleaseBlock(PoolBlock), DeletePool,
    ReleaseStorage(StorageSlot), ClearActive, DeleteQueue(ServiceStatus), Diagnostic(QueueDiagnostic, ServiceStatus),
    RecordError(ServiceStatus), Callback, Retire(ServiceStatus),
}
struct QueueState {
    messages: VecDeque<(PoolBlock, Option<ReleaseMessage<Registration>>)>,
    next: u32,
    send_status: ServiceStatus,
    delete_status: ServiceStatus,
}
struct Transport<'a> { queue: &'a RefCell<QueueState>, events: &'a RefCell<Vec<Event>> }
impl Transport<'_> {
    fn receive(&mut self) -> ReleaseMessage<Registration> {
        let (_, message) = self.queue.borrow_mut().messages.pop_front().expect("receive requires queued message");
        let message = message.expect("worker receives only release messages");
        self.events.borrow_mut().push(Event::Receive(message.command));
        message
    }
}
impl AudioQueue<Registration> for Transport<'_> {
    fn send(&mut self, message: ReleaseMessage<Registration>) -> ServiceStatus {
        let mut state = self.queue.borrow_mut();
        if state.send_status.0 == 0 {
            let block = PoolBlock(state.next);
            state.next += 1;
            state.messages.push_back((block, Some(message)));
            self.events.borrow_mut().push(Event::Post(message.command));
        }
        state.send_status
    }
}
impl QueueRtos for Transport<'_> {
    fn receive_poll(&mut self, queue: QueueId) -> ReceivePoll {
        assert_eq!(queue.slot(), 41);
        match self.queue.borrow_mut().messages.pop_front() {
            Some((block, _)) => { self.events.borrow_mut().push(Event::Drain(block)); ReceivePoll::Message(block) }
            None => ReceivePoll::Stopped(ServiceStatus(-50)),
        }
    }
    fn release_block(&mut self, queue: QueueId, block: PoolBlock) -> ServiceStatus {
        assert_eq!(queue.slot(), 41);
        self.events.borrow_mut().push(Event::ReleaseBlock(block)); ServiceStatus(0)
    }
    fn delete_pool(&mut self, queue: QueueId) -> ServiceStatus {
        assert_eq!(queue.slot(), 41);
        self.events.borrow_mut().push(Event::DeletePool); ServiceStatus(0)
    }
    fn delete_queue(&mut self, queue: QueueId) -> ServiceStatus {
        assert_eq!(queue.slot(), 41);
        let status = self.queue.borrow().delete_status;
        self.events.borrow_mut().push(Event::DeleteQueue(status)); status
    }
}
struct Storage<'a>(&'a RefCell<Vec<Event>>);
impl QueueStorage for Storage<'_> {
    fn release_storage(&mut self, slot: StorageSlot) -> ServiceStatus {
        self.0.borrow_mut().push(Event::ReleaseStorage(slot)); ServiceStatus(0)
    }
    fn clear_active(&mut self, queue: QueueId) { assert_eq!(queue.slot(), 41); self.0.borrow_mut().push(Event::ClearActive); }
    fn diagnostic(&mut self, op: QueueDiagnostic, channel: u32, status: ServiceStatus) {
        assert_eq!(channel, 41); self.0.borrow_mut().push(Event::Diagnostic(op, status));
    }
    fn record_error(&mut self, status: ServiceStatus) { self.0.borrow_mut().push(Event::RecordError(status)); }
}

struct Device { power: CodecWord, output: CodecWord, writes: Vec<CodecWord> }
impl AudioDevice for Device {
    fn shadow(&self, register: CodecRegister) -> CodecWord { match register { CodecRegister::Power => self.power, CodecRegister::Output => self.output } }
    fn store_shadow(&mut self, register: CodecRegister, value: CodecWord) { match register { CodecRegister::Power => self.power = value, CodecRegister::Output => self.output = value } }
    fn open(&mut self) -> Result<SerialHandle, ServiceStatus> { Ok(SerialHandle(1)) }
    fn configure(&mut self, _: SerialHandle) -> ServiceStatus { ServiceStatus(0) }
    fn write(&mut self, _: SerialHandle, value: CodecWord) -> ServiceStatus { self.writes.push(value); ServiceStatus(0) }
    fn status(&mut self, _: SerialHandle, status: &mut CodecStatus) -> ServiceStatus { status.receive = 1; status.transmit = 1; ServiceStatus(0) }
    fn stop(&mut self, _: SerialHandle) -> ServiceStatus { ServiceStatus(0) }
    fn close(&mut self, _: SerialHandle) -> ServiceStatus { ServiceStatus(0) }
    fn lock_codec(&mut self) -> ServiceStatus { ServiceStatus(0) }
    fn unlock_codec(&mut self) -> ServiceStatus { ServiceStatus(0) }
}
struct Memory {
    mode: ExecutorMode, slots: [OperationSlot; 10], handles: [OperationHandle; 10], counter: OperationHandle,
}
impl Memory {
    fn new() -> Self {
        Self { mode: ExecutorMode::Idle,
            slots: [OperationSlot { state: SlotState::Free, remaining: DelayTicks(0), node: NodeAddress(0) }; 10],
            handles: [OperationHandle(0); 10], counter: OperationHandle(0) }
    }
}
impl ExecutorMemory for Memory {
    fn mode(&self) -> ExecutorMode { self.mode }
    fn set_mode(&mut self, mode: ExecutorMode) { self.mode = mode; }
    fn slot(&self, index: usize) -> OperationSlot { self.slots[index] }
    fn set_slot(&mut self, index: usize, slot: OperationSlot) { self.slots[index] = slot; }
    fn generation(&self, index: usize) -> OperationHandle { self.handles[index] }
    fn set_generation(&mut self, index: usize, value: OperationHandle) { self.handles[index] = value; }
    fn generation_counter(&self) -> OperationHandle { self.counter }
    fn set_generation_counter(&mut self, value: OperationHandle) { self.counter = value; }
    fn node(&self, address: NodeAddress) -> OperationNode {
        let action = match address.0 { 1 => Action::Noop, 2 => Action::OutputOff, 3 => Action::PowerOff, 4 => Action::PostFinished,
            _ => panic!("unmapped synthetic operation node") };
        OperationNode { delay: DelayTicks(1), action, next: (address.0 < 4).then_some(NodeAddress(address.0 + 1)) }
    }
}
struct Io<'a> { device: &'a mut Device, queue: Transport<'a> }
impl ExecutorIo for Io<'_> {
    type SavedIrq = ();
    fn save_irq(&mut self) {}
    fn restore_irq(&mut self, _: ()) {}
    fn start_tick_timer(&mut self) -> ServiceStatus { ServiceStatus(0) }
    fn stop_tick_timer(&mut self) -> ServiceStatus { ServiceStatus(0) }
    fn invoke(&mut self, action: Action) -> Result<(), Action> { audio::run_release_action(self.device, &mut self.queue, action) }
    fn diagnostic(&mut self, _: ExecutorDiagnostic) { panic!("unexpected executor diagnostic") }
}
struct Operations<'a, 'io> { memory: &'a mut Memory, io: &'a mut Io<'io> }
impl AudioOperations for Operations<'_, '_> {
    fn schedule_release(&mut self) -> ServiceStatus {
        executor::schedule(self.memory, self.io, NodeAddress(1), &mut OperationHandle(0))
    }
}
struct FlagSignal<'a> { sim: &'a Sim, flag: FlagId }
impl CompletionFlag for FlagSignal<'_> {
    fn set_completion_flag(&mut self, task: u32, bits: u32) -> Result<(), KernelStatus> {
        assert_eq!((task, bits), (self.flag.slot.get(), 1));
        if self.sim.word(self.flag.domain.words().flag_config(self.flag.slot).exists()) == 0 { return Err(KernelStatus(-42)); }
        objects::set_flag(self.sim, self.flag, Pattern(bits));
        Ok(())
    }
}
struct Callbacks<'a> { signal: FlagSignal<'a>, events: &'a RefCell<Vec<Event>>, retire_status: ServiceStatus }
impl AudioCallbacks<Registration> for Callbacks<'_> {
    fn invoke(&mut self, _: Registration) {
        self.events.borrow_mut().push(Event::Callback);
        assert_eq!(audio::signal_shutdown_complete(&mut self.signal), ServiceStatus(0));
    }
    fn retire_task41(&mut self) -> ServiceStatus { self.events.borrow_mut().push(Event::Retire(self.retire_status)); self.retire_status }
}

pub struct AudioWorker {
    sim: Sim, task: Task, flag: FlagId, other: FlagId, out: GuestAddress,
    state: RefCell<State>, queue: RefCell<QueueState>, events: RefCell<Vec<Event>>,
    memory: RefCell<Memory>, device: RefCell<Device>, retire_status: ServiceStatus,
}
impl AudioWorker {
    pub fn new(request_refused: bool, destroy_refused: bool) -> Self {
        let sim = Sim::new(Domain::A);
        sim.install(Domain::A, true);
        let flag = FlagId { domain: Domain::A, slot: FlagSlot::new(2, FlagSlot::COUNT).unwrap() };
        let other = FlagId { domain: Domain::A, slot: FlagSlot::new(3, FlagSlot::COUNT).unwrap() };
        for id in [flag, other] {
            objects::create_flag(&sim, id, FlagCreate { attributes: FlagAttributes(0), initial: Pattern(0) }).unwrap();
        }
        let task = Domain::A.words().task(TaskSlot::new(2).unwrap());
        sim.set(task.domain(), Domain::A.id().word());
        sim.set_byte(task.priority(), 5);
        let _ = sim.insert_ready(Domain::A, task);
        assert_eq!(sim.ready(Domain::A, 5), task.0 .0);
        assert!(sim.ready_bit(Domain::A, 5));
        sim.set_running(Domain::A, task);
        let out = GuestAddress(0x100); // synthetic Sim key, not a device or target address
        sim.set(out, 0x7654_3210);
        Self { sim, task, flag, other, out, state: RefCell::new(State { phase: AudioPhase::from_abi(2), completion: None }),
            queue: RefCell::new(QueueState { messages: VecDeque::new(), next: 1,
                send_status: ServiceStatus(if request_refused { -62 } else { 0 }), delete_status: ServiceStatus(if destroy_refused { -17 } else { 0 }) }),
            events: RefCell::new(Vec::new()), memory: RefCell::new(Memory::new()),
            device: RefCell::new(Device { power: CodecWord(0xffff), output: CodecWord(0xffff), writes: Vec::new() }),
            retire_status: ServiceStatus(if destroy_refused { -20 } else { 0 }) }
    }
    fn transport(&self) -> Transport<'_> { Transport { queue: &self.queue, events: &self.events } }
    pub fn registration(&self) -> Registration { Registration(()) }
    pub fn request(&self, registration: Registration) -> i32 {
        match audio::request_release(&*self.state.borrow(), &mut self.transport(), Some(registration)) {
            Ok(_) => 0, Err(status) => status.0,
        }
    }
    pub fn wait(&self) -> FlagWaitSession<'_, Sim> {
        FlagWaitSession::new(&self.sim, EntryDomain::new(Domain::A), self.task, self.flag,
            WantedMask::new(Pattern(1)).unwrap(), MatchMode::All, OutWord(self.out), Timeout::Forever)
    }
    pub fn pattern(&self) -> u32 { self.sim.word(self.flag.domain.words().flag_control(self.flag.slot).pattern()) }
    pub fn output(&self) -> u32 { self.sim.word(self.out) }
    pub fn waiting(&self) -> bool { self.sim.word(self.task.state()) & u32::from(TaskState::WAIT.bits()) != 0 }
    pub fn queued(&self) -> Vec<ReleaseCommand> {
        self.queue.borrow().messages.iter().filter_map(|(_,message)| message.map(|m|m.command)).collect()
    }
    pub fn phase(&self) -> u32 { self.state.borrow().phase.word() }
    pub fn receive(&self) -> ReleaseDispatch {
        let message = self.transport().receive();
        let mut memory = self.memory.borrow_mut();
        let mut device = self.device.borrow_mut();
        let mut io = Io { device: &mut device, queue: self.transport() };
        let mut operations = Operations { memory: &mut memory, io: &mut io };
        let mut callbacks = Callbacks { signal: FlagSignal { sim: &self.sim, flag: self.flag }, events: &self.events, retire_status: self.retire_status };
        audio::consume_release(&mut *self.state.borrow_mut(), &mut operations, &mut callbacks,
            &mut self.transport(), &mut Storage(&self.events), message)
    }
    pub fn tick(&self) {
        let mut device = self.device.borrow_mut();
        let mut io = Io { device: &mut device, queue: self.transport() };
        executor::tick(&mut *self.memory.borrow_mut(), &mut io).unwrap();
    }
    pub fn wrong_flag(&self) { objects::set_flag(&self.sim, self.other, Pattern(1)); }
    pub fn wrong_bit(&self) { objects::set_flag(&self.sim, self.flag, Pattern(2)); }
    pub fn release_wait_error(&self) { let _ = objects::delete_flag(&self.sim, self.flag); }
    pub fn append_residue(&self) { self.queue.borrow_mut().messages.push_back((PoolBlock(99), None)); }
    pub fn assert_finished(&self, destroy_refused: bool) {
        assert_eq!(self.phase(), 0);
        assert!(self.state.borrow().completion.is_none());
        assert_eq!(self.memory.borrow().mode, ExecutorMode::Idle);
        assert!(self.queue.borrow().messages.is_empty());
        assert_eq!(self.device.borrow().writes, [CodecWord(0xfff3), CodecWord(0xffdf)]);
        let mut expected = vec![Event::Post(ReleaseCommand::Request), Event::Receive(ReleaseCommand::Request),
            Event::Post(ReleaseCommand::SequenceFinished), Event::Receive(ReleaseCommand::SequenceFinished),
            Event::Drain(PoolBlock(99)), Event::ReleaseBlock(PoolBlock(99)), Event::DeletePool,
            Event::ReleaseStorage(StorageSlot(40)), Event::ReleaseStorage(StorageSlot(160)), Event::ClearActive,
            Event::DeleteQueue(ServiceStatus(if destroy_refused { -17 } else { 0 }))];
        if destroy_refused { expected.extend([Event::Diagnostic(QueueDiagnostic::Delete, ServiceStatus(-17)), Event::RecordError(ServiceStatus(-17))]); }
        expected.extend([Event::Callback, Event::Retire(ServiceStatus(if destroy_refused { -20 } else { 0 }))]);
        assert_eq!(*self.events.borrow(), expected);
        assert_eq!(self.pattern(), 3);
        assert!(!self.waiting());
        assert_eq!(self.output(), 0x7654_3210);
        println!("audio task41 worker: request/sequence-finished received, drained block 99, queue destroy {:?}, callback task2:1, retire {:?}; flag wakes before wait return",
            self.queue.borrow().delete_status, self.retire_status);
    }
}
