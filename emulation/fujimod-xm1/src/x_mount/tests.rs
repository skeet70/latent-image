use super::*;
use crate::machine::TICKS_PER_MS;
use fujimod_emulator_devices::exr2::gpio::{self, Gpio};
use fujimod_emulator_devices::exr2::irq::{Arbitration, InterruptController, Options as ControllerOptions, Wiring};
use fujimod_emulator_devices::test_host::{TestHost, read, write};
use fujimod_emulator_imaging::analysis::ImageLayout;
use fujimod_emulator_imaging::scene::optics::Position;
use fujimod_emulator_imaging::scene::{Frame, FramePixels, ImageFrames, SensorFrames, SensorFramesHandle};
use std::sync::{Arc, Mutex};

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

const PROFILE_PAGES: u16 = 48;
fn data() -> Vec<u8> {
    let mut bytes: Vec<u8> = (0..2 * 0x80 + usize::from(PROFILE_PAGES) * 0x800).map(|index: usize| (index * 7 + index / 256) as u8).collect();
    for (word, number) in bytes[0x100 + 0x530..].chunks_exact_mut(2).zip([255].into_iter().chain((70..=800).step_by(10))) { word.copy_from_slice(&u16::to_le_bytes(number)); }
    bytes
}

/// A camera's registers around the lens, driven as stock drives them.
struct Camera { graph: DeviceGraph, lens: usize, gpio: usize, controller: usize, sensor: SensorFramesHandle, seen: Option<Seen>, host: TestHost, sequence: u32 }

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
        let options: Options = serde_json::from_value(options).unwrap();
        let sensor = Arc::new(Mutex::new(SensorFrames::new(Frame::new(5120, 24, FramePixels::Raw16(vec![0; 5120 * 24])).unwrap())));
        let seen = options.picture.map(|picture| Seen::new(picture, Position::default(), None));
        let live = ImageFrames::new(ImageLayout { width: 2496, height: 24, stride: 4992 }).unwrap();
        let picture = seen.clone().map(|seen| PictureOutput::new(seen, &live, sensor.clone()).unwrap());
        install_with(&mut graph, &mut nodes, options, data(), Board { pads, interrupts: inputs, picture }).unwrap();
        let mut camera = Self { graph, lens: nodes[NAME], gpio, controller, sensor, seen, host: TestHost::new(), sequence: 0 };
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
    assert_eq!(camera.ask(0xc0, 0), PROFILE_PAGES);
}

#[test]
fn pages_come_with_the_number_asked_before_and_their_sum() {
    let mut camera = Camera::new(|_| ()).started();
    camera.ask(0xc0, 0);
    let mut pages = Vec::new();
    for next in (1..PROFILE_PAGES).chain([0xffff, 0xff00]) {
        let mut frame = vec![0; 0x803];
        frame[..2].copy_from_slice(&next.to_be_bytes());
        let page = camera.exchange(&frame);
        assert_eq!(page[..0x802].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte)), page[0x802]);
        pages.push(page);
    }
    assert_eq!(pages.iter().map(|page| u16::from_be_bytes([page[0], page[1]])).collect::<Vec<_>>(), (0..PROFILE_PAGES).chain([0xffff]).collect::<Vec<_>>());
    let profile: Vec<u8> = pages[..PROFILE_PAGES.into()].iter().flat_map(|page| page[2..0x802].to_vec()).collect();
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

fn change(value: Value) -> Change { serde_json::from_value(value).unwrap() }

#[test]
fn one_movement_ends_late_and_the_next_in_its_own_time() {
    let mut camera = Camera::new(|_| ()).started();
    camera.change(change(json!({"next-movement": ["focus", {"ends-after": 3100}]})));
    camera.drive(100, 0x7fff);
    camera.wait(3000 * TICKS_PER_MS);
    assert!(!camera.attention());
    camera.wait(110 * TICKS_PER_MS);
    assert!(camera.attention());
    camera.drive(0, 0x7fff);
    camera.wait(100 * TICKS_PER_MS);
    assert!(camera.attention());
}

#[test]
fn a_lens_falls_silent_halfway_with_the_line_down_or_free_and_a_hung_one_recovers_with_its_supply() {
    for (course, line, recovers) in [("hangs", false, true), ("goes-dead", true, false)] {
        let mut camera = Camera::new(|_| ()).started();
        camera.change(change(json!({"next-movement": ["focus", course]})));
        camera.drive(400, 2000);
        assert_eq!(camera.ask(0x20, 0), 0x4301, "{course}");
        camera.wait(1000 * TICKS_PER_MS);
        assert_eq!((camera.attention(), camera.word(0x800)), (line, u32::MAX), "{course}");
        camera.store(PINS + 0x80, 0xc000_0000);
        camera.sequence = 0;
        let mut camera = camera.started();
        if recovers { assert_eq!(camera.ask(0x20, 0), 0x301); } else { assert_eq!(camera.word(0x800), u32::MAX); }
    }
}

#[test]
fn a_lens_comes_off_in_the_middle_of_an_aperture_movement_only() {
    let mut camera = Camera::new(|_| ()).started();
    camera.change(change(json!({"next-movement": ["aperture", "comes-off"]})));
    camera.drive(100, 0x7fff);
    camera.wait(100 * TICKS_PER_MS);
    assert_eq!(camera.load(PINS + 0x14) & DETECTION_BIT, 0);
    for (id, value) in [(0xa0, 0x8004), (0x61, 0), (0x62, 0x6000)] { camera.ask(id, value); }
    camera.wait(100 * TICKS_PER_MS);
    assert_eq!(camera.load(PINS + 0x14) & DETECTION_BIT, DETECTION_BIT);
}

#[test]
fn an_edge_comes_before_the_order_once() {
    let mut camera = Camera::new(|_| ()).started();
    camera.change(change(json!({"next-movement": ["focus", "edge-before-order"]})));
    let edges = camera.edges();
    for expected in [edges + 2, edges + 2] {
        camera.ask(0xa0, 0x8002);
        camera.wait(TICKS_PER_MS);
        assert_eq!((camera.attention(), camera.edges()), (true, expected));
    }
}

#[test]
fn one_answer_is_wrong_and_the_next_is_right() {
    let reply = |camera: &mut Camera| { camera.round(0x21, 1); camera.round(0, 0) };
    let mut camera = Camera::new(|_| ()).started();
    camera.change(change(json!({"next-answer": "sum"})));
    let (word, _) = reply(&mut camera);
    assert_ne!(word, summed(word));
    camera.sequence = 1;
    let (word, _) = reply(&mut camera);
    assert_eq!((word, word >> 6 & 0x1ff), (summed(word), 0x21));
    let mut camera = Camera::new(|_| ()).started();
    camera.change(change(json!({"next-answer": "command"})));
    let (word, _) = reply(&mut camera);
    assert_eq!((word, word >> 6 & 0x1ff != 0x21), (summed(word), true));
    let mut camera = Camera::new(|_| ()).started();
    camera.change(change(json!({"next-answer": "sequence"})));
    assert_ne!(reply(&mut camera).1 >> 24 & 7, 0);
    for (wrong, place) in [("place-missing", i16::MIN), ("place-outside", 1435)] {
        let mut camera = Camera::new(|_| ()).started();
        camera.drive(100, 0x7fff);
        camera.change(change(json!({"next-answer": wrong})));
        assert_ne!(camera.place(), place);
        camera.wait(100 * TICKS_PER_MS);
        assert_eq!((camera.place(), camera.place()), (place, 100));
    }
}

#[test]
fn an_aperture_order_ends_on_every_lens_and_moves_one_with_stops() {
    for (stops, order, reported) in [(json!([450, 500, 560]), 2, 0x200), (json!([450, 500, 560]), 31 + 1, 0x100), (Value::Null, 2, 0)] {
        let mut camera = Camera::new(|options| options["stops"] = stops.clone()).started();
        for (id, value) in [(0xa0, 0x8004), (0x61, 0), (0x62, 0x6000 | order << 6)] { camera.ask(id, value); }
        assert_eq!((camera.attention(), camera.ask(0x20, 0)), (false, 0x4301), "{stops}");
        camera.wait(100 * TICKS_PER_MS);
        assert_eq!((camera.attention(), camera.ask(0x22, 1), camera.ask(0x20, 0)), (true, reported, 0x301), "{stops}");
    }
}

#[test]
fn a_turned_zoom_ring_shows_in_the_status_until_the_camera_asks() {
    let mut camera = Camera::new(|options| options["focal_lengths"] = json!([280, 350, 500])).started();
    assert_eq!((camera.ask(0x20, 0), camera.ask(0x24, 1)), (0x301, 0));
    camera.change(Change::Zoom(Zoom(2)));
    assert_eq!((camera.ask(0x20, 0), camera.ask(0x24, 1), camera.ask(0x20, 0)), (0x321, 0x200, 0x301));
}

#[test]
fn stops_stand_in_the_profile_where_stock_reads_them() {
    let stops = |numbers: &[u16]| numbers.iter().map(|number| serde_json::from_value(json!(number)).unwrap()).collect::<Vec<FNumber>>();
    let mut lens = LensData::parse(data()).unwrap();
    lens.set_stops(&stops(&[450, 560, 800])).unwrap();
    let pages = lens.profile_pages();
    let byte = |lens: &LensData, key: usize| {
        let (page, offset) = if key < 0x3e_2000 { (usize::from(pages) - 4 + (key - 0x3e_0000) / 0x800, key % 0x800) } else { ((key - 0x3e_2000) / 0x800, key % 0x800) };
        lens.page(wire::Page::Profile, wire::PageHeader(page as u16))[offset]
    };
    let half = |lens: &LensData, key: usize| u16::from_le_bytes([byte(lens, key), byte(lens, key + 1)]);
    assert_eq!([0x3e_0f82, 0x3e_22c8, 0x3e_232d].map(|key| byte(&lens, key)), [3, 0, 2]);
    assert_eq!([0, 1, 2].map(|stop| half(&lens, 0x3f_2400 + 2 * stop)), [4333, 5000, 6000]);
    assert_eq!([0, 1, 2].map(|stop| half(&lens, 0x3e_2530 + 2 * usize::from(byte(&lens, 0x3f_4600 + stop)))), [450, 560, 800]);
    assert!(lens.set_stops(&stops(&[451])).is_err() && lens.set_stops(&[]).is_err());
    let infinity = half(&lens, 0x3e_0317);
    lens.set_focal_lengths(&serde_json::from_value::<Vec<FocalLength>>(json!([280, 500])).unwrap()).unwrap();
    assert_eq!((byte(&lens, 0x3e_0f80), byte(&lens, 0x3e_0002), lens.page(wire::Page::Description, wire::PageHeader(0))[10]), (2, b'Z', b'Z'));
    assert_eq!([0x3e_2134, 0x3e_21fd].map(|key| [half(&lens, key), half(&lens, key + 2)]), [[280, 500], [420, 750]]);
    assert_eq!((half(&lens, 0x3e_0317 + 2), byte(&lens, 0x3e_232d + 1), half(&lens, 0x3f_2400 + 62 + 4)), (infinity, 2, 6000));
}

#[test]
fn samples_and_photo_are_sharp_at_the_declared_place_and_lose_alike_on_both_sides() {
    let mut camera = Camera::new(|options| options["picture"] = json!({"sharp_at": 200, "steps_per_pixel": 8})).started();
    let steepest = |levels: Vec<i32>| levels.windows(2).map(|pair| (pair[1] - pair[0]).abs()).max().unwrap();
    let mut seen = |target: i16| {
        camera.drive(target, 0x7fff);
        camera.wait(200 * TICKS_PER_MS);
        let mut row = vec![0; 2 * 4992];
        camera.seen.as_ref().unwrap().photo(4992, 3264).unwrap().row(1000, &mut row);
        let photo = steepest(row.chunks_exact(4).flat_map(|pixels| [pixels[0].into(), pixels[1].into()]).collect());
        let frame = camera.sensor.lock().unwrap().current.clone();
        let FramePixels::Raw16(samples) = &frame.pixels else { panic!("the sensor has no samples") };
        (photo, steepest(samples[..5120].iter().map(|sample| (sample >> 4).into()).collect()))
    };
    let [far, near, sharp, beyond] = [40, 120, 200, 280].map(|target| seen(target));
    assert_eq!(sharp, (128, 128));
    assert_eq!(near, beyond);
    assert!(far.0 < near.0 && near.0 < sharp.0 && far.1 < near.1 && near.1 < sharp.1, "{far:?} {near:?}");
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
