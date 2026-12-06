#[path = "decoder.rs"]
#[allow(dead_code)]
mod decoder;

use decoder::record::*;
use decoder::*;

const PRIVILEGED_MASKED: u32 = 0x6000_01d3;

fn encode(record: &Record) -> Vec<u8> {
    let words = unsafe { std::slice::from_raw_parts((record as *const Record).cast::<u32>(), RECORD_BYTES / 4) };
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn span(start: u32, end: u32, peer: u32) -> Span {
    Span { masked_cpsr: PRIVILEGED_MASKED, start, end, peer_before: peer, peer_after: peer, ..Span::default() }
}

fn complete() -> Record {
    let mut record = Record::INITIAL;
    record.state = STATE_COMPLETE;
    record
}

fn interval(cycles: u32, instructions: u32) -> Interval {
    Interval { a_cpsr: 0x6000_0053, timer_a: 100, timer_b: 200, cycles, instructions, ..Interval::default() }
}

#[test]
fn record_bytes_round_trip_and_refuse_other_shapes() {
    let mut record = complete();
    record.cpi[1].pairs[2].intervals[7].dual_issued = 9;
    record.passes[1].variants[7].spans[7].peer_after = PEER_EXITED;
    let bytes = encode(&record);
    assert_eq!(bytes.len(), RECORD_BYTES);
    assert_eq!(&bytes[..4], b"TSM2");
    assert_eq!(parse(&bytes), Ok(record));
    assert_eq!(parse(&bytes[..bytes.len() - 4]), Err(Unusable::Length { actual: RECORD_BYTES - 4 }));
    let mut wrong = bytes;
    wrong[4] = 1;
    assert_eq!(parse(&wrong), Err(Unusable::Layout(1)));
}

#[test]
fn plan_covers_the_record_through_the_uncached_alias_in_bounded_windows() {
    let windows = plan(RecordAddress::parse("0x00a82000").unwrap());
    assert_eq!(windows[0].address, 0x40a8_2000);
    assert!(windows.iter().all(|w| w.length >= 1 && w.length <= 248));
    assert!(windows.windows(2).all(|pair| pair[0].address + pair[0].length == pair[1].address));
    assert_eq!(windows.iter().map(|w| w.length).sum::<u32>() as usize, RECORD_BYTES);
    let experiment = "{\"symbols\":{\"TIMER_SAMPLER2_RECORD\":\"0x00a82000\"}}";
    assert_eq!(record_symbol(experiment), RecordAddress::parse("0x00a82000"));
    assert!(record_symbol(&experiment.replace("0x00a82000", "0x40a82000")).is_err());
}

#[test]
fn a_span_is_void_with_an_exception_and_parked_figures_need_the_peer_parked_throughout() {
    assert_eq!(check(&span(29_990, 10, 0)), SpanCheck::Valid(20));
    assert_eq!(check(&Span { exceptions: 1, ..span(1, 2, 0) }), SpanCheck::Exceptions);
    assert_eq!(check(&Span { masked_cpsr: 0x6000_0053, ..span(1, 2, 0) }), SpanCheck::IrqUnmasked);
    let mut variant = complete().passes[1].variants[1];
    for (index, slot) in variant.spans.iter_mut().enumerate() {
        *slot = span(100, 132, PEER_PARKED);
        if index < 2 {
            slot.peer_after = PEER_PARKED | PEER_EXITED;
        }
    }
    let parked = variant_figures(&variant, true);
    assert_eq!((parked.valid, parked.parked_throughout, parked.median_steps), (6, 6, Some(32)));
    assert_eq!(variant_figures(&variant, false).valid, 8);
}

#[test]
fn pair_cpi_uses_only_valid_intervals_of_each_core_slot() {
    let mut record = complete();
    let log = &mut record.cpi[1].pairs[2];
    log.valid = 3;
    log.void = 1;
    log.intervals[0] = interval(20_000, 10_000);
    log.intervals[1] = interval(25_000, 10_000);
    log.intervals[2] = interval(30_000, 10_000);
    log.intervals[3] = interval(99_999, 1);
    let figures = pair_figures(&record);
    let pair = figures.iter().find(|f| f.core == 1 && f.pair == 2).unwrap();
    assert_eq!((pair.a_site, pair.b_site), (0x00f5_3498, 0x00ee_99f0));
    assert_eq!((pair.median_cycles, pair.median_instructions, pair.median_steps), (Some(25_000), Some(10_000), Some(100)));
    assert_eq!(pair.cpi, Some(2.5));
    let empty = figures.iter().find(|f| f.core == 0 && f.pair == 0).unwrap();
    assert_eq!((empty.cpi, empty.median_cycles), (None, None));
}

#[test]
fn verdict_stops_on_an_incomplete_run_a_restore_mismatch_or_a_peer_still_parked() {
    let pass = |record: &Record| verdict(record, record);
    assert_eq!(pass(&complete()), Verdict::Pass);
    assert!(matches!(pass(&Record { state: STATE_RUNNING, ..complete() }), Verdict::Stop(_)));
    let mut mismatch = complete();
    mismatch.cpi[1].pairs[1].restore_mismatches = 1;
    assert!(matches!(pass(&mismatch), Verdict::Stop(_)));
    let mut parked = complete();
    parked.park.nonce = PARK_NONCE;
    parked.park.parked = 1;
    assert!(matches!(pass(&parked), Verdict::Stop(_)));
    parked.park.exit_word = PARK_NONCE;
    assert_eq!(pass(&parked), Verdict::Pass);
}

#[test]
fn an_open_slot_stops_only_when_the_same_interval_is_open_in_both_reads() {
    let mut caught = complete();
    caught.cpi[0].pairs[0].opened = 3;
    caught.cpi[0].open = Open { pair: 0, a_lr: 0x00ff_7c58, timer_a: 1_234, start_cycles: 77, ..Open::default() };
    let mut closed = caught;
    closed.cpi[0].open.pair = NO_PAIR;
    closed.cpi[0].pairs[0].valid = 1;
    closed.cpi[0].pairs[0].intervals[0] = interval(30_000, 15_000);
    assert_eq!(verdict(&caught, &closed), Verdict::Pass);
    let mut reopened = caught;
    reopened.cpi[0].pairs[0].opened = 4;
    reopened.cpi[0].open.timer_a = 5_678;
    assert_eq!(verdict(&caught, &reopened), Verdict::Pass);
    assert_eq!(verdict(&closed, &caught), Verdict::Pass);
    assert!(matches!(verdict(&caught, &caught), Verdict::Stop(_)));
    let report = report(&caught, &closed);
    assert!(report.starts_with("{\"verdict\":\"pass\""));
    assert!(report.contains("\"open_first_read\":0,\"open_second_read\":null,\"held_open\":false"));
}

#[test]
fn class_rates_come_from_the_k_difference_in_each_pass() {
    let mut record = complete();
    for variant in record.passes[1].variants.iter_mut().filter(|v| v.class == CLASS_TIGHT) {
        let steps = if variant.k == 64 { 2 } else { 32 };
        for slot in variant.spans.iter_mut() {
            *slot = span(10, 10 + steps, PEER_PARKED);
        }
    }
    let figures: Vec<VariantFigures> = record.passes[1].variants.iter().map(|v| variant_figures(v, true)).collect();
    let tight = class_rates(&figures).into_iter().find(|r| r.class == CLASS_TIGHT).unwrap();
    assert_eq!((tight.instructions, tight.by_median), (1920, Some(64.0)));
}
