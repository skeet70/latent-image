use super::*;
use crate::machine::TICKS_PER_MS;
use fujimod_emulator_devices::exr2::gpio::{self, Gpio};
use fujimod_emulator_devices::exr2::irq::{Arbitration, InterruptController, Options as ControllerOptions, Wiring};
use fujimod_emulator_devices::test_host::{TestHost, read, write};
use fujimod_emulator_imaging::scene::StatisticsSpan;

const PINS: u64 = 0xfff8_9000;
const CONTROLLER: u64 = 0xfffb_3000;
const SEND: u64 = 0xfff0_2080;
const TAKE: u64 = 0xfff0_20c0;
const SENT: u64 = 0x1000;
const TAKEN: u64 = 0x3000;
const ATTENTION_BIT: u64 = 1 << 7;
const DETECTION_BIT: u64 = 1 << 4;

#[derive(Default)]
struct Words(BTreeMap<u64, u64>);
impl Device for Words {
    fn name(&self) -> &'static str { "words" }
    fn read(&mut self, _: &mut Cx<'_>, address: u64, _: u8) -> u64 { self.0.get(&address).copied().unwrap_or(0) }
    fn write(&mut self, _: &mut Cx<'_>, address: u64, _: u8, value: u64) { self.0.insert(address, value); }
    fn checkpoint(&self) -> Result<Checkpoint, String> { Checkpoint::encode("words", &self.0) }
    fn validate_checkpoint(&self, saved: &Checkpoint) -> Result<(), String> { saved.decode::<BTreeMap<u64, u64>>("words").map(|_| ()) }
    fn restore_checkpoint(&mut self, saved: &Checkpoint) -> Result<(), String> { self.0 = saved.decode("words")?; Ok(()) }
}

fn data() -> Vec<u8> { (0..2 * 0x80 + 5 * 0x800).map(|index: usize| (index * 7 + index / 256) as u8).collect() }

/// A camera's registers around the lens, driven as stock drives them.
struct Camera { graph: DeviceGraph, lens: usize, gpio: usize, controller: usize, statistics: StatisticsFrames, host: TestHost, sequence: u32 }

impl Camera {
    fn new(change: impl FnOnce(&mut Value)) -> Self {
        let inputs = Inputs::default();
        let controller = InterruptController::new(ControllerOptions { arbitration: Arbitration::ActiveBitmap }, Wiring { base: CONTROLLER, inputs: inputs.clone(), enables: None, software: Vec::new() }).unwrap();
        let mut levels = [0; 16];
        levels[0] = DETECTION_BIT as u32;
        let gpio = Gpio::new(gpio::Options { input_levels: levels, output_levels: Vec::new() }, gpio::Wiring { irqs: Vec::new() }).unwrap();
        let pads = gpio.pads();
        let mut graph = DeviceGraph::new();
        let controller = graph.register(CONTROLLER, 0x1000, Box::new(controller)).unwrap();
        let gpio = graph.register(PINS, 0x41c, Box::new(gpio)).unwrap();
        graph.register(SEND, 0x40, Box::<Words>::default()).unwrap();
        let port = graph.register(PORT, 0x20, Box::<Words>::default()).unwrap();
        let mut nodes = BTreeMap::from([("irq0", controller), ("gpio", gpio), (PORT_NODE, port)].map(|(name, id)| (name.to_owned(), id)));
        let mut options = json!({"data": {"path": "synthetic", "sha256": ""}, "values": {"32": 0x301}, "travel": [-72, 435], "top_speed": 11400, "attached": true});
        change(&mut options);
        let statistics = StatisticsFrames::new(vec![StatisticsSpan { destination: 2, offset: 0, bytes: vec![9; 16] }]).unwrap();
        let board = Board { pads, interrupts: inputs, statistics: Some(StatisticsFrames(statistics.0.clone())) };
        install_with(&mut graph, &mut nodes, serde_json::from_value(options).unwrap(), data(), board).unwrap();
        let mut camera = Self { graph, lens: nodes[NAME], gpio, controller, statistics, host: TestHost::new(), sequence: 0 };
        for (offset, value) in [(0, 0x40), (4, 8), (8, 0x0909_0000), (0x10, 1), (0x14, 1), (0x20, 0x400)] { camera.store(PORT + offset, value); }
        // Rising and falling edges of the attention line, then a high level of the detection line.
        for (offset, value) in [(0x100, 1 << 15), (0x140, 3 << 30), (0x180, 1 << 24), (0x80, 1 << 15 | 1 << 12)] { camera.store(CONTROLLER + offset, value); }
        camera
    }

    fn device(&mut self, address: u64) -> &mut dyn Device {
        let id = match address { PINS..0xfff8_a000 => self.gpio, CONTROLLER..0xfffb_4000 => self.controller, _ => self.lens };
        &mut *self.graph.nodes[id].device
    }
    fn store(&mut self, address: u64, value: u32) {
        let mut host = std::mem::take(&mut self.host);
        write(self.device(address), &mut host, address, value);
        self.host = host;
        self.work();
    }
    fn load(&mut self, address: u64) -> u64 {
        let mut host = std::mem::take(&mut self.host);
        let value = read(self.device(address), &mut host, address);
        self.host = host;
        value
    }
    fn work(&mut self) {
        let device = &mut self.graph.nodes[self.lens].device;
        let mut cx = self.host.cx();
        device.advance(&mut cx);
        assert_eq!(cx.take_refusal(), None);
    }
    fn wait(&mut self, ticks: u64) {
        self.host.now += ticks;
        self.work();
    }
    fn change(&mut self, change: Change) {
        let now = self.host.now;
        (self.graph.nodes[self.lens].device.as_mut() as &mut dyn std::any::Any).downcast_mut::<XMountLens>().unwrap().change(now, change).unwrap();
        self.work();
    }
    fn supply(&mut self) {
        self.store(PINS + 0x80, 0x4000_4000);
        self.store(PINS + 0x80, 0x8000_8000);
    }
    fn started(mut self) -> Self {
        self.supply();
        self.wait(200 * TICKS_PER_MS);
        self
    }
    fn attention(&mut self) -> bool { self.load(PINS + 0x14) & ATTENTION_BIT != 0 }
    fn edges(&self) -> usize { self.host.irqs.iter().filter(|irq| **irq == (0, 15)).count() }
    fn ends(&self) -> usize { self.host.irqs.iter().filter(|irq| **irq == (0, 94)).count() }

    fn begin(&mut self, bytes: &[u8]) {
        self.host.ram[SENT as usize..][..bytes.len()].copy_from_slice(bytes);
        for (base, words) in [(SEND, [0x0320_016a, SENT as u32, 0xfff8_409c]), (TAKE, [0x0210_0163, 0xfff8_4098, TAKEN as u32])] {
            for (offset, value) in [(0x2c, words[0]), (0, words[1]), (4, words[2]), (8, bytes.len() as u32), (0x28, 8), (0x28, 1)] { self.store(base + offset, value); }
        }
        self.store(PORT, 0xc0);
    }
    fn exchange(&mut self, bytes: &[u8]) -> Vec<u8> {
        let ends = self.ends();
        self.begin(bytes);
        for _ in 0..1000 {
            if self.ends() > ends { break; }
            self.wait(100);
        }
        assert_eq!(self.ends(), ends + 1);
        assert_eq!((self.load(SEND + 0x24), self.load(TAKE + 0x24)), (0x40, 0x40));
        self.host.ram[TAKEN as usize..][..bytes.len()].to_vec()
    }
    fn word(&mut self, word: u32) -> u32 { u32::from_be_bytes(self.exchange(&summed(word).to_be_bytes()).try_into().unwrap()) }
    /// One round: the reply to the round before, and the lens's acknowledgement.
    fn round(&mut self, id: u32, value: u16) -> (u32, u32) {
        let reply = self.word(u32::from(value) << 16 | id << 6);
        let nothing = if reply == 0 { 1 << 20 } else { 0 };
        (reply, self.word(0x0800_8000 | self.sequence << 24 | nothing | reply & 0x7fc0))
    }
    /// The answer to a question, as the camera collects it with an empty command.
    fn ask(&mut self, id: u32, value: u16) -> u16 {
        self.round(id, value);
        let (reply, acknowledgement) = self.round(0, 0);
        assert_eq!((reply >> 6 & 0x1ff, reply & 0x8000), (id, 0));
        assert_eq!(acknowledgement >> 24 & 7, self.sequence);
        self.sequence = (self.sequence + 1) & 7;
        (reply >> 16) as u16
    }
    fn drive(&mut self, target: i16, speed: u16) { for (id, value) in [(0xa0, 0x8002), (0x54, speed), (0x55, 0x1001), (0x56, target as u16)] { self.ask(id, value); } }
    fn place(&mut self) -> i16 { self.ask(0x21, 1) as i16 }
}

fn summed(word: u32) -> u32 {
    let sum = [27, 22, 17, 12, 7].iter().map(|shift| word >> shift & 31).sum::<u32>() + (word >> 6 & 1);
    word & !0x3f | (sum & 31) << 1
}

#[test]
fn a_supplied_lens_pulls_the_attention_line_once_and_answers_with_running_numbers() {
    let mut camera = Camera::new(|_| ());
    camera.store(PINS + 0x80, 0x4000_4000);
    camera.wait(100 * TICKS_PER_MS);
    assert_eq!((camera.load(PINS + 0x14) & DETECTION_BIT, camera.attention(), camera.edges()), (0, true, 0));
    assert_eq!((camera.load(PINS + 0x94) >> 12 & 1, camera.load(PINS + 0x354) & 0x124), (1, 0x120));
    camera.store(PINS + 0x80, 0x8000_8000);
    camera.wait(40 * TICKS_PER_MS);
    assert!(!camera.attention());
    camera.wait(200 * TICKS_PER_MS);
    assert_eq!((camera.attention(), camera.edges()), (true, 2));
    for _ in 0..9 { assert_eq!(camera.ask(0x20, 0), 0x301); }
    assert_eq!(camera.ask(0xc0, 0), 5);
}

#[test]
fn pages_come_with_the_number_asked_before_and_their_sum() {
    let mut camera = Camera::new(|_| ()).started();
    camera.ask(0xc0, 0);
    let mut pages = Vec::new();
    for next in [1u16, 2, 3, 4, 0xffff, 0xff00] {
        let mut frame = vec![0; 0x803];
        frame[..2].copy_from_slice(&next.to_be_bytes());
        let page = camera.exchange(&frame);
        assert_eq!(page[..0x802].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)), page[0x802]);
        pages.push(page);
    }
    assert_eq!(pages.iter().map(|page| u16::from_be_bytes([page[0], page[1]])).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 0xffff]);
    let profile: Vec<u8> = pages[..5].iter().flat_map(|page| page[2..0x802].to_vec()).collect();
    assert!(profile == data()[0x100..]);
    camera.ask(0x15, 0);
    let answer = camera.exchange(&[&[0, 0], &[7; 0x80][..], &[0x80]].concat());
    assert_eq!((&answer[..2], answer[0x82]), (&[0xff, 0][..], 0x5a));
}

#[test]
fn a_focus_drive_holds_the_attention_line_until_it_is_there() {
    let mut camera = Camera::new(|_| ()).started();
    camera.drive(400, 2000);
    let edges = camera.edges();
    assert!(!camera.attention());
    assert_eq!(camera.ask(0x20, 0), 0x4301);
    camera.wait(100 * TICKS_PER_MS);
    let halfway = camera.place();
    assert!((100..300).contains(&halfway), "{halfway}");
    camera.wait(200 * TICKS_PER_MS);
    assert_eq!((camera.attention(), camera.edges()), (true, edges + 1));
    assert_eq!((camera.place(), camera.ask(0x20, 0)), (400, 0x301));
    camera.drive(400, 0x7fff);
    assert!(!camera.attention());
    camera.wait(10 * TICKS_PER_MS);
    assert_eq!((camera.attention(), camera.edges()), (true, edges + 3));
    camera.drive(-500, 0x7fff);
    camera.wait(200 * TICKS_PER_MS);
    assert_eq!(camera.place(), -72);
}

#[test]
fn an_order_to_stop_ends_a_focus_drive_short_of_its_target() {
    let mut camera = Camera::new(|_| ()).started();
    camera.drive(400, 2000);
    camera.wait(100 * TICKS_PER_MS);
    camera.ask(0x58, 0);
    camera.wait(5 * TICKS_PER_MS);
    let stopped = camera.place();
    assert!(camera.attention() && (100..300).contains(&stopped), "{stopped}");
    camera.wait(200 * TICKS_PER_MS);
    assert_eq!(camera.place(), stopped);
}

#[test]
fn a_lens_taken_off_in_a_page_leaves_the_rest_of_it_open_and_can_come_back() {
    let mut camera = Camera::new(|_| ()).started();
    camera.ask(0x14, 0);
    camera.change(Change::DetachInPage);
    assert_eq!(camera.ask(0x20, 0), 0x301);
    camera.exchange(&[&[0xff, 0xff][..], &[0; 0x81]].concat());
    assert!(camera.host.ram[TAKEN as usize..][..0x83].ends_with(&[0xff; 0x20]));
    assert_eq!(camera.load(PINS + 0x14) & DETECTION_BIT, DETECTION_BIT);
    assert_eq!(camera.host.levels.get(&(0, 12)), Some(&true));
    assert_eq!(camera.word(0x800), u32::MAX);
    camera.store(PINS + 0x80, 0xc000_0000);
    camera.change(Change::Attach);
    assert_eq!(camera.host.levels.get(&(0, 12)), Some(&false));
    camera.sequence = 0;
    let mut camera = camera.started();
    assert_eq!(camera.ask(0x20, 0), 0x301);
}

#[test]
fn a_lens_that_never_answers_leaves_line_and_wire_alone() {
    let mut camera = Camera::new(|options| options["fault"] = json!("never-answers"));
    let edges = camera.edges();
    camera.supply();
    camera.wait(6000 * TICKS_PER_MS);
    assert_eq!((camera.attention(), camera.edges(), camera.word(0x3fc0)), (true, edges, u32::MAX));
}

#[test]
fn a_busy_lens_says_so_in_every_acknowledgement_and_takes_nothing() {
    let mut camera = Camera::new(|_| ()).started();
    camera.change(Change::Fault(Fault::StaysBusy));
    let (_, answer) = camera.round(0x20, 0);
    assert_eq!(answer >> 20 & 1, 1);
    for _ in 0..70 { assert_eq!(camera.word(0x0810_8000), answer); }
    assert_eq!(camera.word(0), 0);
}

#[test]
fn a_movement_without_an_end_keeps_the_line_down_while_the_lens_answers() {
    let mut camera = Camera::new(|_| ()).started();
    camera.drive(100, 2000);
    camera.change(Change::Fault(Fault::MovementNeverEnds));
    camera.wait(60_000 * TICKS_PER_MS);
    assert!(!camera.attention());
    assert_eq!(camera.ask(0x20, 0), 0x4301);
}

#[test]
fn an_aperture_order_ends_on_every_lens_and_moves_an_electronic_one() {
    for (kind, stop) in [("electronic-aperture", 0x2500), ("fixed-aperture", 0)] {
        let mut camera = Camera::new(|options| options["kind"] = json!(kind)).started();
        for (id, value) in [(0xa0, 0x8004), (0x61, 0), (0x62, 0x25 << 6)] { camera.ask(id, value); }
        assert_eq!((camera.attention(), camera.ask(0x20, 0)), (false, 0x4301), "{kind}");
        camera.wait(100 * TICKS_PER_MS);
        assert_eq!((camera.attention(), camera.ask(0x22, 1), camera.ask(0x20, 0)), (true, stop, 0x301), "{kind}");
    }
}

#[test]
fn the_declared_contrast_is_highest_at_its_place_and_leaves_the_brightness_alone() {
    let mut camera = Camera::new(|options| options["contrast"] = json!({"peak": 200, "half_at": 40, "height": 100_000, "floor": 500})).started();
    let mut seen = |target: i16| {
        camera.drive(target, 0x7fff);
        camera.wait(200 * TICKS_PER_MS);
        let frame = camera.statistics.0.lock().unwrap();
        let bank = |destination| frame.spans.iter().find(|span| span.destination == destination).unwrap().bytes.clone();
        assert_eq!(bank(2), [9; 16]);
        assert_eq!(bank(0).len(), 0x800);
        u32::from_le_bytes(bank(0)[..4].try_into().unwrap())
    };
    let values = [0, 120, 160, 200, 240, 400].map(|target| seen(target));
    assert_eq!((values[2], values[3], values[4]), (50_500, 100_500, 50_500));
    assert!(values[0] < values[1] && values[1] < values[2] && values[5] < values[4], "{values:?}");
}

#[test]
fn a_reset_drops_the_reply_that_was_not_acknowledged() {
    let mut camera = Camera::new(|_| ()).started();
    camera.round(0x20, 0);
    assert_eq!(camera.exchange(&0xa55a_3cc3u32.to_be_bytes()), 0xc33c_a55au32.to_be_bytes());
    assert_eq!(camera.ask(0x21, 1), 0);
}

#[test]
fn the_boot_loaders_program_of_channel_2_goes_to_its_own_model() {
    let mut camera = Camera::new(|_| ()).started();
    assert_eq!(camera.ask(0x20, 0), 0x301);
    for (offset, value) in [(0x2c, 0x0022_242a), (0, 0x2000), (8, 0x40)] { camera.store(SEND + offset, value); }
    assert_eq!((camera.load(SEND + 0x2c), camera.load(SEND)), (0x0022_242a, 0x2000));
    assert_eq!(camera.ask(0x20, 0), 0x301);
}

#[test]
fn a_saved_lens_goes_on_with_its_transfer_and_its_movement() {
    let mut camera = Camera::new(|_| ()).started();
    camera.drive(400, 2000);
    camera.begin(&summed(0x800).to_be_bytes());
    let saved = camera.graph.nodes[camera.lens].device.checkpoint().unwrap();
    let after = |camera: &mut Camera| {
        camera.wait(300 * TICKS_PER_MS);
        (camera.host.ram[TAKEN as usize..][..4].to_vec(), camera.attention(), camera.ends(), camera.host.now)
    };
    let (host, levels) = (camera.host.clone(), camera.graph.nodes[camera.gpio].device.checkpoint().unwrap());
    let first = after(&mut camera);
    camera.host = host;
    let gpio = camera.gpio;
    camera.graph.nodes[gpio].device.restore_checkpoint(&levels).unwrap();
    let lens = camera.lens;
    camera.graph.nodes[lens].device.restore_checkpoint(&saved).unwrap();
    assert_eq!(after(&mut camera), first);
}
