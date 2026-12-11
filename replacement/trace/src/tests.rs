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

fn setup() -> Setup<'static> {
    Setup {
        base: 0x00bf_0000,
        build_id: 0x1122_3344,
        clock: ClockProvenance { source: u32::from_le_bytes(*b"TK0W"), hz: 100, modulus: 0 },
        now: 7,
        halt_records: &[HaltRecord { address: 0xbdf8c0, bytes: 20 }],
    }
}

#[test]
fn readers_on_other_cores_never_accept_a_torn_record() {
    // One writer per core, as masking gives on the camera; small rings so the wrapping ring laps
    // constantly while two readers copy both cores.
    let trace: Arc<Trace<32, 16, 8>> = Arc::new(Trace::new());
    let stop = Arc::new(AtomicBool::new(false));
    const WRITES: u32 = 100_000;
    let writers: Vec<_> = (0..CORES as u32)
        .map(|core| {
            let trace = trace.clone();
            std::thread::spawn(move || {
                for seq in 0..WRITES {
                    let kind = Kind::from_byte((seq % 11 + 1) as u8).unwrap();
                    trace.write(core as usize, record(seq.wrapping_mul(7) ^ core, (seq & 0xffff) as u16, kind, core as u8 + 1, core << 24 | seq));
                }
            })
        })
        .collect();
    let readers: Vec<_> = (0..2)
        .map(|_| {
            let trace = trace.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut accepted = 0u64;
                loop {
                    let done = stop.load(Ordering::Relaxed);
                    for core in 0..CORES {
                        let mut last = None;
                        trace.read(core, |entry| {
                            let r = entry.record;
                            assert_eq!(r.words[1], check(r.clock, r.site, r.kind, r.context, r.words[0]), "torn record {entry:?}");
                            assert_eq!(r.words[0] >> 24, core as u32);
                            if entry.ring == Ring::Wrapping {
                                assert!(last.map_or(true, |l| entry.index > l));
                                last = Some(entry.index);
                            }
                            accepted += 1;
                        });
                    }
                    if done {
                        break accepted;
                    }
                }
            })
        })
        .collect();
    writers.into_iter().for_each(|w| w.join().unwrap());
    stop.store(true, Ordering::Relaxed);
    for reader in readers {
        assert!(reader.join().unwrap() > 0);
    }
    for core in 0..CORES {
        let status = &trace.status[core];
        assert_eq!(status.keep_committed.load(Ordering::Relaxed), 32);
        assert_eq!(status.keep_dropped.load(Ordering::Relaxed), WRITES - 32);
        assert_eq!(status.wrap_written.load(Ordering::Relaxed), WRITES - 32);
        let read = entries(&*trace, core);
        let wrapping: Vec<u32> = read.iter().filter(|e| e.ring == Ring::Wrapping).map(|e| e.record.words[0] & 0xff_ffff).collect();
        assert_eq!(read.iter().filter(|e| e.ring == Ring::KeepFirst).count(), 32);
        assert_eq!(wrapping, (WRITES - 16..WRITES).collect::<Vec<_>>());
    }
}

#[test]
fn keep_first_stops_when_full_and_counts_the_diverted_records() {
    let trace: Trace<4, 4, 8> = Trace::new();
    let placements: Vec<_> = (0..6).map(|i| trace.write(0, record(i, 1, Kind::PeerPost, 3, i))).collect();
    assert_eq!(placements[..4], [0, 1, 2, 3].map(Placement::KeepFirst));
    assert_eq!(placements[4..], [Placement::Wrapping(0), Placement::Wrapping(1)]);
    assert_eq!(trace.status[0].keep_dropped.load(Ordering::Relaxed), 2);
    let keep: Vec<u32> = entries(&trace, 0).iter().filter(|e| e.ring == Ring::KeepFirst).map(|e| e.record.words[0]).collect();
    assert_eq!(keep, [0, 1, 2, 3]);
    assert!(entries(&trace, 1).is_empty());
}

#[test]
fn a_keep_first_slot_above_the_committed_count_is_not_accepted() {
    let trace: Trace<4, 4, 8> = Trace::new();
    trace.write(0, record(0, 1, Kind::Halt, 1, 0));
    trace.write(0, record(1, 1, Kind::Halt, 1, 1));
    // The second write as another core sees it mid-way: claimed, kind stored, count not yet raised.
    trace.status[0].keep_committed.store(1, Ordering::Relaxed);
    assert_eq!(entries(&trace, 0).iter().map(|e| e.index).collect::<Vec<_>>(), [0]);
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
    // Wrapping indices 0..=4 hold records 1..=5. A writer of index 5 has raised `wrap_active` and
    // stored a word into slot 1, whose kind still names index 1: only the flag tells the reader.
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
}

#[test]
fn counter_indices_follow_the_published_table() {
    assert_eq!((direct_call_counter(0), direct_call_counter(142), direct_call_counter(192)), (Some(0), Some(142), None));
    assert_eq!((service_counter(0), service_counter(191), service_counter(192)), (Some(192), Some(383), None));
    assert_eq!((owned_counter(0), owned_counter(127), owned_counter(128)), (Some(384), Some(511), None));
}

#[test]
fn counts_made_before_initialisation_survive_it() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.count(1, 7);
    trace.count(0, 200);
    trace.initialize(&setup());
    assert_eq!((trace.counter(1, 7), trace.counter(0, 200)), (Some(1), Some(1)));
}

#[test]
fn initialisation_leaves_one_record_in_each_core_ring() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.write(0, record(1, 9, Kind::Halt, 1, 0));
    trace.initialize(&setup());
    let first = |core| entries(&*trace, core).iter().map(|e| (e.record.kind, e.record.words)).collect::<Vec<_>>();
    assert_eq!(first(0), [(Kind::Halt as u8, [0, check(1, 9, Kind::Halt as u8, 1, 0)]), (Kind::Milestone as u8, [milestone::TRACE_INIT, 0])]);
    assert_eq!(first(1), [(Kind::Milestone as u8, [milestone::TRACE_INIT, 1])]);
    assert_eq!(trace.status[1].milestones.load(Ordering::Relaxed), 1);
}

#[test]
fn panic_fills_the_record_magic_last_and_writes_no_ring_record() {
    let trace: Trace<2, 2, 8> = Trace::new();
    trace.panic(1, 77, 43, 0xabc0, 0xabd4, 0x1234);
    let p = &trace.panic[1];
    let words = [&p.magic, &p.count, &p.clock, &p.task, &p.pc, &p.lr, &p.location, &p.core].map(|c| c.load(Ordering::Relaxed));
    assert_eq!(words, [PANIC_MAGIC, 1, 77, 43, 0xabc0, 0xabd4, 0x1234, 1]);
    assert!(entries(&trace, 1).is_empty());
    assert_eq!((trace.status[1].panics.load(Ordering::Relaxed), trace.panic[0].magic.load(Ordering::Relaxed)), (1, 0));
}

#[test]
fn the_first_panic_stays_and_later_ones_count_with_the_next_eight_in_the_ring() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.initialize(&setup());
    assert_eq!(trace.panic(0, 100, 43, 0xac_c000, 0xac_b204, 0xbeef), None);
    let placed: Vec<bool> = (1..=11).map(|i| trace.panic(0, 100 + i, 44, 0xac_d000 + i, 0xac_b300, 0xfeed).is_some()).collect();
    assert_eq!(placed, [[true; 8].as_slice(), &[false; 3]].concat());
    assert_eq!(trace.panic_record(0), (12, Some((100, 43, 0xac_c000, 0xac_b204, 0xbeef))));
    assert_eq!(trace.status[0].panics.load(Ordering::Relaxed), 12);
    let rings: Vec<(u8, u8, u32)> =
        entries(&trace, 0).into_iter().filter(|e| e.record.kind == Kind::Panic as u8).map(|e| (e.record.context, e.record.site as u8, e.record.words[0])).collect();
    assert_eq!(rings, (1..=8).map(|i| (44, 0, 0xac_d000 + i)).collect::<Vec<_>>());
    assert_eq!(trace.panic_record(1), (0, None));
    // Before the header exists, later panics still count but write no ring record.
    let early: Trace<2, 2, 8> = Trace::new();
    early.panic(1, 1, 43, 0x10, 0x20, 0x30);
    assert_eq!(early.panic(1, 2, 43, 0x11, 0x21, 0x31), None);
    assert_eq!(early.panic_record(1), (2, Some((1, 43, 0x10, 0x20, 0x30))));
}

#[test]
fn the_serialized_bytes_follow_the_structure_layout() {
    use core::mem::{offset_of, size_of};
    type Core = Rings<KEEP_FIRST, WRAPPING, COUNTERS>;
    assert_eq!(
        [offset_of!(Xm1Trace, status), offset_of!(Xm1Trace, panic), offset_of!(Xm1Trace, cores), size_of::<Core>()],
        [STATUS_OFFSET, PANIC_OFFSET, CORE_OFFSET, 0x3000].map(|v| v as usize)
    );
    assert_eq!(
        [offset_of!(Header, halts), offset_of!(Status, pre_init_dropped), offset_of!(Status, unmasked_calls), size_of::<Status>(), size_of::<PanicRecord>()],
        [0x44, 0x1c, 0x20, 0x40, 0x20]
    );
    assert_eq!([offset_of!(Slot, site), offset_of!(Slot, kind), offset_of!(Slot, context), offset_of!(Slot, words), size_of::<Slot>()], [4, 6, 7, 8, 16]);
    assert_eq!([offset_of!(Core, wrap), offset_of!(Core, counters)], [KEEP_FIRST * 16, (KEEP_FIRST + WRAPPING) * 16]);
    assert_eq!([COUNTER_OFFSET, CORE_STRIDE], [offset_of!(Core, counters) as u32, size_of::<Core>() as u32]);
    assert_eq!([offset_of!(Header, init_clock), offset_of!(Header, census_offset), offset_of!(Xm1Trace, census)], [0x74, 0x78, CENSUS_OFFSET as usize]);
    assert_eq!((CENSUS_WORDS, size_of::<Xm1Trace>(), offset_of!(Status, rejected), COUNTER_OFFSET), (222, 0x6f00, 0x24, 0x2800));
    assert_eq!([offset_of!(Xm1Trace, exception), offset_of!(ExceptionRecord, hook), size_of::<ExceptionRecord>()], [0x6830, 0x30, 0x40]);
    assert_eq!([offset_of!(Xm1Trace, marks), size_of::<StackMark>()], [0x68b0, 0x10]);
    assert_eq!(
        [offset_of!(Status, refusal_committed), offset_of!(Xm1Trace, refusal_claimed), offset_of!(Xm1Trace, refusal_dropped), offset_of!(Xm1Trace, refusals), REFUSAL_STRIDE as usize],
        [0x3c, 0x68f0, 0x68f8, 0x6900, 0x300]
    );

    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.initialize(&setup());
    trace.write(1, record(9, 0x0102, Kind::RetainedEnter, 5, 0x0072_b110));
    trace.count(0, 400);
    trace.panic(1, 3, 7, 0x10, 0x20, 0x30);
    trace.raise_mark(mark::HANDLER_CORE1, 300, 9, 0xffc);
    trace.note_unmasked(1);
    trace.note_unmasked(1);
    trace.dispatched(1, CensusSet::SaclacAction, 0, 0);
    trace.dispatched(1, CensusSet::Modal, 173, 14);
    trace.dispatched(1, CensusSet::Modal, 173, 15);
    trace.exception(1, 11, context::ABORT, &Exception { kind: exception::DATA_ABORT, pc: 0xac2000, fsr: 0x805, far: 0x4, ..Exception::default() });
    trace.record(1, record(12, 0x0396, Kind::Halt, 43, 0x55));
    trace.set_exception_hook(1, 0x0069_cc6c);
    let mut bytes = vec![0u8; XM1_TRACE_BYTES];
    assert_eq!(trace.serialize(&mut bytes), XM1_TRACE_BYTES);
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    assert_eq!([word(0), word(4), word(8), word(12), word(0x34), word(0x38), word(0x3c), word(0x40), word(0x44)], [MAGIC, SCHEMA, 0x6f00, 0x00bf_0000, PANIC_OFFSET, CORE_OFFSET, 0x3000, 1, 0xbdf8c0]);
    let refusal1 = (REFUSAL_OFFSET + REFUSAL_STRIDE) as usize;
    assert_eq!((word(refusal1), bytes[refusal1 + 6], word(refusal1 + 8)), (11, Kind::Exception as u8, 0xac2000));
    assert_eq!((word(refusal1 + 16), u16::from_le_bytes([bytes[refusal1 + 20], bytes[refusal1 + 21]]), bytes[refusal1 + 22], word(refusal1 + 24)), (12, 0x0396, Kind::Halt as u8, 0x55));
    assert_eq!([word(STATUS_OFFSET as usize + 0x3c), word((STATUS_OFFSET + STATUS_STRIDE) as usize + 0x3c), word(0x68f4), word(0x68fc)], [0, 2, 2, 0]);
    let mark1 = (MARKS_OFFSET + MARK_STRIDE) as usize;
    assert_eq!([word(mark1), word(mark1 + 4), word(mark1 + 8), word(mark1 + 12)], [300, 1, 9, 0xffc]);
    let exception1 = (EXCEPTION_OFFSET + EXCEPTION_STRIDE) as usize;
    assert_eq!(
        [word(exception1), word(exception1 + 4), word(exception1 + 8), word(exception1 + 12), word(exception1 + 16), word(exception1 + 0x20), word(exception1 + 0x24), word(exception1 + 0x30), word(exception1 + 0x3c)],
        [EXCEPTION_MAGIC, 1, 11, exception::DATA_ABORT, 0xac2000, 0x805, 4, 0x0069_cc6c, 1]
    );
    assert_eq!(word(EXCEPTION_OFFSET as usize), 0);
    assert_eq!([word(0x78), word(0x7c)], [CENSUS_OFFSET, CENSUS_BITS as u32]);
    let census1 = CENSUS_OFFSET as usize + CENSUS_WORDS * 4;
    assert_eq!([word(census1), word(census1 + 4 * 221)], [1, 1 << 31]);
    let slot1 = (CORE_OFFSET + CORE_STRIDE) as usize + 16;
    assert_eq!((word(slot1), word(slot1 + 8), bytes[slot1 + 6], bytes[slot1 + 7]), (9, 0x0072_b110, Kind::RetainedEnter as u8, 5));
    assert_eq!(word(CORE_OFFSET as usize + (KEEP_FIRST + WRAPPING) * 16 + 400 * 4), 1);
    let panic1 = (PANIC_OFFSET + PANIC_STRIDE) as usize;
    assert_eq!([word(panic1), word(panic1 + 16), word(panic1 + 28)], [PANIC_MAGIC, 0x10, 1]);
    let status1 = (STATUS_OFFSET + STATUS_STRIDE) as usize;
    assert_eq!([word(status1), word(status1 + 4), word(status1 + 0x14), word(status1 + 0x18), word(status1 + 0x20), word(status1 + 0x24)], [4, 4, 1, 1, 2, 1]);
    assert_eq!((trace.unmasked_calls(0), trace.unmasked_calls(1)), (0, 2));
}

#[test]
fn census_bits_follow_the_published_numbering() {
    assert_eq!(
        [census_bit(CensusSet::SaclacAction, 0, 5), census_bit(CensusSet::SaclacAction, 3, 15), census_bit(CensusSet::SaclacAction, 36, 7)],
        [Some(5), Some(100), Some(886)]
    );
    assert_eq!([census_bit(CensusSet::SaclacSecond, 6, 1), census_bit(CensusSet::SaclacSecond, 36, 1)], [Some(900), Some(960)]);
    assert_eq!([census_bit(CensusSet::Modal, 0, 0), census_bit(CensusSet::Modal, 74, 500), census_bit(CensusSet::Modal, 173, 14)], [Some(961), Some(3728), Some(7103)]);
    assert_eq!(
        [census_bit(CensusSet::SaclacAction, 0, 46), census_bit(CensusSet::SaclacSecond, 0, 2), census_bit(CensusSet::Modal, 74, 501), census_bit(CensusSet::Modal, 174, 0)],
        [None; 4]
    );
}

#[test]
fn the_census_sets_bits_per_core_and_counts_refusals() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.dispatched(0, CensusSet::SaclacAction, 1, 7);
    trace.dispatched(0, CensusSet::SaclacAction, 1, 7);
    trace.dispatched(1, CensusSet::Modal, 2, 5);
    trace.dispatched(0, CensusSet::Modal, 2, 6);
    assert!(trace.censused(0, 53) && !trace.censused(1, 53) && trace.censused(1, 961 + 111 + 5) && !trace.censused(0, 961 + 111 + 5));
    assert_eq!(trace.census[0].iter().map(|w| w.load(Ordering::Relaxed).count_ones()).sum::<u32>(), 1);
    assert_eq!((trace.rejected(0), trace.rejected(1)), (1, 0));
}

#[test]
fn out_of_range_arguments_are_dropped_and_counted_never_a_panic() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.initialize(&setup());
    // Machine and controller ids past every table, and entries past a table's count.
    for (set, table, index) in [
        (CensusSet::SaclacAction, 37, 0),
        (CensusSet::SaclacAction, u16::MAX, u16::MAX),
        (CensusSet::SaclacSecond, 37, 0),
        (CensusSet::SaclacSecond, 0, 2),
        (CensusSet::Modal, 174, 0),
        (CensusSet::Modal, 0, 106),
    ] {
        trace.dispatched(0, set, table, index);
    }
    assert_eq!(trace.census[0].iter().map(|w| w.load(Ordering::Relaxed)).sum::<u32>(), 0);
    // A counter index past the table, and record kinds 0 and 14.
    trace.count(0, COUNTERS as u16);
    trace.count(0, u16::MAX);
    let before = entries(&trace, 0).len();
    assert_eq!(trace.record(0, Record { clock: 1, site: 1, kind: 0, context: 43, words: [0, 0] }), None);
    assert_eq!(trace.record(0, Record { clock: 2, site: 1, kind: 14, context: 43, words: [0, 0] }), None);
    assert_eq!(entries(&trace, 0).len(), before);
    assert_eq!((trace.rejected(0), trace.rejected(1)), (10, 0));
    // In range, all still land.
    trace.dispatched(0, CensusSet::Modal, 173, 14);
    trace.count(0, (COUNTERS - 1) as u16);
    assert!(trace.record(0, record(3, 1, Kind::PeerPost, 43, 0)).is_some());
    assert!(trace.censused(0, CENSUS_BITS - 1) && trace.counter(0, (COUNTERS - 1) as u16) == Some(1) && trace.rejected(0) == 10);
}

#[test]
fn storage_untrusted_keeps_the_first_refusal_and_records_each() {
    use core::mem::offset_of;
    assert_eq!([offset_of!(Status, storage_untrusted), offset_of!(Status, storage_clock)], [0x28, 0x38]);
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.initialize(&setup());
    trace.storage_untrusted(1, 40, 0x0390, 0x81, 0x80, 0x1234);
    trace.storage_untrusted(1, 41, 0x0391, 0x81, 0x60, 0x5678);
    let status = &trace.status[1];
    assert_eq!(
        [status.storage_untrusted.load(Ordering::Relaxed), status.storage_site.load(Ordering::Relaxed), status.storage_command.load(Ordering::Relaxed), status.storage_detail.load(Ordering::Relaxed), status.storage_clock.load(Ordering::Relaxed)],
        [2, 0x0390, 0x80, 0x1234, 40]
    );
    assert_eq!(trace.storage_untrusted_count(0), 0);
    let kinds: Vec<(u8, u16)> = entries(&trace, 1).into_iter().map(|e| (e.record.kind, e.record.site)).collect();
    assert_eq!(&kinds[1..], [(Kind::StorageUntrusted as u8, 0x0390), (Kind::StorageUntrusted as u8, 0x0391)]);
}

#[test]
fn a_budgeted_site_rings_its_first_eight_records_per_core_and_counts_every_one() {
    const REFUSAL: Budgeted = Budgeted::new(0x0390, 32);
    const GUARD: Budgeted = Budgeted::new(0x0391, 33);
    assert_eq!((REFUSAL.counter(), GUARD.counter()), (OWNED_BASE + 32, OWNED_BASE + 33));
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    let placed: Vec<bool> =
        (0..12).map(|i| trace.budgeted(0, REFUSAL, &[record(i, REFUSAL.site, Kind::PersistRefused, 43, i)]).is_some()).collect();
    assert_eq!(placed, [[true; 8].as_slice(), &[false; 4]].concat());
    trace.budgeted(0, GUARD, &[record(20, GUARD.site, Kind::Halt, 43, 1)]);
    trace.budgeted(1, REFUSAL, &[record(21, REFUSAL.site, Kind::PersistRefused, 43, 99)]);
    assert_eq!(
        [trace.counter(0, REFUSAL.counter()), trace.counter(0, GUARD.counter()), trace.counter(1, REFUSAL.counter())],
        [Some(12), Some(1), Some(1)]
    );
    let sites: Vec<(u16, u32)> = entries(&trace, 0).into_iter().map(|e| (e.record.site, e.record.words[0])).collect();
    assert_eq!(sites, (0..8).map(|i| (0x0390, i)).chain([(0x0391, 1)]).collect::<Vec<_>>());
}

#[test]
fn a_budgeted_pair_takes_one_slot_and_one_count() {
    const REFUSAL: Budgeted = Budgeted::new(0x0390, 40);
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    for i in 0..10 {
        let pair = [record(i, REFUSAL.site, Kind::RetainedEnter, 43, 0x6efbac), record(i, REFUSAL.site, Kind::PersistRefused, 43, i)];
        trace.budgeted(0, REFUSAL, &pair);
    }
    let kinds: Vec<u8> = entries(&trace, 0).into_iter().map(|e| e.record.kind).collect();
    assert_eq!((kinds.len(), trace.counter(0, REFUSAL.counter())), (16, Some(10)));
    assert!(kinds.chunks(2).all(|pair| pair == [Kind::RetainedEnter as u8, Kind::PersistRefused as u8]));
}

#[test]
fn storage_untrusted_rings_only_its_budget() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    let placed = (0..10).filter(|&i| trace.storage_untrusted(0, i, 0x0390, 0x81, 0x80, i).is_some()).count();
    assert_eq!((placed, trace.storage_untrusted_count(0)), (SITE_BUDGET as usize, 10));
}

#[test]
fn routine_records_never_crowd_out_the_guards_refusals() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.initialize(&setup());
    // The funnel's routine records fill both rings many times over.
    for i in 0..50_000u32 {
        let (site, kind) = if i % 2 == 0 { (0x0181, Kind::RetainedEnter) } else { (0x0183, Kind::RetainedReturn) };
        trace.record(0, record(i, site, kind, 43, i));
    }
    // Issuer guards 0x0390..=0x0394 refuse as the persistence guard does (a pair, then storage
    // untrusted at the same site); the charger guard 0x0396 refuses with a pair only. Ten rounds.
    let guards: Vec<(Budgeted, bool)> =
        (0..5).map(|i| (Budgeted::new(0x0390 + i, 44 + i), true)).chain([(Budgeted::new(0x0396, 50), false)]).collect();
    for round in 0..10u32 {
        for &(guard, issuer) in &guards {
            let clock = 100_000 + round;
            let refusal = |kind: Kind, words| Record { clock, site: guard.site, kind: kind as u8, context: 43, words };
            trace.budgeted(0, guard, &[refusal(Kind::RetainedEnter, [0x006e_fbac, 0x00ac_b500]), refusal(Kind::PersistRefused, [persist_word(1, 15, 3, 2), round])]);
            if issuer {
                trace.storage_untrusted(0, clock, guard.site, 43, 0x80, round);
            }
        }
    }
    let mut kept: Vec<Record> = Vec::new();
    trace.read_refusals(0, |_, record| kept.push(record));
    for &(guard, issuer) in &guards {
        assert_eq!(trace.counter(0, guard.counter()), Some(10));
        let own: Vec<(u8, u32)> = kept.iter().filter(|r| r.site == guard.site).map(|r| (r.kind, r.clock - 100_000)).collect();
        let (enter, refused, storage) = (Kind::RetainedEnter as u8, Kind::PersistRefused as u8, Kind::StorageUntrusted as u8);
        let first_four = if issuer { [(enter, 0), (refused, 0), (storage, 0), (enter, 1)] } else { [(enter, 0), (refused, 0), (enter, 1), (refused, 1)] };
        assert_eq!(own, first_four, "site {:#06x}", guard.site);
    }
    assert_eq!(trace.refusal_counts(0), (24, 0));
    assert_eq!(trace.storage_untrusted_count(0), 50);
    assert!(entries(&trace, 0).iter().all(|e| e.ring == Ring::Wrapping || !refusal_class(e.record.kind)));
}

#[test]
fn the_refusal_area_keeps_four_records_per_site_and_counts_what_finds_it_full() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    // Thirteen halt sites, five halts each: twelve sites fill the 48 slots and their fifth halts are
    // past budget, not dropped; the thirteenth site holds nothing, so all five of its are dropped.
    for site in 0..13u16 {
        for i in 0..5 {
            trace.record(1, record(i, 0x0500 + site, Kind::Halt, 43, i));
        }
    }
    let mut sites: Vec<u16> = Vec::new();
    trace.read_refusals(1, |_, record| sites.push(record.site));
    assert_eq!(sites, (0..12u16).flat_map(|site| [0x0500 + site; 4]).collect::<Vec<_>>());
    assert_eq!((trace.refusal_counts(1), trace.refusal_counts(0)), ((48, 5), (0, 0)));
    // Routine kinds never enter it; exception records keep a budget apart from site 0's others.
    let other: Box<Xm1Trace> = Box::new(Trace::new());
    other.initialize(&setup());
    other.record(0, record(1, 0, Kind::PeerPost, 43, 1));
    for pc in 0..6 {
        other.exception(0, pc, context::ABORT, &abort(pc));
    }
    other.record(0, record(9, 0, Kind::Halt, 43, 9));
    let mut kinds: Vec<u8> = Vec::new();
    other.read_refusals(0, |_, record| kinds.push(record.kind));
    assert_eq!(kinds, [[Kind::Exception as u8; 4].as_slice(), &[Kind::Halt as u8]].concat());
}

fn abort(pc: u32) -> Exception {
    Exception { kind: exception::DATA_ABORT, pc, lr: 0xac1000, sp: 0xa86100, spsr: 0x6000_0013, fsr: 0x0000_0805, far: 0x10, instruction: 0, cpsr: 0x6000_01d7 }
}

#[test]
fn the_first_exception_stays_and_every_one_is_counted_with_the_first_eight_in_the_ring() {
    let trace: Box<Xm1Trace> = Box::new(Trace::new());
    trace.initialize(&setup());
    for i in 0..10 {
        trace.exception(0, 100 + i, context::ABORT, &abort(0xac2000 + 4 * i));
    }
    assert_eq!(trace.exception_record(0), (10, Some((100, abort(0xac2000)))));
    assert_eq!(trace.exception_record(1), (0, None));
    let ringed: Vec<[u32; 2]> = entries(&*trace, 0).into_iter().filter(|e| e.record.kind == Kind::Exception as u8).map(|e| e.record.words).collect();
    assert_eq!(ringed.len(), SITE_BUDGET as usize);
    assert_eq!(ringed[1], [0xac2004, exception::DATA_ABORT << 24 | 0x805]);
}

#[test]
fn an_exception_before_the_header_keeps_its_record_but_writes_no_ring_record() {
    let trace: Trace<2, 2, 8> = Trace::new();
    assert_eq!(trace.exception(1, 5, context::UNDEFINED, &abort(0x40)), None);
    assert_eq!(trace.exception_record(1).1.map(|(clock, e)| (clock, e.pc)), Some((5, 0x40)));
    assert!(entries(&trace, 1).is_empty());
}

#[test]
fn an_exception_inside_the_hook_is_counted_and_skipped_and_the_chain_is_kept() {
    let trace: Trace<2, 2, 8> = Trace::new();
    trace.set_exception_hook(1, 0x0069_cc6c);
    assert!(trace.enter_exception(1));
    assert!(!trace.enter_exception(1));
    trace.leave_exception(1);
    assert!(trace.enter_exception(1));
    assert_eq!((trace.exception_record(1), trace.exception_hook(1), trace.exception_installed(1), trace.exception_installed(0)), ((1, None), 0x0069_cc6c, true, false));
    assert_eq!(trace.exception[1].skipped.load(Ordering::Relaxed), 1);
}

#[test]
fn an_svc_caller_on_the_atcm_irq_stack_is_in_irq_context() {
    use target::context_of;
    assert_eq!(context_of(0x6000_0153, 0x7000_1fd0), context::IRQ);
    assert_eq!(context_of(0x6000_0153, 0x7000_0000), context::IRQ);
    assert_eq!(context_of(0x6000_0153, 0x7000_2000), context::UNKNOWN);
    assert_eq!(context_of(0x6000_0153, 0x00a8_6128), context::UNKNOWN);
    assert_eq!(context_of(0x6000_00d2, 0x00a8_6128), context::IRQ);
    assert_eq!(context_of(0x6000_00d7, 0x7000_0c00), context::ABORT);
}

#[test]
fn painted_use_counts_from_the_lowest_overwritten_word_to_the_top() {
    let top = HANDLER_STACK_TOP;
    let deepest = top - 0x234;
    let read = |at: u32| if at >= deepest { 0x1234 } else { HANDLER_PAINT };
    assert_eq!(painted_use(HANDLER_STACK_BOTTOM, HANDLER_PAINT_END, top, HANDLER_PAINT, read), 0x234);
    assert_eq!(painted_use(HANDLER_STACK_BOTTOM, HANDLER_PAINT_END, top, HANDLER_PAINT, |_| HANDLER_PAINT), 4);
    assert_eq!(painted_use(HANDLER_STACK_BOTTOM, HANDLER_PAINT_END, top, HANDLER_PAINT, |_| 0), 0x1000);
}

#[test]
fn a_mark_keeps_the_deepest_use_and_counts_every_scan() {
    let trace: Trace<2, 2, 8> = Trace::new();
    trace.raise_mark(mark::TASK43, 0x900, 5, 0xa71a00);
    trace.raise_mark(mark::TASK43, 0x400, 6, 0xa71a00);
    assert_eq!(trace.mark(mark::TASK43), (0x900, 2, 6, 0xa71a00));
    assert_eq!(trace.handler_painted(1), 0);
    trace.set_handler_painted(1, 0xffc);
    assert_eq!(trace.handler_painted(1), 0xffc);
}
