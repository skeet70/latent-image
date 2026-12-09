use super::*;
use std::sync::atomic::AtomicBool;
use std::sync::Arc;

fn record(clock: u32, site: u16, kind: Kind, context: u8, a: u32) -> Record {
    Record { clock, site, kind: kind as u8, context, words: [a, check(clock, site, kind as u8, context, a)] }
}

/// Word 1 of a test record, a function of every other field, so a torn record fails it.
fn check(clock: u32, site: u16, kind: u8, context: u8, a: u32) -> u32 {
    let mut h = 0x9e37_79b9u32;
    for v in [clock, site as u32, kind as u32, context as u32, a] {
        h = (h ^ v).wrapping_mul(0x85eb_ca6b).rotate_left(13);
    }
    h
}

fn entries<const K: usize, const W: usize, const C: usize>(trace: &Trace<K, W, C>, core: usize) -> Vec<Entry> {
    let mut out = Vec::new();
    trace.read(core, |entry| out.push(entry));
    out
}

#[test]
fn concurrent_writers_never_tear_a_record_the_reader_accepts() {
    // Small rings so the wrapping ring laps constantly; two writers per core contend for it.
    let trace: Arc<Trace<32, 16, 8>> = Arc::new(Trace::new());
    let stop = Arc::new(AtomicBool::new(false));
    const WRITES: u32 = 60_000;
    let writers: Vec<_> = (0..4u32)
        .map(|thread| {
            let trace = trace.clone();
            std::thread::spawn(move || {
                let mut placed = [0u32; 4];
                for seq in 0..WRITES {
                    let kind = Kind::from_byte((seq % 11 + 1) as u8).unwrap();
                    let r = record(seq.wrapping_mul(7) ^ thread, (seq & 0xffff) as u16, kind, thread as u8 + 1, thread << 24 | seq);
                    match trace.write(thread as usize % CORES, r) {
                        Placement::KeepFirst(_) => placed[0] += 1,
                        Placement::Wrapping(_) => placed[1] += 1,
                        Placement::Contended => placed[2] += 1,
                        Placement::Lost => placed[3] += 1,
                    }
                }
                placed
            })
        })
        .collect();
    let reader = {
        let trace = trace.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut accepted = 0u64;
            loop {
                let done = stop.load(Ordering::Relaxed);
                for core in 0..CORES {
                    let mut last_wrapping = None;
                    trace.read(core, |entry| {
                        let r = entry.record;
                        assert_eq!(r.words[1], check(r.clock, r.site, r.kind, r.context, r.words[0]), "torn record {entry:?}");
                        assert!(Kind::from_byte(r.kind).is_some());
                        if entry.ring == Ring::Wrapping {
                            assert!(last_wrapping.map_or(true, |last| entry.index > last));
                            last_wrapping = Some(entry.index);
                        }
                        accepted += 1;
                    });
                }
                if done {
                    break accepted;
                }
            }
        })
    };
    let placed: Vec<[u32; 4]> = writers.into_iter().map(|w| w.join().unwrap()).collect();
    stop.store(true, Ordering::Relaxed);
    assert!(reader.join().unwrap() > 0);
    for core in 0..CORES {
        let status = &trace.status[core];
        let ours = placed.iter().enumerate().filter(|(t, _)| t % CORES == core).map(|(_, p)| *p);
        let sum = ours.fold([0u32; 4], |a, p| [a[0] + p[0], a[1] + p[1], a[2] + p[2], a[3] + p[3]]);
        assert_eq!(sum.iter().sum::<u32>(), 2 * WRITES);
        assert_eq!(sum[0], 32);
        assert_eq!(status.wrap_written.load(Ordering::Relaxed), sum[1]);
        // Increments of these two may themselves exhaust their exclusive attempts.
        assert!(status.wrap_contended.load(Ordering::Relaxed) <= sum[2]);
        assert!(status.claim_lost.load(Ordering::Relaxed) <= sum[3]);
        // Quiescent: every keep-first slot and the newest 16 wrapping records read back.
        let read = entries(&*trace, core);
        assert_eq!(read.iter().filter(|e| e.ring == Ring::KeepFirst).count(), 32);
        assert_eq!(read.iter().filter(|e| e.ring == Ring::Wrapping).count(), sum[1].min(16) as usize);
    }
}

#[test]
fn keep_first_stops_when_full_and_counts_the_diverted_records() {
    let trace: Trace<4, 4, 8> = Trace::new();
    let placements: Vec<_> = (0..6).map(|i| trace.write(0, record(i, 1, Kind::PeerPost, 3, i))).collect();
    assert_eq!(placements[..4], [0, 1, 2, 3].map(Placement::KeepFirst));
    assert_eq!(placements[4..], [Placement::Wrapping(0), Placement::Wrapping(1)]);
    assert_eq!(trace.status[0].keep_dropped.load(Ordering::Relaxed), 2);
    let read = entries(&trace, 0);
    let keep: Vec<u32> = read.iter().filter(|e| e.ring == Ring::KeepFirst).map(|e| e.record.words[0]).collect();
    assert_eq!(keep, [0, 1, 2, 3]);
    assert!(entries(&trace, 1).is_empty());
}

#[test]
fn the_wrapping_ring_keeps_the_newest_records_in_order() {
    let trace: Trace<2, 4, 8> = Trace::new();
    for i in 0..13 {
        trace.write(1, record(i, 2, Kind::RetainedEnter, 0x81, i));
    }
    let wrapping: Vec<(u32, u32)> =
        entries(&trace, 1).into_iter().filter(|e| e.ring == Ring::Wrapping).map(|e| (e.index, e.record.words[0])).collect();
    assert_eq!(wrapping, [(7, 9), (8, 10), (9, 11), (10, 12)]);
}

#[test]
fn a_wrapping_slot_written_during_the_read_is_dropped() {
    // Eight records written before the copies; a write that may have begun by their end reaches
    // index `reached - 1`, whose slot then no longer holds the older record.
    assert_eq!(wrapping_accepted(8, 8, 4), 4..8);
    assert_eq!(wrapping_accepted(8, 9, 4), 5..8);
    assert_eq!(wrapping_accepted(8, 12, 4), 8..8);
    assert_eq!(wrapping_accepted(2, 2, 4), 0..2);
}

#[test]
fn an_in_flight_wrapping_write_is_not_accepted() {
    let trace: Trace<1, 4, 8> = Trace::new();
    for i in 0..6 {
        trace.write(0, record(i, 2, Kind::Halt, 1, i));
    }
    // Wrapping indices 0..=4 hold records 1..=5. A writer of index 5 holds the ring and has stored a word
    // into slot 1, whose kind still names index 1: only the held flag tells the reader.
    trace.status[0].wrap_active.store(1, Ordering::Relaxed);
    trace.cores[0].wrap[5 % 4].words[0].store(0xdead, Ordering::Relaxed);
    let wrapping: Vec<u32> = entries(&trace, 0).into_iter().filter(|e| e.ring == Ring::Wrapping).map(|e| e.index).collect();
    assert_eq!(wrapping, [2, 3, 4]);
    trace.status[0].wrap_active.store(0, Ordering::Relaxed);
    trace.cores[0].wrap[5 % 4].words[0].store(2, Ordering::Relaxed);
    let wrapping: Vec<u32> = entries(&trace, 0).into_iter().filter(|e| e.ring == Ring::Wrapping).map(|e| e.index).collect();
    assert_eq!(wrapping, [1, 2, 3, 4]);
}

#[test]
fn a_nested_writer_finding_the_wrapping_ring_held_drops_and_counts() {
    let trace: Trace<1, 4, 8> = Trace::new();
    trace.write(0, record(0, 1, Kind::Halt, 1, 0));
    trace.status[0].wrap_active.store(1, Ordering::Relaxed);
    assert_eq!(trace.write(0, record(1, 1, Kind::Halt, 1, 1)), Placement::Contended);
    assert_eq!(trace.status[0].wrap_contended.load(Ordering::Relaxed), 1);
}

#[test]
fn counters_saturate_and_stay_per_core() {
    let trace: Trace<1, 1, 8> = Trace::new();
    trace.cores[0].counters[3].store(u32::MAX - 2, Ordering::Relaxed);
    for _ in 0..5 {
        trace.count(0, 3);
    }
    trace.count(1, 3);
    trace.count(0, 8);
    assert_eq!(trace.counter(0, 3), Some(u32::MAX));
    assert_eq!(trace.counter(1, 3), Some(1));
    assert_eq!(trace.counter(0, 8), None);
    assert_eq!(trace.status[0].counter_lost.load(Ordering::Relaxed), 0);
}

#[test]
fn counter_indices_follow_the_published_table() {
    assert_eq!(service_counter(0, 0), Some(0));
    assert_eq!(service_counter(1, 176), Some(368));
    assert_eq!(service_counter(1, 192), None);
    assert_eq!(owned_counter(0), Some(384));
    assert_eq!(owned_counter(127), Some(511));
    assert_eq!(owned_counter(128), None);
}

#[test]
fn panic_fills_the_record_magic_last_and_writes_a_panic_record() {
    let trace: Trace<2, 2, 8> = Trace::new();
    trace.panic(1, 77, 43, 0xabc0, 0xabd4, 0x1234);
    let p = &trace.panic[1];
    let words = [&p.magic, &p.count, &p.clock, &p.task, &p.pc, &p.lr, &p.location, &p.core].map(|c| c.load(Ordering::Relaxed));
    assert_eq!(words, [PANIC_MAGIC, 1, 77, 43, 0xabc0, 0xabd4, 0x1234, 1]);
    let read = entries(&trace, 1);
    assert_eq!(read.len(), 1);
    assert_eq!(read[0].record, Record { clock: 77, site: 0, kind: Kind::Panic as u8, context: 43, words: [0xabc0, 0xabd4] });
    assert_eq!(trace.panic[0].magic.load(Ordering::Relaxed), 0);
}

#[test]
fn milestones_set_their_bit_even_when_the_rings_are_full() {
    let trace: Trace<1, 1, 8> = Trace::new();
    trace.write(0, record(0, 1, Kind::Halt, 1, 0));
    trace.status[0].wrap_active.store(1, Ordering::Relaxed);
    assert_eq!(trace.milestone(0, 5, 0, milestone::FIRST_IDLE, 0), Placement::Contended);
    assert_eq!(trace.status[0].milestones.load(Ordering::Relaxed), 1 << milestone::FIRST_IDLE);
}

#[test]
fn the_serialized_bytes_follow_the_structure_layout() {
    use core::mem::{offset_of, size_of};
    type Core = Rings<KEEP_FIRST, WRAPPING, COUNTERS>;
    assert_eq!(
        [offset_of!(Xm1Trace, status), offset_of!(Xm1Trace, panic), offset_of!(Xm1Trace, cores), size_of::<Core>()],
        [STATUS_OFFSET, PANIC_OFFSET, CORE_OFFSET, 0x3000].map(|v| v as usize)
    );
    assert_eq!([offset_of!(Header, halts), offset_of!(Status, pre_init_dropped), size_of::<Status>(), size_of::<PanicRecord>()], [0x44, 0x28, 0x40, 0x20]);
    assert_eq!([offset_of!(Slot, site), offset_of!(Slot, kind), offset_of!(Slot, context), offset_of!(Slot, words), size_of::<Slot>()], [4, 6, 7, 8, 16]);
    assert_eq!([offset_of!(Core, wrap), offset_of!(Core, counters)], [KEEP_FIRST * 16, (KEEP_FIRST + WRAPPING) * 16]);

    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.initialize(&Setup {
        base: 0x00bf_0000,
        build_id: 0x1122_3344,
        clock: ClockProvenance { source: u32::from_le_bytes(*b"TK0W"), hz: 100, modulus: 0 },
        halt_records: &[HaltRecord { address: 0xbdf8c0, bytes: 20 }],
    });
    trace.write(1, record(9, 0x0102, Kind::RetainedEnter, 5, 0x0072_b110));
    trace.count(0, 400);
    trace.panic(1, 3, 7, 0x10, 0x20, 0x30);
    let mut bytes = vec![0u8; XM1_TRACE_BYTES];
    assert_eq!(trace.serialize(&mut bytes), XM1_TRACE_BYTES);
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    assert_eq!([word(0), word(4), word(8), word(12), word(0x34), word(0x38), word(0x3c), word(0x40), word(0x44)], [MAGIC, SCHEMA, 0x6140, 0x00bf_0000, PANIC_OFFSET, CORE_OFFSET, 0x3000, 1, 0xbdf8c0]);
    let core1 = (CORE_OFFSET + 0x3000) as usize;
    assert_eq!((word(core1), word(core1 + 8), bytes[core1 + 6], bytes[core1 + 7]), (9, 0x0072_b110, Kind::RetainedEnter as u8, 5));
    assert_eq!(word(CORE_OFFSET as usize + (KEEP_FIRST + WRAPPING) * 16 + 400 * 4), 1);
    let panic1 = (PANIC_OFFSET + PANIC_STRIDE) as usize;
    assert_eq!([word(panic1), word(panic1 + 16), word(panic1 + 28)], [PANIC_MAGIC, 0x10, 1]);
    assert_eq!(word((STATUS_OFFSET + STATUS_STRIDE) as usize), 2);
}
