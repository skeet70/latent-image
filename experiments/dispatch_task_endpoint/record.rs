#[path = "../../replacement/first_stage/decode_test_crc.rs"]
#[allow(dead_code)]
mod crc;

pub const SERVICE: u32 = 0x0072_3cb8;
pub const CALLER: u32 = 0x00c2_3278;
pub const ROOT_A: u32 = 0x4004_dae0;
pub const PRIMARY: u32 = 0x4003;
pub const CONTROL_MASK: u32 = (1 << 24) | 0x3ff;
pub const MODE_MASK: u32 = (1 << 24) | (1 << 9) | (1 << 7) | (1 << 6) | (1 << 5) | 0x1f;
pub const SVC_ARM_IRQ_ENABLED_FIQ_MASKED: u32 = 0x53;
pub const ENTRY_SP: u32 = 0x00a4_cdd0;
pub const STACK_BASE: u32 = 0x00a4_c200;
pub const STACK_BYTES: u32 = 0xc00;
pub const QUERY_STACK: u32 = 36;
pub const SAMPLE_WORDS: usize = Field::Tick as usize + 1;
const HEADER: usize = 8;
const PREFIX: usize = 8 + SAMPLE_WORDS;
const RETURN: usize = 2;
const COMPLETION: usize = 1 + SAMPLE_WORDS;
const PREFIX_START: usize = HEADER;
const PREFIX_SEAL: usize = PREFIX_START + PREFIX;
const PREFIX_COMMIT: usize = PREFIX_SEAL + 1;
const RETURN_START: usize = PREFIX_COMMIT + 1;
const RETURN_SEAL: usize = RETURN_START + RETURN;
const RETURN_COMMIT: usize = RETURN_SEAL + 1;
const COMPLETION_START: usize = RETURN_COMMIT + 1;
const COMPLETION_SEAL: usize = COMPLETION_START + COMPLETION;
const COMPLETION_COMMIT: usize = COMPLETION_SEAL + 1;
const WORDS: usize = COMPLETION_COMMIT + 1;
pub const BYTES: usize = WORDS * 4;
const _: () = assert!(BYTES == 212);
const MAGIC: u32 = u32::from_le_bytes(*b"DTA2");
const VERSION: u32 = 1;
const INTENT: u32 = 1;
const COMMITTED_PREFIX: u32 = u32::from_le_bytes(*b"DTP1");
const COMMITTED_RETURN: u32 = u32::from_le_bytes(*b"DTR1");
const COMMITTED_COMPLETION: u32 = u32::from_le_bytes(*b"DTC1");

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Attempt(pub [u32; 4]);

impl Attempt {
    pub const QUALIFICATION: Self = Self([0x6635_fbff, 0x12c2_78ab, 0xfad9_4fac, 0x6fd2_df5f]);
    pub const LIVE: Self = Self([0x4556_494c, 0x20cd_bd2e, 0x6e01_7beb, 0x70dc_f289]);

    const fn header(self) -> [u32; HEADER] {
        let [a, b, c, d] = self.0;
        [MAGIC, VERSION, BYTES as u32, a, b, c, d, SERVICE]
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(usize)]
pub enum Field {
    Cpsr = 1,
    Core,
    Root,
    Context,
    Node,
    Domain,
    Backlink,
    Slot,
    Exists,
    Stack,
    StackBytes,
    Sp,
    Tick,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Sample([u32; SAMPLE_WORDS]);

impl Sample {
    pub const EMPTY: Self = Self([0; SAMPLE_WORDS]);

    #[inline(always)]
    pub fn insert(&mut self, field: Field, raw: u32) {
        self.0[field as usize] = raw;
        self.0[0] |= 1 << field as usize;
    }

    pub fn mark_coherent(&mut self) {
        self.0[0] |= 1;
    }

    pub fn raw(&self, field: Field) -> Option<u32> {
        let index = field as usize;
        (self.0[0] & (1 << index) != 0).then_some(self.0[index])
    }

    fn complete(&self) -> bool {
        self.0[0] == (1 << SAMPLE_WORDS) - 1
    }

    fn canonical(&self) -> bool {
        self.0[0] & !((1 << SAMPLE_WORDS) - 1) == 0
            && self.0.iter().enumerate().skip(1).all(|(i, &word)| self.0[0] & (1 << i) != 0 || word == 0)
    }

    pub fn same_task(&self, other: &Self) -> bool {
        [Field::Core, Field::Root, Field::Context, Field::Node, Field::Domain, Field::Backlink, Field::Slot,
            Field::Exists, Field::Stack, Field::StackBytes, Field::Sp].into_iter().all(|field| self.raw(field) == other.raw(field))
            && self.raw(Field::Cpsr).zip(other.raw(Field::Cpsr)).is_some_and(|(a, b)| (a ^ b) & CONTROL_MASK == 0)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TaskResult(pub u32);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Dispatch {
    pub caller: u32,
    pub entry_sp: u32,
    pub args: [u32; 4],
}

impl Dispatch {
    pub fn admitted(self) -> bool {
        self.caller == CALLER && self.entry_sp == ENTRY_SP
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Refusal {
    Root = 2,
    Context,
    Node,
    Domain,
    Descriptor,
    Stack,
    Changed,
    Prediction,
    Mode,
}

impl Refusal {
    fn from_word(word: u32) -> Option<Self> {
        Some(match word {
            2 => Self::Root, 3 => Self::Context, 4 => Self::Node, 5 => Self::Domain,
            6 => Self::Descriptor, 7 => Self::Stack, 8 => Self::Changed, 9 => Self::Prediction, 10 => Self::Mode,
            _ => return None,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u32)]
pub enum Outcome {
    Returned = 1,
    Mismatched,
    RecheckFailed,
}

impl Outcome {
    fn from_word(word: u32) -> Option<Self> {
        match word { 1 => Some(Self::Returned), 2 => Some(Self::Mismatched), 3 => Some(Self::RecheckFailed), _ => None }
    }
}

pub struct Prefix {
    pub dispatch: Dispatch,
    pub sample: Sample,
    pub prediction: TaskResult,
}

pub struct Completion {
    pub sample: Sample,
    pub outcome: Outcome,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Finding {
    Absent,
    Refused(Refusal, Dispatch, Sample, TaskResult),
    Attempted(Dispatch, Sample, TaskResult),
    Returned(Dispatch, Sample, TaskResult, TaskResult, u32),
    Completed(Dispatch, Sample, Sample, TaskResult, TaskResult, u32, Outcome),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InvalidRecord { Extent, Identity, Torn, InvalidPrefix, InvalidReturn, InvalidCompletion }

#[repr(transparent)]
pub struct Record([u32; WORDS]);

#[cfg(any(test, target_arch = "arm"))]
impl Record {
    pub const fn empty(attempt: Attempt) -> Self {
        let mut words = [0; WORDS];
        let mut n = 0;
        while n < HEADER {
            words[n] = attempt.header()[n];
            n += 1;
        }
        Self(words)
    }

    /// The caller owns this attempt's only write permit, and `ptr` points to its aligned uncached record.
    pub unsafe fn prefix(ptr: *mut Self, attempt: Attempt, prefix: &Prefix, refusal: Option<Refusal>) -> u32 {
        let words = ptr.cast::<u32>();
        let [a, b, c, d] = prefix.dispatch.args;
        let phase = refusal.map_or(INTENT, |reason| reason as u32);
        let data = [phase, prefix.dispatch.caller, prefix.dispatch.entry_sp, a, b, c, d, prefix.prediction.0];
        let crc = checksum(crc::start(), &attempt.header());
        let crc = unsafe { write_fragment(words.add(PREFIX_START), crc, &data) };
        let crc = unsafe { write_fragment(words.add(PREFIX_START + data.len()), crc, &prefix.sample.0) };
        let seal = crc::finish(crc);
        unsafe { commit_fragment(words.add(PREFIX_SEAL), seal, COMMITTED_PREFIX) };
        seal
    }

    pub unsafe fn returned(ptr: *mut Self, prefix_seal: u32, result: TaskResult, tick: u32) -> u32 {
        let words = ptr.cast::<u32>();
        let data = [result.0, tick];
        let crc = checksum(crc::start(), &[COMMITTED_RETURN, prefix_seal]);
        let seal = crc::finish(unsafe { write_fragment(words.add(RETURN_START), crc, &data) });
        unsafe { commit_fragment(words.add(RETURN_SEAL), seal, COMMITTED_RETURN) };
        seal
    }

    pub unsafe fn complete(ptr: *mut Self, prefix_seal: u32, return_seal: u32, completion: &Completion) {
        let words = ptr.cast::<u32>();
        let data = [completion.outcome as u32];
        let crc = checksum(crc::start(), &[COMMITTED_COMPLETION, prefix_seal, return_seal]);
        let crc = unsafe { write_fragment(words.add(COMPLETION_START), crc, &data) };
        let crc = unsafe { write_fragment(words.add(COMPLETION_START + data.len()), crc, &completion.sample.0) };
        unsafe { commit_fragment(words.add(COMPLETION_SEAL), crc::finish(crc), COMMITTED_COMPLETION) };
    }

    #[cfg(test)]
    pub fn encode(&self) -> [u8; BYTES] {
        let mut bytes = [0; BYTES];
        for (group, word) in bytes.chunks_exact_mut(4).zip(self.0) {
            group.copy_from_slice(&word.to_le_bytes());
        }
        bytes
    }
}

#[cfg(any(test, target_arch = "arm"))]
unsafe fn write_fragment(ptr: *mut u32, mut crc: u32, data: &[u32]) -> u32 {
    for (index, &word) in data.iter().enumerate() {
        unsafe { ptr.add(index).write_volatile(word) };
        crc = checksum(crc, &[word]);
    }
    crc
}

#[cfg(any(test, target_arch = "arm"))]
unsafe fn commit_fragment(ptr: *mut u32, seal: u32, marker: u32) {
    use core::sync::atomic::{fence, Ordering};
    unsafe { ptr.write_volatile(seal) };
    fence(Ordering::Release);
    unsafe { ptr.add(1).write_volatile(marker) };
    fence(Ordering::SeqCst);
}

fn checksum(crc: u32, words: &[u32]) -> u32 {
    words.iter().flat_map(|word| word.to_le_bytes()).fold(crc, crc::update)
}

pub fn decode(bytes: &[u8], attempt: Attempt) -> Result<Finding, InvalidRecord> {
    if bytes.len() != BYTES { return Err(InvalidRecord::Extent); }
    let mut words = [0; WORDS];
    for (word, group) in words.iter_mut().zip(bytes.chunks_exact(4)) {
        let [a, b, c, d] = group else { return Err(InvalidRecord::Extent); };
        *word = u32::from_le_bytes([*a, *b, *c, *d]);
    }
    if words[..HEADER] != attempt.header() { return Err(InvalidRecord::Identity); }
    let empty_return = words[RETURN_START..].iter().all(|&word| word == 0);
    let empty_completion = words[COMPLETION_START..].iter().all(|&word| word == 0);
    if words[PREFIX_COMMIT] == 0 && words[PREFIX_START..].iter().all(|&word| word == 0) { return Ok(Finding::Absent); }
    if words[PREFIX_COMMIT] != COMMITTED_PREFIX || crc::finish(checksum(crc::start(), &words[..PREFIX_SEAL])) != words[PREFIX_SEAL] {
        return Err(InvalidRecord::Torn);
    }
    let [phase, caller, entry_sp, a, b, c, d, prediction, raw @ ..] = &words[PREFIX_START..PREFIX_SEAL] else { return Err(InvalidRecord::InvalidPrefix); };
    let sample = Sample(raw.try_into().map_err(|_| InvalidRecord::InvalidPrefix)?);
    let dispatch = Dispatch { caller: *caller, entry_sp: *entry_sp, args: [*a, *b, *c, *d] };
    if !dispatch.admitted() || !sample.canonical() {
        return Err(InvalidRecord::InvalidPrefix);
    }
    let prediction = TaskResult(*prediction);
    if *phase != INTENT {
        let reason = Refusal::from_word(*phase).ok_or(InvalidRecord::InvalidPrefix)?;
        if !empty_return || !valid_refusal(reason, &sample, prediction) { return Err(InvalidRecord::InvalidPrefix); }
        return Ok(Finding::Refused(reason, dispatch, sample, prediction));
    }
    if prediction.0 != 1 || !accepted_sample(&sample) { return Err(InvalidRecord::InvalidPrefix); }
    if empty_return { return Ok(Finding::Attempted(dispatch, sample, prediction)); }
    let crc = checksum(crc::start(), &[COMMITTED_RETURN, words[PREFIX_SEAL]]);
    if words[RETURN_COMMIT] != COMMITTED_RETURN
        || crc::finish(checksum(crc, &words[RETURN_START..RETURN_SEAL])) != words[RETURN_SEAL] {
        return Err(InvalidRecord::Torn);
    }
    let [result, return_tick] = words[RETURN_START..RETURN_SEAL] else { return Err(InvalidRecord::InvalidReturn); };
    let result = TaskResult(result);
    if empty_completion { return Ok(Finding::Returned(dispatch, sample, prediction, result, return_tick)); }
    let crc = checksum(crc::start(), &[COMMITTED_COMPLETION, words[PREFIX_SEAL], words[RETURN_SEAL]]);
    if words[COMPLETION_COMMIT] != COMMITTED_COMPLETION
        || crc::finish(checksum(crc, &words[COMPLETION_START..COMPLETION_SEAL])) != words[COMPLETION_SEAL] {
        return Err(InvalidRecord::Torn);
    }
    let [outcome, raw @ ..] = &words[COMPLETION_START..COMPLETION_SEAL] else { return Err(InvalidRecord::InvalidCompletion); };
    let after = Sample(raw.try_into().map_err(|_| InvalidRecord::InvalidCompletion)?);
    let outcome = Outcome::from_word(*outcome).ok_or(InvalidRecord::InvalidCompletion)?;
    if !possible_capture(&after) { return Err(InvalidRecord::InvalidCompletion); }
    let expected = if !accepted_sample(&after) || !sample.same_task(&after) {
        Outcome::RecheckFailed
    } else if result == prediction {
        Outcome::Returned
    } else {
        Outcome::Mismatched
    };
    if outcome != expected { return Err(InvalidRecord::InvalidCompletion); }
    Ok(Finding::Completed(dispatch, sample, after, prediction, result, return_tick, outcome))
}

fn mask_through(field: Field) -> u32 {
    (1 << (field as u32 + 1)) - 2
}

fn valid_refusal(reason: Refusal, sample: &Sample, prediction: TaskResult) -> bool {
    if reason != Refusal::Prediction && prediction != TaskResult(0) { return false; }
    use Field::*;
    let expected = match reason {
        Refusal::Mode => if sample.raw(Core).is_some() { mask_through(Core) } else { mask_through(Cpsr) },
        Refusal::Root => mask_through(Root),
        Refusal::Context => mask_through(Context),
        Refusal::Node => mask_through(Node),
        Refusal::Domain => mask_through(Domain),
        Refusal::Descriptor => if sample.raw(Slot).is_some() { mask_through(Exists) } else { mask_through(Backlink) },
        Refusal::Stack => mask_through(Sp),
        Refusal::Changed => mask_through(Tick),
        Refusal::Prediction => (1 << SAMPLE_WORDS) as u32 - 1,
    };
    let reason_matches = match reason {
        Refusal::Mode => sample.raw(Cpsr).is_some_and(|cpsr| cpsr & MODE_MASK != SVC_ARM_IRQ_ENABLED_FIQ_MASKED)
            || sample.raw(Core).is_some_and(|core| core != PRIMARY),
        Refusal::Context => sample.raw(Field::Context) != Some(0),
        Refusal::Node => sample.raw(Field::Node).is_none_or(|node| predict_task(node) != 1),
        Refusal::Domain => sample.raw(Field::Domain) != Some(1),
        Refusal::Descriptor => sample.raw(Field::Backlink) != Some(0x4005_beac)
            || sample.raw(Field::Slot).is_some_and(|slot| slot != 1)
            || sample.raw(Field::Exists).is_some_and(|exists| exists != 1),
        Refusal::Stack => !accepted_stack(sample),
        Refusal::Prediction => accepted_sample(sample) && prediction.0 != 1,
        Refusal::Root | Refusal::Changed => true,
    };
    sample.0[0] == expected && reason_matches
}

fn predict_task(node: u32) -> u32 {
    node.checked_sub(0x4005_ff0c).filter(|delta| delta % 56 == 0 && delta / 56 < 120)
        .map_or(0, |delta| delta / 56 + 1)
}

fn accepted_stack(sample: &Sample) -> bool {
    use Field::*;
    sample.raw(Stack) == Some(STACK_BASE) && sample.raw(StackBytes) == Some(STACK_BYTES)
        && sample.raw(Sp).is_some_and(|sp| {
            let normalized = if (0x4000_0000..0x6000_0000).contains(&sp) { sp - 0x4000_0000 } else { sp };
            sp == normalized && sp & 7 == 0 && sp.checked_sub(QUERY_STACK).is_some_and(|limit| limit >= STACK_BASE)
                && sp <= STACK_BASE + STACK_BYTES
        })
}

fn possible_capture(sample: &Sample) -> bool {
    if !sample.canonical() { return false; }
    use Field::*;
    let mask = sample.0[0];
    if sample.complete() { return accepted_sample(sample); }
    match mask {
        value if value == mask_through(Cpsr) =>
            sample.raw(Cpsr).is_some_and(|cpsr| cpsr & MODE_MASK != SVC_ARM_IRQ_ENABLED_FIQ_MASKED),
        value if value == mask_through(Core) =>
            sample.raw(Cpsr).is_some_and(|cpsr| cpsr & MODE_MASK == SVC_ARM_IRQ_ENABLED_FIQ_MASKED)
                && sample.raw(Core).is_some_and(|core| core != PRIMARY),
        value if value == mask_through(Root) => true,
        value if value == mask_through(Context) => sample.raw(Context) != Some(0),
        value if value == mask_through(Node) => sample.raw(Node).is_none_or(|node| predict_task(node) != 1),
        value if value == mask_through(Domain) => sample.raw(Domain) != Some(1),
        value if value == mask_through(Backlink) => sample.raw(Backlink) != Some(0x4005_beac),
        value if value == mask_through(Exists) =>
            sample.raw(Slot) != Some(1) || sample.raw(Exists) != Some(1),
        value if value == mask_through(Sp) => !accepted_stack(sample),
        value if value == mask_through(Tick) => true,
        _ => false,
    }
}

fn accepted_sample(sample: &Sample) -> bool {
    use Field::*;
    let slot = sample.raw(Node).map(predict_task);
    sample.complete() && slot == Some(1) && sample.raw(Slot) == slot
        && sample.raw(Core) == Some(PRIMARY) && sample.raw(Root) == Some(ROOT_A) && sample.raw(Context) == Some(0)
        && sample.raw(Cpsr).is_some_and(|value| value & MODE_MASK == SVC_ARM_IRQ_ENABLED_FIQ_MASKED)
        && sample.raw(Domain) == Some(1) && sample.raw(Backlink) == Some(0x4005_beac) && sample.raw(Exists) == Some(1)
        && accepted_stack(sample)
}
