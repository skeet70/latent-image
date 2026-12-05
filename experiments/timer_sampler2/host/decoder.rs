//! Host decoder for `TIMER_SAMPLER2_RECORD`: its read plan, record parsing and the derived
//! per-pair CPI and counter-step figures.

#[path = "../record.rs"]
#[allow(dead_code)]
pub mod record;

use record::*;
use std::fmt::Write as _;

/// Kernel timer counts per 10 ms tick in mode `0x23` (E-XM1-TIMER-IRQ-LAWS-150).
pub const PERIOD: u32 = 30_000;
pub const WINDOW_BYTES: u32 = 248;
pub const UNCACHED: u32 = 0x4000_0000;
const DRAM_END: u32 = 0x2000_0000;
const MODE_USER: u32 = 0x10;
const IRQ_MASKED: u32 = 1 << 7;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordAddress(u32);

impl RecordAddress {
    /// A link address in cached DRAM, word aligned, with room for the whole record.
    pub fn parse(text: &str) -> Result<Self, String> {
        let digits = text.strip_prefix("0x").filter(|d| d.len() == 8 && d.bytes().all(|b| b.is_ascii_hexdigit()))
            .ok_or_else(|| format!("record address {text:?} is not 0x and 8 hex digits"))?;
        let address = u32::from_str_radix(digits, 16).map_err(|e| e.to_string())?;
        if address % 4 != 0 || address as u64 + RECORD_BYTES as u64 > DRAM_END as u64 {
            return Err(format!("record address {text} is not a word-aligned cached DRAM address"));
        }
        Ok(Self(address))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Window {
    pub address: u32,
    pub length: u32,
    pub offset: u32,
}

/// The record through the uncached alias in `read-ram` windows of at most 248 bytes.
pub fn plan(record: RecordAddress) -> Vec<Window> {
    (0..RECORD_BYTES as u32)
        .step_by(WINDOW_BYTES as usize)
        .map(|offset| Window {
            address: (record.0 | UNCACHED) + offset,
            length: WINDOW_BYTES.min(RECORD_BYTES as u32 - offset),
            offset,
        })
        .collect()
}

pub fn plan_json(windows: &[Window]) -> String {
    let rows: Vec<String> = windows
        .iter()
        .enumerate()
        .map(|(index, w)| format!(
            "{{\"index\":{index},\"address\":\"0x{:08x}\",\"length\":{},\"purpose\":\"TIMER_SAMPLER2_RECORD +{}\"}}",
            w.address, w.length, w.offset
        ))
        .collect();
    format!("{{\"windows\":[{}]}}\n", rows.join(","))
}

/// The `TIMER_SAMPLER2_RECORD` entry of a relink's `experiment.json` (canonical, compact JSON).
pub fn record_symbol(experiment_json: &str) -> Result<RecordAddress, String> {
    let key = "\"TIMER_SAMPLER2_RECORD\":\"";
    let mut found = experiment_json.match_indices(key);
    let (start, _) = found.next().ok_or("experiment.json names no TIMER_SAMPLER2_RECORD symbol")?;
    if found.next().is_some() {
        return Err("experiment.json names TIMER_SAMPLER2_RECORD more than once".into());
    }
    let value = &experiment_json[start + key.len()..];
    let end = value.find('"').ok_or("unterminated TIMER_SAMPLER2_RECORD address")?;
    RecordAddress::parse(&value[..end])
}

#[derive(Debug, PartialEq, Eq)]
pub enum Unusable {
    Length { actual: usize },
    Magic(u32),
    Layout(u32),
}

impl std::fmt::Display for Unusable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Unusable::Length { actual } => write!(f, "record is {actual} bytes, not {RECORD_BYTES}"),
            Unusable::Magic(magic) => write!(f, "record magic {magic:#010x} is not TSM2"),
            Unusable::Layout(layout) => write!(f, "record layout {layout} is not {LAYOUT}"),
        }
    }
}

pub fn parse(bytes: &[u8]) -> Result<Record, Unusable> {
    if bytes.len() != RECORD_BYTES {
        return Err(Unusable::Length { actual: bytes.len() });
    }
    let mut words = vec![0u32; RECORD_BYTES / 4];
    for (word, chunk) in words.iter_mut().zip(bytes.chunks_exact(4)) {
        *word = u32::from_le_bytes(chunk.try_into().unwrap());
    }
    // Every field is a u32, so the record is exactly these words in order.
    let record = unsafe { std::ptr::read_unaligned(words.as_ptr().cast::<Record>()) };
    if record.magic != MAGIC {
        return Err(Unusable::Magic(record.magic));
    }
    if record.layout != LAYOUT {
        return Err(Unusable::Layout(record.layout));
    }
    Ok(record)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Idle,
    Running,
    Complete,
    Unprivileged,
    Unknown(u32),
}

impl State {
    pub fn of(word: u32) -> Self {
        match word {
            STATE_IDLE => State::Idle,
            STATE_RUNNING => State::Running,
            STATE_COMPLETE => State::Complete,
            STATE_UNPRIVILEGED => State::Unprivileged,
            other => State::Unknown(other),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanCheck {
    /// Counter steps between the two reads, modulo the period.
    Valid(u32),
    Unprivileged,
    IrqUnmasked,
    CounterOutOfRange,
    Exceptions,
}

/// Valid only with a privileged mode and the I bit set in the CPSR read after masking, both
/// counter reads inside `0..PERIOD` and no exception counted.
pub fn check(span: &Span) -> SpanCheck {
    if span.masked_cpsr & 0x1f == MODE_USER {
        SpanCheck::Unprivileged
    } else if span.masked_cpsr & IRQ_MASKED == 0 {
        SpanCheck::IrqUnmasked
    } else if span.start >= PERIOD || span.end >= PERIOD {
        SpanCheck::CounterOutOfRange
    } else if span.exceptions != 0 {
        SpanCheck::Exceptions
    } else {
        SpanCheck::Valid((span.end + PERIOD - span.start) % PERIOD)
    }
}

/// Parked for the whole span: the peer had parked before it and had not left after it.
pub fn peer_parked_throughout(span: &Span) -> bool {
    span.peer_before == PEER_PARKED && span.peer_after == PEER_PARKED
}

fn median(mut values: Vec<u32>) -> Option<u32> {
    values.sort_unstable();
    (!values.is_empty()).then(|| values[(values.len() - 1) / 2])
}

#[derive(Clone, Debug, PartialEq)]
pub struct VariantFigures {
    pub class: u32,
    pub k: u32,
    pub body_instructions: u32,
    pub valid: usize,
    pub parked_throughout: usize,
    pub min_steps: Option<u32>,
    pub median_steps: Option<u32>,
    pub median_cycles: Option<u32>,
    pub median_instructions_event: Option<u32>,
    pub median_dual_issued: Option<u32>,
}

/// Figures over the valid spans; in the park-requested pass a span also needs the peer parked throughout.
pub fn variant_figures(variant: &Variant, require_parked: bool) -> VariantFigures {
    let kept: Vec<(u32, &Span)> = variant
        .spans
        .iter()
        .filter_map(|span| match check(span) {
            SpanCheck::Valid(steps) if !require_parked || peer_parked_throughout(span) => Some((steps, span)),
            _ => None,
        })
        .collect();
    VariantFigures {
        class: variant.class,
        k: variant.k,
        body_instructions: body_instructions(variant.class, variant.k),
        valid: kept.len(),
        parked_throughout: variant.spans.iter().filter(|s| peer_parked_throughout(s)).count(),
        min_steps: kept.iter().map(|(s, _)| *s).min(),
        median_steps: median(kept.iter().map(|(s, _)| *s).collect()),
        median_cycles: median(kept.iter().map(|(_, s)| s.cycles).collect()),
        median_instructions_event: median(kept.iter().map(|(_, s)| s.instructions).collect()),
        median_dual_issued: median(kept.iter().map(|(_, s)| s.dual_issued).collect()),
    }
}

/// Instructions per counter step for one class, from the K = 1024 and K = 64 difference.
#[derive(Clone, Debug, PartialEq)]
pub struct ClassRate {
    pub class: u32,
    pub instructions: u32,
    pub by_min: Option<f64>,
    pub by_median: Option<f64>,
}

pub fn class_rates(figures: &[VariantFigures]) -> Vec<ClassRate> {
    CLASSES
        .iter()
        .filter_map(|&class| {
            let small = figures.iter().find(|f| f.class == class && f.k == KS[0])?;
            let large = figures.iter().find(|f| f.class == class && f.k == KS[1])?;
            let instructions = large.body_instructions - small.body_instructions;
            let rate = |a: Option<u32>, b: Option<u32>| match (a, b) {
                (Some(a), Some(b)) if b > a => Some(instructions as f64 / (b - a) as f64),
                _ => None,
            };
            Some(ClassRate { class, instructions, by_min: rate(small.min_steps, large.min_steps), by_median: rate(small.median_steps, large.median_steps) })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct PairFigures {
    pub core: usize,
    pub identity: u32,
    pub pair: usize,
    pub a_site: u32,
    pub b_site: u32,
    pub opened: u32,
    pub valid: u32,
    pub void: u32,
    pub restore_mismatches: u32,
    pub median_cycles: Option<u32>,
    pub median_instructions: Option<u32>,
    pub median_dual_issued: Option<u32>,
    pub median_steps: Option<u32>,
    /// Median cycles over median instructions events.
    pub cpi: Option<f64>,
}

pub fn pair_figures(record: &Record) -> Vec<PairFigures> {
    let mut out = Vec::new();
    for (core, cpi) in record.cpi.iter().enumerate() {
        for (pair, log) in cpi.pairs.iter().enumerate() {
            let valid = &log.intervals[..(log.valid as usize).min(INTERVALS)];
            let cycles = median(valid.iter().map(|i| i.cycles).collect());
            let instructions = median(valid.iter().map(|i| i.instructions).collect());
            out.push(PairFigures {
                core,
                identity: cpi.identity,
                pair,
                a_site: log.a_site,
                b_site: log.b_site,
                opened: log.opened,
                valid: log.valid,
                void: log.void,
                restore_mismatches: log.restore_mismatches,
                median_cycles: cycles,
                median_instructions: instructions,
                median_dual_issued: median(valid.iter().map(|i| i.dual_issued).collect()),
                median_steps: median(valid.iter().map(|i| i.timer_b - i.timer_a).collect()),
                cpi: match (cycles, instructions) {
                    (Some(c), Some(i)) if i > 0 => Some(c as f64 / i as f64),
                    _ => None,
                },
            });
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Stop(String),
}

/// An interval a core slot holds open in `later` that it already held, unchanged, in `earlier`,
/// with no interval of that pair opened in between.
pub fn held_open(earlier: &CoreCpi, later: &CoreCpi) -> bool {
    let pair = later.open.pair;
    pair != NO_PAIR
        && later.open == earlier.open
        && later.pairs.get(pair as usize).map(|log| log.opened) == earlier.pairs.get(pair as usize).map(|log| log.opened)
}

/// Judges the later of two reads of one record: stops on an incomplete run, a PMU register the
/// payload did not put back, a peer that did not leave the park or an interval held open across
/// both reads.
pub fn verdict(first: &Record, second: &Record) -> Verdict {
    let state = State::of(second.state);
    if state != State::Complete {
        return Verdict::Stop(format!("state {state:?}"));
    }
    if second.pmu.state == PMU_USED && second.pmu.restore_mismatches != 0 {
        return Verdict::Stop(format!("PMU restore read back differently in {} spans", second.pmu.restore_mismatches));
    }
    if second.park.post_status == 0 && second.park.parked == 1 && second.park.exit_word != second.park.nonce {
        return Verdict::Stop("the peer parked and has not reported leaving".into());
    }
    for (core, (earlier, later)) in first.cpi.iter().zip(&second.cpi).enumerate() {
        if let Some(log) = later.pairs.iter().find(|log| log.restore_mismatches != 0) {
            return Verdict::Stop(format!("core slot {core} pair at {:#010x}: PMU restore mismatch", log.a_site));
        }
        if held_open(earlier, later) {
            return Verdict::Stop(format!("core slot {core} held pair {} open across both reads: the PMU is still programmed", later.open.pair));
        }
    }
    Verdict::Pass
}

fn class_name(class: u32) -> &'static str {
    match class {
        CLASS_TIGHT => "tight",
        CLASS_DEPENDENT_ADD => "dependent-add",
        CLASS_INDEPENDENT_MIX => "independent-mix",
        CLASS_WARM_LOADS => "warm-loads",
        _ => "unknown",
    }
}

fn option<T: std::fmt::Display>(value: Option<T>) -> String {
    value.map_or("null".into(), |v| v.to_string())
}

fn ratio(value: Option<f64>) -> String {
    value.map_or("null".into(), |v| format!("{v:.3}"))
}

fn hex(value: u32) -> String {
    format!("\"0x{value:08x}\"")
}

fn pass_json(pass: &Pass, require_parked: bool) -> String {
    let figures: Vec<VariantFigures> = pass.variants.iter().map(|v| variant_figures(v, require_parked)).collect();
    let rows: Vec<String> = figures.iter().map(|f| format!(
        "{{\"class\":\"{}\",\"k\":{},\"body_instructions\":{},\"valid\":{},\"parked_throughout\":{},\"min_steps\":{},\"median_steps\":{},\"median_cycles\":{},\"median_event_08\":{},\"median_event_5e\":{}}}",
        class_name(f.class), f.k, f.body_instructions, f.valid, f.parked_throughout, option(f.min_steps), option(f.median_steps),
        option(f.median_cycles), option(f.median_instructions_event), option(f.median_dual_issued))).collect();
    let rates: Vec<String> = class_rates(&figures).iter().map(|r| format!(
        "{{\"class\":\"{}\",\"instructions\":{},\"per_step_by_min\":{},\"per_step_by_median\":{}}}",
        class_name(r.class), r.instructions, ratio(r.by_min), ratio(r.by_median))).collect();
    format!("{{\"variants\":[{}],\"instructions_per_counter_step\":[{}]}}", rows.join(","), rates.join(","))
}

fn open_pair(cpi: &CoreCpi) -> String {
    if cpi.open.pair == NO_PAIR { "null".into() } else { cpi.open.pair.to_string() }
}

/// The later of two reads as one JSON document, with the verdict over both.
pub fn report(first: &Record, second: &Record) -> String {
    let record = second;
    let mut out = String::new();
    let state = State::of(record.state);
    let _ = write!(out, "{{\"verdict\":{},", match verdict(first, second) {
        Verdict::Pass => "\"pass\"".to_string(),
        Verdict::Stop(reason) => format!("{{\"stop\":\"{reason}\"}}"),
    });
    let p = &record.placement;
    let _ = write!(out, "\"state\":\"{state:?}\",\"handler_calls\":{},\"entry_cpsr\":{},\"core_identity\":{},\"cpi_user_skips\":{},\"placement\":{{\"code\":{},\"record\":{},\"load_buffer\":{},\"stack\":{}}},",
        record.handler_calls, hex(record.entry_cpsr), hex(record.core_identity), record.cpi_user_skips,
        hex(p.code), hex(p.record), hex(p.load_buffer), hex(p.stack));
    let m = &record.pmu;
    let _ = write!(out, "\"pmu\":{{\"used\":{},\"pmnc_saved\":{},\"pmnc_23_16\":{},\"cntens_saved\":{},\"cntens_restored\":{},\"pmselr_saved\":{},\"intens_saved\":{},\"intens_restored\":{},\"restore_mismatches\":{}}},",
        m.state == PMU_USED, hex(m.pmnc_saved), hex((m.pmnc_saved >> 16) & 0xff), hex(m.cntens_saved), hex(m.cntens_restored),
        hex(m.pmselr_saved), hex(m.intens_saved), hex(m.intens_restored), m.restore_mismatches);
    let k = &record.park;
    let _ = write!(out, "\"park\":{{\"post_status\":{},\"parked\":{},\"wait_spins\":{},\"release_wait_spins\":{},\"peer_identity\":{},\"peer_entry_cpsr\":{},\"peer_masked_cpsr\":{},\"peer_spins\":{},\"peer_timer_counts\":{},\"peer_exit\":{},\"exited\":{},\"completed\":{},\"completion_result\":{}}},",
        k.post_status as i32, k.parked == 1, k.wait_spins, k.release_wait_spins, hex(k.peer_identity), hex(k.peer_entry_cpsr),
        hex(k.peer_masked_cpsr), k.peer_spins, k.peer_timer_counts, k.peer_exit, k.exit_word == k.nonce, k.completion_word == k.nonce,
        k.completion_result as i32);
    let _ = write!(out, "\"peer_free\":{},\"peer_parked\":{},", pass_json(&record.passes[PEER_FREE], false), pass_json(&record.passes[PEER_PARK_REQUESTED], true));
    let slots: Vec<String> = first.cpi.iter().zip(&second.cpi).enumerate().map(|(core, (earlier, later))| format!(
        "{{\"core_slot\":{core},\"identity\":{},\"busy_skips\":{},\"open_first_read\":{},\"open_second_read\":{},\"held_open\":{}}}",
        hex(later.identity), later.busy_skips, open_pair(earlier), open_pair(later), held_open(earlier, later))).collect();
    let _ = write!(out, "\"core_slots\":[{}],", slots.join(","));
    let rows: Vec<String> = pair_figures(record).iter().map(|f| format!(
        "{{\"core_slot\":{},\"identity\":{},\"pair\":{},\"a\":{},\"b\":{},\"opened\":{},\"valid\":{},\"void\":{},\"median_cycles\":{},\"median_instructions\":{},\"median_dual_issued\":{},\"median_steps\":{},\"cpi\":{}}}",
        f.core, hex(f.identity), f.pair, hex(f.a_site), hex(f.b_site), f.opened, f.valid, f.void, option(f.median_cycles),
        option(f.median_instructions), option(f.median_dual_issued), option(f.median_steps), ratio(f.cpi))).collect();
    let _ = write!(out, "\"pairs\":[{}]}}", rows.join(","));
    out.push('\n');
    out
}
