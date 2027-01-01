//! What the watch does where stock jumps to a word nobody set. The comparison with stock covers the rest.
use crate::identify::{interface, Interface};
use crate::memory::{Header, Payload};
use crate::shared::{zeroed, Callback, Shared};
use crate::supply::{Pins, Register, Ticks};
use crate::watch::{Ask, Edge, Key, Memory, Repeats, Request, Services, State, Status, Timer, Value, Watching};

#[derive(Default)]
struct Camera { told: Vec<(u32, Option<u32>)>, asked: Vec<Ask> }
impl Pins for Camera {
    fn load(&mut self, _: Register) -> u32 { 0 }
    fn store(&mut self, _: Register, _: u32) {}
    fn update(&mut self, _: Register, _: u32, _: u32) {}
    fn wait(&mut self, _: Ticks) {}
}
impl Services for Camera {
    type Locked = ();
    fn lock(&mut self) {}
    fn unlock(&mut self, (): ()) {}
    fn post(&mut self, _: Request, _: Option<Payload>) {}
    fn key(&mut self, _: Key) {}
    fn error_event(&mut self, _: u32) {}
    fn notify(&mut self, _: u32, _: u32) {}
    fn start_timer(&mut self, _: Ticks, _: Repeats, _: Timer, _: Option<&Shared<u32>>) {}
    fn cancel_timer(&mut self, _: u32) {}
    fn call(&mut self, callback: Callback, status: Option<Status>) { self.told.push((callback.0, status.map(|status| status.0))); }
    fn call_with(&mut self, callback: Callback, status: Status, _: *const u8) { self.told.push((callback.0, Some(status.0))); }
    fn hold_attention(&mut self, _: bool) {}
    fn wait_for(&mut self, _: Edge) {}
    fn forget_edge(&mut self, _: Edge) {}
    fn ask(&mut self, ask: Ask) { self.asked.push(ask); }
    fn await_removal(&mut self, _: bool, _: &Shared<u32>) {}
    fn already_pulled(&mut self) -> bool { false }
    fn take_boot_power(&mut self) -> bool { false }
    fn setting(&mut self, _: u16) -> u8 { 0 }
    fn received(&self, _: u32) -> u8 { 0 }
    fn lens_version(&mut self, _: &Shared<u16>) {}
    fn lens_named(&mut self) {}
    fn forget_class(&mut self) {}
    fn accepted(&mut self) -> bool { false }
    fn watch_value(&mut self, _: Value, _: Ticks, _: u32) {}
    fn forget_value(&mut self, _: Value) {}
    fn note_error(&mut self, _: *const u8) {}
    fn stop_stabilizer(&mut self) {}
    fn cut_off(&mut self) -> bool { false }
}

fn memory() -> &'static Memory {
    Box::leak(Box::new(Memory { watch: zeroed(), public: zeroed(), camera: zeroed(), boot_power: zeroed(), description: zeroed(), second: zeroed(), class: zeroed(), last: zeroed() }))
}
fn handle(memory: &'static Memory, camera: &mut Camera, request: Request, payload: &[u32]) {
    memory.watch.message.set(Header { request, sender: 0x32, receiver: 0x63, bytes: 24, payload: 0 });
    for (word, value) in memory.watch.payload.iter().zip(payload) { word.set(*value); }
    Watching { memory, services: camera }.handle_message();
}

const FIRST: u32 = 0x1000;
const SECOND: u32 = 0x2000;

#[test]
fn a_second_stop_is_refused_and_the_first_ends() {
    let (memory, mut camera) = (memory(), Camera::default());
    memory.watch.state.set(State::Polled as u32);
    handle(memory, &mut camera, Request::STOP, &[FIRST]);
    assert_eq!(camera.asked, [Ask::Close]);
    handle(memory, &mut camera, Request::STOP, &[SECOND]);
    assert_eq!(camera.told, [(SECOND, Some(Status::REFUSED.0))]);
    handle(memory, &mut camera, Request::CLOSED, &[]);
    assert_eq!(camera.told[1..], [(FIRST, Some(Status::DONE.0))]);
}

#[test]
fn a_request_the_state_refuses_needs_no_caller() {
    for request in [Request::RESUME, Request::SUSPEND] {
        let (memory, mut camera) = (memory(), Camera::default());
        memory.watch.state.set(State::Ready as u32);
        handle(memory, &mut camera, request, &[FIRST]);
        handle(memory, &mut camera, request, &[0]);
        assert_eq!(camera.told, []);
    }
}

#[test]
fn only_a_lens_newer_than_the_camera_knows_is_restricted() {
    assert!(matches!(interface([2, 0x51], [2, 0x50]), Interface::Newer));
    assert!(matches!(interface([2, 0x50], [2, 0x50]), Interface::Known(_)));
    assert!(matches!(interface([1, 0x99], [2, 0x50]), Interface::Unknown));
}
