//! Host decoder for `TIMER_SAMPLER_RECORD`: its read plan, record parsing and the derived
//! counter-step figures.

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
            "{{\"index\":{index},\"address\":\"0x{:08x}\",\"length\":{},\"purpose\":\"TIMER_SAMPLER_RECORD +{}\"}}",
            w.address, w.length, w.offset
        ))
        .collect();
    format!("{{\"windows\":[{}]}}\n", rows.join(","))
}

/// The `TIMER_SAMPLER_RECORD` entry of a relink's `experiment.json` (canonical, compact JSON).
pub fn record_symbol(experiment_json: &str) -> Result<RecordAddress, String> {
    let key = "\"TIMER_SAMPLER_RECORD\":\"";
    let mut found = experiment_json.match_indices(key);
    let (start, _) = found.next().ok_or("experiment.json names no TIMER_SAMPLER_RECORD symbol")?;
    if found.next().is_some() {
        return Err("experiment.json names TIMER_SAMPLER_RECORD more than once".into());
    }
    let value = &experiment_json[start + key.len()..];
    let end = value.find('"').ok_or("unterminated TIMER_SAMPLER_RECORD address")?;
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
            Unusable::Magic(magic) => write!(f, "record magic {magic:#010x} is not TSMP"),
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
pub enum Region {
    DramCached,
    DramUncached,
    Atcm,
    Btcm,
    Other,
}

/// A TCM region register (DDI 0363E 4.2.21, 4.2.22): base [31:12], size [6:2] as 512 << n bytes,
/// enable bit 0.
fn tcm_contains(register: u32, address: u32) -> bool {
    let size_field = (register >> 2) & 0x1f;
    if register & 1 == 0 || size_field == 0 {
        return false;
    }
    let base = (register & 0xffff_f000) as u64;
    let size = 512u64 << size_field;
    (base..base + size).contains(&(address as u64))
}

pub fn region(identity: &Identity, address: u32) -> Region {
    if tcm_contains(identity.atcm_region, address) {
        Region::Atcm
    } else if tcm_contains(identity.btcm_region, address) {
        Region::Btcm
    } else if address < DRAM_END {
        Region::DramCached
    } else if (UNCACHED..UNCACHED + DRAM_END).contains(&address) {
        Region::DramUncached
    } else {
        Region::Other
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanCheck {
    /// Counter steps between the two reads, modulo the period.
    Valid(u32),
    Unprivileged,
    IrqUnmasked,
    CounterOutOfRange,
}

/// Valid only with a privileged mode and the I bit set in the CPSR read after masking, and both
/// counter reads inside `0..PERIOD`.
pub fn check(span: &Span) -> SpanCheck {
    if span.masked_cpsr & 0x1f == MODE_USER {
        SpanCheck::Unprivileged
    } else if span.masked_cpsr & IRQ_MASKED == 0 {
        SpanCheck::IrqUnmasked
    } else if span.start >= PERIOD || span.end >= PERIOD {
        SpanCheck::CounterOutOfRange
    } else {
        SpanCheck::Valid((span.end + PERIOD - span.start) % PERIOD)
    }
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
    pub void: usize,
    pub min_steps: Option<u32>,
    pub median_steps: Option<u32>,
    pub median_cycles: Option<u32>,
    pub median_instructions_event: Option<u32>,
    pub median_dual_issued: Option<u32>,
}

pub fn variant_figures(variant: &Variant) -> VariantFigures {
    let checks: Vec<(SpanCheck, &Span)> = variant.spans.iter().map(|span| (check(span), span)).collect();
    let valid: Vec<&Span> = checks.iter().filter(|(c, _)| matches!(c, SpanCheck::Valid(_))).map(|(_, s)| *s).collect();
    let steps: Vec<u32> = checks.iter().filter_map(|(c, _)| match c { SpanCheck::Valid(steps) => Some(*steps), _ => None }).collect();
    VariantFigures {
        class: variant.class,
        k: variant.k,
        body_instructions: body_instructions(variant.class, variant.k),
        valid: valid.len(),
        void: PASSES - valid.len(),
        min_steps: steps.iter().copied().min(),
        median_steps: median(steps),
        median_cycles: median(valid.iter().map(|s| s.cycles).collect()),
        median_instructions_event: median(valid.iter().map(|s| s.instructions).collect()),
        median_dual_issued: median(valid.iter().map(|s| s.dual_issued).collect()),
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
            Some(ClassRate {
                class,
                instructions,
                by_min: rate(small.min_steps, large.min_steps),
                by_median: rate(small.median_steps, large.median_steps),
            })
        })
        .collect()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SamplerFigures {
    pub min: u32,
    pub max: u32,
    pub at_or_above_period: usize,
    /// Consecutive samples where the counter went down.
    pub decreases: usize,
    pub largest_increase: u32,
    pub repeats: usize,
}

pub fn sampler_figures(samples: &[u32]) -> SamplerFigures {
    let mut figures = SamplerFigures {
        min: samples.iter().copied().min().unwrap_or(0),
        max: samples.iter().copied().max().unwrap_or(0),
        at_or_above_period: samples.iter().filter(|&&s| s >= PERIOD).count(),
        decreases: 0,
        largest_increase: 0,
        repeats: 0,
    };
    for pair in samples.windows(2) {
        if pair[1] < pair[0] {
            figures.decreases += 1;
        } else if pair[1] == pair[0] {
            figures.repeats += 1;
        } else {
            figures.largest_increase = figures.largest_increase.max(pair[1] - pair[0]);
        }
    }
    figures
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Pass,
    Stop(String),
}

/// Stops on an incomplete run or a register the payload did not put back.
pub fn verdict(record: &Record) -> Verdict {
    let state = State::of(record.state);
    if state != State::Complete {
        return Verdict::Stop(format!("state {state:?}"));
    }
    if record.identity.csselr_restored != record.identity.csselr_saved {
        return Verdict::Stop(format!(
            "CSSELR read back {:#010x}, saved {:#010x}",
            record.identity.csselr_restored, record.identity.csselr_saved
        ));
    }
    if record.pmu.state == PMU_USED && record.pmu.restore_mismatches != 0 {
        return Verdict::Stop(format!("PMU restore read back differently in {} spans", record.pmu.restore_mismatches));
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

fn rate(value: Option<f64>) -> String {
    value.map_or("null".into(), |v| format!("{v:.3}"))
}

/// The decoded record as one JSON document.
pub fn report(record: &Record) -> String {
    let mut out = String::new();
    let state = State::of(record.state);
    let verdict = verdict(record);
    let hex = |value: u32| format!("\"0x{value:08x}\"");
    let place = |name: &str, address: u32| {
        format!("\"{name}\":{{\"address\":{},\"region\":\"{:?}\"}}", hex(address), region(&record.identity, address))
    };
    let _ = write!(out, "{{\"verdict\":{},", match &verdict {
        Verdict::Pass => "\"pass\"".to_string(),
        Verdict::Stop(reason) => format!("{{\"stop\":\"{reason}\"}}"),
    });
    let _ = write!(out, "\"state\":\"{state:?}\",\"handler_calls\":{},\"entry_cpsr\":{},\"entry_mode\":{},\"core_identity\":{},\"peer\":\"{}\",",
        record.handler_calls, hex(record.entry_cpsr), hex(record.entry_cpsr & 0x1f), hex(record.core_identity),
        if record.peer == PEER_NOT_PARKED { "not-parked" } else { "unknown" });
    let p = &record.placement;
    let _ = write!(out, "\"placement\":{{{},{},{},{},{}}},", place("code", p.code), place("record", p.record),
        place("samples", p.samples), place("load_buffer", p.load_buffer), place("stack", p.stack));
    let i = &record.identity;
    let _ = write!(out, "\"identity\":{{\"midr\":{},\"mpidr\":{},\"mpuir\":{},\"sctlr\":{},\"actlr\":{},\"clidr\":{},\"ccsidr_data\":{},\"ccsidr_instruction\":{},\"csselr_saved\":{},\"csselr_restored\":{},\"btcm_region\":{},\"atcm_region\":{},\"masked_cpsr\":{}}},",
        hex(i.midr), hex(i.mpidr), hex(i.mpuir), hex(i.sctlr), hex(i.actlr), hex(i.clidr), hex(i.ccsidr_data),
        hex(i.ccsidr_instruction), hex(i.csselr_saved), hex(i.csselr_restored), hex(i.btcm_region), hex(i.atcm_region),
        hex(i.masked_cpsr));
    let m = &record.pmu;
    let _ = write!(out, "\"pmu\":{{\"used\":{},\"pmnc_saved\":{},\"pmnc_23_16\":{},\"pmnc_restored\":{},\"cntens_saved\":{},\"cntens_restored\":{},\"pmselr_saved\":{},\"pmselr_restored\":{},\"flag_saved\":{},\"restore_mismatches\":{}}},",
        m.state == PMU_USED, hex(m.pmnc_saved), hex((m.pmnc_saved >> 16) & 0xff), hex(m.pmnc_restored), hex(m.cntens_saved),
        hex(m.cntens_restored), hex(m.pmselr_saved), hex(m.pmselr_restored), hex(m.flag_saved), m.restore_mismatches);
    let s = sampler_figures(&record.samples);
    let _ = write!(out, "\"sampler\":{{\"reload\":{},\"masked_cpsr\":{},\"count\":{},\"min\":{},\"max\":{},\"at_or_above_period\":{},\"decreases\":{},\"repeats\":{},\"largest_increase\":{}}},",
        hex(record.reload), hex(record.sampler_masked_cpsr), SAMPLES, s.min, s.max, s.at_or_above_period, s.decreases, s.repeats, s.largest_increase);
    let figures: Vec<VariantFigures> = record.variants.iter().map(variant_figures).collect();
    let rows: Vec<String> = figures.iter().map(|f| format!(
        "{{\"class\":\"{}\",\"k\":{},\"body_instructions\":{},\"valid\":{},\"void\":{},\"min_steps\":{},\"median_steps\":{},\"median_cycles\":{},\"median_event_08\":{},\"median_event_5e\":{}}}",
        class_name(f.class), f.k, f.body_instructions, f.valid, f.void, option(f.min_steps), option(f.median_steps),
        option(f.median_cycles), option(f.median_instructions_event), option(f.median_dual_issued))).collect();
    let _ = write!(out, "\"variants\":[{}],", rows.join(","));
    let rates: Vec<String> = class_rates(&figures).iter().map(|r| format!(
        "{{\"class\":\"{}\",\"instructions\":{},\"per_step_by_min\":{},\"per_step_by_median\":{}}}",
        class_name(r.class), r.instructions, rate(r.by_min), rate(r.by_median))).collect();
    let _ = write!(out, "\"instructions_per_counter_step\":[{}]}}", rates.join(","));
    out.push('\n');
    out
}
