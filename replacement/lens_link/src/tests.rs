//! What the link does where stock hangs, overwrites or loses something. The comparison with stock covers the rest.
use crate::attention::Edge;
use crate::driver::{Answer, Board, Check, Memory as DriverMemory, PageLength, Refused, Source, Wait};
use crate::frame::{CommandWord, PageId};
use crate::link::{Header, Key, LensVersion, Link, Memory, Services, Status};
use crate::reply::Request;
use crate::shared::{zeroed, Callback, Shared};

const LIFECYCLE: u32 = 1;
const OBSERVER: u32 = 2;
const CALLER: u32 = 3;
const FOCUS_STATE: u16 = 0x720c;
const RESET: [u8; 4] = [0xa5, 0x5a, 0x3c, 0xc3];
const RESET_ANSWER: [u8; 4] = [0xc3, 0x3c, 0xa5, 0x5a];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Refuses { Nothing, Port, Timer, Exchange }

struct Camera { refuses: Refuses, frame: Vec<u8>, on_the_way: Option<Vec<u8>>, received: Vec<u8>, waiting: bool, posts: Vec<(u16, [u32; 2])>, told: Vec<(u32, Status)> }
impl Camera {
    fn unless(&self, refused: Refuses) -> Result<u32, Refused> { if self.refuses == refused { Err(Refused) } else { Ok(1) } }
}
impl Board for Camera {
    fn hold_level(&mut self, _: bool) {}
    fn select_pins(&mut self) {}
    fn open_port(&mut self) -> Result<u32, Refused> { self.unless(Refuses::Port) }
    fn stop_port(&mut self, _: u32) { self.on_the_way = None; }
    fn close_port(&mut self, _: u32) {}
    fn open_timer(&mut self) -> Result<u32, Refused> { Ok(1) }
    fn start_timer(&mut self, _: u32, _: Wait) -> Result<(), Refused> { self.unless(Refuses::Timer)?; self.waiting = true; Ok(()) }
    fn stop_timer(&mut self, _: u32) { self.waiting = false; }
    fn close_timer(&mut self, _: u32) {}
    fn put_word(&mut self, word: CommandWord) { self.frame = word.raw().to_be_bytes().to_vec(); }
    fn put_page(&mut self, page: PageId, length: PageLength, _: Option<Source>, _: Check) {
        self.frame = page.get().to_be_bytes().to_vec();
        self.frame.resize(length.bytes() + 3, 0);
    }
    fn first_sent(&self) -> CommandWord { CommandWord::new(0) }
    fn exchange(&mut self, _: u32, bytes: usize) -> Result<(), Refused> {
        self.unless(Refuses::Exchange)?;
        self.on_the_way = Some(self.frame[..bytes].to_vec());
        Ok(())
    }
    fn first_received(&self) -> CommandWord { CommandWord::new(self.received.first_chunk().map_or(0, |word| u32::from_be_bytes(*word))) }
    fn received(&self, at: usize) -> u8 { self.received[at] }
    fn replied(&mut self, reply: CommandWord) -> Answer { self.posts.push((0x7251, [reply.raw(), 0])); Answer::Quick }
    fn failed(&mut self) { self.posts.push((0x7251, [0, 1])); }
    fn page_written(&mut self, page: PageId, confirmed: bool) { self.posts.push((0x7253, [u32::from(page.get()), u32::from(confirmed)])); }
    fn page_read(&mut self, page: PageId) { self.posts.push((0x7255, [u32::from(page.get()), 0])); }
}
impl Services for Camera {
    type Locked = ();
    fn lock(&mut self) {}
    fn unlock(&mut self, (): ()) {}
    fn setting(&mut self, _: Key) -> u8 { 0 }
    fn lens_version(&mut self) -> LensVersion { LensVersion(230) }
    fn call(&mut self, callback: Callback, status: Status, _: *const u8) -> u32 { self.told.push((callback.0, status)); 1 }
    fn page_sum(&self, _: u32, _: PageLength) -> (u8, u8) { (0, 0) }
    fn clear_pin(&mut self) {}
    fn pull_pin(&mut self, _: bool) {}
    fn pin_high(&mut self) -> bool { false }
    fn register_interrupt(&mut self, _: Edge, _: &Shared<u32>) {}
    fn release_interrupt(&mut self, _: u32) {}
}

struct World { memory: &'static Memory, camera: Camera }
impl World {
    fn new(refuses: Refuses) -> Self {
        let driver = DriverMemory { registers: zeroed(), commands: zeroed(), states: zeroed(), steps: zeroed(), words: zeroed() };
        let memory = Box::leak(Box::new(Memory { task: zeroed(), ring: zeroed(), states: zeroed(), steps: zeroed(), driver }));
        memory.states.begin();
        Self { memory, camera: Camera { refuses, frame: Vec::new(), on_the_way: None, received: Vec::new(), waiting: false, posts: Vec::new(), told: Vec::new() } }
    }
    fn opened(refuses: Refuses) -> Self {
        let mut world = Self::new(refuses);
        world.message(0x7200, &[LIFECYCLE, OBSERVER]);
        world.camera.told.clear();
        world
    }
    fn message(&mut self, request: u16, payload: &[u32]) {
        self.memory.task.message.set(Header { request: Request(request), sender: 0x63, receiver: 0x62, bytes: 4 * payload.len() as u32, payload: 0 });
        for (slot, word) in self.memory.task.payload.iter().zip(payload) { slot.set(*word); }
        Link { memory: self.memory, services: &mut self.camera }.handle_message();
    }
    fn commands(&mut self, request: u16, commands: &[u32]) {
        let mut payload = [0; 12];
        payload[0] = CALLER;
        payload[1..=commands.len()].copy_from_slice(commands);
        payload[11] = commands.len() as u32;
        self.message(request, &payload);
    }
    fn deliver(&mut self) { for (request, payload) in std::mem::take(&mut self.camera.posts) { self.message(request, &payload); } }
    fn receives(&mut self, bytes: &[u8]) {
        self.camera.on_the_way = None;
        self.camera.received = bytes.to_vec();
        self.memory.driver(&mut self.camera).exchanged();
    }
    fn waits(&mut self) { self.memory.driver(&mut self.camera).waited(); }
    /// The lens takes the opening's reset, and the link is idle.
    fn settle(&mut self) {
        for _ in 0..8 {
            if let Some(sent) = self.camera.on_the_way.take() { self.receives(if sent == RESET { &RESET_ANSWER } else { &[0; 4] }); }
            if self.camera.waiting { self.waits(); }
        }
        assert!(self.camera.on_the_way.is_none() && !self.camera.waiting);
    }
}

#[test]
fn commands_the_queue_cannot_hold_are_refused_whole() {
    let mut world = World::opened(Refuses::Nothing);
    world.settle();
    for _ in 0..7 { world.commands(FOCUS_STATE, &[0x800, 0x800]); }
    assert_eq!(world.camera.told, []);
    world.commands(FOCUS_STATE, &[0x800, 0x800]);
    assert_eq!(world.camera.told, [(CALLER, Status::Closed)]);
}

#[test]
fn a_refused_device_closes_the_link_and_tells_the_caller() {
    for refuses in [Refuses::Port, Refuses::Exchange] {
        let mut world = World::opened(refuses);
        world.commands(FOCUS_STATE, &[0x800]);
        world.deliver();
        assert_eq!(world.camera.told[..2], [(CALLER, Status::Closed), (OBSERVER, Status::Closed)]);
        world.camera.told.clear();
        world.commands(FOCUS_STATE, &[0x800]);
        assert_eq!(world.camera.told, [(CALLER, Status::Closed)]);
    }
}

#[test]
fn a_refused_timer_closes_the_link() {
    let mut world = World::opened(Refuses::Nothing);
    world.settle();
    world.camera.refuses = Refuses::Timer;
    world.commands(FOCUS_STATE, &[0x800]);
    world.receives(&[0; 4]);
    world.deliver();
    assert_eq!(world.camera.told[..2], [(CALLER, Status::Closed), (OBSERVER, Status::Closed)]);
}

#[test]
fn a_reply_nobody_waits_for_tells_nobody() {
    let mut world = World::opened(Refuses::Nothing);
    world.settle();
    world.message(0x7251, &[0x0301_0818, 0]);
    assert_eq!(world.camera.told, []);
}

#[test]
fn a_page_leaves_the_word_on_its_way_alone() {
    let mut world = World::opened(Refuses::Nothing);
    world.settle();
    world.commands(FOCUS_STATE, &[0x800]);
    let frame = world.camera.frame.clone();
    assert_eq!(world.camera.on_the_way.as_ref(), Some(&frame));
    world.message(0x7252, &[0xff00, 0, 7, 1, CALLER]);
    assert_eq!(world.camera.frame, frame);
}

#[test]
fn a_page_longer_than_the_buffers_is_refused() {
    let mut world = World::opened(Refuses::Nothing);
    world.settle();
    for exponent in [12, 31, 32, 255] {
        world.message(0x7252, &[0, 0, exponent, 1, CALLER]);
        world.message(0x7254, &[0, exponent, 1, 0, CALLER]);
        assert_eq!(std::mem::take(&mut world.camera.told), [(CALLER, Status::WriteUnconfirmed), (CALLER, Status::PageDamaged)]);
    }
    assert_eq!(world.camera.on_the_way, None);
}
