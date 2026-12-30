//! Synthetic `XM1_TRACE` images for `//replacement/trace:tool-tests`, written by the crate's own host
//! writer. Provenance: the scenario below, nothing captured. `ToolTests.hs` states the same facts.

use std::path::Path;
use xm1_trace::*;

const HALTS: [HaltRecord; 4] = [
    HaltRecord { address: 0x00bd_f8c0, bytes: 20 },
    HaltRecord { address: 0x00bd_f8d4, bytes: 12 },
    HaltRecord { address: 0x00bd_fdd8, bytes: 0x78 },
    HaltRecord { address: 0x00be_6638, bytes: 8 },
];

struct Writer {
    trace: Box<Xm1Trace>,
    clock: u32,
}

impl Writer {
    fn new(now: u32) -> Self {
        let trace = Box::new(Xm1Trace::new());
        trace.initialize(&Setup {
            base: 0x00bf_0000,
            build_id: 0x5ca1_ab1e,
            clock: ClockProvenance { source: u32::from_le_bytes(*b"TK0W"), hz: 100, modulus: 0 },
            now,
            halt_records: &HALTS,
        });
        Self { trace, clock: now }
    }

    fn put(&mut self, core: usize, site: u16, kind: Kind, context: u8, words: [u32; 2]) {
        self.clock += 1;
        self.trace.record(core, Record { clock: self.clock, site, kind: kind as u8, context, words });
    }

    fn call(&mut self, core: usize, site: u16, target: u32, back: u32, result: Option<u32>) {
        self.put(core, site, Kind::RetainedEnter, 43, [target, back]);
        if let Some(result) = result {
            self.put(core, site, Kind::RetainedReturn, 43, [target, result]);
        }
    }

    fn post(&mut self, result: u32) { self.put(0, 0x0201, Kind::PeerPost, 43, [peer_word(0x2b, 50, 0x0110), result]); }

    fn milestone(&mut self, core: usize, id: u32) {
        self.clock += 1;
        self.trace.milestone(core, self.clock, 43, id, 0);
    }

    fn save(&self, path: &Path) {
        let mut bytes = vec![0u8; XM1_TRACE_BYTES];
        assert_eq!(self.trace.serialize(&mut bytes), XM1_TRACE_BYTES);
        std::fs::write(path, bytes).unwrap();
    }
}

fn main() {
    let out = std::env::args().nth(1).expect("output directory");
    let out = Path::new(&out);

    // The emulator's route.
    let mut emulator = Writer::new(1);
    emulator.milestone(0, milestone::BANK_ENTRY);
    emulator.call(0, 0x0101, 0x0004_d39c, 0x00ac_b100, Some(0));
    emulator.post(0);
    emulator.call(0, 0x0102, 0x00f0_1bc8, 0x00ac_b200, Some(1));
    emulator.put(0, 0x0202, Kind::KernelPost, 43, [kernel_post_word(50, 0x0110), 0]);
    emulator.milestone(0, milestone::ROOT_ENABLE);
    emulator.call(1, 0x0101, 0x000d_d39c, 0x00ac_b300, Some(0));
    emulator.milestone(1, milestone::FIRST_IDLE);
    for _ in 0..3 {
        emulator.trace.count(0, direct_call_counter(5).unwrap());
    }
    for _ in 0..10 {
        emulator.trace.count(0, owned_counter(0).unwrap());
    }
    emulator.trace.dispatched(0, CensusSet::SaclacAction, 0, 5);
    emulator.trace.dispatched(0, CensusSet::SaclacAction, 3, 15);
    emulator.trace.dispatched(0, CensusSet::Modal, 0, 3);
    for core in 0..CORES {
        emulator.trace.set_exception_hook(core, 0x0069_cc6c);
    }
    emulator.trace.raise_mark(mark::HANDLER_CORE0, 1000, 20, 0xffc);
    emulator.save(&out.join("fixture-emulator.bin"));

    // The body's run of the same route: the post comes first and answers NoBlock, 0x72b110 is used
    // only here, 0xf01bc8 never returns, a completion times out, the kernel post is missing, service
    // body 9 is counted only here, saclac machine 6's second entry 1 and modal controller 74's
    // action 500 are dispatched only here, a NAND issuer refuses (storage untrusted), core 0
    // panics, and core 1 takes a data abort writing 0x10 from owned code, then a second one.
    let mut body = Writer::new(2);
    body.milestone(0, milestone::BANK_ENTRY);
    body.post(2);
    body.call(0, 0x0101, 0x0004_d39c, 0x00ac_b100, Some(0));
    body.call(0, 0x0103, 0x0072_b110, 0x00ac_b400, Some(0));
    body.call(0, 0x0102, 0x00f0_1bc8, 0x00ac_b200, None);
    body.put(0, 0x0701, Kind::CompletionTimeout, 43, [7, 300]);
    body.milestone(0, milestone::ROOT_ENABLE);
    body.call(1, 0x0101, 0x000d_d39c, 0x00ac_b300, Some(0));
    body.milestone(1, milestone::FIRST_IDLE);
    for _ in 0..3 {
        body.trace.count(0, direct_call_counter(5).unwrap());
    }
    body.trace.count(0, service_counter(9).unwrap());
    for _ in 0..10 {
        body.trace.count(0, owned_counter(0).unwrap());
    }
    body.trace.dispatched(0, CensusSet::SaclacAction, 0, 5);
    body.trace.dispatched(0, CensusSet::SaclacSecond, 6, 1);
    body.trace.dispatched(0, CensusSet::Modal, 74, 500);
    body.clock += 1;
    // A persistence guard that fires in a loop: twelve refusals, each a pair under one budget slot.
    const GUARD: Budgeted = Budgeted::new(0x0385, 32);
    for offset in 0..12 {
        let refusal = |kind: Kind, words| Record { clock: body.clock, site: GUARD.site, kind: kind as u8, context: 43, words };
        body.trace.budgeted(0, GUARD, &[refusal(Kind::RetainedEnter, [0x006e_fbac, 0x00ac_b500]), refusal(Kind::PersistRefused, [persist_word(1, 2, 0, 0x800), offset])]);
    }
    body.clock += 1;
    body.trace.storage_untrusted(0, body.clock, 0x0390, 43, 0x80, 0x0001_2340);
    body.clock += 1;
    body.trace.panic(0, body.clock, 43, 0x00ac_c000, 0x00ac_b204, 0xbeef);
    for core in 0..CORES {
        body.trace.set_exception_hook(core, 0x0069_cc6c);
    }
    for pc in [0x00ac_d000, 0x00ac_d010] {
        body.clock += 1;
        let abort = Exception {
            kind: exception::DATA_ABORT,
            pc,
            lr: 0x00ac_b208,
            sp: 0x00a8_6100,
            spsr: 0x6000_0013,
            fsr: 0x0000_080d,
            far: 0x0000_0010,
            instruction: 0,
            cpsr: 0x6000_01d7,
        };
        body.trace.exception(1, body.clock, context::ABORT, &abort);
    }
    // Core 0's handler stack reached 3,200 B, over the 3,072 B stop; task 43 used 0x900 B and the
    // menu engine 0x180 B.
    body.trace.raise_mark(mark::HANDLER_CORE0, 3200, body.clock, 0xffc);
    body.trace.raise_mark(mark::TASK43, 0x900, body.clock, 0x00a7_1a00);
    body.trace.raise_mark(mark::MENU_ENGINE, 0x180, body.clock, 0x00bd_7408);
    body.put(0, 0x0702, Kind::MmioRead, context::IRQ, [0xffff_0004, 0x11]);
    body.put(0, 0x0702, Kind::MmioWrite, context::IRQ, [0xffff_0004, 0x10]);
    body.save(&out.join("fixture-body.bin"));

    // Core 1 past both rings: the initialisation record and 383 kept, 301 more into a 256-slot ring,
    // so 45 are overwritten.
    let mut overflow = Writer::new(3);
    for index in 0..(KEEP_FIRST as u32 + 300) {
        overflow.put(1, 0x0101, Kind::RetainedEnter, 0x81, [index, 0]);
    }
    overflow.save(&out.join("fixture-overflow.bin"));
}
