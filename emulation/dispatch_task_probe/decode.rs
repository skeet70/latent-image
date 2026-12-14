mod record;

use record::{Phase, Sample, CLOCK, MAGIC, RECORD_WORDS, SERVICE};
use std::io::{self, Read};
use std::process::ExitCode;

const BYTES: usize = RECORD_WORDS * std::mem::size_of::<u32>();

#[derive(Clone, Copy)]
struct Tick(u32);

const CONTROL_BITS: u32 = (1 << 24) | 0x3ff;

struct ContextWitness {
    node: u32,
    sp: u32,
    cpsr: u32,
    depth: u32,
}

impl ContextWitness {
    fn matches(&self, sample: Sample) -> bool {
        sample.node == self.node && sample.sp == self.sp && sample.context == self.depth
            && sample.cpsr & CONTROL_BITS == self.cpsr & CONTROL_BITS
    }
}

struct Admission {
    first: Tick,
    last: Tick,
    caller: u32,
    dispatcher: u32,
    task: u32,
    creation: u32,
    stack: u32,
    stack_bytes: u32,
    before: ContextWitness,
    after: ContextWitness,
}

impl Admission {
    fn includes(&self, before: Tick, after: Tick) -> bool {
        let span = self.last.0.wrapping_sub(self.first.0);
        let before = before.0.wrapping_sub(self.first.0);
        let after = after.0.wrapping_sub(self.first.0);
        span < 0x8000_0000 && before <= after && after <= span
    }

    fn read(path: &str) -> Result<Self, String> {
        let mut witness = String::new();
        std::fs::File::open(path).and_then(|file| file.take(513).read_to_string(&mut witness))
            .map_err(|error| error.to_string())?;
        if witness.len() > 512 { return Err("overlong observation witness".into()); }
        let mut words = witness.split_whitespace();
        let mut data = [0u32; 16];
        for word in &mut data {
            *word = words.next().ok_or("truncated observation witness")?.parse::<u32>()
                .map_err(|error| error.to_string())?;
        }
        if words.next().is_some() { return Err("overlong observation witness".into()); }
        let [first, last, caller, dispatcher, task, creation, stack, stack_bytes,
            before_node, before_sp, before_cpsr, before_depth, after_node, after_sp, after_cpsr, after_depth] = data;
        Ok(Self {
            first: Tick(first), last: Tick(last), caller, dispatcher, task, creation, stack, stack_bytes,
            before: ContextWitness { node: before_node, sp: before_sp, cpsr: before_cpsr, depth: before_depth },
            after: ContextWitness { node: after_node, sp: after_sp, cpsr: after_cpsr, depth: after_depth },
        })
    }
}

fn snapshot(w: &[u32; 9]) -> Sample {
    let &[tick, cpsr, context, node, creation, stack, stack_bytes, sp, task] = w;
    Sample { tick, cpsr, context, node, creation, stack, stack_bytes, sp, task }
}

fn read(path: &str) -> io::Result<[u8; BYTES]> {
    let mut file = std::fs::File::open(path)?;
    let mut bytes = [0; BYTES];
    file.read_exact(&mut bytes)?;
    if file.read(&mut [0])? != 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "overlong attribution record"));
    }
    Ok(bytes)
}

fn judge(bytes: &[u8; BYTES], admission: &Admission) -> Result<(Sample, Sample, u32), &'static str> {
    let mut words = [0; RECORD_WORDS];
    for (word, bytes) in words.iter_mut().zip(bytes.chunks_exact(4)) {
        *word = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    }
    let [magic, clock, phase, service, core, dispatcher, caller, owned, returned, snapshots @ ..] = words;
    if (magic, clock, service) != (MAGIC, CLOCK, SERVICE) { return Err("wrong record identity"); }
    if phase == Phase::Idle as u32 || phase == Phase::Attempted as u32 { return Err("unpublished terminal"); }
    if phase == Phase::Refused as u32 { return Err("first entry refused"); }
    if phase == Phase::InvalidReturn as u32 { return Err("unattributed return"); }
    if phase != Phase::Returned as u32 { return Err("unknown record phase"); }
    let ([before, after], []) = snapshots.as_chunks::<9>() else { return Err("wrong snapshot extent"); };
    let before = snapshot(before);
    let after = snapshot(after);
    if !admission.includes(Tick(before.tick), Tick(after.tick)) { return Err("stale tick window"); }
    if (core, dispatcher, caller) != (0x4003, admission.dispatcher, admission.caller) { return Err("wrong dispatch identity"); }
    if returned == 0 || returned != owned || returned != admission.task || before.task != owned || !before.same_task(after) {
        return Err("task attribution mismatch");
    }
    if before.creation != admission.creation || before.stack != admission.stack || before.stack_bytes != admission.stack_bytes
        || !admission.before.matches(before) || !admission.after.matches(after) {
        return Err("record differs from observed task context");
    }
    Ok((before, after, returned))
}

fn run(args: &[String]) -> Result<(), String> {
    let [path, witness] = args else {
        return Err("usage: decode RECORD OBSERVATION_WITNESS".into());
    };
    let admission = Admission::read(witness)?;
    let bytes = read(path).map_err(|error| error.to_string())?;
    let (before, after, id) = judge(&bytes, &admission)?;
    println!("{{\"task\":{id},\"node\":{},\"descriptor\":{},\"clock\":\"TK0W\",\"before\":{},\"after\":{}}}",
        before.node, before.creation, before.tick, after.tick);
    Ok(())
}

fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => { eprintln!("dispatch-task-decode: {error}"); ExitCode::FAILURE }
    }
}
