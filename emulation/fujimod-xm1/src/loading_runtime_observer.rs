use fujimod_emulator::board::bus::TransactionBatch;
use fujimod_emulator::board::observation::{MemoryWatch, ViewPolicy, WatchKinds, WatchRange};
use fujimod_emulator_cpu::{Register, arm};
use fujimod_xm1::{bridge::{read, write}, machine::Machine, provenance::Guest, run::{self, RunDocument, ValidatedUpdate}, trace::{TaskCapture, TaskContext}};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, num::{NonZeroU32, NonZeroUsize}, path::{Path, PathBuf}, process::ExitCode};

#[path = "loading_runtime_observer/plain_entry.rs"]
mod plain_entry;

const USAGE: &str = "fujimod-xm1-loading-runtime [--image5-read-refusal|--plain-first IMAGE6|--startup-order|--startup-quiet-expiry|--startup-traffic-expiry|--startup-refused-notice|--startup-refused-allocation|--startup-refused-submit|--startup-receive-timeout] --run RUN --update DAT --boot-rom ROM --artifact DIR --output NEW_DIR";
const SOURCE_UPDATE: &str = "43d67afa1a2bc9ae8481bc0acf02cb085ed0f515122dcbd26addcae102cd1490";
const RUN_SHA256: &str = "efa32ff8d2a378ba9e098ac28015faf82856765c866d5db5b97cb1c38342deef";
const ROM_SHA256: &str = "4ecedfbfc1910bde488d36abe4380621f8845e6afcfc6cf54a49a33ec0abf9be";
/// Plain (kind 3) is the last of the natural boot requests; the stock natural
/// plain run reaches the shooting menu at 382,000,000 instructions.
const LIMIT: u64 = 400_000_000;
const READ_REFUSAL_LIMIT: u64 = 70_000_000;
const SKIP_COUNT: Guest = Guest(0x4310);
const SKIP_CAPACITY: u32 = 314;
const NAND_CHANNEL_RESOURCE: u32 = 10;
const IMAGE5: Guest = Guest(0xbf1a00);
const IMAGE5_BYTES: usize = 0x4f1e60;
const IMAGE5_BSS: Guest = Guest(0x01460000);
const IMAGE5_BSS_BYTES: usize = 0x2bbe40;
const IMAGE5_CONSUMER: Guest = Guest(0xd985a4);

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
struct Digest(String);
impl Digest {
    fn of(bytes: &[u8]) -> Self { Self(format!("{:x}", Sha256::digest(bytes))) }
    fn is(&self, expected: &str) -> bool { self.0 == expected }
}
#[derive(Clone, Debug, Serialize)]
struct FileIdentity { path: PathBuf, bytes: usize, sha256: Digest }
fn identity(path: &Path) -> Result<(Vec<u8>, FileIdentity), String> {
    let bytes = read(path)?;
    Ok((bytes.clone(), FileIdentity { path: path.to_path_buf(), bytes: bytes.len(), sha256: Digest::of(&bytes) }))
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
enum Entry { LoaderInit, LoaderRequest, LoaderCancel, WorkerReceive, DecoderInit, DecoderFeed, DecoderProgress, DecoderComplete, DecoderFinish }
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Export { kind: Entry, symbol: String, veneer: Guest, address: Guest, bytes: u32 }
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Publication { address: Guest, old: u32, new: u32 }
#[derive(Clone, Debug, Deserialize, Serialize)]
struct DeadlinePolicy { scope: String, timeout_ms: u32, counts_per_millisecond: u64, timer_contract: String, formed_once_per_request: bool, cleanup_budget: u32 }
#[derive(Clone, Debug, Deserialize, Serialize)]
struct PlainReceipt { final_offer: Guest, notice: Guest, final_cycle: Guest }
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Contract {
    schema: u32, firmware_sha256: Digest, staging_dat_sha256: Digest, candidate_dat_sha256: Digest, candidate_image4_sha256: Digest,
    candidate_image5_sha256: Digest,
    candidate_plain_sha256: Digest,
    body_sha256: Digest, symbols_sha256: Digest, body_bytes: u32, body_start: Guest, bss: [Guest; 2],
    entries: Vec<Export>, publications: Vec<Publication>, deadline_policy: DeadlinePolicy,
    plain_receipt: PlainReceipt,
    plain_startup_state: Option<Guest>,
    drain_scope: String,
}
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum Role { FujiModSuccess, RetentionControl, Image5ReadRefusal }
#[derive(Clone, Debug)]
struct Symbol { address: u32, bytes: u32, kind: char }
fn symbols(bytes: &[u8]) -> Result<Vec<(String, Symbol)>, String> {
    let text = std::str::from_utf8(bytes).map_err(|error| error.to_string())?;
    let mut result = Vec::new();
    for line in text.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        let (address, size, kind, name) = match fields.as_slice() {
            [address, size, kind, name] => (*address, Some(*size), *kind, *name),
            [address, kind, name] => (*address, None, *kind, *name),
            _ => return Err("bank symbol row differs".into()),
        };
        let address = u32::from_str_radix(address, 16).map_err(|error| error.to_string())?;
        let bytes = size.map(|size| u32::from_str_radix(size, 16)).transpose().map_err(|error| error.to_string())?.unwrap_or(0);
        let kind = kind.chars().next().ok_or("bank symbol kind absent")?;
        result.push((name.to_owned(), Symbol { address, bytes, kind }));
    }
    Ok(result)
}
fn required<'a>(symbols: &'a [(String, Symbol)], name: &str) -> Result<&'a Symbol, String> {
    let mut found = symbols.iter().filter(|(candidate, _)| candidate == name).map(|(_, symbol)| symbol);
    match (found.next(), found.next()) {
        (Some(symbol), None) => Ok(symbol),
        (None, _) => Err(format!("bank symbol absent: {name}")),
        _ => Err(format!("bank symbol duplicated: {name}")),
    }
}
/// Code owned by the task60 loader, its NAND port and its policy.
fn loading_text(symbols: &[(String, Symbol)]) -> Vec<(u32, u32)> {
    symbols.iter().filter(|(name, symbol)| matches!(symbol.kind, 't' | 'T') && symbol.bytes != 0
        && ["xm1_executable_loading", "xm1_application_nand", "xm1_loading_policy", "xm1_loading_"].iter().any(|crate_name| name.contains(crate_name)))
        .map(|(_, symbol)| (symbol.address, symbol.bytes)).collect()
}
/// Mutable state owned by the task60 loader and its policy.
fn loading_state(symbols: &[(String, Symbol)], bss: [u32; 2]) -> Vec<(u32, u32)> {
    symbols.iter().filter(|(name, symbol)| symbol.bytes != 0 && symbol.address >= bss[0] && symbol.address < bss[1]
        && ["xm1_executable_loading", "xm1_loading_policy", "XM1_LOADING_DEADLINE_CALLS", "XM1_LOADING_ENVELOPES", "XM1_LOADING_PLAIN_"].iter().any(|crate_name| name.contains(crate_name)))
        .map(|(_, symbol)| (symbol.address, symbol.bytes)).collect()
}
fn require(condition: bool, message: &str) -> Result<(), String> { if condition { Ok(()) } else { Err(message.into()) } }

#[derive(Clone, Debug, Serialize)]
struct Registers { r: [u32; 13], sp: Guest, lr: Guest, cpsr: u32 }
fn registers(machine: &Machine, core: usize) -> Result<Registers, String> {
    let mut r = [0; 13];
    for (index, value) in r.iter_mut().enumerate() {
        *value = u32::try_from(machine.session.board.read_register(core, Register::Arm32(arm::Register::R(index as u8)))?).map_err(|_| "register exceeds word")?;
    }
    let get = |register| u32::try_from(machine.session.board.read_register(core, Register::Arm32(register))?).map_err(|_| "register exceeds word".to_owned());
    Ok(Registers { r, sp: Guest(get(arm::Register::R(13))?), lr: Guest(get(arm::Register::R(14))?), cpsr: get(arm::Register::Cpsr)? })
}
fn memory(machine: &Machine, address: u32, bytes: usize) -> Result<Vec<u8>, String> {
    let mut result = vec![0; bytes];
    machine.session.board.read_memory(0, u64::from(address), &mut result)?;
    Ok(result)
}
fn words(machine: &Machine, address: u32, count: usize) -> Result<Vec<u32>, String> {
    let bytes = memory(machine, address, count.checked_mul(4).ok_or("word extent overflow")?)?;
    Ok(bytes.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().expect("word chunk"))).collect())
}

fn fixed_words<const N: usize>(machine: &Machine, address: Guest) -> Result<[u32; N], String> {
    let mut bytes = [[0; 4]; N];
    machine.session.board.read_memory(0, u64::from(address.0), bytes.as_flattened_mut())?;
    Ok(bytes.map(u32::from_le_bytes))
}

#[derive(Clone, Debug, Serialize)]
struct State { latches: Vec<u32>, busy: u32, task: u32, nand_state: u32, index: u32, handle: u32, token: u32, completion: u32 }
fn state(machine: &Machine) -> Result<State, String> {
    let nand = words(machine, 0x916528, 9)?;
    Ok(State { latches: words(machine, 0x944440, 9)?, busy: words(machine, 0x957600, 1)?[0], task: words(machine, 0x914830, 1)?[0],
        nand_state: nand[0], index: nand[2], handle: nand[4], token: nand[6], completion: nand[8] })
}
#[derive(Clone, Debug, Serialize)]
struct Event { instructions: u64, core: usize, pc: Guest, registers: Registers, state: State, descriptor: Option<Vec<u32>>, envelope: Option<Vec<u32>> }
#[derive(Clone, Debug, Serialize)]
struct Callback { kind: u32, address: Guest, argument: u32, failed: u32, instructions: u64 }

struct InitReturn { pc: Guest, sp: Guest, decoder_address: Guest }

#[derive(Serialize)]
struct ReadRefusal {
    address: Guest, original_count: u32, refused_count: u32, instructions: u64,
    decoder_address: Guest, decoder: [u32; 13], released_handle: Option<NonZeroU32>,
    bss_before: Digest,
}

#[derive(Serialize)]
struct BssPublication { bytes: usize, callback: u64, consumer: Option<u64> }

fn image5_matches(machine: &Machine, expected: &Digest) -> Result<bool, String> {
    Ok(Digest::of(&memory(machine, IMAGE5.0, IMAGE5_BYTES)?) == *expected)
}

fn watch_committed_image5(machine: &mut Machine) -> Result<Box<MemoryWatch>, String> {
    let ranges = [(IMAGE5, IMAGE5_BYTES), (IMAGE5_BSS, IMAGE5_BSS_BYTES)].into_iter().map(|(start, bytes)| {
        WatchRange { start: start.0.into(), end: u64::from(start.0) + bytes as u64, kinds: WatchKinds::WRITES }
    }).collect();
    machine.session.board.memory_watch_begin_classified(ranges, 64, run::memory_maps(&machine.document)?, ViewPolicy::Fixed)
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum ObservedViews { Fixed, Observe }

#[derive(Deserialize)]
struct PublicationWrites {
    enabled: bool,
    violation: Option<serde::de::IgnoredAny>,
    views: ObservedViews,
    records: Vec<serde::de::IgnoredAny>,
}

fn require_unchanged_publication(state: PublicationWrites) -> Result<(), String> {
    require(state.enabled && state.violation.is_none() && state.views == ObservedViews::Fixed,
        "image5 publication watch lost fixed-view coverage")?;
    require(state.records.is_empty(), "a write entered the committed image5 or BSS before its first consumer")
}

fn finish_image5_watch(machine: &mut Machine, mut watch: Box<MemoryWatch>, output: &Path) -> Result<(), String> {
    let captured = watch.records.borrow().state();
    let stopped = machine.session.board.memory_watch_end(&mut watch);
    write(&output.join("image5-publication-watch.json"), &serde_json::to_vec_pretty(&captured).map_err(|error| error.to_string())?)?;
    stopped?;
    require_unchanged_publication(serde_json::from_value(captured).map_err(|error| error.to_string())?)
}

enum ReadControl { Disabled, AwaitInit(Guest), AwaitReturn(InitReturn), Injected(ReadRefusal) }

impl ReadControl {
    fn injected(&self) -> Option<&ReadRefusal> {
        match self { Self::Injected(witness) => Some(witness), _ => None }
    }
}

fn decoder_state(machine: &Machine, address: Guest) -> Result<[u32; 13], String> {
    words(machine, address.0, 13)?.try_into().map_err(|_| "decoder state extent differs".into())
}

#[derive(Serialize)]
struct Receipt {
    schema: u32, role: Role, run: FileIdentity, update: FileIdentity, rom: FileIdentity, executable: FileIdentity,
    contract: FileIdentity, body: FileIdentity, symbols: FileIdentity, staging_source: Digest, policy: DeadlinePolicy, drain_scope: String,
    events: Vec<Event>, callbacks: Vec<Callback>, transactions: TransactionBatch, final_state: State,
    loading_text_installed: bool, loading_state_zero: bool, loading_text_ranges: usize, loading_state_ranges: usize,
    deadline_calls: u32, instructions: u64, machine_failure: Option<String>, trace: FileIdentity,
    #[serde(skip_serializing_if = "Option::is_none")]
    image5_read_refusal: Option<ReadRefusal>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image5_bss: Option<BssPublication>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image5_committed_sha256: Option<Digest>,
    limits: Vec<String>, passed: bool,
}

fn role(contract: &Contract) -> Result<Role, String> {
    match contract.deadline_policy.scope.as_str() {
        "fujimod-3d90035d" => Ok(Role::FujiModSuccess),
        "synthetic-retention-control" => Ok(Role::RetentionControl),
        _ => Err("runtime qualification policy scope differs".into()),
    }
}
#[derive(Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum StartupCase { Observe, QuietExpiry, TrafficExpiry, RefusedNotice, RefusedAllocation, RefusedSubmit, ReceiveTimeout }

impl StartupCase {
    fn post_refusal_status(self) -> Option<i32> {
        match self {
            Self::RefusedAllocation => Some(-62),
            Self::RefusedSubmit => Some(-50),
            _ => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Selection { LinkedPolicy, Image5ReadRefusal, Startup(StartupCase) }

fn parse_args() -> Result<(BTreeMap<String, PathBuf>, Selection), String> {
    let mut args = std::env::args_os().skip(1);
    let mut values = BTreeMap::new();
    let mut selection = Selection::LinkedPolicy;
    while let Some(flag) = args.next() {
        let selected = match flag.to_str() {
            Some("--image5-read-refusal") => Some(Selection::Image5ReadRefusal),
            Some("--startup-order") => Some(Selection::Startup(StartupCase::Observe)),
            Some("--startup-quiet-expiry") => Some(Selection::Startup(StartupCase::QuietExpiry)),
            Some("--startup-traffic-expiry") => Some(Selection::Startup(StartupCase::TrafficExpiry)),
            Some("--startup-refused-notice") => Some(Selection::Startup(StartupCase::RefusedNotice)),
            Some("--startup-refused-allocation") => Some(Selection::Startup(StartupCase::RefusedAllocation)),
            Some("--startup-refused-submit") => Some(Selection::Startup(StartupCase::RefusedSubmit)),
            Some("--startup-receive-timeout") => Some(Selection::Startup(StartupCase::ReceiveTimeout)),
            _ => None,
        };
        if let Some(selected) = selected {
            require(matches!(selection, Selection::LinkedPolicy), USAGE)?;
            selection = selected;
            continue;
        }
        let flag = flag.to_str().ok_or(USAGE)?.to_owned();
        if !["--run", "--update", "--boot-rom", "--artifact", "--output", "--plain-first"].contains(&flag.as_str()) { return Err(USAGE.into()); }
        let value = PathBuf::from(args.next().ok_or(USAGE)?);
        if values.insert(flag, value).is_some() { return Err(USAGE.into()); }
    }
    if ["--run", "--update", "--boot-rom", "--artifact", "--output"].iter().all(|key| values.contains_key(*key))
        && (matches!(selection, Selection::LinkedPolicy) || !values.contains_key("--plain-first"))
    {
        Ok((values, selection))
    } else { Err(USAGE.into()) }
}
fn take(values: &mut BTreeMap<String, PathBuf>, key: &str) -> Result<PathBuf, String> { values.remove(key).ok_or_else(|| USAGE.into()) }

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum SenderTaskQuery { Retained, OwnedKernel, StartupContext }

struct StartupSender {
    task_query: SenderTaskQuery,
    task_return: Option<u32>,
    post_call: u32,
    post_return: u32,
    plain_envelope: u32,
}

impl StartupSender {
    fn bind(contract: &Contract, symbols: &[(String, Symbol)], body: &[u8]) -> Result<Self, String> {
        let owned_post = symbols.iter().any(|(name, _)| name == "xm1_loading_post_task59");
        let (post_target, issue_target) = if owned_post {
            (required(symbols, "xm1_loading_post_task59")?.address, Some(required(symbols, "xm1_loading_startup_plain_issue")?.address))
        } else {
            (STOCK_POST, None)
        };
        let mut matched = None;
        for (_, sender) in symbols.iter().filter(|(name, symbol)| matches!(symbol.kind, 't' | 'T')
            && ((name == "xm1_loading_startup_plain_issue" && Some(symbol.address) == issue_target)
                || (name.contains("xm1_executable_loading") && name.contains("6Sender4send")
                && name.contains("11NativeClock") && name.contains("12NativeKernel"))))
        {
            let offset = sender.address.checked_sub(contract.body_start.0).ok_or("sender precedes bank body")? as usize;
            let end = offset.checked_add(sender.bytes as usize).ok_or("sender extent overflow")?;
            let code = body.get(offset..end).ok_or("sender leaves bank body")?;
            if Self::calls(code, sender.address, post_target).next().is_some() {
                require(matched.replace((code, sender.address)).is_none(), "startup has multiple linked native senders")?;
            }
        }
        let (code, address) = matched.ok_or("startup has no linked native sender for its post target")?;
        let calls = |target| Self::calls(code, address, target);
        let call = |target| {
            let mut sites = calls(target);
            match (sites.next(), sites.next()) {
                (Some(pc), None) => Ok(pc),
                _ => Err("startup sender call target is missing or ambiguous"),
            }
        };
        let post_call = call(post_target)?;
        let (task_query, task_return) = if owned_post {
            require(calls(STOCK_POST).next().is_none(), "startup sender also calls the retained post")?;
            (SenderTaskQuery::StartupContext, None)
        } else if symbols.iter().any(|(name, _)| name == "xm1_loading_sender_task") {
            let query = required(symbols, "xm1_loading_sender_task")?;
            require(query.bytes != 0 && query.address >= contract.body_start.0
                && query.address.checked_add(query.bytes).is_some_and(|end| end <= contract.body_start.0 + contract.body_bytes),
                "owned sender task query leaves bank body")?;
            require(calls(0x723cb8).next().is_none(), "owned sender also calls the retained task query")?;
            (SenderTaskQuery::OwnedKernel, Some(call(query.address)? + 4))
        } else {
            (SenderTaskQuery::Retained, Some(call(0x723cb8)? + 4))
        };
        require(task_return.is_none_or(|pc| pc < post_call), "startup task query does not precede the post")?;
        let envelopes = required(symbols, "XM1_LOADING_ENVELOPES")?;
        require(envelopes.bytes == 9 * 24 && envelopes.address >= contract.bss[0].0
            && envelopes.address.checked_add(envelopes.bytes).is_some_and(|end| end <= contract.bss[1].0),
            "startup envelopes leave owned BSS")?;
        Ok(Self { task_query, task_return, post_call, post_return: post_call + 4, plain_envelope: envelopes.address + 3 * 24 })
    }

    fn calls(code: &[u8], address: u32, target: u32) -> impl Iterator<Item = u32> + '_ {
        code.chunks_exact(4).enumerate().filter_map(move |(offset, bytes)| {
            let word = u32::from_le_bytes(bytes.try_into().expect("instruction word"));
            let pc = address + (offset as u32) * 4;
            let displacement = (((word << 8) as i32) >> 6) as u32;
            (word >> 24 == 0xeb && pc.wrapping_add(8).wrapping_add(displacement) == target).then_some(pc)
        })
    }

    fn sites(&self) -> impl Iterator<Item = (u32, &'static str)> + Clone + use<> {
        self.task_return.map(|pc| (pc, "sender-task-return")).into_iter()
            .chain([(self.post_call, "sender-post-call"), (self.post_return, "sender-post-return")])
    }
}

struct SenderQuery {
    instructions: u64,
    value: u32,
    sp: Guest,
}

const STOCK_POST: u32 = 0x72503c;
const STOCK_RECEIVE: std::ops::Range<u32> = 0x725318..0x725424;
const LOADING_QUEUE_OBJECT: u32 = 0x1003c;
const STOCK_POST_SITES: [(u32, &str); 6] = [
    (0x7250d0, "queue-hook-return"),
    (0x725100, "queue-allocate-call"),
    (0x725104, "queue-allocate-return"),
    (0x725194, "queue-mode-return"),
    (0x7251b4, "queue-submit-call"),
    (0x7251b8, "queue-submit-return"),
];

#[derive(Serialize)]
#[serde(tag = "stage", rename_all = "kebab-case")]
enum StockPostStep {
    HookReturned,
    Allocate { slot: Guest, object: u32, output: Guest },
    Block { address: Guest },
    Mode { value: u32 },
    Submit { slot: Guest, block: Guest },
    Submitted { status: i32 },
}

struct StockPostProbe {
    sp: Guest,
    root: Guest,
    descriptor: Guest,
    header: u32,
    steps: Vec<StockPostStep>,
}

impl StockPostProbe {
    fn sites() -> impl Iterator<Item = (u32, &'static str)> {
        STOCK_POST_SITES.into_iter().flat_map(|(pc, label)| [(pc, label), (pc | 0x4000_0000, label)])
    }

    fn arm(machine: &mut Machine, registers: &Registers, header: u32) -> Result<Self, String> {
        let bytes = memory(machine, STOCK_POST, 472)?;
        require(Digest::of(&bytes).is("0c02b587b70e68d634585bde3cd9f34240350253bb3a4f22341f742ed7da8b37"),
            "queue witness does not match the retained send body")?;
        let [root] = fixed_words(machine, Guest(0x96bd20))?;
        let [capacity] = fixed_words(machine, Guest(0x40a0fa50 + 4 * 59))?;
        require(capacity == 16, "queue60 capacity differs")?;
        let sp = Guest(registers.sp.0.checked_sub(32).ok_or("queue frame address underflow")?);
        machine.traces.add_sites(&machine.session, Self::sites().map(|(pc, label)| (pc, label.to_owned())).collect())?;
        Ok(Self { sp, root: Guest(root), descriptor: Guest(registers.r[1]), header, steps: Vec::with_capacity(STOCK_POST_SITES.len()) })
    }

    fn observe(&mut self, machine: &Machine, site: u32, registers: &Registers, request: NonZeroU32) -> Result<(), String> {
        let step = match (self.steps.as_slice(), site) {
            ([], 0x7250d0) => {
                let [header, length, payload] = fixed_words(machine, self.descriptor)?;
                require(header == self.header && length == 8
                    && fixed_words::<2>(machine, Guest(payload))? == [request.get(), 3],
                    "queue hook changed the plain descriptor")?;
                StockPostStep::HookReturned
            }
            ([StockPostStep::HookReturned], 0x725100) => {
                let [root] = fixed_words(machine, Guest(0x96bd20))?;
                let [slot] = fixed_words(machine, Guest(self.root.0 + 0x170))?;
                require(root == self.root.0 && slot == registers.r[3] && registers.r[0] & 0xffff == 60,
                    "queue allocation does not use the primary queue60 slot")?;
                StockPostStep::Allocate { slot: Guest(slot), object: registers.r[0], output: Guest(registers.r[1]) }
            }
            ([_, StockPostStep::Allocate { output, .. }], 0x725104) => {
                let [block] = fixed_words(machine, *output)?;
                require(registers.r[0] == 0 && block != 0 && block % 4 == 0, "queue allocation did not return a block")?;
                StockPostStep::Block { address: Guest(block) }
            }
            ([_, _, StockPostStep::Block { .. }], 0x725194) => {
                require(registers.r[0] == 0, "queue mode did not select task submission")?;
                StockPostStep::Mode { value: 0 }
            }
            ([_, StockPostStep::Allocate { object, .. }, StockPostStep::Block { address }, StockPostStep::Mode { .. }], 0x7251b4) => {
                let [root] = fixed_words(machine, Guest(0x96bd20))?;
                let [slot] = fixed_words(machine, Guest(self.root.0 + 0xac))?;
                require(root == self.root.0 && slot == registers.r[3] && registers.r[0] == *object && registers.r[1] == address.0,
                    "queue submission does not use the allocated block and primary task slot")?;
                require(fixed_words::<4>(machine, Guest(address.0 + 4))? == [self.header, 8, request.get(), 3],
                    "queue block does not contain the submitted plain message")?;
                StockPostStep::Submit { slot: Guest(slot), block: *address }
            }
            ([_, _, _, _, StockPostStep::Submit { .. }], 0x7251b8) => {
                require(registers.r[0] == 0, "task queue submission refused the plain block")?;
                StockPostStep::Submitted { status: 0 }
            }
            _ => return Err("unexpected plain queue post sequence".into()),
        };
        self.steps.push(step);
        Ok(())
    }
}

#[derive(Serialize)]
struct OwnedQueueAttempt {
    hook: Guest,
    allocation: Guest,
    submission: Guest,
    object: u32,
    block: Option<Guest>,
    released: bool,
}

struct OwnedPostProbe {
    root: Guest,
    hook: Guest,
    allocation: Guest,
    submission: Guest,
    release: Guest,
    shared_release: bool,
    descriptor: Option<Guest>,
    output: Option<(u32, Guest)>,
    block: Option<Guest>,
    released: bool,
}

impl OwnedPostProbe {
    fn arm(machine: &mut Machine, reader: Option<&Task60Probe>) -> Result<Self, String> {
        let [root] = fixed_words(machine, Guest(0x96bd20))?;
        let [allocation] = fixed_words(machine, Guest(root + 0x170))?;
        let [submission] = fixed_words(machine, Guest(root + 0xac))?;
        let [release] = fixed_words(machine, Guest(root + 0xf8))?;
        let [hook] = fixed_words(machine, Guest(0x4089ea94))?;
        let [capacity] = fixed_words(machine, Guest(0x40a0fa50 + 4 * 59))?;
        require(capacity == 16, "owned queue60 capacity differs")?;
        let probe = Self { root: Guest(root), hook: Guest(hook), allocation: Guest(allocation), submission: Guest(submission),
            release: Guest(release), shared_release: reader.is_some_and(|reader| reader.release == Guest(release)),
            descriptor: None, output: None, block: None, released: false };
        machine.traces.add_sites(&machine.session, probe.temporary_sites().map(|(pc, label)| (pc.0, label.to_owned())).collect())?;
        Ok(probe)
    }

    fn sites(&self) -> impl Iterator<Item = (Guest, &'static str)> + use<> {
        [self.hook, self.allocation, self.submission, self.release, Guest(STOCK_POST)].into_iter()
            .zip(["owned-queue-hook", "owned-queue-allocate", "owned-queue-submit", "owned-queue-release", "owned-queue-legacy"])
    }

    fn temporary_sites(&self) -> impl Iterator<Item = (Guest, &'static str)> + use<> {
        let shared = self.shared_release.then_some(self.release);
        self.sites().filter(move |(pc, _)| Some(*pc) != shared)
    }

    fn observe(&mut self, machine: &Machine, pc: Guest, registers: &Registers, request: NonZeroU32) -> Result<(), String> {
        let [root] = fixed_words(machine, Guest(0x96bd20))?;
        require(root == self.root.0, "owned queue changed the primary root")?;
        let header = u32::from_le_bytes([3, 0x4c, 59, 60]);
        if pc == Guest(STOCK_POST) {
            return Err("startup used the retained queue wrapper during its owned post".into());
        } else if pc == self.hook {
            require(self.descriptor.replace(Guest(registers.r[0])).is_none(), "owned queue ran more than one hook")?;
        } else if pc == self.allocation {
            let descriptor = self.descriptor.ok_or("owned queue allocates before the hook")?;
            let [observed_header, length, payload] = fixed_words(machine, descriptor)?;
            require(observed_header == header && length == 8 && fixed_words::<2>(machine, Guest(payload))? == [request.get(), 3],
                "owned queue hook changed the plain descriptor")?;
            require(self.output.replace((registers.r[0], Guest(registers.r[1]))).is_none() && registers.r[0] == LOADING_QUEUE_OBJECT,
                "owned queue did not allocate exactly once for queue60")?;
        } else if pc == self.submission {
            let (object, output) = self.output.ok_or("owned queue submits before allocation")?;
            let [block] = fixed_words(machine, output)?;
            require(self.block.is_none() && registers.r[0] == object && block != 0 && block % 4 == 0 && registers.r[1] == block,
                "owned queue does not submit the allocated block")?;
            require(fixed_words::<4>(machine, Guest(block + 4))? == [header, 8, request.get(), 3],
                "owned queue block does not contain the plain message")?;
            self.block = Some(Guest(block));
        } else {
            let (object, _) = self.output.ok_or("owned queue releases before allocation")?;
            require(!self.released && registers.r[0] == object && self.block == Some(Guest(registers.r[1])),
                "owned queue release does not match its single allocated block")?;
            self.released = true;
        }
        Ok(())
    }

    fn finish(self, case: StartupCase) -> Result<OwnedQueueAttempt, String> {
        let (object, _) = self.output.ok_or("plain owned queue did not attempt allocation")?;
        require(self.block.is_some() == (case != StartupCase::RefusedAllocation)
            && self.released == (case == StartupCase::RefusedSubmit), "plain owned queue took the wrong ownership path")?;
        Ok(OwnedQueueAttempt { hook: self.hook, allocation: self.allocation, submission: self.submission,
            object, block: self.block, released: self.released })
    }
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "kebab-case")]
enum QueueReceiver { Retained, Owned }

#[derive(Serialize)]
struct PlainReceive {
    receiver: QueueReceiver,
    task: TaskContext,
    block: Guest,
    request: NonZeroU32,
    wait_instructions: u64,
    release_instructions: u64,
}

#[derive(Serialize)]
struct CreditWait {
    word: u32,
    entered: u64,
    returned: u64,
    continuation: Guest,
    status: i32,
}

struct CreditProbe {
    wait: Guest,
    handles: [u32; 9],
    continuation: Option<Guest>,
    in_flight: Option<(u32, u64)>,
    completed: Vec<CreditWait>,
}

impl CreditProbe {
    fn watches(&self, pc: Guest) -> bool { pc == self.wait || self.continuation == Some(pc) }

    fn observe(&mut self, machine: &mut Machine, pc: Guest, registers: &Registers, instructions: u64) -> Result<(), String> {
        if pc == self.wait {
            let id = self.handles.iter().copied().filter(|id| *id != 0).nth(self.completed.len());
            let word = registers.r[0];
            require(self.in_flight.is_none() && id == Some(word & 0xffff) && registers.r[1] == u32::MAX,
                "Task60 waited for an unexpected initial credit")?;
            let continuation = registers.lr;
            require(continuation.0 % 4 == 0, "Task60 initial credit wait has no ARM continuation")?;
            match self.continuation {
                None => {
                    machine.traces.add_sites(&machine.session, [(continuation.0, "task60-credit-result".into())].into())?;
                    self.continuation = Some(continuation);
                }
                Some(prior) => require(prior == continuation, "Task60 changed its initial credit continuation")?,
            }
            self.in_flight = Some((word, instructions));
        } else if let Some((word, entered)) = self.in_flight.take() {
            require(instructions > entered, "Task60 credit returned before its wait")?;
            self.completed.push(CreditWait { word, entered, returned: instructions, continuation: pc, status: registers.r[0] as i32 });
        }
        Ok(())
    }

    fn finish(self, machine: &mut Machine) -> Result<Vec<CreditWait>, String> {
        require(self.in_flight.is_none() && self.completed.len() == self.handles.into_iter().filter(|id| *id != 0).count(),
            "Task60 entered receive before returning from all its initial credit waits")?;
        let mut sites = vec![self.wait];
        sites.extend(self.continuation);
        machine.traces.remove_sites(&machine.session, &sites)?;
        Ok(self.completed)
    }
}

struct Task60Probe {
    root: Guest,
    receive: Guest,
    release: Guest,
    receiver: QueueReceiver,
    pending: Option<(Guest, u64)>,
    credit_probe: Option<CreditProbe>,
    plain: Option<PlainReceive>,
}

impl Task60Probe {
    fn arm(machine: &mut Machine, receiver: QueueReceiver) -> Result<Self, String> {
        let [root] = fixed_words(machine, Guest(0x96bd20))?;
        let [receive] = fixed_words(machine, Guest(root + 0xc8))?;
        let [release] = fixed_words(machine, Guest(root + 0xf8))?;
        let [wait] = fixed_words(machine, Guest(root + 0x7c))?;
        let handles = fixed_words(machine, Guest(0x817700))?;
        machine.traces.add_sites(&machine.session, [(receive, "task60-queue-wait".into()),
            (release, "task60-queue-release".into()), (wait, "task60-credit-wait".into())].into())?;
        let credit_probe = Some(CreditProbe { wait: Guest(wait), handles, continuation: None, in_flight: None, completed: Vec::new() });
        Ok(Self { root: Guest(root), receive: Guest(receive), release: Guest(release), receiver, pending: None, credit_probe, plain: None })
    }

    fn watches(&self, pc: Guest) -> bool {
        pc == self.receive || pc == self.release || self.credit_probe.as_ref().is_some_and(|probe| probe.watches(pc))
    }

    fn observe(&mut self, machine: &mut Machine, contract: &Contract, pc: Guest, registers: &Registers,
        task: TaskContext, instructions: u64, credits: &mut Option<Vec<CreditWait>>) -> Result<(), String> {
        if let Some(probe) = self.credit_probe.as_mut().filter(|probe| probe.watches(pc)) {
            return probe.observe(machine, pc, registers, instructions);
        }
        if !self.watches(pc) || registers.r[0] != LOADING_QUEUE_OBJECT {
            return Ok(());
        }
        let [root] = fixed_words(machine, Guest(0x96bd20))?;
        let return_pc = registers.lr.0 & !0x4000_0000;
        let owner = match self.receiver {
            QueueReceiver::Retained => STOCK_RECEIVE,
            QueueReceiver::Owned => contract.body_start.0..contract.body_start.0 + contract.body_bytes,
        };
        require(root == self.root.0 && owner.contains(&return_pc), "Task60 service root or receive owner differs")?;
        if pc == self.receive {
            if let Some(probe) = self.credit_probe.take() {
                *credits = Some(probe.finish(machine)?);
            }
            require(registers.r[2] == u32::MAX, "Task60 receive is not an infinite wait")?;
            self.pending = Some((Guest(registers.r[1]), instructions));
        } else {
            let (output, wait_instructions) = self.pending.take().ok_or("Task60 released without receiving")?;
            let [block] = fixed_words(machine, output)?;
            require(block != 0 && block % 4 == 0 && block == registers.r[1] && wait_instructions < instructions,
                "Task60 does not release the block delivered by its wait")?;
            let [header, bytes] = fixed_words(machine, Guest(block + 4))?;
            if header as u16 == 0x4c03 {
                require(self.plain.is_none() && header.to_le_bytes()[3] == 60 && bytes == 8,
                    "Task60 plain receipt header or lifetime differs")?;
                let [id, kind] = fixed_words(machine, Guest(block + 12))?;
                let request = NonZeroU32::new(id).ok_or("Task60 plain receipt has no request ID")?;
                require(kind == 3, "Task60 plain receipt has the wrong command kind")?;
                self.plain = Some(PlainReceive { receiver: self.receiver, task, block: Guest(block), request,
                    wait_instructions, release_instructions: instructions });
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
struct PlainPost {
    task_query: SenderTaskQuery,
    query_instructions: Option<u64>,
    post_instructions: u64,
    return_instructions: Option<u64>,
    task: TaskContext,
    sender: u8,
    request: NonZeroU32,
    envelope: [u32; 6],
    status: Option<i32>,
    stock_queue: Vec<StockPostStep>,
    owned_queue: Option<OwnedQueueAttempt>,
}

fn startup_order(machine: &mut Machine, contract: &Contract, update: FileIdentity, output: &Path,
    case: StartupCase, startup_receive: Option<&Symbol>, sender: Option<StartupSender>,
    worker: (u32, QueueReceiver)) -> Result<(), String> {
    const STARTUP_ORDER_LIMIT: u64 = 70_000_000;
    let sites = [
        (0x73e048, "initcont-entry"), (0x73e0a4, "initcont-receive-call"),
        (0x73e0a8, "initcont-receive-return"),
        (0x73ebc0, "initcont-submit-loads"), (0x73cdb8, "initcont-submit-plain"),
        (0x73ebc4, "initcont-loads-return"), (0x73cdc0, "initcont-image5-transition"),
        (0x73c4a0, "initcont-enable"), (0x73e6b4, "initcont-set-channel-state"),
        (0xd985a4, "image5-entry"), (0xd986ac, "image5-return"),
        (0xec2668, "syscont-entry"), (0xec6ae8, "syscont-overlay3-wait"),
        (0xec8228, "syscont-overlay3-check"), (0x73b7a0, "overlay-wait-entry"),
        (0xec6aec, "syscont-overlay3-return"), (0xc22f60, "task1-entry"),
        (0xc23150, "task1-receive-return"), (0x110f9d8, "first-plain-hook"),
        (0x73be78, "overlay-release"), (0x73be7c, "overlay-release-return"),
        (0xec62e4, "syscont-operation-e8"), (0xec630c, "syscont-overlay0-return"),
        (0xc24530, "task1-resume-action"), (0xd0c3cc, "task1-resume-return"),
        (0xdb8838, "task1-resume-entry"), (0xdb8864, "task1-reissue-uilib-start"),
        (0xdb889c, "task1-replay-event"), (0xdb88d0, "task1-resume-notification"),
        (0xdb6804, "post-uilib-request"),
    ];
    let sites = sites.into_iter().chain(sender.as_ref().into_iter().flat_map(StartupSender::sites))
        .chain(sender.as_ref().map(|_| (worker.0, "task60-queue-entry")));
    machine.traces.bound_full_registers(NonZeroUsize::new(1024).expect("positive trace bound"));
    machine.traces.stop_labels.extend(sites.clone().map(|(_, name)| name.to_owned()));
    let task_capture = if sender.is_some() { TaskCapture::Logical } else { TaskCapture::Off };
    machine.traces.arm_with_task_capture(&machine.session, sites.flat_map(|(pc, name)| {
        [pc, pc | 0x4000_0000].map(|address| (address, name.to_owned()))
    }).collect(), task_capture)?;
    let mut query = None;
    let mut stock_post: Option<StockPostProbe> = None;
    let mut owned_post: Option<OwnedPostProbe> = None;
    let mut worker_probe = None;
    let mut credits = None;
    let mut plain_receive = None;
    let mut plain_post: Option<PlainPost> = None;
    let mut rows = Vec::new();
    let mut injection = None;
    let mut after_image5 = false;
    let mut receive_stack = None;
    if case != StartupCase::Observe {
        require(contract.plain_startup_state.is_some() && startup_receive.is_some(), "startup control needs the linked deadline owner")?;
        require(case.post_refusal_status().is_none() || sender.as_ref().is_some_and(|sender| sender.task_return.is_none()),
            "queue refusal needs the linked Task59 post owner")?;
        require(case != StartupCase::ReceiveTimeout || matches!(worker.1, QueueReceiver::Owned),
            "receive control needs the linked Task60 receive owner")?;
        machine.traces.stop_labels.insert("startup-park".into());
        machine.traces.add_sites(&machine.session, [(0x7240c8, "startup-park".into())].into())?;
    }
    while machine.instructions() < STARTUP_ORDER_LIMIT {
        machine.run(STARTUP_ORDER_LIMIT - machine.instructions());
        machine.require_running()?;
        for hit in std::mem::take(&mut machine.traces.hits) {
            let registers = registers(machine, hit.core)?;
            let pc = machine.session.board.read_register(hit.core, Register::Pc)?;
            require(hit.address == format!("0x{pc:x}"), "startup observation is not at the live boundary")?;
            let address = Guest(u32::try_from(pc).map_err(|_| "startup observation PC exceeds a word")?);
            let site = address.0 & !0x4000_0000;
            if worker_probe.as_ref().is_some_and(|probe: &Task60Probe| probe.watches(address))
                && (hit.core != 0 || !matches!(hit.task, Some(TaskContext::Available { task_id, context_depth, .. })
                    if matches!(task_id.get(), 59 | 60) && context_depth.get() == 0))
            {
                continue;
            }
            if sender.is_some() && hit.core == 0
                && let Some(task @ TaskContext::Available { task_id, context_depth, .. }) = hit.task
                && task_id.get() == 60 && context_depth.get() == 0
            {
                if site == worker.0 {
                    require(worker_probe.is_none(), "Task60 entered twice during startup")?;
                    worker_probe = Some(Task60Probe::arm(machine, worker.1)?);
                } else if let Some(probe) = &mut worker_probe {
                    probe.observe(machine, contract, address, &registers, task, hit.instructions, &mut credits)?;
                    if case == StartupCase::ReceiveTimeout && address == probe.receive
                        && registers.r[0] == LOADING_QUEUE_OBJECT && injection.is_none()
                    {
                        require(registers.lr.0 % 4 == 0, "Task60 receive does not have an ARM return boundary")?;
                        machine.session.board.write_register(0, Register::Arm32(arm::Register::R(0)), u64::from((-50i32) as u32))?;
                        machine.session.board.write_register(0, Register::Pc, u64::from(registers.lr.0))?;
                        injection = Some(serde_json::json!({"pc": pc, "instructions": hit.instructions, "status": -50, "task":task}));
                    }
                }
            }
            if let (Some(probe), Some(post)) = (&mut stock_post, &plain_post)
                && hit.core == 0 && registers.sp == probe.sp && STOCK_POST_SITES.iter().any(|&(pc, _)| pc == site)
            {
                probe.observe(machine, site, &registers, post.request)?;
            }
            if let (Some(probe), Some(post)) = (&mut owned_post, &plain_post)
                && probe.sites().any(|(address, _)| u64::from(address.0) == pc)
                && hit.core == 0
                && matches!(hit.task, Some(TaskContext::Available { task_id, context_depth, .. })
                    if task_id.get() == 59 && context_depth.get() == 0)
            {
                let address = Guest(pc as u32);
                probe.observe(machine, address, &registers, post.request)?;
                if (case == StartupCase::RefusedAllocation && address == probe.allocation)
                    || (case == StartupCase::RefusedSubmit && address == probe.submission)
                {
                    let body = contract.body_start.0..contract.body_start.0 + contract.body_bytes;
                    require(injection.is_none() && registers.lr.0 % 4 == 0 && body.contains(&registers.lr.0),
                        "queue refusal is not at its first owned return boundary")?;
                    machine.session.board.write_register(0, Register::Arm32(arm::Register::R(0)), u64::from((-50i32) as u32))?;
                    machine.session.board.write_register(0, Register::Pc, u64::from(registers.lr.0))?;
                    injection = Some(serde_json::json!({"pc": pc, "instructions": hit.instructions, "status": -50}));
                }
            }
            if let Some(sender) = &sender {
                if Some(site) == sender.task_return {
                    query = Some(SenderQuery { instructions: hit.instructions, value: registers.r[0], sp: registers.sp });
                } else if site == sender.post_call {
                    let owned = sender.task_return.is_none();
                    let observed_query = query.take();
                    let (queue, header, length, payload_address) = if owned {
                        let operation = u16::try_from(registers.r[2]).map_err(|_| "owned post operation exceeds halfword")?;
                        let [low, high] = operation.to_le_bytes();
                        (registers.r[1], u32::from_le_bytes([low, high, 59, 60]), 8, registers.r[3])
                    } else {
                        let [header, length, payload_address] = fixed_words(machine, Guest(registers.r[1]))?;
                        (registers.r[0], header, length, payload_address)
                    };
                    let [low, high, sender_byte, destination] = header.to_le_bytes();
                    if u16::from_le_bytes([low, high]) == 0x4c03 {
                        let task = hit.task.ok_or("plain post lacks logical task identity")?;
                        let TaskContext::Available { task_id, context_depth, .. } = task
                            else { return Err("plain post has no current task".into()); };
                        require(plain_post.is_none() && hit.core == 0 && context_depth.get() == 0 && task_id.get() == 59
                            && sender_byte == 59 && (owned || observed_query.as_ref().is_some_and(|query| {
                                query.value == u32::from(sender_byte) && query.sp == registers.sp && query.instructions < hit.instructions
                            })), "plain sender does not match the observed Task59")?;
                        require(queue == 60 && destination == 60 && length == 8, "plain queue header differs")?;
                        let [request, kind] = fixed_words(machine, Guest(payload_address))?;
                        let request = NonZeroU32::new(request).ok_or("plain post has no request ID")?;
                        let envelope = fixed_words(machine, Guest(sender.plain_envelope))?;
                        require(kind == 3 && envelope[0..2] == [1, request.get()] && envelope[4..6] == [0, 0],
                            "plain queue payload does not name its owned envelope")?;
                        if owned {
                            owned_post = Some(OwnedPostProbe::arm(machine, worker_probe.as_ref())?);
                        } else {
                            stock_post = Some(StockPostProbe::arm(machine, &registers, header)?);
                        }
                        plain_post = Some(PlainPost { task_query: sender.task_query,
                            query_instructions: observed_query.map(|query| query.instructions), post_instructions: hit.instructions,
                            return_instructions: None, task, sender: sender_byte, request, envelope, status: None,
                            stock_queue: Vec::new(), owned_queue: None });
                    }
                } else if site == sender.post_return && let Some(post) = plain_post.as_mut().filter(|post| post.status.is_none()) {
                    if let Some(probe) = owned_post.take() {
                        let sites: Vec<_> = probe.temporary_sites().map(|(pc, _)| pc).collect();
                        machine.traces.remove_sites(&machine.session, &sites)?;
                        post.owned_queue = Some(probe.finish(case)?);
                    } else {
                        let probe = stock_post.take().ok_or("plain stock queue observation is missing")?;
                        require(matches!(probe.steps.last(), Some(StockPostStep::Submitted { status: 0 })),
                            "plain queue return lacks the observed ownership transfer")?;
                        let sites: Vec<_> = StockPostProbe::sites().map(|(pc, _)| Guest(pc)).collect();
                        machine.traces.remove_sites(&machine.session, &sites)?;
                        post.stock_queue = probe.steps;
                    }
                    post.status = Some(registers.r[0] as i32);
                    post.return_instructions = Some(hit.instructions);
                }
            }
            if plain_post.as_ref().is_some_and(|post| post.status == Some(0))
                && worker_probe.as_ref().is_some_and(|probe| probe.plain.is_some())
            {
                let probe = worker_probe.take().ok_or("Task60 receipt lost its queue probe")?;
                machine.traces.remove_sites(&machine.session, &[probe.receive, probe.release])?;
                plain_receive = probe.plain;
            }
            let deferred = if matches!(site, 0xdb8838 | 0xdb8864 | 0xd0c3cc) {
                Some(words(machine, 0x14e32b0, 2)?)
            } else { None };
            let startup = contract.plain_startup_state.map(|address| words(machine, address.0, 4)).transpose()?;
            let notice = words(machine, contract.plain_receipt.notice.0, 2)?;
            let cycle = words(machine, contract.plain_receipt.final_cycle.0, 1)?[0];
            if site == 0xd986ac { after_image5 = true; }
            if case != StartupCase::Observe && injection.is_none() && hit.core == 0
                && let Some(state) = &startup
                && state[0] == 0 && state[1] != 0
            {
                if site == 0x73e0a4 && receive_stack.is_none() {
                    receive_stack = Some(registers.sp.0);
                    if case == StartupCase::TrafficExpiry {
                        machine.traces.stop_labels.insert("startup-receive-before-return".into());
                        machine.traces.add_sites(&machine.session, [(0x72541c, "startup-receive-before-return".into())].into())?;
                    }
                }
                let replace_deadline = match case {
                    StartupCase::QuietExpiry => site == 0x73e0a4 && after_image5,
                    StartupCase::TrafficExpiry if site == 0x72541c && registers.r[0] == 0 => {
                        let continuation = words(machine, registers.r[11], 1)?[0];
                        startup_receive.is_some_and(|symbol| (symbol.address..symbol.address + symbol.bytes).contains(&continuation))
                    }
                    _ => false,
                };
                if replace_deadline {
                    let address = contract.plain_startup_state.ok_or("startup control state absent")?;
                    let tick = u64::from(words(machine, 0x400c0800, 1)?[0]);
                    let next = (tick + u64::from(case == StartupCase::QuietExpiry)) * 30_000;
                    let original = u64::from(state[2]) | u64::from(state[3]) << 32;
                    require(next < original && cycle == 0, "startup expiry control is not before the original deadline and final cycle")?;
                    machine.session.board.write_memory(0, u64::from(address.0) + 8, &next.to_le_bytes())?;
                    injection = Some(serde_json::json!({"pc": pc, "instructions": hit.instructions,
                        "old_deadline": original, "deadline": next, "stack": receive_stack}));
                    if case == StartupCase::TrafficExpiry {
                        machine.traces.remove_sites(&machine.session, &[Guest(0x72541c)])?;
                    }
                } else if case == StartupCase::RefusedNotice && site == 0x73be7c && registers.r[7] == 3 {
                    require(notice == [0x360000, 0] && cycle == 0, "startup refusal control is not at the accepted final notification")?;
                    machine.session.board.write_memory(0, u64::from(contract.plain_receipt.notice.0) + 4, &(-50i32).to_le_bytes())?;
                    injection = Some(serde_json::json!({"pc": pc, "instructions": hit.instructions,
                        "old_status": 0, "status": -50, "stack": receive_stack}));
                }
            }
            rows.push(serde_json::json!({
                "site": hit.site, "address": hit.address, "core": hit.core, "sp": hit.sp,
                "instructions": hit.instructions, "tick": hit.tick, "lr": hit.lr, "r": registers.r[..4],
                "cycle": cycle, "deferred": deferred, "notice": notice, "plain_startup": startup,
                "initcont_message": words(machine, 0x957084, 1)?[0], "startup_columns": words(machine, 0x972e88, 3)?,
            }));
        }
        require(rows.len() <= 1024, "startup order exceeded its trace bound")?;
    }
    require(!rows.is_empty(), "startup order has no observed boundaries")?;
    require(case == StartupCase::Observe || injection.is_some(), "startup control did not reach its natural input")?;
    let terminal = contract.plain_startup_state.map(|address| words(machine, address.0, 4)).transpose()?;
    require(sender.is_none() || credits.is_some(), "startup did not finish Task60's initial credit waits")?;
    if sender.is_some() {
        let post = plain_post.as_ref().ok_or("startup did not issue the plain request")?;
        if let Some(status) = case.post_refusal_status() {
            require(worker_probe.as_ref().is_some_and(|probe| probe.plain.is_none())
                && post.status == Some(status) && terminal.as_deref() == Some(&[2, 0, 0, 0][..])
                && rows.iter().all(|row| row["site"] != "task1-resume-entry" && row["site"] != "first-plain-hook" && row["cycle"] == 0),
                "refused plain post published or reached the deferred replay")?;
        } else {
            require(post.status == Some(0) && terminal.as_ref().is_some_and(|state| state[1] == post.request.get()),
                "plain post does not bind to the accepted startup request")?;
            let received = plain_receive.as_ref().ok_or("Task60 never released the accepted plain request")?;
            let posted_block = post.owned_queue.as_ref().and_then(|attempt| attempt.block)
                .or_else(|| post.stock_queue.iter().find_map(|step| match step {
                    StockPostStep::Submit { block, .. } => Some(*block), _ => None,
                }));
            require(Some(received.block) == posted_block && received.request == post.request
                && received.release_instructions > post.post_instructions, "Task60 receipt does not match the Task59 post")?;
        }
    }
    let raw = serde_json::to_vec_pretty(&serde_json::json!({"update": update, "case": case, "injection": injection,
        "terminal": terminal, "rows": rows, "task60_credits": credits, "plain_post": plain_post, "plain_receive": plain_receive}))
        .map_err(|error| error.to_string())?;
    write(&output.join("startup-order.json"), &raw)
}

fn drive() -> Result<(), String> {
    let (mut args, selection) = parse_args()?;
    let run_path = take(&mut args, "--run")?;
    let update_path = take(&mut args, "--update")?;
    let rom_path = take(&mut args, "--boot-rom")?;
    let artifact = take(&mut args, "--artifact")?;
    let output = take(&mut args, "--output")?;
    let plain = args.remove("--plain-first");
    std::fs::create_dir(&output).map_err(|error| error.to_string())?;
    let (run_bytes, run_id) = identity(&run_path)?;
    let (update_bytes, update_id) = identity(&update_path)?;
    let (rom_bytes, rom_id) = identity(&rom_path)?;
    let (contract_bytes, contract_id) = identity(&artifact.join("runtime-contract.json"))?;
    let (body_bytes, body_id) = identity(&artifact.join("runtime.bin"))?;
    let (symbol_bytes, symbol_id) = identity(&artifact.join("runtime.symbols"))?;
    let contract: Contract = serde_json::from_slice(&contract_bytes).map_err(|error| error.to_string())?;
    let role = match (selection, role(&contract)?) {
        (Selection::Image5ReadRefusal, Role::FujiModSuccess) => Role::Image5ReadRefusal,
        (Selection::Image5ReadRefusal, _) => return Err("image5 read refusal requires the normal FujiMod drain policy".into()),
        (Selection::Startup(_), Role::FujiModSuccess) => Role::FujiModSuccess,
        (Selection::Startup(_), _) => return Err("startup order requires the normal FujiMod drain policy".into()),
        (Selection::LinkedPolicy, linked) => linked,
    };
    require(contract.schema == 3 && contract.firmware_sha256.is(SOURCE_UPDATE), "runtime source contract differs")?;
    require(run_id.sha256.is(RUN_SHA256) && rom_id.sha256.is(ROM_SHA256) && update_id.sha256 == contract.candidate_dat_sha256, "runtime input identity differs")?;
    require(body_id.sha256 == contract.body_sha256 && symbol_id.sha256 == contract.symbols_sha256 && body_bytes.len() == contract.body_bytes as usize, "runtime body identity differs")?;
    require(contract.deadline_policy.formed_once_per_request && contract.deadline_policy.cleanup_budget == 0 && contract.deadline_policy.timeout_ms != 0
        && contract.deadline_policy.counts_per_millisecond == 3000, "runtime deadline contract differs")?;
    require(contract.body_start.0 % 4 == 0 && contract.bss[0].0 >= contract.body_start.0 + contract.body_bytes && contract.bss[1].0 >= contract.bss[0].0 && contract.bss[1].0 <= 0xbf1a00, "bank fixed composition differs")?;
    let symbols = symbols(&symbol_bytes)?;
    let expected_entries = [(Entry::LoaderInit, "xm1_loading_startup", 0x73ac74), (Entry::LoaderRequest, "xm1_loading_legacy_request", 0x73ac94),
        (Entry::LoaderCancel, "xm1_loading_legacy_cancel", 0x73aca4), (Entry::WorkerReceive, "xm1_loading_overlay_receive", 0x73bd1c),
        (Entry::DecoderInit, "xm1_decoder_init", 0x6ae360),
        (Entry::DecoderFeed, "xm1_decoder_feed", 0x6ae500), (Entry::DecoderProgress, "xm1_decoder_progress", 0x6ae1dc),
        (Entry::DecoderComplete, "xm1_decoder_complete", 0x6ae310), (Entry::DecoderFinish, "xm1_decoder_finish", 0x6ae3f4)];
    require(contract.entries.len() == expected_entries.len(), "runtime export count differs")?;
    for (kind, name, veneer) in expected_entries {
        let export = contract.entries.iter().find(|entry| entry.kind == kind).ok_or("runtime export absent")?;
        let symbol = required(&symbols, name)?;
        require(export.symbol == name && export.veneer == Guest(veneer) && export.address == Guest(symbol.address) && export.bytes == symbol.bytes && symbol.bytes != 0, "runtime export binding differs")?;
    }
    for (name, address, bytes) in [
        ("XM1_LOADING_PLAIN_FINAL_OFFER", contract.plain_receipt.final_offer, 4),
        ("XM1_LOADING_PLAIN_NOTICE", contract.plain_receipt.notice, 8),
        ("XM1_LOADING_PLAIN_FINAL_CYCLE", contract.plain_receipt.final_cycle, 4),
    ] {
        let symbol = required(&symbols, name)?;
        require(address.0 == symbol.address && symbol.bytes == bytes && address.0 >= contract.bss[0].0
            && address.0.checked_add(bytes).is_some_and(|end| end <= contract.bss[1].0),
            "plain publication receipt does not bind its BSS symbol")?;
    }
    if let Some(address) = contract.plain_startup_state {
        let value = required(&symbols, "XM1_LOADING_STARTUP_PLAIN")?;
        require(value.address == address.0 && value.bytes == 16 && address.0 >= contract.bss[0].0
            && address.0.checked_add(16).is_some_and(|end| end <= contract.bss[1].0), "plain startup state differs")?;
    }
    let executable_path = std::env::current_exe().map_err(|error| error.to_string())?;
    let (_, executable_id) = identity(&executable_path)?;
    fujimod_emulator_exr2_board::register_board_builder();
    fujimod_emulator_models::register();
    let document = RunDocument::parse(&run_bytes)?;
    let mut session = run::open(&document, &ValidatedUpdate(update_bytes), &rom_bytes)?;
    session.board.set_execution_policy(document.execution_policy.into())?;
    let mut machine = Machine::new(document, session)?;
    require(machine.instructions() == 0, "runtime observer did not start from reset")?;
    let task_entry = required(&symbols, "xm1_loading_task")?.address;
    if let Selection::Startup(case) = selection {
        let receive = contract.plain_startup_state.map(|_| required(&symbols, "xm1_loading_startup_plain_receive")).transpose()?;
        let sender = contract.plain_startup_state.map(|_| StartupSender::bind(&contract, &symbols, &body_bytes)).transpose()?;
        let receiver = if symbols.iter().any(|(name, _)| name == "xm1_loading_take_task60") {
            QueueReceiver::Owned
        } else {
            QueueReceiver::Retained
        };
        return startup_order(&mut machine, &contract, update_id, &output, case, receive, sender, (task_entry, receiver));
    }
    if let Some(source) = plain {
        require(role == Role::FujiModSuccess, "plain first entry requires the normal FujiMod policy")?;
        let reporter = required(&symbols, "xm1_loading_report_plain_prefix")?;
        require(reporter.bytes != 0 && reporter.address >= contract.body_start.0 && reporter.address.checked_add(reporter.bytes)
            .is_some_and(|end| end <= contract.body_start.0 + contract.body_bytes), "plain reporter leaves the linked bank")?;
        return plain_entry::observe(&mut machine, Guest(task_entry), Guest(reporter.address), &contract, update_id, &source, &output);
    }
    let body_receive = {
        let mut found = symbols.iter().filter(|(name, symbol)| name.contains("xm1_executable_loading") && name.ends_with("6native12receive_once") && matches!(symbol.kind, 't' | 'T'));
        match (found.next(), found.next()) {
            (Some((_, symbol)), None) => symbol.address,
            _ => return Err("task60 receive iteration is not one bank function".into()),
        }
    };
    let body_startup = required(&symbols, "xm1_loading_startup")?.address;
    let body_request = required(&symbols, "xm1_loading_legacy_request")?.address;
    let body_cancel = required(&symbols, "xm1_loading_legacy_cancel")?.address;
    let decoder_entry = |kind| contract.entries.iter().find(|entry| entry.kind == kind).map(|entry| entry.address).ok_or("decoder export absent");
    let decoder_body = |suffix: &str| -> Result<Guest, String> {
        let mut matches = symbols.iter().filter(|(name, symbol)| name.contains("xm1_image5_decoder") && name.ends_with(suffix)
            && matches!(symbol.kind, 't' | 'T') && symbol.bytes != 0);
        match (matches.next(), matches.next()) {
            (Some((_, symbol)), None) => Ok(Guest(symbol.address)),
            _ => Err(format!("Task60 decoder operation {suffix} is not one bank function")),
        }
    };
    let decoder_init = decoder_body("11task60_init")?;
    let decoder_finish = decoder_body("13task60_finish")?;
    let legacy_finish = decoder_entry(Entry::DecoderFinish)?;
    let (mut read_control, channel_release) = if role == Role::Image5ReadRefusal {
        let release = required(&symbols, "xm1_power_semaphore_signal")?;
        require(release.kind == 'T' && release.bytes != 0 && release.address >= contract.body_start.0
            && release.address.checked_add(release.bytes).is_some_and(|end| end <= contract.body_start.0 + contract.body_bytes),
            "NAND channel release is not linked in the bank")?;
        let symbol = required(&symbols, "XM1_DECODER_STATE")?;
        require(symbol.bytes == 52 && symbol.address >= contract.bss[0].0
            && symbol.address.checked_add(symbol.bytes).is_some_and(|end| end <= contract.bss[1].0),
            "decoder state is not in the loaded BSS")?;
        (ReadControl::AwaitInit(Guest(symbol.address)), Some(Guest(release.address)))
    } else { (ReadControl::Disabled, None) };
    let deadline_calls_address = required(&symbols, "XM1_LOADING_DEADLINE_CALLS")?.address;
    let envelopes_address = required(&symbols, "XM1_LOADING_ENVELOPES")?.address;
    let text_ranges = loading_text(&symbols);
    let state_ranges = loading_state(&symbols, [contract.bss[0].0, contract.bss[1].0]);
    require(!text_ranges.is_empty() && !state_ranges.is_empty()
        && text_ranges.iter().all(|(address, bytes)| *address >= contract.body_start.0 && address + bytes <= contract.body_start.0 + contract.body_bytes),
        "loading-owned text or state is not in the bank")?;
    let mut sites: BTreeMap<u32, String> =
        [0x73ac74, 0x73ac94, 0x73aca4, task_entry, body_receive, body_startup, body_request, body_cancel, decoder_init.0, decoder_finish.0, 0x6ae360, 0x6ae3f4]
            .into_iter().map(|address| (address, "loading-runtime".into())).collect();
    for entry in contract.entries.iter().filter(|entry| entry.kind != Entry::WorkerReceive) {
        sites.insert(entry.address.0, "loading-runtime".into());
    }
    if role == Role::FujiModSuccess { sites.insert(IMAGE5_CONSUMER.0, "loading-runtime".into()); }
    machine.traces.bound_full_registers(NonZeroUsize::new(131_072).ok_or("zero trace bound")?);
    machine.traces.stop_labels = ["loading-runtime".into(), "loading-service".into(), "loading-callback".into(), "loading-return".into()].into();
    machine.traces.arm(&machine.session, sites)?;
    let mut cursor = 0usize;
    let mut events = Vec::new();
    let mut callbacks = Vec::new();
    let mut bss_publication: Option<BssPublication> = None;
    let mut publication_watch = None;
    let mut callback_kinds = BTreeMap::new();
    let mut body_installed = false;
    let mut state_zero = false;
    let mut transaction_started = false;
    let mut seen_requests = BTreeSet::new();
    let mut returns: BTreeMap<u32, u32> = BTreeMap::new();
    let limit = if role == Role::Image5ReadRefusal { READ_REFUSAL_LIMIT } else { LIMIT };
    let outcome = (|| -> Result<(), String> {
        loop {
            require(machine.instructions() < limit, "runtime observer deadline exhausted")?;
            let before = machine.instructions();
            machine.run(limit - before);
            machine.require_running()?;
            while cursor < machine.traces.hits.len() {
                let hit = &machine.traces.hits[cursor];
                cursor += 1;
                let core = hit.core;
                let pc = Guest(u32::from_str_radix(hit.address.trim_start_matches("0x"), 16).map_err(|_| "runtime trace address malformed")?);
                require(machine.session.board.read_register(core, Register::Pc)? == u64::from(pc.0), "runtime event is not at live PC")?;
                let regs = registers(&machine, core)?;
                if pc == Guest(body_startup) && !body_installed {
                    body_installed = true;
                    for (address, bytes) in &text_ranges {
                        let offset = (address - contract.body_start.0) as usize;
                        body_installed &= memory(&machine, *address, *bytes as usize)? == body_bytes[offset..offset + *bytes as usize];
                    }
                    machine.traces.add_sites(&machine.session, [(0x724cdc, "loading-service".into()), (0x725dd8, "loading-service".into())].into())?;
                    state_zero = true;
                    for (address, bytes) in &state_ranges {
                        state_zero &= memory(&machine, *address, *bytes as usize)?.iter().all(|byte| *byte == 0);
                    }
                    require(body_installed && state_zero, "loading-owned text or zero-once state differs at startup")?;
                    machine.session.board.transaction_watch_begin(vec![(0xfff52000, 0xfff53000)], 1_000_000)?;
                    transaction_started = true;
                }
                if pc == Guest(body_request) && !machine.traces.sites.contains_key(&0x72503c) {
                    machine.traces.add_sites(&machine.session, [(0x72503c, "loading-service".into())].into())?;
                }
                if pc == Guest(body_receive) {
                    let additions = [(0x725318, "loading-service".into()), (0x657114, "loading-service".into())]
                        .into_iter().filter(|(address, _)| !machine.traces.sites.contains_key(address)).collect();
                    machine.traces.add_sites(&machine.session, additions)?;
                }
                let descriptor = if pc == Guest(0x724cdc) {
                    let mut words = vec![regs.r[0]];
                    words.extend(self::words(&machine, regs.r[1], 2)?);
                    Some(words)
                } else if pc == Guest(0x725dd8) {
                    Some(words(&machine, regs.r[0], 7)?)
                } else { None };
                let envelope = if pc == Guest(0x72503c) {
                    let message = words(&machine, regs.r[1], 3)?;
                    let payload = words(&machine, message[2], 2)?;
                    let kind = u32::from(message[0] as u16).checked_sub(0x4c00).filter(|kind| *kind < 9).ok_or("owned task60 operation differs")?;
                    require(payload[1] == kind, "owned task60 message kind differs")?;
                    let record = words(&machine, envelopes_address + kind * 24, 6)?;
                    seen_requests.insert(kind);
                    let tick = words(&machine, 0x400c0800, 1)?;
                    Some([message, payload, record, tick].concat())
                } else if pc == Guest(0x725318) {
                    let message = words(&machine, regs.r[1], 3)?;
                    require(regs.r[0] == 60 && regs.r[2] == u32::MAX && message[1] == 8 && message[2] != 0, "owned task60 receive buffer differs")?;
                    Some(message)
                } else { None };
                let snapshot = state(&machine)?;
                match &mut read_control {
                    ReadControl::AwaitInit(decoder_address) if pc == decoder_init => {
                        require(core == 0 && snapshot.task == 60 && seen_requests.contains(&0),
                            "image5 refusal did not reach the expected Task60 decoder initialization")?;
                        require((contract.body_start.0..contract.body_start.0 + contract.body_bytes).contains(&regs.lr.0)
                            && !machine.traces.sites.contains_key(&regs.lr.0), "decoder initialization continuation is not a fresh bank site")?;
                        machine.traces.add_sites(&machine.session, [(regs.lr.0, "loading-return".into())].into())?;
                        read_control = ReadControl::AwaitReturn(InitReturn { pc: regs.lr, sp: regs.sp, decoder_address: *decoder_address });
                    }
                    ReadControl::AwaitReturn(init) if pc == init.pc => {
                        require(core == 0 && snapshot.task == 60 && regs.sp == init.sp && snapshot.nand_state == 0
                            && snapshot.handle == 0 && snapshot.latches[0] == 0, "decoder return is not before the image5 read")?;
                        let decoder = decoder_state(&machine, init.decoder_address)?;
                        require(decoder[0..2] == [1, 2] && decoder[2] != 0 && decoder[5..] == [0, 0x43e40000, 0, 0x40bf1a00, 0x43e40014, 0, 0, 60],
                            "decoder did not return initialized and idle")?;
                        require(words(&machine, 0x4061c00c, 1)?[0] == 0x4061c184 && words(&machine, 0x4061c188, 1)?[0] == SKIP_COUNT.0,
                            "stored skip-table publication differs before refusal")?;
                        let original_count = words(&machine, SKIP_COUNT.0, 1)?[0];
                        require(original_count <= SKIP_CAPACITY, "skip table already exceeds capacity")?;
                        let refused_count = SKIP_CAPACITY + 1;
                        machine.session.board.write_memory(core, u64::from(SKIP_COUNT.0), &refused_count.to_le_bytes())?;
                        require(words(&machine, SKIP_COUNT.0, 1)?[0] == refused_count, "refused skip count was not installed")?;
                        machine.traces.remove_sites(&machine.session, &[pc])?;
                        let release = channel_release.ok_or("NAND channel release site absent")?;
                        machine.traces.add_sites(&machine.session, [(release.0, "loading-service".into())].into())?;
                        read_control = ReadControl::Injected(ReadRefusal {
                            address: SKIP_COUNT, original_count, refused_count, instructions: machine.instructions(),
                            decoder_address: init.decoder_address, decoder, released_handle: None,
                            bss_before: Digest::of(&memory(&machine, IMAGE5_BSS.0, IMAGE5_BSS_BYTES)?),
                        });
                    }
                    ReadControl::Injected(witness) if Some(pc) == channel_release && snapshot.task == 60 && regs.r[0] == NAND_CHANNEL_RESOURCE => {
                        require(core == 0 && snapshot.nand_state == 1 && snapshot.token == 0
                            && regs.lr.0 >= contract.body_start.0 && regs.lr.0 < contract.body_start.0 + contract.body_bytes,
                            "refused read did not release its acquired idle NAND channel from the bank")?;
                        let handle = NonZeroU32::new(snapshot.handle).ok_or("idle NAND release has no channel handle")?;
                        require(witness.released_handle.replace(handle).is_none(), "NAND channel released more than once")?;
                    }
                    _ => {}
                }
                if pc == Guest(0x73ac94) && regs.r[1] != 0 {
                    callback_kinds.insert(regs.r[1], regs.r[0]);
                    if !machine.traces.sites.contains_key(&regs.r[1]) { machine.traces.add_sites(&machine.session, [(regs.r[1], "loading-callback".into())].into())?; }
                }
                if let Some(kind) = callback_kinds.get(&pc.0).copied() {
                    callbacks.push(Callback { kind, address: pc, argument: regs.r[0], failed: regs.r[1], instructions: machine.instructions() });
                    if role == Role::FujiModSuccess && kind == 0 && regs.r[1] == 0 && bss_publication.is_none() {
                        require(core == 0 && image5_matches(&machine, &contract.candidate_image5_sha256)?,
                            "committed image5 differs from the independent decode at success")?;
                        require(memory(&machine, IMAGE5_BSS.0, IMAGE5_BSS_BYTES)?.iter().all(|byte| *byte == 0),
                            "image5 BSS was not zero when success was delivered")?;
                        publication_watch = Some(watch_committed_image5(&mut machine)?);
                        bss_publication = Some(BssPublication { bytes: IMAGE5_BSS_BYTES, callback: machine.instructions(), consumer: None });
                    }
                }
                if pc == IMAGE5_CONSUMER {
                    let publication = bss_publication.as_mut().ok_or("image5 consumer ran before BSS publication")?;
                    let watch = publication_watch.take().ok_or("image5 consumer has no publication watch")?;
                    finish_image5_watch(&mut machine, watch, &output)?;
                    require(core == 0 && image5_matches(&machine, &contract.candidate_image5_sha256)?,
                        "committed image5 differs from the independent decode at its first consumer")?;
                    require(memory(&machine, IMAGE5_BSS.0, IMAGE5_BSS_BYTES)?.iter().all(|byte| *byte == 0),
                        "image5 BSS differed at its first observed consumer")?;
                    publication.consumer = Some(machine.instructions());
                    machine.traces.remove_sites(&machine.session, &[pc])?;
                }
                let link = regs.lr.0;
                events.push(Event { instructions: machine.instructions(), core, pc, registers: regs, state: snapshot.clone(), descriptor, envelope });
                if matches!(pc.0, 0x724cdc | 0x725dd8 | 0x72503c | 0x725318 | 0x657114) {
                    machine.traces.remove_sites(&machine.session, &[pc])?;
                    if !machine.traces.sites.contains_key(&link) {
                        machine.traces.add_sites(&machine.session, [(link, "loading-return".into())].into())?;
                        returns.insert(link, pc.0);
                    }
                } else if returns.remove(&pc.0).is_some() {
                    machine.traces.remove_sites(&machine.session, &[pc])?;
                }
                let terminal = match role {
                    Role::FujiModSuccess => snapshot.latches[0] == 1 && snapshot.latches[3] == 1 && snapshot.busy == 0 && snapshot.nand_state == 0
                        && seen_requests.contains(&0) && seen_requests.contains(&3) && callbacks.iter().any(|callback| callback.kind == 0 && callback.failed == 0)
                        && events.iter().any(|event| event.pc == decoder_init) && events.iter().any(|event| event.pc == decoder_finish)
                        && bss_publication.as_ref().is_some_and(|publication| publication.consumer.is_some()),
                    Role::RetentionControl => snapshot.busy == 1 && snapshot.nand_state == 2 && snapshot.handle != 0 && snapshot.latches[0] == 0
                        && callbacks.iter().any(|callback| callback.kind == 0 && callback.failed == 1),
                    Role::Image5ReadRefusal => callbacks.iter().any(|callback| callback.kind == 0),
                };
                if terminal { return Ok(()); }
            }
            require(machine.instructions() > before, "runtime observer made no progress")?;
        }
    })();
    let outcome = if let Some(watch) = publication_watch.take() {
        let stopped = finish_image5_watch(&mut machine, watch, &output);
        outcome.and(stopped).and(Err("image5 publication watch stopped before its first consumer".into()))
    } else { outcome };
    let transactions = if transaction_started { machine.session.board.transaction_watch_end()? } else { TransactionBatch { transactions: Vec::new(), omitted: 0 } };
    let starts = transactions.transactions.iter().filter(|row| row.operation == "write" && row.address == 0xfff5201c && row.value == 0x00300000).count();
    let outcome = outcome.and_then(|()| {
        let final_state = state(&machine)?;
        require(transactions.omitted == 0 && transactions.transactions.iter().all(|row| row.accepted), "runtime NAND transaction observation was refused or exhausted")?;
        match role {
            // The NAND window is shared with stock storage users; the owner alone issues 23 image5 + 27 plain block starts.
            Role::FujiModSuccess => require(starts >= 50 && final_state.nand_state == 0 && final_state.handle == 0 && final_state.token == 0 && final_state.latches[0] == 1 && final_state.latches[3] == 1 && final_state.busy == 0, "runtime successful read/stop/publication lifecycle differs")?,
            Role::RetentionControl => require(starts >= 1 && final_state.nand_state == 2 && final_state.handle != 0 && final_state.latches[0] == 0 && final_state.busy == 1, "runtime failed drain did not retain the storage lease")?,
            Role::Image5ReadRefusal => {
                let witness = read_control.injected().ok_or("image5 refusal did not inject the skip-table control")?;
                require(witness.released_handle.is_some() && final_state.nand_state == 0 && final_state.handle == 0 && final_state.token == 0,
                    "image5 refusal did not release NAND")?;
                require(final_state.latches[0] == 0 && final_state.busy == 1
                    && callbacks.iter().any(|callback| callback.kind == 0 && callback.failed == 1),
                    "image5 refusal published success or cleared busy")?;
                let mut quarantined = witness.decoder;
                quarantined[1] = 4;
                require(decoder_state(&machine, witness.decoder_address)? == quarantined
                    && !events.iter().any(|event| event.pc == decoder_finish || event.pc == legacy_finish),
                    "image5 refusal did not retain exactly the initialized decoder")?;
                require(witness.bss_before == Digest::of(&memory(&machine, IMAGE5_BSS.0, IMAGE5_BSS_BYTES)?),
                    "image5 refusal changed BSS while the decoder was retained")?;
                require(!transactions.transactions.iter().any(|row| row.operation == "write" && row.address == 0xfff5201c
                    && row.value == 0x00300000 && (u64::from(contract.body_start.0)..u64::from(contract.body_start.0 + contract.body_bytes)).contains(&row.pc)),
                    "refused image5 read started owned NAND DMA")?;
            }
        }
        Ok(final_state)
    });
    if let Err(error) = &outcome {
        let failure = serde_json::json!({
            "error": error, "role": role, "instructions": machine.instructions(), "machine_failure": machine.failure,
            "final_state": state(&machine).ok(), "seen_requests": seen_requests, "transaction_starts": starts,
            "transactions": transactions.transactions.len(), "deadline_calls": words(&machine, deadline_calls_address, 1).ok(),
            "callbacks": callbacks, "events": events, "image5_read_refusal": read_control.injected(), "image5_bss": bss_publication,
            "stop_context": (0..2usize).map(|core| (machine.session.board.read_register(core, Register::Pc).ok(), registers(&machine, core).ok())).collect::<Vec<_>>(),
        });
        write(&output.join("failure.json"), &serde_json::to_vec_pretty(&failure).map_err(|error| error.to_string())?)?;
    }
    let final_state = outcome?;
    require(machine.failure.is_none() && final_state.task == 60, "owned task60 context or machine state differs")?;
    let sends: Vec<_> = events.iter().filter(|event| event.pc == Guest(0x72503c)).collect();
    let receives: Vec<_> = events.iter().filter(|event| event.pc == Guest(0x725318)).collect();
    require(!sends.is_empty() && sends.len() == receives.len(), "owned task60 send/receive count differs")?;
    for event in sends {
        let envelope = event.envelope.as_ref().ok_or("owned task60 send envelope absent")?;
        // [header, length 8, data, id, kind, version, id, deadline lo, deadline hi, callback, argument, tick cell]
        require(envelope.len() == 12 && envelope[1] == 8 && envelope[5] == 1 && envelope[6] == envelope[3] && envelope[3] != 0,
            "owned task60 message or envelope record differs")?;
        // The deadline was formed from now = tick * 30000 + sub-tick at most one tick before this send.
        let deadline = u64::from(envelope[7]) | (u64::from(envelope[8]) << 32);
        let timeout = u64::from(contract.deadline_policy.timeout_ms) * contract.deadline_policy.counts_per_millisecond;
        let remaining = deadline.checked_sub(u64::from(envelope[11]) * 30_000).ok_or("envelope deadline precedes its send tick")?;
        require(remaining + 30_000 > timeout && remaining < timeout + 30_000, "envelope deadline is not the configured millisecond timeout")?;
    }
    let deadline_calls = words(&machine, deadline_calls_address, 1)?[0];
    require(deadline_calls as usize == receives.len(), "configured deadline provider was not called exactly once per posted request")?;
    let task = events.iter().filter_map(|event| event.descriptor.as_ref())
        .find(|descriptor| descriptor.len() == 7 && descriptor[0] == 60 && descriptor[4] == task_entry)
        .ok_or("owned task60 constructor was not called")?;
    require(task[2] == 4 && task[3] == 0xc00, "owned task60 constructor differs")?;
    let channel = events.iter().filter_map(|event| event.descriptor.as_ref())
        .find(|descriptor| descriptor.as_slice() == [60, 48, 16])
        .ok_or("owned queue60 constructor was not called")?;
    let _ = channel;
    require(events.iter().any(|event| event.pc == Guest(task_entry)) && events.iter().any(|event| event.pc == Guest(body_receive)), "owned task60 receiver did not execute")?;
    write(&output.join("trace.json"), &serde_json::to_vec_pretty(&machine.traces.hits).map_err(|error| error.to_string())?)?;
    let (_, trace_id) = identity(&output.join("trace.json"))?;
    let receipt = Receipt { schema: 1, role, run: run_id, update: update_id, rom: rom_id, executable: executable_id,
        contract: contract_id, body: body_id, symbols: symbol_id, staging_source: contract.staging_dat_sha256.clone(),
        policy: contract.deadline_policy, drain_scope: contract.drain_scope,
        events, callbacks, transactions, final_state, loading_text_installed: body_installed, loading_state_zero: state_zero,
        loading_text_ranges: text_ranges.len(), loading_state_ranges: state_ranges.len(), deadline_calls, instructions: machine.instructions(),
        machine_failure: machine.failure.clone(), trace: trace_id,
        image5_read_refusal: match read_control { ReadControl::Injected(witness) => Some(witness), _ => None },
        image5_committed_sha256: bss_publication.as_ref().and_then(|record| record.consumer.map(|_| contract.candidate_image5_sha256)),
        image5_bss: bss_publication,
        limits: vec![
            "FujiMod-3d90035d synchronous-copy drain is emulator-only".into(),
            match role {
                Role::RetentionControl => "retention control uses an explicit false external quiescence leaf".into(),
                Role::Image5ReadRefusal => "image5 read refusal uses a synthetic invalid skip-table count after decoder initialization".into(),
                Role::FujiModSuccess => "only the natural boot success route is observed".into(),
            },
            "physical NAND quiescence remains unproved".into(),
        ], passed: true };
    write(&output.join("receipt.json"), &serde_json::to_vec_pretty(&receipt).map_err(|error| error.to_string())?)?;
    Ok(())
}

fn main() -> ExitCode {
    match drive() { Ok(()) => ExitCode::SUCCESS, Err(error) => { eprintln!("{error}"); ExitCode::FAILURE } }
}

#[cfg(test)]
mod publication_tests {
    use super::*;

    #[test]
    fn equal_boundary_bytes_do_not_excuse_a_write_in_the_interval() {
        let empty = r#"{"enabled":true,"violation":null,"views":"fixed","records":[]}"#;
        let write = r#"{"enabled":true,"violation":null,"views":"fixed","records":[{"source":"cpu-write"}]}"#;
        assert!(require_unchanged_publication(serde_json::from_str(empty).unwrap()).is_ok());
        assert!(require_unchanged_publication(serde_json::from_str(write).unwrap()).is_err());
    }

    #[test]
    fn an_empty_watch_requires_fixed_live_views_without_a_violation() {
        for state in [
            r#"{"enabled":false,"violation":null,"views":"fixed","records":[]}"#,
            r#"{"enabled":true,"violation":null,"views":"observe","records":[]}"#,
            r#"{"enabled":true,"violation":"record limit","views":"fixed","records":[]}"#,
        ] {
            assert!(require_unchanged_publication(serde_json::from_str(state).unwrap()).is_err());
        }
    }
}
