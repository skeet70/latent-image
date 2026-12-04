#![forbid(unsafe_code)]

use xm1_kernel::{Backend, Header, MessageQueue, TaskContext, Timeout};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Event(u32);
impl Event {
    pub const fn new(code: u32) -> Self { Self(code) }
    pub const fn code(self) -> u32 { self.0 }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PayloadLimit(usize);
impl PayloadLimit {
    pub const fn new(bytes: usize) -> Self { Self(bytes) }
    pub fn allows(self, payload: &[u8]) -> bool { payload.len() <= self.0 }
}

pub trait Ports {
    fn event(&self, operation: u16) -> Event;
    fn command_capacity(&self, event: Event) -> Option<PayloadLimit>;
    fn stage(&mut self, header: Header, payload: &[u8]);
    fn dispatch(&mut self, event: Event);
    fn fault(&mut self);
}

pub fn receive_one<B: Backend>(queue: MessageQueue, caller: &TaskContext<'_, B>, ports: &mut impl Ports) {
    let received = match queue.receive(caller, Timeout::Forever) {
        Ok(received) => received,
        Err(_) => {
            ports.fault();
            return;
        }
    };
    let header = received.header();
    let event = ports.event(header.operation);
    if ports.command_capacity(event).is_some_and(|capacity| !capacity.allows(received.payload())) {
        drop(received);
        ports.fault();
        return;
    }
    ports.stage(header, received.payload());
    drop(received);
    ports.dispatch(event);
}

pub fn run<B: Backend>(queue: MessageQueue, caller: &TaskContext<'_, B>, ports: &mut impl Ports) -> ! {
    loop {
        #[cfg(target_arch = "arm")]
        crate::task_stack::xm1_saclac_check_stack_guard();
        receive_one(queue, caller, ports);
    }
}

#[cfg(any(test, target_arch = "arm"))]
pub(super) const GUARD_BYTES: u32 = 4096;

#[cfg(any(test, target_arch = "arm"))]
pub(super) const TASK: u8 = 43;

#[cfg(any(test, target_arch = "arm"))]
pub(super) fn check_stack_paint(mut read: impl FnMut(u32) -> u32, halt: fn() -> !) {
    for at in (0..GUARD_BYTES).step_by(size_of::<u32>()) {
        if read(at) != u32::from_ne_bytes([TASK; size_of::<u32>()]) {
            halt();
        }
    }
}

#[cfg(test)]
#[test]
fn changed_stack_paint_does_not_return() {
    struct Halted;
    fn halt() -> ! { std::panic::panic_any(Halted) }

    const PAINT: u32 = 0x2b2b_2b2b;
    let mut band = [PAINT; 1024];
    check_stack_paint(|at| band[at as usize / 4], halt);
    for word in [0, 521, 1023] {
        band[word] ^= 0x0000_0100;
        let result = std::panic::catch_unwind(|| check_stack_paint(|at| band[at as usize / 4], halt));
        assert!(result.is_err_and(|failure| failure.is::<Halted>()));
        band[word] = PAINT;
    }
}
