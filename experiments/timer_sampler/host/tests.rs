#[path = "decoder.rs"]
#[allow(dead_code)]
mod decoder;

use decoder::record::*;
use decoder::*;

const PRIVILEGED_MASKED: u32 = 0x6000_01df;

fn encode(record: &Record) -> Vec<u8> {
    let words = unsafe { std::slice::from_raw_parts((record as *const Record).cast::<u32>(), RECORD_BYTES / 4) };
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

fn span(start: u32, end: u32) -> Span {
    Span { masked_cpsr: PRIVILEGED_MASKED, start, end, cycles: 0, instructions: 0, dual_issued: 0 }
}

fn complete() -> Record {
    let mut record = Record::INITIAL;
    record.state = STATE_COMPLETE;
    record.entry_cpsr = 0x6000_015f;
    record
}

fn with_steps(mut record: Record, class: u32, k: u32, steps: [u32; PASSES]) -> Record {
    let variant = record.variants.iter_mut().find(|v| v.class == class && v.k == k).unwrap();
    for (span_slot, step) in variant.spans.iter_mut().zip(steps) {
        *span_slot = span(100, 100 + step);
    }
    record
}

#[test]
fn record_bytes_round_trip_and_refuse_other_shapes() {
    let mut record = complete();
    record.samples[4095] = 0x1234_5678;
    record.variants[7].spans[7].dual_issued = 9;
    let bytes = encode(&record);
    assert_eq!(bytes.len(), 18_128);
    assert_eq!(&bytes[..4], b"TSMP");
    assert_eq!(parse(&bytes), Ok(record));
    assert_eq!(parse(&bytes[..bytes.len() - 4]), Err(Unusable::Length { actual: 18_124 }));
    let mut wrong = bytes.clone();
    wrong[0] = b'X';
    assert!(matches!(parse(&wrong), Err(Unusable::Magic(_))));
    let mut wrong = bytes;
    wrong[4] = 2;
    assert_eq!(parse(&wrong), Err(Unusable::Layout(2)));
}

#[test]
fn plan_covers_the_record_through_the_uncached_alias_in_bounded_windows() {
    let windows = plan(RecordAddress::parse("0x00a81d40").unwrap());
    assert_eq!(windows.len(), 74);
    assert_eq!(windows[0].address, 0x40a8_1d40);
    assert!(windows.iter().all(|w| w.length >= 1 && w.length <= 248));
    assert!(windows.windows(2).all(|pair| pair[0].address + pair[0].length == pair[1].address));
    assert_eq!(windows.iter().map(|w| w.length).sum::<u32>() as usize, RECORD_BYTES);
    let json = plan_json(&windows);
    assert!(json.starts_with("{\"windows\":[{\"index\":0,\"address\":\"0x40a81d40\",\"length\":248,"));
}

#[test]
fn record_symbol_is_taken_once_from_experiment_json_and_must_be_cached_dram() {
    let experiment = "{\"base\":\"0x00a81d00\",\"symbols\":{\"TIMER_SAMPLER_RECORD\":\"0x00a81d40\",\"timer_sampler_on_dispatch\":\"0x00a81d00\"}}";
    assert_eq!(record_symbol(experiment), RecordAddress::parse("0x00a81d40"));
    assert!(record_symbol("{\"symbols\":{}}").is_err());
    assert!(record_symbol(&experiment.replace("0x00a81d40", "0x40a81d40")).is_err());
    assert!(record_symbol(&experiment.replace("0x00a81d40", "0x00a81d42")).is_err());
    assert!(record_symbol(&experiment.replace("0x00a81d40", "0xa81d40")).is_err());
    let twice = format!("{experiment}{experiment}");
    assert!(record_symbol(&twice).is_err());
}

#[test]
fn a_span_counts_steps_across_one_wrap_and_is_void_unless_privileged_and_masked() {
    assert_eq!(check(&span(29_990, 10)), SpanCheck::Valid(20));
    assert_eq!(check(&span(5, 5)), SpanCheck::Valid(0));
    assert_eq!(check(&Span { masked_cpsr: 0x6000_0090, ..span(1, 2) }), SpanCheck::Unprivileged);
    assert_eq!(check(&Span { masked_cpsr: 0x6000_015f, ..span(1, 2) }), SpanCheck::IrqUnmasked);
    assert_eq!(check(&span(30_000, 2)), SpanCheck::CounterOutOfRange);
}

#[test]
fn instructions_per_step_come_from_the_k_difference_of_each_class() {
    let record = with_steps(complete(), CLASS_TIGHT, 64, [3, 2, 2, 2, 2, 2, 2, 9]);
    let record = with_steps(record, CLASS_TIGHT, 1024, [32, 32, 33, 32, 32, 32, 40, 32]);
    let figures: Vec<VariantFigures> = record.variants.iter().map(variant_figures).collect();
    let tight = figures.iter().find(|f| f.class == CLASS_TIGHT && f.k == 1024).unwrap();
    assert_eq!((tight.valid, tight.min_steps, tight.median_steps), (8, Some(32), Some(32)));
    let rates = class_rates(&figures);
    let tight = rates.iter().find(|r| r.class == CLASS_TIGHT).unwrap();
    assert_eq!(tight.instructions, 1920);
    assert_eq!(tight.by_min, Some(1920.0 / 30.0));
    assert_eq!(tight.by_median, Some(1920.0 / 30.0));
    let loads = rates.iter().find(|r| r.class == CLASS_WARM_LOADS).unwrap();
    assert_eq!((loads.instructions, loads.by_median), (990, None));
}

#[test]
fn void_spans_are_left_out_of_the_figures() {
    let mut record = with_steps(complete(), CLASS_DEPENDENT_ADD, 64, [70; PASSES]);
    record.variants[2].spans[0].masked_cpsr = 0x6000_0010;
    record.variants[2].spans[1].start = 40_000;
    let figures = variant_figures(&record.variants[2]);
    assert_eq!((figures.class, figures.k), (CLASS_DEPENDENT_ADD, 64));
    assert_eq!((figures.valid, figures.void, figures.median_steps), (6, 2, Some(70)));
}

#[test]
fn verdict_stops_on_an_incomplete_run_or_an_unrestored_register() {
    assert_eq!(verdict(&complete()), Verdict::Pass);
    for state in [STATE_IDLE, STATE_RUNNING, STATE_UNPRIVILEGED, 9] {
        assert!(matches!(verdict(&Record { state, ..complete() }), Verdict::Stop(_)));
    }
    let mut csselr = complete();
    csselr.identity.csselr_saved = 1;
    assert!(matches!(verdict(&csselr), Verdict::Stop(_)));
    let mut pmu = complete();
    pmu.pmu.restore_mismatches = 1;
    assert_eq!(verdict(&pmu), Verdict::Pass);
    pmu.pmu.state = PMU_USED;
    assert!(matches!(verdict(&pmu), Verdict::Stop(_)));
}

#[test]
fn regions_follow_enabled_tcm_registers_then_the_dram_aliases() {
    let identity = Identity { atcm_region: 0x0000_0000 | (3 << 2) | 1, btcm_region: 0x0080_0000 | (7 << 2), ..Identity::default() };
    assert_eq!(region(&identity, 0x0000_0ffc), Region::Atcm);
    assert_eq!(region(&identity, 0x0000_1000), Region::DramCached);
    assert_eq!(region(&identity, 0x0080_0000), Region::DramCached);
    let identity = Identity { btcm_region: identity.btcm_region | 1, ..identity };
    assert_eq!(region(&identity, 0x0080_fffc), Region::Btcm);
    assert_eq!(region(&identity, 0x40a8_1d40), Region::DramUncached);
    assert_eq!(region(&identity, 0xfff9_1000), Region::Other);
}

#[test]
fn sampler_figures_count_wraps_repeats_and_out_of_range_values() {
    let figures = sampler_figures(&[29_990, 29_995, 29_995, 3, 9, 30_001, 4]);
    assert_eq!(figures.min, 3);
    assert_eq!(figures.max, 30_001);
    assert_eq!(figures.at_or_above_period, 1);
    assert_eq!(figures.decreases, 2);
    assert_eq!(figures.repeats, 1);
    assert_eq!(figures.largest_increase, 29_992);
}
