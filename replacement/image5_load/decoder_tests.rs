use std::collections::BTreeMap;

use super::*;
use engine::{EngineRegister, Register};

const STAGING: u32 = 0x43e4_0000;
const DESTINATION: u32 = 0x00bf_1a00;
const BLOCK: u32 = 0x2_0000;
const IMAGE: ImageExtent = ImageExtent { decoded: 0x4f_1e60, stored: 0x2e_0000 };

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct Job { source: u32, bytes: u32, destination: u32 }

struct Machine {
    header: [u32; 5],
    cells: BTreeMap<usize, u32>,
    engine: BTreeMap<u32, u32>,
    jobs: Vec<Job>,
    attached: Option<Callback>,
    stream: u32,
    /// Decoded bytes the engine reports for each job.
    output: fn(usize) -> u32,
}

impl Bus for Machine {
    fn read(&mut self, register: Register) -> u32 {
        match register {
            Register::Engine(EngineRegister::Reset | EngineRegister::Status) => 1,
            Register::Engine(EngineRegister::OutputCount) => (self.output)(self.jobs.len() - 1),
            other => panic!("read of {other:?}"),
        }
    }
    fn write(&mut self, register: Register, value: u32) {
        let Register::Engine(register) = register else { panic!("write of {register:?}") };
        self.engine.insert(register as u32, value);
        if register == EngineRegister::Start {
            let field = |register: EngineRegister| self.engine[&(register as u32)];
            self.jobs.push(Job { source: field(EngineRegister::Source), bytes: field(EngineRegister::Length) & 0xff_ffff, destination: field(EngineRegister::Destination) });
        }
    }
}

impl Port for Machine {
    fn load<T: Word>(&mut self, cell: Cell<T>) -> T { T::decode(self.cells.get(&cell.offset.0).copied().unwrap_or(0)) }
    fn store<T: Word>(&mut self, cell: Cell<T>, value: T) { self.cells.insert(cell.offset.0, value.encode()); }
    fn word(&mut self, address: Address) -> u32 { self.header[(address.0 - STAGING) as usize / 4] }
    fn byte(&mut self, address: Address) -> u8 { self.word(address) as u8 }
    fn task(&mut self) -> Task { Task(60) }
    fn take(&mut self, resource: Resource, _: Wait) -> ServiceStatus {
        if resource == Resource::Engine { return ServiceStatus(0); }
        if self.stream == 0 { return ServiceStatus(-50); }
        self.stream -= 1;
        ServiceStatus(0)
    }
    fn give(&mut self, resource: Resource) -> ServiceStatus { if resource == Resource::Stream { self.stream += 1; } ServiceStatus(0) }
    fn route(&mut self, _: RouteLevel) -> ServiceStatus { ServiceStatus(0) }
    fn reserve_clock(&mut self) -> ServiceStatus { self.store(CLOCK, Handle(1)); ServiceStatus(0) }
    fn release_clock(&mut self, _: Handle) -> ServiceStatus { ServiceStatus(0) }
    fn attach(&mut self, callback: Callback) -> ServiceStatus { self.attached = Some(callback); self.store(IRQ, Handle(2)); ServiceStatus(0) }
    fn detach(&mut self, _: Handle) -> ServiceStatus { self.attached = None; ServiceStatus(0) }
    fn marker(&mut self, _: Marker) {}
}

fn live() -> Option<RemainingCounts> { RemainingCounts::new(30_000_000) }

fn session(header: [u32; 5], output: fn(usize) -> u32) -> Decoder<Machine> {
    let mut decoder = Decoder::new(Machine { header, cells: BTreeMap::new(), engine: BTreeMap::new(), jobs: Vec::new(), attached: None, stream: 1, output });
    decoder.init(Destination(DESTINATION), Source(STAGING), Budget(Some(&live))).unwrap();
    decoder
}

fn feed(decoder: &mut Decoder<Machine>, loaded: u32) -> Result<(), DecoderFailure> {
    decoder.admit(Bytes(loaded), IMAGE)?;
    decoder.feed(Bytes(loaded), Budget(Some(&live)))
}

/// The engine finishes its job and raises its interrupt.
fn interrupt(decoder: &mut Decoder<Machine>) -> Result<(), DecoderFailure> {
    match decoder.port.attached.expect("no job is running") { Callback::Progress => decoder.progress(), Callback::Final => decoder.complete() }
}

fn header(length: u32, page: u32) -> [u32; 5] { [IMAGE.decoded, length, length.div_ceil(0x4000), page, 4] }

#[test]
fn a_damaged_header_starts_no_job() {
    let good = header(0x2c_6567, 0x4000);
    let with = |index: usize, value: u32| { let mut words = good; words[index] = value; words };
    let lengths = (0..=20).chain([IMAGE.stored + 1, u32::MAX]).map(|length| with(1, length));
    let pages = [0, 20, BLOCK + 1, u32::MAX].map(|page| with(3, page));
    let sizes = [0, IMAGE.decoded - 1, IMAGE.decoded + 1].map(|decoded| with(0, decoded));
    for words in lengths.chain(pages).chain(sizes) {
        let mut decoder = session(words, |_| 0);
        assert!(matches!(feed(&mut decoder, BLOCK), Err(DecoderFailure::Malformed)), "{words:x?}");
        assert_eq!(decoder.port.jobs, [], "{words:x?}");
    }
}

/// Decodes a whole record, with `busy` blocks loaded during each job.
fn decode(length: u32, busy: u32, output: fn(usize) -> u32) -> (Result<(), DecoderFailure>, Vec<Job>) {
    let mut decoder = session(header(length, 0x4000), output);
    let mut loaded = 0;
    while loaded < IMAGE.stored {
        for _ in 0..busy {
            loaded = (loaded + BLOCK).min(IMAGE.stored);
            feed(&mut decoder, loaded).unwrap();
        }
        if decoder.port.attached.is_some() && loaded < IMAGE.stored { interrupt(&mut decoder).unwrap(); }
    }
    while decoder.port.attached.is_some() {
        if let Err(error) = interrupt(&mut decoder) { return (Err(error), decoder.port.jobs); }
    }
    (decoder.finish(Budget(Some(&live))), decoder.port.jobs)
}

#[test]
fn a_backlog_is_split_into_jobs_the_length_field_holds() {
    const LENGTH: u32 = 0x2c_6567;
    for busy in [1, 2, 4, 5, 9, 23] {
        let (_, jobs) = decode(LENGTH, busy, |_| 0x1000);
        let mut next = STAGING + 20;
        for (index, job) in jobs.iter().enumerate() {
            assert_eq!(job.source, next, "{busy} blocks, job {index}");
            assert!(job.bytes > 0 && job.bytes <= 0x7_ffff, "{busy} blocks, job {index}: {:#x}", job.bytes);
            assert_eq!(job.destination & !0x4000_0000, DESTINATION + 0x1000 * index as u32);
            next += job.bytes;
            assert!(next == STAGING + LENGTH || (next - STAGING) % 0x4000 == 0, "{busy} blocks, job {index} splits a page");
        }
        assert_eq!(next, STAGING + LENGTH, "{busy} blocks");
    }
}

#[test]
fn only_the_whole_image_is_reported_loaded() {
    assert!(matches!(decode(0x2c_6567, 23, |job| if job == 6 { 0xd_1e60 } else { 0xb_0000 }), (Ok(()), jobs) if jobs.len() == 7));
    assert!(matches!(decode(0x2c_6567, 23, |job| if job == 6 { 0xd_1e5c } else { 0xb_0000 }), (Err(DecoderFailure::Malformed), _)));
    let (result, jobs) = decode(0x2c_6567, 23, |_| 0x28_0000);
    assert!(matches!(result, Err(DecoderFailure::Malformed)));
    assert_eq!(jobs.len(), 2, "the overrun stops at the job that shows it");
}
