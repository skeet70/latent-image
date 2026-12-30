//! Native contract wires judged by the observation `native_case::run` prints.

use fujimod_xm1::native_case;
use serde::Deserialize;
use std::collections::BTreeMap;

const CODE: u32 = 0x1000;
const EXIT: u32 = 0x10f0;
const STACK: u32 = 0x3000;
const SP: u32 = 0x3100;
const STUB: u32 = 0x2000;
const READ: u8 = 1;
const READ_WRITE: u8 = 3;
const READ_EXECUTE: u8 = 5;
const DEVICE: u8 = 10;

const BX_LR: u32 = 0xe12f_ff1e;
const LDR_PC_ENTRY_LITERAL: u32 = 0xe51f_f004;
const PUSH_LR: u32 = 0xe92d_4000;
const POP_PC: u32 = 0xe8bd_8000;
const POP_SINGLE_PC: u32 = 0xe49d_f004;
const ADD_R0_1: u32 = 0xe280_0001;
const STR_R0_R1_POST_4: u32 = 0xe481_0004;
const LDR_R0_R1: u32 = 0xe591_0000;

#[derive(Clone)]
struct Region {
    address: u32,
    size: u32,
    permission: u8,
    bytes: Vec<u8>,
}

#[derive(Clone)]
struct Stub {
    address: u32,
    inputs: Vec<(u8, u32)>,
    outputs: Vec<(u8, u32)>,
}

#[derive(Clone, Copy)]
enum MemoryTarget {
    Absolute(u32),
    Register(u8),
    Indirect(u8),
}

#[derive(Clone)]
struct ScriptMemory {
    target: MemoryTarget,
    offset: i32,
    bytes: Vec<u8>,
}

impl ScriptMemory {
    fn new(target: MemoryTarget, offset: i32, bytes: &[u8]) -> Self {
        Self { target, offset, bytes: bytes.to_vec() }
    }

    fn row(&self) -> String {
        let (kind, base) = match self.target {
            MemoryTarget::Absolute(address) => ("a", address),
            MemoryTarget::Register(register) => ("r", u32::from(register)),
            MemoryTarget::Indirect(register) => ("i", u32::from(register)),
        };
        let hex = hex_bytes(&self.bytes);
        format!("{kind} {base:x} {:x} {:x} {hex}\n", self.offset as u32, self.bytes.len())
    }
}

#[derive(Clone, Default)]
struct ScriptCall {
    inputs: Vec<(u8, u32)>,
    outputs: Vec<(u8, u32)>,
    reads: Vec<ScriptMemory>,
    writes: Vec<ScriptMemory>,
}

impl ScriptCall {
    fn scalar(inputs: &[(u8, u32)], outputs: &[(u8, u32)]) -> Self {
        Self { inputs: inputs.to_vec(), outputs: outputs.to_vec(), ..Self::default() }
    }
}

#[derive(Clone)]
struct ScriptStub {
    address: u32,
    calls: Vec<ScriptCall>,
}

/// One case: code at `CODE`, the exit inside the code region, a stack below `SP`.
#[derive(Clone)]
struct Case {
    entry: u32,
    exit: u32,
    registers: [u32; 16],
    instructions: u32,
    wall_ms: u32,
    regions: Vec<Region>,
    functions: Vec<(u32, u32)>,
    stubs: Vec<Stub>,
    scripts: Vec<ScriptStub>,
    /// The wire's CP14 identity token of a privileged case.
    identity: Option<String>,
    /// The wire's kernel row of a kernel case.
    kernel: Option<String>,
    stack_contexts: Option<String>,
    /// The wire's cache-register row of a kernel case.
    cache: Option<String>,
    /// The wire's provenance-retention row of a kernel case.
    provenance: Option<String>,
    resource8: bool,
    /// Bases of regions whose wire row carries the uncached-alias marker.
    aliases: Vec<u32>,
    /// The wire's access-coverage marker; region rows then name generated ids.
    coverage: bool,
}

/// A kernel case's wire row; `None` is `n`.
#[derive(Clone, Copy, Default)]
struct Kernel {
    stop: Option<u32>,
    tpidrurw: Option<u32>,
    cpacr: Option<u32>,
    fpexc: Option<u32>,
}

impl Kernel {
    fn row(self) -> String {
        let token = |value: Option<u32>| value.map_or("n".to_owned(), |value| format!("{value:x}"));
        format!("k {} {} {} {}", token(self.stop), token(self.tpidrurw), token(self.cpacr), token(self.fpexc))
    }
}

fn hex_bytes(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        hex.push(DIGITS[usize::from(byte >> 4)] as char);
        hex.push(DIGITS[usize::from(byte & 15)] as char);
    }
    hex
}

fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_le_bytes()).collect()
}

impl Case {
    fn new(code: &[u32]) -> Self {
        let mut bytes = vec![0u8; 0x100];
        bytes[..4 * code.len()].copy_from_slice(&words(code));
        let mut registers = [0u32; 16];
        registers[13] = SP;
        registers[14] = EXIT;
        registers[15] = 0x10;
        Self {
            entry: CODE,
            exit: EXIT,
            registers,
            instructions: 1000,
            wall_ms: 1000,
            regions: vec![
                Region { address: CODE, size: 0x100, permission: READ_EXECUTE, bytes },
                Region { address: STACK, size: 0x100, permission: READ_WRITE, bytes: vec![0; 0x100] },
            ],
            functions: vec![(CODE, 4 * code.len() as u32)],
            stubs: Vec::new(),
            scripts: Vec::new(),
            identity: None,
            kernel: None,
            stack_contexts: None,
            cache: None,
            provenance: None,
            resource8: false,
            aliases: Vec::new(),
            coverage: false,
        }
    }

    fn code(mut self, address: u32, code: &[u32]) -> Self {
        let offset = (address - CODE) as usize;
        self.regions[0].bytes[offset..offset + 4 * code.len()].copy_from_slice(&words(code));
        self
    }

    fn function(mut self, address: u32, size: u32) -> Self {
        self.functions.push((address, size));
        self
    }

    fn region(mut self, address: u32, permission: u8, bytes: &[u8]) -> Self {
        self.regions.push(Region { address, size: bytes.len() as u32, permission, bytes: bytes.to_vec() });
        self
    }

    fn aliased(mut self, address: u32, permission: u8, bytes: &[u8]) -> Self {
        self.aliases.push(address);
        self.region(address, permission, bytes)
    }

    fn coverage(mut self) -> Self {
        self.coverage = true;
        self
    }

    fn register(mut self, index: usize, value: u32) -> Self {
        self.registers[index] = value;
        self
    }

    fn stack_b(self) -> Self {
        self.region(STACK_B, READ_WRITE, &[0; 0x100])
    }

    fn stub(mut self, address: u32, inputs: &[(u8, u32)], outputs: &[(u8, u32)]) -> Self {
        self.stubs.push(Stub { address, inputs: inputs.to_vec(), outputs: outputs.to_vec() });
        self
    }

    fn script(mut self, address: u32, calls: Vec<ScriptCall>) -> Self {
        self.scripts.push(ScriptStub { address, calls });
        self
    }

    /// A `None` identity is the wire's `n` token.
    fn privileged(mut self, cpsr: u32, identity: Option<u32>) -> Self {
        self.registers[15] = cpsr;
        self.identity = Some(identity.map_or("n".to_owned(), |value| format!("i {value:x}")));
        self
    }

    /// A kernel case in SVC without a CP14 identity.
    fn kernel(mut self, kernel: Kernel) -> Self {
        self = self.privileged(SVC_ENTRY, None);
        self.kernel = Some(kernel.row());
        self
    }

    fn stacks(mut self, bounds: &[(u32, u32)]) -> Self {
        let pairs: Vec<String> = bounds.iter().map(|(low, high)| format!(" {low:x} {high:x}")).collect();
        self.stack_contexts = Some(format!("c {}{}", bounds.len(), pairs.concat()));
        self
    }

    fn context_row(mut self, row: &str) -> Self {
        self.stack_contexts = Some(row.to_owned());
        self
    }

    /// The `p` row of a case declaring SCTLR, CLIDR, CSSELR and `(selector, ccsidr)` pairs.
    fn cache(self, sctlr: u32, clidr: u32, csselr: u32, sizes: &[(u32, u32)]) -> Self {
        let pairs: Vec<String> = sizes.iter().map(|(selector, ccsidr)| format!(" {selector:x} {ccsidr:x}")).collect();
        self.cache_row(&format!("p {sctlr:x} {clidr:x} {csselr:x} {}{}", sizes.len(), pairs.concat()))
    }

    fn cache_row(mut self, row: &str) -> Self {
        self.cache = Some(row.to_owned());
        self
    }

    fn provenance_row(mut self, row: &str) -> Self {
        self.provenance = Some(row.to_owned());
        self
    }

    /// Four regions sharing page 0x4000: r, rw, r, an unmapped gap, then rw.
    fn shared_page(self) -> Self {
        self.region(0x4000, READ, &[0x44, 0x33, 0x22, 0x11])
            .region(0x4004, READ_WRITE, &[0; 4])
            .region(0x4008, READ, &[0xdd, 0xcc, 0xbb, 0xaa])
            .region(0x4010, READ_WRITE, &[1, 2, 3, 4])
    }

    fn wire(&self) -> String {
        self.wire_with(|_, region| hex_bytes(&region.bytes))
    }

    fn wire_with(&self, initial: impl Fn(usize, &Region) -> String) -> String {
        let mut header = match (self.resource8, self.scripts.is_empty()) {
            (false, true) => "FUJI_NATIVE_V1",
            (false, false) => "FUJI_NATIVE_SCRIPT_V1",
            (true, true) => "FUJI_NATIVE_RESOURCE8_V1",
            (true, false) => "FUJI_NATIVE_RESOURCE8_SCRIPT_V1",
        }.to_owned();
        if self.coverage {
            header += " a";
        }
        let mut text = format!(
            "{header}\ncortex-r5f-arm-le\n{:x} {:x} {} {}\n",
            self.entry, self.exit, self.instructions, self.wall_ms
        );
        let registers: Vec<String> = self.registers.iter().map(|value| format!("{value:x}")).collect();
        text += &registers.join(" ");
        if let Some(identity) = &self.identity {
            text += &format!("\n{identity}");
        }
        if let Some(kernel) = &self.kernel {
            text += &format!("\n{kernel}");
        }
        if let Some(contexts) = &self.stack_contexts {
            text += &format!("\n{contexts}");
        }
        if let Some(cache) = &self.cache {
            text += &format!("\n{cache}");
        }
        if let Some(provenance) = &self.provenance {
            text += &format!("\n{provenance}");
        }
        text += &format!("\n{} {} {}\n", self.regions.len(), self.functions.len(), self.stubs.len() + self.scripts.len());
        for (index, region) in self.regions.iter().enumerate() {
            let id = if self.coverage { format!(" region{index}") } else { String::new() };
            let marker = if self.aliases.contains(&region.address) { " u" } else { "" };
            text += &format!("{:x} {:x} {}{id}{marker} {}\n", region.address, region.size, region.permission, initial(index, region));
        }
        for (address, size) in &self.functions {
            text += &format!("{address:x} {size:x}\n");
        }
        for stub in &self.stubs {
            text += &format!("{:x} {} {}\n", stub.address, stub.inputs.len(), stub.outputs.len());
            for (register, value) in stub.inputs.iter().chain(&stub.outputs) {
                text += &format!("{register} {value:x}\n");
            }
        }
        for stub in &self.scripts {
            text += &format!("{:x} {}\n", stub.address, stub.calls.len());
            for call in &stub.calls {
                text += &format!("{} {} {} {}\n", call.inputs.len(), call.outputs.len(), call.reads.len(), call.writes.len());
                for (register, value) in call.inputs.iter().chain(&call.outputs) {
                    text += &format!("{register} {value:x}\n");
                }
                for memory in call.reads.iter().chain(&call.writes) {
                    text += &memory.row();
                }
            }
        }
        text
    }

    fn run(&self) -> Observed {
        observe(self.wire().as_bytes())
    }
}

#[derive(Deserialize)]
struct Memory {
    address: String,
    bytes: Option<String>,
}

#[derive(Clone, Deserialize, Debug, PartialEq)]
struct Event {
    address: String,
    inputs: BTreeMap<String, String>,
    outputs: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Trace {
    pc: String,
}

/// One declared function extent's executed-word and condition-outcome bitmaps.
#[derive(Clone, Deserialize, Debug, PartialEq)]
struct ExecutedExtent {
    base: String,
    bytes: String,
    executed: String,
    condition_passed: String,
    condition_failed: String,
}

/// A declared function extent the case reported without bitmaps.
#[derive(Clone, Deserialize, Debug, PartialEq)]
struct UnobservedExtent {
    base: String,
    bytes: String,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Read,
    Write,
    DeviceRead,
}

#[derive(Deserialize, Debug, PartialEq)]
struct Provenance {
    pc: String,
    kind: Kind,
    address: String,
    size: u32,
    value: String,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum BarrierTag {
    Barrier,
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Barrier {
    Dmb,
    Dsb,
    Isb,
}

#[derive(Deserialize, Debug, PartialEq)]
struct BarrierRow {
    pc: String,
    kind: BarrierTag,
    barrier: Barrier,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(untagged)]
enum Row {
    Access(Provenance),
    Barrier(BarrierRow),
    System(SystemRow),
    Maintenance(MaintenanceRow),
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum SystemTag {
    System,
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum SystemRegister {
    Tpidrurw,
    Fpexc,
    Sctlr,
    Csselr,
}

#[derive(Deserialize, Debug, PartialEq)]
struct SystemRow {
    pc: String,
    kind: SystemTag,
    register: SystemRegister,
    value: String,
}

fn system(pc: u32, register: SystemRegister, value: u32) -> Row {
    Row::System(SystemRow { pc: format!("0x{pc:08x}"), kind: SystemTag::System, register, value: format!("0x{value:08x}") })
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum MaintenanceTag {
    Maintenance,
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Maintenance {
    Iciallu,
    Icimvau,
    Dcimvac,
    Dcisw,
    Dccmvac,
    Dccsw,
    Dccimvac,
    Dccisw,
    InvalidateAllData,
}

#[derive(Deserialize, Debug, PartialEq)]
struct MaintenanceRow {
    pc: String,
    kind: MaintenanceTag,
    operation: Maintenance,
    value: String,
}

fn maintenance(pc: u32, operation: Maintenance, value: u32) -> Row {
    Row::Maintenance(MaintenanceRow {
        pc: format!("0x{pc:08x}"),
        kind: MaintenanceTag::Maintenance,
        operation,
        value: format!("0x{value:08x}"),
    })
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Returned,
    InstructionBudget,
    WallBudget,
    MemoryGuard,
    FetchGuard,
    UnknownCall,
    UnsupportedInstruction,
    StubContract,
    EngineError,
    StopAddress,
    InvalidCase,
}

/// Final values of a kernel case's declared TPIDRURW and FPEXC.
#[derive(Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct KernelRegisters {
    tpidrurw: Option<String>,
    fpexc: Option<String>,
    reserved: Option<String>,
}

#[derive(Clone, Copy, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
enum VfpEnable {
    Runner,
    Case,
}

#[derive(Deserialize, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
struct Vfp {
    enabled_by: VfpEnable,
    touched: bool,
}

/// One declared region's complete access bitmaps, one bit per region byte.
#[derive(Clone, Deserialize, Debug, PartialEq)]
struct CoverageRow {
    id: String,
    read: String,
    written: String,
    exposed: String,
}

#[derive(Deserialize)]
struct Observation {
    wire_version: u32,
    status: Status,
    instructions: String,
    registers: BTreeMap<String, String>,
    memory: Vec<Memory>,
    events: Vec<Event>,
    trace: Vec<Trace>,
    #[serde(default)]
    executed: Vec<ExecutedExtent>,
    #[serde(default)]
    executed_unobserved: Vec<UnobservedExtent>,
    #[serde(default)]
    coverage: Option<Vec<CoverageRow>>,
    memory_provenance_total: String,
    #[serde(default)]
    memory_provenance_limit: Option<String>,
    memory_provenance: Vec<Row>,
    #[serde(default)]
    kernel: Option<KernelRegisters>,
    #[serde(default)]
    vfp: Option<Vfp>,
}

struct Observed {
    returned: bool,
    observation: Observation,
}

fn observe(wire: &[u8]) -> Observed {
    let outcome = native_case::run(wire);
    let text = String::from_utf8(outcome.json).unwrap();
    let observation: Observation = serde_json::from_str(&text).unwrap_or_else(|error| panic!("{error}: {text}"));
    assert_eq!(observation.wire_version, 1, "{text}");
    Observed { returned: outcome.returned, observation }
}

fn word(text: &str) -> u32 {
    u32::from_str_radix(text.strip_prefix("0x").unwrap(), 16).unwrap()
}

impl Observed {
    fn status(&self) -> Status {
        self.observation.status
    }

    fn register(&self, name: &str) -> u32 {
        word(&self.observation.registers[name])
    }

    fn bytes(&self, address: u32) -> String {
        let label = format!("0x{address:08x}");
        let region = self.observation.memory.iter().find(|region| region.address == label).unwrap();
        region.bytes.clone().unwrap()
    }

    fn instructions(&self) -> u64 {
        self.observation.instructions.parse().unwrap()
    }

    fn trace(&self) -> Vec<u32> {
        self.observation.trace.iter().map(|entry| word(&entry.pc)).collect()
    }

    fn assert_stopped(&self, status: Status, pc: u32) {
        assert_eq!(self.status(), status);
        assert!(!self.returned);
        assert_eq!(self.register("pc"), pc);
    }

    fn assert_returned(&self) {
        assert_eq!(self.status(), Status::Returned);
        assert!(self.returned);
        assert_eq!(self.register("pc"), EXIT);
    }

    fn kernel(&self) -> &KernelRegisters {
        self.observation.kernel.as_ref().expect("a kernel observation")
    }

    fn coverage(&self, id: &str) -> &CoverageRow {
        self.observation
            .coverage
            .as_ref()
            .expect("a coverage observation")
            .iter()
            .find(|row| row.id == id)
            .unwrap_or_else(|| panic!("missing coverage row {id}"))
    }
}

fn branch(from: u32, to: u32, link: bool) -> u32 {
    let offset = (to.wrapping_sub(from).wrapping_sub(8) >> 2) & 0x00ff_ffff;
    (if link { 0xeb00_0000 } else { 0xea00_0000 }) | offset
}

fn bindings(pairs: &[(&str, u32)]) -> BTreeMap<String, String> {
    pairs.iter().map(|(name, value)| (name.to_string(), format!("0x{value:08x}"))).collect()
}

#[test]
fn smlabb_multiplies_signed_bottom_halves_and_returns_the_abi_result() {
    // smlabb r0, r0, r3, r1
    for (r0, r3, r1, product) in [(0x1234_fffe, 0xabcd_0003, 100, 94), (3, 0x1d0, 0x0159_6800, 0x0159_6d70)] {
        let observed = Case::new(&[0xe100_1380, BX_LR]).register(0, r0).register(1, r1).register(3, r3).run();
        observed.assert_returned();
        assert_eq!(observed.register("r0"), product);
        assert_eq!(observed.register("lr"), EXIT);
        assert_eq!(observed.instructions(), 2);
    }
}

#[test]
fn clz_counts_leading_zeros_including_a_zero_operand() {
    // clz r0, r1
    for (operand, zeros) in [(0x0001_0000, 15), (0, 32), (0x8000_0000, 0), (1, 31)] {
        let observed = Case::new(&[0xe16f_0f11, BX_LR]).register(1, operand).run();
        observed.assert_returned();
        assert_eq!(observed.register("r0"), zeros);
    }
}

#[test]
fn post_indexed_transfers_update_the_base_memory_and_provenance() {
    // str r0, [r1], #4; ldr r3, [r1], #4; ldr r2, [r1, #-8]
    let observed = Case::new(&[STR_R0_R1_POST_4, 0xe491_3004, 0xe511_2008, BX_LR])
        .region(0x4000, READ_WRITE, &[0, 0, 0, 0, 0x88, 0x77, 0x66, 0x55])
        .register(0, 0xdead_beef)
        .register(1, 0x4000)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r1"), 0x4008);
    assert_eq!(observed.register("r2"), 0xdead_beef);
    assert_eq!(observed.register("r3"), 0x5566_7788);
    assert_eq!(observed.bytes(0x4000), "efbeadde88776655");
    let entry = |pc: &str, kind: Kind, address: &str, value: &str| Row::Access(Provenance {
        pc: pc.into(),
        kind,
        address: address.into(),
        size: 4,
        value: value.into(),
    });
    assert_eq!(
        observed.observation.memory_provenance,
        [
            entry("0x00001000", Kind::Write, "0x00004000", "0x00000000deadbeef"),
            entry("0x00001004", Kind::Read, "0x00004004", "0x0000000055667788"),
            entry("0x00001008", Kind::Read, "0x00004000", "0x00000000deadbeef"),
        ]
    );
    assert_eq!(observed.observation.memory_provenance_total, "3");
}

#[test]
fn writable_and_read_only_subranges_of_one_page_keep_their_own_permissions() {
    let store = Case::new(&[STR_R0_R1_POST_4, BX_LR]).shared_page().register(0, 0xdead_beef);
    let accepted = store.clone().register(1, 0x4004).run();
    accepted.assert_returned();
    assert_eq!(accepted.bytes(0x4004), "efbeadde");
    assert_eq!(accepted.register("r1"), 0x4008);

    let load = Case::new(&[LDR_R0_R1, BX_LR]).shared_page().register(1, 0x4008).run();
    load.assert_returned();
    assert_eq!(load.register("r0"), 0xaabb_ccdd);

    for refused_at in [0x4000, 0x4008, 0x400c] {
        let refused = store.clone().register(1, refused_at).run();
        refused.assert_stopped(Status::MemoryGuard, CODE);
        assert_eq!(refused.instructions(), 1);
        assert_eq!(refused.register("r1"), refused_at, "the post-indexed base is not written back");
        assert_eq!(refused.register("r0"), 0xdead_beef);
        assert_eq!(refused.bytes(0x4000), "44332211");
        assert_eq!(refused.bytes(0x4004), "00000000");
        assert_eq!(refused.bytes(0x4008), "ddccbbaa");
        assert_eq!(refused.bytes(0x4010), "01020304");
        assert_eq!(refused.observation.memory_provenance_total, "0");
    }
}

#[test]
fn a_load_from_a_gap_inside_a_mapped_page_leaves_its_destination() {
    let observed = Case::new(&[LDR_R0_R1, BX_LR]).shared_page().register(0, 0x77).register(1, 0x400c).run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.register("r0"), 0x77);
}

#[test]
fn a_store_multiple_reaching_a_read_only_subrange_has_no_effect() {
    // stmia r2!, {r0, r1}
    let observed = Case::new(&[0xe8a2_0003, BX_LR])
        .shared_page()
        .register(0, 0x1111_1111)
        .register(1, 0x2222_2222)
        .register(2, 0x4004)
        .run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.bytes(0x4004), "00000000");
    assert_eq!(observed.bytes(0x4008), "ddccbbaa");
    assert_eq!(observed.register("r2"), 0x4004);
    assert_eq!(observed.observation.memory_provenance_total, "0");
}

#[test]
fn a_load_multiple_reaching_a_gap_leaves_every_destination() {
    // ldmia r2, {r0, r1}
    let observed = Case::new(&[0xe892_0003, BX_LR])
        .shared_page()
        .register(0, 0x77)
        .register(1, 0x88)
        .register(2, 0x4008)
        .run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.register("r0"), 0x77);
    assert_eq!(observed.register("r1"), 0x88);
}

#[test]
fn stores_to_read_only_and_unmapped_pages_are_refused_without_effects() {
    for (pointer, regions) in [(0x6000, true), (0x5000, false)] {
        let mut case = Case::new(&[STR_R0_R1_POST_4, BX_LR]).register(0, 0xdead_beef).register(1, pointer);
        if regions {
            case = case.region(0x6000, READ, &[9, 9, 9, 9]);
        }
        let observed = case.run();
        observed.assert_stopped(Status::MemoryGuard, CODE);
        assert_eq!(observed.register("r1"), pointer);
        if regions {
            assert_eq!(observed.bytes(0x6000), "09090909");
        }
    }
}

#[test]
fn a_doubleword_store_reaching_a_read_only_subrange_has_no_effect() {
    // strd r0, r1, [r2]
    let observed = Case::new(&[0xe1c2_00f0, BX_LR])
        .shared_page()
        .register(0, 0x1111_1111)
        .register(1, 0x2222_2222)
        .register(2, 0x4004)
        .run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.bytes(0x4004), "00000000");
    assert_eq!(observed.bytes(0x4008), "ddccbbaa");
    assert_eq!(observed.observation.memory_provenance_total, "0");
}

#[test]
fn register_offset_doublewords_admit_four_byte_aligned_transfers() {
    // ldrd r0, r1, [r2, r3]; strd r0, r1, [r2, r3]
    let loaded = Case::new(&[0xe182_00d3, BX_LR])
        .region(0x4004, READ, &[0x44, 0x33, 0x22, 0x11, 0xdd, 0xcc, 0xbb, 0xaa])
        .register(2, 0x4000)
        .register(3, 4)
        .run();
    loaded.assert_returned();
    assert_eq!(loaded.register("r0"), 0x1122_3344);
    assert_eq!(loaded.register("r1"), 0xaabb_ccdd);
    assert_eq!(loaded.register("r2"), 0x4000);
    assert_eq!(loaded.register("r3"), 4);

    let stored = Case::new(&[0xe182_00f3, BX_LR])
        .region(0x4004, READ_WRITE, &[0; 8])
        .register(0, 0x1122_3344)
        .register(1, 0xaabb_ccdd)
        .register(2, 0x4000)
        .register(3, 4)
        .run();
    stored.assert_returned();
    assert_eq!(stored.bytes(0x4004), "44332211ddccbbaa");
    assert_eq!(stored.register("r2"), 0x4000);
    assert_eq!(stored.register("r3"), 4);
}

#[test]
fn post_indexed_doubleword_stores_refuse_the_whole_transfer_before_writeback() {
    for word in [0xe0c2_00f8, 0xe082_00f3] {
        let observed = Case::new(&[word, BX_LR])
            .shared_page()
            .register(0, 0x1122_3344)
            .register(1, 0xaabb_ccdd)
            .register(2, 0x4004)
            .register(3, 8)
            .run();
        observed.assert_stopped(Status::MemoryGuard, CODE);
        assert_eq!(observed.bytes(0x4000), "44332211", "{word:#010x}");
        assert_eq!(observed.bytes(0x4004), "00000000", "{word:#010x}");
        assert_eq!(observed.bytes(0x4008), "ddccbbaa", "{word:#010x}");
        assert_eq!(observed.bytes(0x4010), "01020304", "{word:#010x}");
        assert_eq!(observed.register("r0"), 0x1122_3344, "{word:#010x}");
        assert_eq!(observed.register("r1"), 0xaabb_ccdd, "{word:#010x}");
        assert_eq!(observed.register("r2"), 0x4004, "{word:#010x}");
        assert_eq!(observed.register("r3"), 8, "{word:#010x}");
        assert_eq!(observed.observation.memory_provenance_total, "0", "{word:#010x}");
    }
}

#[test]
fn post_indexed_doubleword_loads_refuse_the_whole_transfer_before_writeback() {
    for word in [0xe0c2_00d8, 0xe082_00d3] {
        let observed = Case::new(&[word, BX_LR])
            .shared_page()
            .register(0, 0x77)
            .register(1, 0x88)
            .register(2, 0x4008)
            .register(3, 8)
            .run();
        observed.assert_stopped(Status::MemoryGuard, CODE);
        assert_eq!(observed.bytes(0x4000), "44332211", "{word:#010x}");
        assert_eq!(observed.bytes(0x4004), "00000000", "{word:#010x}");
        assert_eq!(observed.bytes(0x4008), "ddccbbaa", "{word:#010x}");
        assert_eq!(observed.bytes(0x4010), "01020304", "{word:#010x}");
        assert_eq!(observed.register("r0"), 0x77, "{word:#010x}");
        assert_eq!(observed.register("r1"), 0x88, "{word:#010x}");
        assert_eq!(observed.register("r2"), 0x4008, "{word:#010x}");
        assert_eq!(observed.register("r3"), 8, "{word:#010x}");
        assert_eq!(observed.observation.memory_provenance_total, "0", "{word:#010x}");
    }
}

#[test]
fn post_indexed_doubleword_stores_write_both_words_then_update_the_base() {
    for (word, base) in [(0xe0c2_00f8, 0x400c), (0xe082_00f3, 0x400c), (0xe082_00f2, 0x8008)] {
        let observed = Case::new(&[word, BX_LR])
            .region(0x4004, READ_WRITE, &[0; 8])
            .register(0, 0x1122_3344)
            .register(1, 0xaabb_ccdd)
            .register(2, 0x4004)
            .register(3, 8)
            .run();
        observed.assert_returned();
        assert_eq!(observed.bytes(0x4004), "44332211ddccbbaa", "{word:#010x}");
        assert_eq!(observed.register("r0"), 0x1122_3344, "{word:#010x}");
        assert_eq!(observed.register("r1"), 0xaabb_ccdd, "{word:#010x}");
        assert_eq!(observed.register("r2"), base, "{word:#010x}");
        assert_eq!(observed.register("r3"), 8, "{word:#010x}");
        assert_eq!(observed.observation.memory_provenance_total, "2", "{word:#010x}");
    }
}

#[test]
fn post_indexed_doubleword_loads_read_both_words_then_update_the_base() {
    for (word, base) in [(0xe0c2_00d8, 0x400c), (0xe082_00d3, 0x400c), (0xe082_00d2, 0x8008)] {
        let observed = Case::new(&[word, BX_LR])
            .region(0x4004, READ, &[0x44, 0x33, 0x22, 0x11, 0xdd, 0xcc, 0xbb, 0xaa])
            .register(0, 0x77)
            .register(1, 0x88)
            .register(2, 0x4004)
            .register(3, 8)
            .run();
        observed.assert_returned();
        assert_eq!(observed.bytes(0x4004), "44332211ddccbbaa", "{word:#010x}");
        assert_eq!(observed.register("r0"), 0x1122_3344, "{word:#010x}");
        assert_eq!(observed.register("r1"), 0xaabb_ccdd, "{word:#010x}");
        assert_eq!(observed.register("r2"), base, "{word:#010x}");
        assert_eq!(observed.register("r3"), 8, "{word:#010x}");
        assert_eq!(observed.observation.memory_provenance_total, "2", "{word:#010x}");
    }
}

#[test]
fn unpredictable_post_indexed_doublewords_are_refused_without_effects() {
    for word in [
        0xe0c0_00d8, 0xe0c1_00d8, 0xe0c0_00f8, 0xe0c1_00f8,
        0xe080_00d3, 0xe081_00d3, 0xe080_00f3, 0xe081_00f3,
        0xe082_00d0, 0xe082_00d1,
        0xe0e2_00d8, 0xe0e2_00f8, 0xe0a2_00d3, 0xe0a2_00f3,
    ] {
        let observed = Case::new(&[word, BX_LR])
            .region(0x4004, READ_WRITE, &[0; 16])
            .register(0, 0x4004)
            .register(1, 0x4004)
            .register(2, 0x4004)
            .register(3, 8)
            .run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.bytes(0x4004), "00000000000000000000000000000000", "{word:#010x}");
        assert_eq!(observed.register("r0"), 0x4004, "{word:#010x}");
        assert_eq!(observed.register("r1"), 0x4004, "{word:#010x}");
        assert_eq!(observed.register("r2"), 0x4004, "{word:#010x}");
        assert_eq!(observed.register("r3"), 8, "{word:#010x}");
        assert_eq!(observed.observation.memory_provenance_total, "0", "{word:#010x}");
    }
}

#[test]
fn a_register_doubleword_store_reaching_read_only_memory_has_no_first_store() {
    let observed = Case::new(&[0xe182_00f3, BX_LR])
        .shared_page()
        .register(0, 0x1122_3344)
        .register(1, 0xaabb_ccdd)
        .register(2, 0x4000)
        .register(3, 4)
        .run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.bytes(0x4004), "00000000");
    assert_eq!(observed.bytes(0x4008), "ddccbbaa");
    assert_eq!(observed.register("r2"), 0x4000);
    assert_eq!(observed.observation.memory_provenance_total, "0");
}

#[test]
fn a_register_doubleword_load_reaching_a_gap_leaves_both_destinations() {
    let observed = Case::new(&[0xe182_00d3, BX_LR])
        .region(0x4004, READ, &[0x44, 0x33, 0x22, 0x11])
        .register(0, 0x77)
        .register(1, 0x88)
        .register(2, 0x4000)
        .register(3, 4)
        .run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.register("r0"), 0x77);
    assert_eq!(observed.register("r1"), 0x88);
    assert_eq!(observed.register("r2"), 0x4000);
    assert_eq!(observed.observation.memory_provenance_total, "0");
}

#[test]
fn a_load_from_an_unmapped_page_leaves_its_destination_and_base() {
    // ldr r0, [r1], #4
    let observed = Case::new(&[0xe491_0004, BX_LR]).register(0, 0x77).register(1, 0x5000).run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.register("r0"), 0x77);
    assert_eq!(observed.register("r1"), 0x5000);
}

#[test]
fn a_single_register_pop_returns_through_nested_call_frames() {
    let case = Case::new(&[PUSH_LR, branch(CODE + 4, 0x1040, true), ADD_R0_1, POP_SINGLE_PC])
        .code(0x1040, &[PUSH_LR, ADD_R0_1, POP_SINGLE_PC])
        .function(0x1040, 12)
        .register(0, 40);
    for case in [case.clone(), case.kernel(Kernel::default())] {
        let observed = case.run();
        observed.assert_returned();
        assert_eq!(observed.register("r0"), 42);
        assert_eq!(observed.register("sp"), SP);
    }
}

#[test]
fn a_single_register_pop_cannot_return_to_another_declared_function() {
    let observed = Case::new(&[PUSH_LR, 0xe58d_0000, POP_SINGLE_PC])
        .code(0x1040, &[BX_LR])
        .function(0x1040, 4)
        .register(0, 0x1040)
        .run();
    observed.assert_stopped(Status::UnknownCall, CODE + 8);
    assert_eq!(observed.register("sp"), SP - 4);
}

#[test]
fn a_single_register_pop_cannot_read_past_its_stack_region() {
    let observed = Case::new(&[POP_SINGLE_PC]).run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.register("sp"), SP);
}

fn stub_call(r0: u32) -> Observed {
    Case::new(&[PUSH_LR, branch(0x1004, STUB, true), ADD_R0_1, POP_PC])
        .stub(STUB, &[(0, 5)], &[(0, 0x40), (1, 7)])
        .register(0, r0)
        .run()
}

#[test]
fn a_called_stub_applies_its_contract_and_returns_after_the_call() {
    let observed = stub_call(5);
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 0x41);
    assert_eq!(observed.register("r1"), 7);
    assert_eq!(observed.register("lr"), 0x1008);
    assert_eq!(observed.register("sp"), SP);
    assert_eq!(observed.instructions(), 4);
    assert_eq!(
        observed.observation.events,
        [Event {
            address: "0x00002000".into(),
            inputs: bindings(&[("r0", 5)]),
            outputs: bindings(&[("r0", 0x40), ("r1", 7)]),
        }]
    );
    assert!(observed.bytes(STACK).ends_with("f0100000"));
}

#[test]
fn a_called_stub_with_a_mismatched_input_is_a_contract_failure() {
    let observed = stub_call(6);
    observed.assert_stopped(Status::StubContract, 0x1004);
    assert!(observed.observation.events.is_empty());
    assert_eq!(observed.register("r0"), 6);
}

#[test]
fn scripted_calls_consume_ordered_scalar_and_memory_contracts() {
    let first = ScriptCall {
        inputs: vec![(0, 5), (13, SP - 4), (14, CODE + 8)],
        outputs: vec![(0, 7)],
        reads: vec![ScriptMemory::new(MemoryTarget::Absolute(0x4004), -4, &[1, 2, 3, 4])],
        writes: vec![ScriptMemory::new(MemoryTarget::Register(1), -4, &[5, 6, 7, 8])],
    };
    let second = ScriptCall {
        inputs: vec![(0, 8), (14, CODE + 16)],
        outputs: vec![(0, 9)],
        reads: vec![ScriptMemory::new(MemoryTarget::Register(1), -4, &[5, 6, 7, 8])],
        writes: vec![ScriptMemory::new(MemoryTarget::Absolute(0x4000), 4, &[9, 10, 11, 12])],
    };
    let observed = Case::new(&[PUSH_LR, branch(CODE + 4, STUB, true), ADD_R0_1, branch(CODE + 12, STUB, true), POP_PC])
        .register(0, 5)
        .register(1, 0x4004)
        .region(0x4000, READ_WRITE, &[1, 2, 3, 4, 0, 0, 0, 0])
        .script(STUB, vec![first, second])
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 9);
    assert_eq!(observed.bytes(0x4000), "05060708090a0b0c");
    assert_eq!(
        observed.observation.events,
        [
            Event {
                address: "0x00002000".into(),
                inputs: bindings(&[("r0", 5), ("sp", SP - 4), ("lr", CODE + 8)]),
                outputs: bindings(&[("r0", 7)]),
            },
            Event {
                address: "0x00002000".into(),
                inputs: bindings(&[("r0", 8), ("lr", CODE + 16)]),
                outputs: bindings(&[("r0", 9)]),
            },
        ]
    );
}

#[test]
fn scripted_scalar_mismatch_stops_before_declared_outputs() {
    let observed = Case::new(&[branch(CODE, STUB, false)])
        .register(0, 6)
        .region(0x4000, READ_WRITE, &[1, 2, 3, 4])
        .script(
            STUB,
            vec![ScriptCall {
                inputs: vec![(0, 5)],
                outputs: vec![(0, 9)],
                writes: vec![ScriptMemory::new(MemoryTarget::Absolute(0x4000), 0, &[5, 6, 7, 8])],
                ..ScriptCall::default()
            }],
        )
        .run();
    observed.assert_stopped(Status::StubContract, CODE);
    assert_eq!(observed.register("r0"), 6);
    assert_eq!(observed.bytes(0x4000), "01020304");
    assert!(observed.observation.events.is_empty());
}

#[test]
fn scripted_read_mismatch_stops_before_declared_outputs() {
    let observed = Case::new(&[branch(CODE, STUB, false)])
        .region(0x4000, READ_WRITE, &[1, 2, 3, 4])
        .script(
            STUB,
            vec![ScriptCall {
                outputs: vec![(0, 9)],
                reads: vec![ScriptMemory::new(MemoryTarget::Absolute(0x4000), 0, &[1, 2, 3, 5])],
                writes: vec![ScriptMemory::new(MemoryTarget::Absolute(0x4000), 0, &[5, 6, 7, 8])],
                ..ScriptCall::default()
            }],
        )
        .run();
    observed.assert_stopped(Status::StubContract, CODE);
    assert_eq!(observed.register("r0"), 0);
    assert_eq!(observed.bytes(0x4000), "01020304");
    assert!(observed.observation.events.is_empty());
}

#[test]
fn an_extra_scripted_call_fails_after_the_last_declared_call() {
    let observed = Case::new(&[PUSH_LR, branch(CODE + 4, STUB, true), branch(CODE + 8, STUB, true), POP_PC])
        .script(STUB, vec![ScriptCall::scalar(&[], &[(0, 7)])])
        .run();
    observed.assert_stopped(Status::StubContract, CODE + 8);
    assert_eq!(observed.register("r0"), 7);
    assert_eq!(
        observed.observation.events,
        [Event { address: "0x00002000".into(), inputs: bindings(&[]), outputs: bindings(&[("r0", 7)]) }]
    );
}

#[test]
fn an_empty_service_queue_allows_only_cases_that_skip_the_service() {
    let skipped = Case::new(&[BX_LR]).script(STUB, vec![]).run();
    assert_eq!(skipped.observation.status, Status::Returned);
    assert!(skipped.observation.events.is_empty());

    let called = Case::new(&[branch(CODE, STUB, false)]).script(STUB, vec![]).run();
    called.assert_stopped(Status::StubContract, CODE);
    assert!(called.observation.events.is_empty());
}

#[test]
fn returning_with_an_omitted_scripted_call_is_a_contract_failure() {
    let observed = Case::new(&[branch(CODE, STUB, false)])
        .script(STUB, vec![ScriptCall::scalar(&[], &[(0, 7)]), ScriptCall::scalar(&[], &[(0, 9)])])
        .run();
    observed.assert_stopped(Status::StubContract, EXIT);
    assert_eq!(observed.register("r0"), 7);
    assert_eq!(observed.observation.events.len(), 1);

    let uncalled = Case::new(&[BX_LR]).script(STUB, vec![ScriptCall::default()]).run();
    uncalled.assert_stopped(Status::StubContract, EXIT);
    assert!(uncalled.observation.events.is_empty());
}

#[test]
fn pending_scripted_calls_do_not_replace_an_execution_failure() {
    let observed = Case::new(&[LDR_R0_R1, BX_LR]).register(1, 0x5000).script(STUB, vec![ScriptCall::default()]).run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert!(observed.observation.events.is_empty());
}

#[test]
fn scripted_output_bytes_reach_the_indirect_fifth_argument_on_the_stack() {
    // push {lr}; sub sp, sp, #4; str r1, [sp]; bl STUB; ldr r0, [r1]; add sp, sp, #4; pop {pc}
    let observed = Case::new(&[
        PUSH_LR,
        0xe24d_d004,
        0xe58d_1000,
        branch(CODE + 12, STUB, true),
        LDR_R0_R1,
        0xe28d_d004,
        POP_PC,
    ])
    .register(1, 0x4000)
    .region(0x4000, READ_WRITE, &[0; 4])
    .script(
        STUB,
        vec![ScriptCall {
            inputs: vec![(13, SP - 8)],
            reads: vec![
                ScriptMemory::new(MemoryTarget::Register(13), 0, &0x4000u32.to_le_bytes()),
                ScriptMemory::new(MemoryTarget::Indirect(13), 0, &[0; 4]),
            ],
            writes: vec![ScriptMemory::new(MemoryTarget::Indirect(13), 0, &[0x12, 0x34, 0x56, 0x78])],
            ..ScriptCall::default()
        }],
    )
    .run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 0x7856_3412);
    assert_eq!(observed.register("sp"), SP);
    assert_eq!(observed.bytes(0x4000), "12345678");
    assert_eq!(
        observed.observation.events,
        [Event { address: "0x00002000".into(), inputs: bindings(&[("sp", SP - 8)]), outputs: bindings(&[]) }]
    );
}

#[test]
fn scripted_memory_ranges_and_pointer_overflow_are_memory_guards() {
    let invalid = [
        (MemoryTarget::Absolute(0x5000), 0, 0x4000),
        (MemoryTarget::Absolute(0x4006), 0, 0x4000),
        (MemoryTarget::Absolute(u32::MAX - 1), 0, 0x4000),
        (MemoryTarget::Absolute(0), -1, 0x4000),
        (MemoryTarget::Register(1), 0, 0x5000),
        (MemoryTarget::Register(1), 4, u32::MAX - 1),
        (MemoryTarget::Register(1), -1, 0),
        (MemoryTarget::Indirect(1), 0, 0x5000),
        (MemoryTarget::Indirect(1), 4, u32::MAX - 1),
        (MemoryTarget::Indirect(1), -1, 0),
        (MemoryTarget::Indirect(13), 0, 0x5000),
        (MemoryTarget::Indirect(13), 0, u32::MAX - 1),
    ];
    for (target, offset, pointer) in invalid {
        for write in [false, true] {
            let memory = ScriptMemory::new(target, offset, &[0; 4]);
            let call = if write {
                ScriptCall { writes: vec![memory], ..ScriptCall::default() }
            } else {
                ScriptCall { reads: vec![memory], ..ScriptCall::default() }
            };
            let observed = Case::new(&[branch(CODE, STUB, false)])
                .register(1, pointer)
                .region(0x4000, READ_WRITE, &[0; 8])
                .region(SP, READ_WRITE, &pointer.to_le_bytes())
                .script(STUB, vec![call])
                .run();
            observed.assert_stopped(Status::MemoryGuard, CODE);
            assert!(observed.observation.events.is_empty());
        }
    }
}

#[test]
fn scripted_writes_cannot_modify_read_only_memory() {
    for target in [MemoryTarget::Absolute(0x4000), MemoryTarget::Register(1), MemoryTarget::Indirect(13)] {
        let observed = Case::new(&[branch(CODE, STUB, false)])
            .register(1, 0x4000)
            .region(0x4000, READ, &[1, 2, 3, 4])
            .region(SP, READ, &0x4000u32.to_le_bytes())
            .script(
                STUB,
                vec![ScriptCall {
                    reads: vec![ScriptMemory::new(target, 0, &[1, 2, 3, 4])],
                    writes: vec![ScriptMemory::new(target, 0, &[5, 6, 7, 8])],
                    ..ScriptCall::default()
                }],
            )
            .run();
        observed.assert_stopped(Status::MemoryGuard, CODE);
        assert_eq!(observed.bytes(0x4000), "01020304");
        assert!(observed.observation.events.is_empty());
    }
}

#[test]
fn legacy_stub_wires_keep_repeatable_and_optional_calls() {
    let legacy = Case::new(&[PUSH_LR, branch(CODE + 4, STUB, true), branch(CODE + 8, STUB, true), POP_PC])
        .stub(STUB, &[(0, 5)], &[(0, 5)])
        .register(0, 5);
    let wire = legacy.wire();
    assert!(wire.starts_with("FUJI_NATIVE_V1\n"));
    assert!(wire.ends_with("2000 1 1\n0 5\n0 5\n"));
    let observed = observe(wire.as_bytes());
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 5);
    let event = Event { address: "0x00002000".into(), inputs: bindings(&[("r0", 5)]), outputs: bindings(&[("r0", 5)]) };
    assert_eq!(observed.observation.events, [event.clone(), event]);

    let uncalled = Case::new(&[BX_LR]).stub(STUB, &[], &[(0, 7)]).run();
    uncalled.assert_returned();
    assert_eq!(uncalled.register("r0"), 0);
    assert!(uncalled.observation.events.is_empty());
}

#[test]
fn legacy_wire_bytes_and_return_behavior_match_the_fixed_fixture() {
    let mut case = Case::new(&[BX_LR]);
    case.exit = CODE + 4;
    case.registers[13] = STACK + 8;
    case.registers[14] = CODE + 4;
    case.regions[0].size = 8;
    case.regions[0].bytes = words(&[BX_LR, 0]);
    case.regions[1].size = 8;
    case.regions[1].bytes = vec![0; 8];
    let fixture = concat!(
        "FUJI_NATIVE_V1\n",
        "cortex-r5f-arm-le\n",
        "1000 1004 1000 1000\n",
        "0 0 0 0 0 0 0 0 0 0 0 0 0 3008 1004 10\n",
        "2 1 0\n",
        "1000 8 5 1eff2fe100000000\n",
        "3000 8 3 0000000000000000\n",
        "1000 4\n",
    );
    assert_eq!(case.wire().as_bytes(), fixture.as_bytes());
    let observed = observe(fixture.as_bytes());
    assert!(observed.returned);
    assert_eq!(observed.status(), Status::Returned);
    assert_eq!(observed.register("pc"), CODE + 4);
    assert_eq!(observed.register("sp"), STACK + 8);
    assert!(observed.observation.events.is_empty());
}

#[test]
fn scripted_writes_over_an_exclusive_reservation_are_refused_before_all_outputs() {
    let observed = Case::new(&[
        PUSH_LR,
        LDREX_R1_R2,
        branch(CODE + 8, STUB, true),
        STREX_R3_R1_R2,
        POP_PC,
    ])
    .kernel(Kernel::default())
    .region(DATA, READ_WRITE, &words(&[5, 0]))
    .register(0, 17)
    .register(2, DATA)
    .register(3, 23)
    .script(STUB, vec![ScriptCall {
        outputs: vec![(0, 99)],
        writes: vec![
            ScriptMemory::new(MemoryTarget::Absolute(DATA + 4), 0, &8u32.to_le_bytes()),
            ScriptMemory::new(MemoryTarget::Register(2), 0, &9u32.to_le_bytes()),
        ],
        ..ScriptCall::default()
    }])
    .run();
    observed.assert_stopped(Status::UnsupportedInstruction, CODE + 8);
    assert_eq!(observed.bytes(DATA), "0500000000000000");
    assert_eq!(observed.register("r0"), 17);
    assert_eq!(observed.register("r1"), 5);
    assert_eq!(observed.register("r3"), 23);
    assert!(observed.observation.events.is_empty());
}

#[test]
fn combined_mapping_and_script_contracts_can_exceed_the_legacy_wire_cap() {
    const TWO_MIB: usize = 2 * 1024 * 1024;
    let payload = vec![9; TWO_MIB];
    let case = Case::new(&[branch(CODE, STUB, false)])
        .region(0x0040_0000, READ_WRITE, &vec![0; TWO_MIB])
        .region(0x0080_0000, READ, &vec![0; TWO_MIB - 0x200])
        .script(STUB, vec![ScriptCall {
            writes: vec![
                ScriptMemory::new(MemoryTarget::Absolute(0x0040_0000), 0, &payload),
                ScriptMemory::new(MemoryTarget::Absolute(0x0040_0000), 0, &payload),
            ],
            ..ScriptCall::default()
        }]);
    let wire = case.wire();
    assert!(wire.len() > native_case::MAX_WIRE_BYTES);
    let observed = observe(wire.as_bytes());
    observed.assert_returned();
    assert_eq!(observed.observation.events.len(), 1);
    assert_eq!(observed.bytes(0x0040_0000), "09".repeat(TWO_MIB));
}

#[test]
fn legacy_wires_above_the_original_byte_cap_remain_invalid() {
    let mut wire = Case::new(&[BX_LR]).wire();
    wire.extend(std::iter::repeat_n(' ', native_case::MAX_WIRE_BYTES + 1 - wire.len()));
    assert_eq!(observe(wire.as_bytes()).status(), Status::InvalidCase);
}

#[test]
fn an_immutable_entry_literal_reaches_its_declared_body_and_returns_ordinary_state() {
    for cpsr in [0x10, 0xa000_0010] {
        let observed = Case::new(&[LDR_PC_ENTRY_LITERAL, CODE + 0x40, 0xe3a0_0000, BX_LR])
            .code(CODE + 0x40, &[ADD_R0_1, 0xe581_0000, BX_LR])
            .function(CODE + 0x40, 12)
            .register(0, 40)
            .register(1, STACK)
            .register(4, 0x1234_5678)
            .register(15, cpsr)
            .run();
        observed.assert_returned();
        assert_eq!(observed.register("r0"), 41);
        assert_eq!(observed.register("r4"), 0x1234_5678);
        assert_eq!(observed.register("sp"), SP);
        assert_eq!(observed.register("lr"), EXIT);
        assert_eq!(observed.register("cpsr"), cpsr);
        assert!(observed.bytes(STACK).starts_with("29000000"));
        assert!(observed.observation.kernel.is_none());
    }
}

#[test]
fn a_nested_entry_literal_preserves_the_callers_return_frame() {
    let observed = Case::new(&[PUSH_LR, branch(CODE + 4, CODE + 0x40, true), ADD_R0_1, POP_PC])
        .code(CODE + 0x40, &[LDR_PC_ENTRY_LITERAL, CODE + 0x80])
        .function(CODE + 0x40, 8)
        .code(CODE + 0x80, &[ADD_R0_1, BX_LR])
        .function(CODE + 0x80, 8)
        .register(0, 40)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 42);
    assert_eq!(observed.register("sp"), SP);
}

#[test]
fn a_kernel_literal_stop_keeps_its_existing_stop_contract() {
    let observed = Case::new(&[LDR_PC_ENTRY_LITERAL, CODE + 0x80])
        .kernel(Kernel { stop: Some(CODE + 0x80), ..Kernel::default() })
        .register(0, 40)
        .run();
    observed.assert_stopped(Status::StopAddress, CODE + 0x80);
    assert_eq!(observed.register("r0"), 40);
    assert!(observed.observation.kernel.is_some());
}

#[test]
fn other_ordinary_pc_writes_do_not_acquire_a_literal_transfer_contract() {
    for instruction in [0xe59f_f000, 0xe51f_f008, 0xe591_f000, 0x151f_f004, 0xe1a0_f000] {
        let observed = Case::new(&[instruction, CODE + 0x40])
            .code(CODE + 0x40, &[BX_LR])
            .function(CODE + 0x40, 4)
            .register(0, CODE + 0x40)
            .register(1, CODE + 4)
            .run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.register("r0"), CODE + 0x40);
        assert_eq!(observed.register("sp"), SP);
    }
}

#[test]
fn an_entry_literal_cannot_start_in_the_middle_of_a_declared_function() {
    let observed = Case::new(&[0xe1a0_0000, LDR_PC_ENTRY_LITERAL, CODE + 0x40])
        .code(CODE + 0x40, &[BX_LR])
        .function(CODE + 0x40, 4)
        .run();
    observed.assert_stopped(Status::UnsupportedInstruction, CODE + 4);
}

#[test]
fn an_entry_literal_needs_its_second_word_in_the_same_immutable_function() {
    for permission in [None, Some(READ), Some(READ_WRITE), Some(READ_EXECUTE)] {
        let mut case = Case::new(&[LDR_PC_ENTRY_LITERAL])
            .region(CODE + 0x40, READ_EXECUTE, &words(&[BX_LR]))
            .region(EXIT, READ_EXECUTE, &words(&[0]))
            .function(CODE + 0x40, 4);
        case.regions[0].size = 4;
        case.regions[0].bytes.truncate(4);
        if let Some(permission) = permission {
            case = case.region(CODE + 4, permission, &words(&[CODE + 0x40]));
        }
        case.run().assert_stopped(Status::UnsupportedInstruction, CODE);
    }
}

#[test]
fn an_entry_literal_requires_a_positive_aligned_declared_executable_entry() {
    for (target, status) in [
        (0, Status::UnsupportedInstruction),
        (CODE + 0x42, Status::UnsupportedInstruction),
        (CODE + 0x44, Status::UnknownCall),
        (CODE + 0x80, Status::UnknownCall),
        (0x4000, Status::UnknownCall),
        (0x5000, Status::UnknownCall),
        (STACK, Status::UnknownCall),
        (STUB, Status::UnknownCall),
        (EXIT, Status::UnknownCall),
    ] {
        let observed = Case::new(&[LDR_PC_ENTRY_LITERAL, target])
            .code(CODE + 0x40, &[ADD_R0_1, BX_LR])
            .function(CODE + 0x40, 8)
            .region(0x5000, READ, &words(&[BX_LR]))
            .stub(STUB, &[], &[(0, 0x55)])
            .register(0, 40)
            .run();
        observed.assert_stopped(status, CODE);
        assert_eq!(observed.register("r0"), 40);
        assert_eq!(observed.register("lr"), EXIT);
        assert!(observed.observation.events.is_empty());
    }
}

#[test]
fn declaring_a_literal_target_does_not_make_nonexecutable_memory_executable() {
    for permission in [READ, READ_WRITE] {
        let observed = Case::new(&[LDR_PC_ENTRY_LITERAL, 0x4000])
            .region(0x4000, permission, &words(&[BX_LR]))
            .function(0x4000, 4)
            .run();
        assert_eq!(observed.status(), Status::InvalidCase);
    }
}

#[test]
fn an_entry_tail_stub_returns_to_the_exit_with_lr_preserved() {
    // bx r12
    let tail = Case::new(&[0xe12f_ff1c]).stub(STUB, &[(1, 7)], &[(0, 0x55)]).register(12, STUB);
    let observed = tail.clone().register(1, 7).run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 0x55);
    assert_eq!(observed.register("lr"), EXIT);
    assert_eq!(observed.instructions(), 1);
    assert_eq!(observed.observation.events.len(), 1);

    let mismatch = tail.register(1, 8).run();
    mismatch.assert_stopped(Status::StubContract, CODE);
    assert!(mismatch.observation.events.is_empty());
}

fn nested_tail(inner: &[u32], r1: u32) -> Observed {
    Case::new(&[PUSH_LR, branch(0x1004, 0x1040, true), ADD_R0_1, POP_PC])
        .code(0x1040, inner)
        .function(0x1040, 4 * inner.len() as u32)
        .stub(STUB, &[(1, 7)], &[(0, 0x55)])
        .register(1, r1)
        .run()
}

#[test]
fn a_nested_tail_stub_returns_to_the_tracked_caller() {
    let observed = nested_tail(&[branch(0x1040, STUB, false)], 7);
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 0x56);
    assert_eq!(observed.register("lr"), 0x1008);
    assert_eq!(observed.instructions(), 5);
    assert_eq!(observed.observation.events.len(), 1);

    let mismatch = nested_tail(&[branch(0x1040, STUB, false)], 8);
    mismatch.assert_stopped(Status::StubContract, 0x1040);
    assert_eq!(mismatch.register("lr"), 0x1008);
    assert!(mismatch.observation.events.is_empty());
}

#[test]
fn a_tail_stub_with_a_link_outside_the_tracked_frame_is_an_unknown_call() {
    // mov lr, #0; b STUB
    let observed = nested_tail(&[0xe3a0_e000, branch(0x1044, STUB, false)], 7);
    observed.assert_stopped(Status::UnknownCall, 0x1044);
    assert!(observed.observation.events.is_empty());
}

#[test]
fn a_call_to_an_undeclared_target_is_an_unknown_call() {
    let observed = Case::new(&[branch(CODE, 0x1080, true), BX_LR]).run();
    observed.assert_stopped(Status::UnknownCall, CODE);
    assert_eq!(observed.instructions(), 1);
}

#[test]
fn falling_past_a_retired_function_body_is_an_unknown_call() {
    // mov r0, #1, then executable bytes outside the declared function
    let mut case = Case::new(&[0xe3a0_0001, BX_LR]);
    case.functions = vec![(CODE, 4)];
    let observed = case.run();
    observed.assert_stopped(Status::UnknownCall, CODE + 4);
    assert_eq!(observed.register("r0"), 1);
    assert_eq!(observed.instructions(), 1);
}

#[test]
fn fetches_outside_executable_regions_are_fetch_guards() {
    let other_page = Case::new(&[branch(CODE, 0x4000, false)]).region(0x4000, READ_WRITE, &words(&[BX_LR])).run();
    other_page.assert_stopped(Status::FetchGuard, 0x4000);
    assert_eq!(other_page.instructions(), 1);

    let same_page = Case::new(&[branch(CODE, 0x1100, false)]).region(0x1100, READ_WRITE, &words(&[BX_LR])).run();
    same_page.assert_stopped(Status::FetchGuard, 0x1100);
    assert_eq!(same_page.instructions(), 1);
}

#[test]
fn the_instruction_budget_stops_before_the_next_entry() {
    // b .
    let mut case = Case::new(&[0xeaff_fffe]);
    case.instructions = 5;
    let observed = case.run();
    observed.assert_stopped(Status::InstructionBudget, CODE);
    assert_eq!(observed.instructions(), 5);
    assert_eq!(observed.observation.trace.len(), 5);
    assert!(observed.observation.trace.iter().all(|entry| entry.pc == "0x00001000"));
}

#[test]
fn the_wall_budget_stops_a_long_loop() {
    let mut case = Case::new(&[0xeaff_fffe]);
    case.instructions = 4_000_000;
    case.wall_ms = 1;
    let observed = case.run();
    assert_eq!(observed.status(), Status::WallBudget);
    assert!(!observed.returned);
    assert!(observed.instructions() < 4_000_000);
}

#[test]
fn cortex_r4f_exclusions_are_refused_before_they_execute() {
    // sdiv r0, r0, r1; udiv r0, r0, r1; sdiveq r0, r0, r1 with Z clear; mrc p15, 0, r0, c0, c0, 5
    for word in [0xe710_f110, 0xe730_f110, 0x0710_f110, 0xee10_0fb0] {
        let observed = Case::new(&[word, BX_LR]).register(0, 9).register(1, 3).run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.register("r0"), 9, "{word:#010x}");
        assert_eq!(observed.instructions(), 1);
    }
}

#[test]
fn register_apsr_writes_change_only_the_selected_nzcvq_and_ge_bits() {
    for (instruction, source, expected) in [
        (0xe128_f00c, 0xffff_ffff, 0xf800_0010),
        (0xe12c_f00c, 0xffff_ffff, 0xf80f_0010),
        (0xe128_f00c, 0x000f_ffff, 0x0000_0010),
        (0xe12c_f00c, 0x000a_ffff, 0x000a_0010),
    ] {
        let observed = Case::new(&[instruction, BX_LR]).register(12, source).run();
        observed.assert_returned();
        assert_eq!(observed.register("cpsr"), expected, "{instruction:#010x}");
        assert_eq!(observed.register("r12"), source);
        assert_eq!(observed.observation.memory_provenance_total, "0");
    }
}

#[test]
fn nzcvq_writes_preserve_ge_and_nzcvqg_writes_can_clear_every_application_flag() {
    let preserved = Case::new(&[0xe12c_f001, 0xe128_f00c, BX_LR])
        .register(1, 0xa80a_ffff)
        .register(12, 0x5005_ffff)
        .run();
    preserved.assert_returned();
    assert_eq!(preserved.register("cpsr"), 0x500a_0010);
    let cleared = Case::new(&[0xe12c_f001, 0xe12c_f00c, BX_LR])
        .register(1, 0xffff_ffff)
        .register(12, 0)
        .run();
    cleared.assert_returned();
    assert_eq!(cleared.register("cpsr"), 0x10);
}

#[test]
fn condition_false_apsr_writes_preserve_the_application_flags() {
    for instruction in [0x0128_f00c, 0x012c_f00c] {
        let observed = Case::new(&[instruction, BX_LR]).register(12, 0xffff_ffff).run();
        observed.assert_returned();
        assert_eq!(observed.register("cpsr"), 0x10);
    }
}

fn assert_status_write_has_no_effect(case: &Case, observed: &Observed) {
    observed.assert_stopped(Status::UnsupportedInstruction, CODE);
    for (index, label) in ["r0", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "r12", "sp", "lr", "cpsr"].iter().enumerate() {
        assert_eq!(observed.register(label), case.registers[index], "{label}");
    }
    for region in &case.regions {
        let expected: String = region.bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(observed.bytes(region.address), expected);
    }
    assert_eq!(observed.observation.memory_provenance_total, "0");
}

#[test]
fn other_register_status_masks_and_spsr_targets_are_refused_without_effects() {
    for saved_status in [0, 1 << 22] {
        for mask in 0..16 {
            if saved_status == 0 && matches!(mask, 8 | 12) {
                continue;
            }
            let instruction = 0xe120_f00c | saved_status | (mask << 16);
            let case = Case::new(&[instruction, STR_R0_R1_POST_4, BX_LR])
                .region(0x4000, READ_WRITE, &[0x44, 0x33, 0x22, 0x11])
                .register(0, 9)
                .register(1, 0x4000)
                .register(12, 0xffff_ffff)
                .register(15, 0xa000_0010);
            let observed = case.run();
            assert_status_write_has_no_effect(&case, &observed);
        }
    }
}

#[test]
fn immediate_status_writes_pc_sources_and_condition_false_control_writes_still_refuse() {
    for instruction in [
        0xe321_f0ff, 0xe322_f0ff, 0xe324_f0ff, 0xe329_f0ff, 0xe32f_f0ff,
        0xe328_f20f, 0xe368_f20f, 0xe128_f00f, 0xe12c_f00f, 0x0121_f00c,
    ] {
        let case = Case::new(&[instruction, BX_LR]).register(12, 0xffff_ffff);
        let observed = case.run();
        assert_status_write_has_no_effect(&case, &observed);
    }
}

#[test]
fn an_undefined_instruction_is_unsupported() {
    // udf #0
    let observed = Case::new(&[0xe7f0_00f0, BX_LR]).register(0, 9).run();
    observed.assert_stopped(Status::UnsupportedInstruction, CODE);
    assert_eq!(observed.register("r0"), 9);
}

#[test]
fn hints_status_writes_and_synchronization_primitives_are_refused_before_they_execute() {
    // nop; yield; wfi; msr cpsr_f, #0xf0000000; msr cpsr_fc, r0; swp r0, r1, [r2]; ldrex r0, [r2]; strex r0, r1, [r2]
    for word in [0xe320_f000, 0xe320_f001, 0xe320_f003, 0xe328_f20f, 0xe129_f000, 0xe102_0091, 0xe192_0f9f, 0xe182_0f91] {
        let observed = Case::new(&[word, BX_LR])
            .region(0x4000, READ_WRITE, &[0x44, 0x33, 0x22, 0x11])
            .register(0, 9)
            .register(1, 3)
            .register(2, 0x4000)
            .run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.register("r0"), 9, "{word:#010x}");
        assert_eq!(observed.bytes(0x4000), "44332211", "{word:#010x}");
        assert_eq!(observed.instructions(), 1);
    }
}

#[test]
fn user_barriers_are_ordered_markers_and_other_synchronization_words_stay_refused() {
    // dmb ish; dsb sy; isb sy
    let observed = Case::new(&[0xf57f_f05b, DSB_SY, ISB_SY, BX_LR]).register(0, 9).run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 9);
    assert_eq!(
        observed.observation.memory_provenance,
        [barrier(CODE, Barrier::Dmb), barrier(CODE + 4, Barrier::Dsb), barrier(CODE + 8, Barrier::Isb)]
    );
    // ldrex r0, [r2]; cpsid i; mcr p15, 0, r5, c7, c10, 5; dmb #0; isb #11; dsb #1
    for word in [0xe192_0f9f, 0xf10c_0080, CP15_DMB_R5, 0xf57f_f050, 0xf57f_f06b, 0xf57f_f041] {
        let observed = Case::new(&[word, BX_LR]).region(0x4000, READ_WRITE, &[0x44, 0x33, 0x22, 0x11]).register(0, 9).register(2, 0x4000).run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.register("r0"), 9, "{word:#010x}");
        assert!(observed.observation.memory_provenance.is_empty(), "{word:#010x}");
    }
}

#[test]
fn a_privileged_case_without_a_kernel_records_barriers() {
    // dmb ish; dsb sy; isb sy
    let observed = Case::new(&[0xf57f_f05b, DSB_SY, ISB_SY, BX_LR]).privileged(SVC_ENTRY, None).register(0, 9).run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 9);
    assert!(observed.observation.kernel.is_none());
    assert_eq!(
        observed.observation.memory_provenance,
        [barrier(CODE, Barrier::Dmb), barrier(CODE + 4, Barrier::Dsb), barrier(CODE + 8, Barrier::Isb)]
    );
}

#[test]
fn mrs_reads_the_declared_user_status_and_refuses_a_pc_destination() {
    // mrs r0, cpsr
    let read = Case::new(&[0xe10f_0000, BX_LR]).register(15, 0x6000_0010).run();
    read.assert_returned();
    assert_eq!(read.register("r0"), 0x6000_0010);
    // mrs pc, cpsr
    let into_pc = Case::new(&[0xe10f_f000, BX_LR]).run();
    into_pc.assert_stopped(Status::UnsupportedInstruction, CODE);
}

#[test]
fn unpredictable_transfer_and_multiply_forms_are_refused_before_they_execute() {
    // ldr r2, [r2, r3]!; strh r2, [r2, #2]!; ldrd r4, r5, [r4, #8]!; ldrd r4, r5, [r2, r4];
    // smull r1, r1, r2, r3; ldrb r0, [r2, pc]; strb pc, [r2, r3]; stmdb sp!, {r0, sp}
    for word in [0xe7b2_2003, 0xe1e2_20b2, 0xe1e4_40d8, 0xe182_40d4, 0xe0c1_1392, 0xe7d2_000f, 0xe7c2_f003, 0xe92d_2001] {
        let observed = Case::new(&[word, BX_LR])
            .region(0x4000, READ_WRITE, &[0; 16])
            .register(0, 9)
            .register(1, 7)
            .register(2, 0x4000)
            .register(3, 4)
            .register(4, 0x4000)
            .run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.register("r1"), 7, "{word:#010x}");
        assert_eq!(observed.register("r2"), 0x4000, "{word:#010x}");
        assert_eq!(observed.bytes(0x4000), "00000000000000000000000000000000", "{word:#010x}");
    }
}

#[test]
fn pc_destinations_outside_the_call_contract_are_refused() {
    // mov pc, r1; movw pc, #0; uxtb pc, r1; ubfx pc, r1, #4, #12; smulbb pc, r1, r2; clz pc, r1
    for word in [0xe1a0_f001, 0xe300_f000, 0xe6ef_f071, 0xe7eb_f251, 0xe16f_0281, 0xe16f_ff11] {
        let observed = Case::new(&[word, BX_LR]).register(1, CODE + 4).register(2, 1).run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.instructions(), 1, "{word:#010x}");
    }
}

#[test]
fn malformed_and_out_of_contract_wires_are_invalid_cases() {
    let valid = Case::new(&[PUSH_LR, branch(0x1004, STUB, true), ADD_R0_1, POP_PC]).register(0, 5).stub(STUB, &[(0, 5)], &[(0, 0x40)]);
    let text = valid.wire();
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let nine_digit_entry = {
        lines[2] = lines[2].replacen("1000", "000001000", 1);
        lines.join("\n")
    };
    let structural = |change: fn(&mut Case)| {
        let mut case = valid.clone();
        change(&mut case);
        case.wire()
    };
    let wires = [
        String::new(),
        text.replacen("FUJI_NATIVE_V1", "FUJI_NATIVE_V2", 1),
        text.trim_end().rsplit_once(' ').unwrap().0.to_owned(),
        format!("{text} 0\n"),
        text.replacen("00402de9", "00402DE9", 1),
        nine_digit_entry,
        structural(|case| case.instructions = 0),
        structural(|case| case.instructions = 4_000_001),
        structural(|case| case.regions[1].permission = 2),
        structural(|case| case.regions.push(Region { address: 0x30f0, size: 0x20, permission: READ_WRITE, bytes: vec![0; 0x20] })),
        structural(|case| case.regions.push(Region { address: 0xffff_f000, size: 0x2000, permission: READ, bytes: vec![0; 0x2000] })),
        structural(|case| case.registers[14] = CODE),
        structural(|case| case.registers[15] = 0x30),
        structural(|case| case.entry = CODE + 4),
        structural(|case| case.stubs[0].address = CODE + 4),
        structural(|case| case.stubs[0].inputs = vec![(0, 5), (0, 5)]),
        structural(|case| case.stubs[0].inputs = vec![(13, 0)]),
    ];
    for wire in wires {
        let observed = observe(wire.as_bytes());
        assert_eq!(observed.status(), Status::InvalidCase, "{wire}");
        assert!(!observed.returned);
    }
    let mut largest = valid.clone();
    largest.instructions = 4_000_000;
    let observed = largest.run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 0x41);
}

#[test]
fn function_count_boundary_calls_the_last_function_and_refuses_one_more() {
    const LAST: u32 = 0x6000 + 8 * 510;
    let mut instructions = vec![BX_LR; 2 * 512];
    instructions[2 * 510] = 0xe3a0_002a;
    let mut case = Case::new(&[PUSH_LR, branch(CODE + 4, LAST, true), POP_PC])
        .region(0x6000, READ_EXECUTE, &words(&instructions));
    for index in 0..511 {
        case = case.function(0x6000 + 8 * index, 8);
    }
    let observed = case.run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 42);
    assert_eq!(observed.register("sp"), SP);

    case = case.function(0x6000 + 8 * 511, 8);
    assert_eq!(case.run().status(), Status::InvalidCase);
}

#[test]
fn region_count_boundary_reads_the_last_region_and_refuses_past_limits() {
    const LAST: u32 = 0x6000 + 4 * 125;
    let mut valid = Case::new(&[LDR_R0_R1, ADD_R0_1, STR_R0_R1_POST_4, BX_LR]).register(1, LAST);
    for i in 0..125 {
        valid = valid.region(0x6000 + 4 * i, READ_WRITE, &[0; 4]);
    }
    valid = valid.region(LAST, READ_WRITE, &[0; 4]);
    let observed = valid.run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 1);
    assert_eq!(observed.bytes(LAST), "01000000");

    let mut too_many = Case::new(&[BX_LR]);
    for i in 0..127 {
        too_many = too_many.region(0x6000 + 4 * i, READ_WRITE, &[0; 4]);
    }
    assert_eq!(too_many.run().status(), Status::InvalidCase);

    let mut oversized = Case::new(&[BX_LR]);
    for i in 0..126 {
        oversized = oversized.region(0x1000_0000 + 0x2_0000 * i, READ_WRITE, &vec![0; 33_300]);
    }
    assert_eq!(oversized.run().status(), Status::InvalidCase);

    let mut read_only = Case::new(&[STR_R0_R1_POST_4, BX_LR]).register(0, 0xdead_beef).register(1, LAST);
    for i in 0..125 {
        read_only = read_only.region(0x6000 + 4 * i, READ_WRITE, &[0; 4]);
    }
    read_only = read_only.region(LAST, READ, &[0; 4]);
    let observed = read_only.run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.register("r0"), 0xdead_beef);
    assert_eq!(observed.register("r1"), LAST);
    assert_eq!(observed.bytes(LAST), "00000000");

    let mut bad_permission = Case::new(&[BX_LR]);
    for i in 0..125 {
        bad_permission = bad_permission.region(0x6000 + 4 * i, READ_WRITE, &[0; 4]);
    }
    bad_permission = bad_permission.region(LAST, 2, &[0; 4]);
    assert_eq!(bad_permission.run().status(), Status::InvalidCase);
}

const SVC_ENTRY: u32 = 0x6000_00d3;
const SYS_ENTRY: u32 = 0x0801_001f;
const MRS_R1_CPSR: u32 = 0xe10f_1000;
const MSR_CPSR_C_R1: u32 = 0xe121_f001;
const MSR_CPSR_FC_R1: u32 = 0xe129_f001;
const ORR_R1_I: u32 = 0xe381_1080;
const BIC_R1_I: u32 = 0xe3c1_1080;
const MRC_P14_R0_IDENTITY: u32 = 0xee12_0e10;

#[test]
fn privileged_status_writes_set_and_clear_i_in_svc_and_sys() {
    for (entry, change, expected) in [
        (0x4000_0013, ORR_R1_I, 0x4000_0093),
        (SVC_ENTRY, BIC_R1_I, 0x6000_0053),
        (SYS_ENTRY, ORR_R1_I, 0x0801_009f),
        (0x0801_00df, BIC_R1_I, 0x0801_005f),
    ] {
        for write in [MSR_CPSR_C_R1, MSR_CPSR_FC_R1] {
            let observed = Case::new(&[MRS_R1_CPSR, change, write, BX_LR]).privileged(entry, None).run();
            observed.assert_returned();
            assert_eq!(observed.register("cpsr"), expected, "{entry:#010x} {write:#010x}");
            assert_eq!(observed.register("r1"), expected, "{entry:#010x} {write:#010x}");
            assert_eq!(observed.register("sp"), SP);
            assert_eq!(observed.register("lr"), EXIT);
        }
    }
}

#[test]
fn privileged_cpsid_and_cpsie_change_only_the_named_i_and_f_masks() {
    // cpsid i; cpsie i; cpsid f; cpsie f; cpsid if; cpsie if
    for (entry, word, expected) in [
        (0x4000_0013, 0xf10c_0080, 0x4000_0093),
        (SVC_ENTRY, 0xf108_0080, 0x6000_0053),
        (SYS_ENTRY, 0xf10c_0080, 0x0801_009f),
        (0x4000_0013, 0xf10c_0040, 0x4000_0053),
        (0x6000_00d3, 0xf108_0080, 0x6000_0053),
        (0x6000_00d3, 0xf108_0040, 0x6000_0093),
        (0x4000_0013, 0xf10c_00c0, 0x4000_00d3),
        (0x6000_00d3, 0xf108_00c0, 0x6000_0013),
        (SYS_ENTRY, 0xf10c_00c0, 0x0801_00df),
    ] {
        let observed = Case::new(&[word, BX_LR]).privileged(entry, None).run();
        observed.assert_returned();
        assert_eq!(observed.register("cpsr"), expected, "{word:#010x}");
        assert_eq!(observed.register("sp"), SP);
        assert_eq!(observed.register("lr"), EXIT);
    }
}

#[test]
fn privileged_cpsid_if_masks_both_bits_and_cpsie_if_restores_them() {
    // cpsid if; mrs r1, cpsr; cpsie if; mrs r2, cpsr; bx lr
    let observed = Case::new(&[0xf10c_00c0, MRS_R1_CPSR, 0xf108_00c0, 0xe10f_2000, BX_LR])
        .privileged(0x6000_0013, None)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r1"), 0x6000_00d3);
    assert_eq!(observed.register("r2"), 0x6000_0013);
    assert_eq!(observed.register("cpsr"), 0x6000_0013);
    assert_eq!(observed.register("sp"), SP);
    assert_eq!(observed.register("lr"), EXIT);
}

#[test]
fn privileged_status_writes_that_change_the_mode_or_set_t_are_refused_without_effects() {
    for (entry, source) in [(SVC_ENTRY, 0x6000_00df), (SVC_ENTRY, 0x6000_00d0), (SVC_ENTRY, 0x6000_00f3), (SYS_ENTRY, 0x0801_0013), (SYS_ENTRY, 0x0801_003f)] {
        // msr CPSR_c, r12; msr CPSR_fc, r12
        for word in [0xe121_f00c, 0xe129_f00c] {
            let case = Case::new(&[word, BX_LR]).privileged(entry, None).register(12, source);
            assert_status_write_has_no_effect(&case, &case.run());
        }
    }
}

#[test]
fn conditional_privileged_status_writes_check_the_value_only_when_the_condition_passes() {
    // msreq CPSR_c, r12 with Z set and r12 naming SYS
    let taken = Case::new(&[0x0121_f00c, BX_LR]).privileged(SVC_ENTRY, None).register(12, 0x6000_00df);
    assert_status_write_has_no_effect(&taken, &taken.run());
    // msrne CPSR_c, r12 with Z set
    let skipped = Case::new(&[0x1121_f00c, BX_LR]).privileged(SVC_ENTRY, None).register(12, 0x6000_00df).run();
    skipped.assert_returned();
    assert_eq!(skipped.register("cpsr"), SVC_ENTRY);
}

#[test]
fn privileged_cases_refuse_spsr_mode_changes_exception_returns_and_other_coprocessor_words() {
    for word in [
        0xe14f_0000, // mrs r0, spsr
        0x114f_0000, // mrsne r0, spsr
        0xe169_f00c, // msr SPSR_fc, r12
        0xe361_f0d3, // msr SPSR_c, #0xd3
        0xe321_f0d3, // msr CPSR_c, #0xd3
        0xe125_f00c, // msr CPSR_sc, r12
        0xe123_f00c, // msr CPSR_xc, r12
        0xe121_f00f, // msr CPSR_c, pc
        0xe100_0200, // mrs r0, r8_usr
        0xe120_f20c, // msr r8_usr, r12
        0xf102_0013, // cps #0x13
        0xf10e_0093, // cpsid i, #0x13
        0xf10e_00c0, // cpsid if, #0
        0xf10c_0100, // cpsid a
        0xf10c_0180, // cpsid ai
        0xf10c_01c0, // cpsid aif
        0xf108_0140, // cpsie af
        0xf10d_00c0, // cpsid if with bit 16 set
        0xf10c_00e0, // cpsid if with bit 5 set
        0xf10c_02c0, // cpsid if with bit 9 set
        0xf10c_04c0, // cpsid if with bit 10 set
        0xf10c_00c1, // cpsid if with mode bit 0 set
        0xf10c_00df, // cpsid if with the SYS mode field
        0xf10c_0000, // cpsid with no flag
        0xf108_0000, // cpsie with no flag
        0xf104_00c0, // cpsie with imod 0b01
        0xf100_00c0, // cpsie with imod 0b00 and flags
        0xef00_0000, // svc #0
        0xe1b0_f00e, // movs pc, lr
        0xe25e_f004, // subs pc, lr, #4
        0xe8fd_8000, // ldm sp!, {pc}^
        0xe8c2_0001, // stmia r2, {r0}^
        0xf8bd_0a00, // rfeia sp!
        0xe160_006e, // eret
        0xee12_0e30, // mrc p14, 0, r0, c2, c0, 1
        0xee10_0e10, // mrc p14, 0, r0, c0, c0, 0
        0xee32_0e10, // mrc p14, 1, r0, c2, c0, 0
        0xee12_fe10, // mrc p14, 0, pc, c2, c0, 0
        0xee02_0e10, // mcr p14, 0, r0, c2, c0, 0
        0xfe12_0e10, // mrc2 p14, 0, r0, c2, c0, 0
        0xee10_0fb0, // mrc p15, 0, r0, c0, c0, 5
        0xec50_0e00, // mrrc p14, 0, r0, r0, c0
        0xec40_0e00, // mcrr p14, 0, r0, r0, c0
        0xed92_0e00, // ldc p14, c0, [r2]
        0xed82_0e00, // stc p14, c0, [r2]
        0xee12_0e00, // cdp p14, 1, c0, c2, c0, 0
        0xe320_f003, // wfi
    ] {
        for entry in [SVC_ENTRY, SYS_ENTRY] {
            let case = Case::new(&[word, BX_LR])
                .privileged(entry, Some(0x4003))
                .register(0, 9)
                .register(2, STACK)
                .register(12, entry);
            let observed = case.run();
            assert_eq!(observed.status(), Status::UnsupportedInstruction, "{word:#010x}");
            assert_status_write_has_no_effect(&case, &observed);
        }
    }
}

#[test]
fn the_cp14_identity_read_returns_the_case_identity() {
    for identity in [0x4003, 0x8003, 0] {
        let observed = Case::new(&[MRC_P14_R0_IDENTITY, BX_LR]).privileged(SVC_ENTRY, Some(identity)).register(0, 9).run();
        observed.assert_returned();
        assert_eq!(observed.register("r0"), identity);
        assert_eq!(observed.instructions(), 2);
    }
    // mrc p14, 0, r7, c2, c0, 0 in SYS
    let observed = Case::new(&[0xee12_7e10, BX_LR]).privileged(SYS_ENTRY, Some(0x14003)).run();
    observed.assert_returned();
    assert_eq!(observed.register("r7"), 0x14003);
}

#[test]
fn a_condition_false_cp14_read_leaves_its_destination_and_continues() {
    // mrcne / mrceq p14, 0, r0, c2, c0, 0 with Z set
    for (word, expected) in [(0x1e12_0e10, 9), (0x0e12_0e10, 0x4003)] {
        let observed = Case::new(&[word, ADD_R0_1, BX_LR]).privileged(0x4000_0013, Some(0x4003)).register(0, 9).run();
        observed.assert_returned();
        assert_eq!(observed.register("r0"), expected + 1, "{word:#010x}");
        assert_eq!(observed.instructions(), 3);
    }
}

#[test]
fn a_cp14_read_without_a_case_identity_or_in_user_mode_is_refused() {
    for case in [
        Case::new(&[MRC_P14_R0_IDENTITY, BX_LR]).privileged(SVC_ENTRY, None).register(0, 9),
        Case::new(&[MRC_P14_R0_IDENTITY, BX_LR]).register(0, 9),
    ] {
        let observed = case.run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.register("r0"), 9);
    }
}

#[test]
fn user_cases_refuse_cps_mask_words() {
    for word in [0xf10c_0080, 0xf108_0080, 0xf10c_00c0] {
        let observed = Case::new(&[word, BX_LR]).register(0, 9).run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE);
        assert_eq!(observed.register("cpsr"), 0x10, "{word:#010x}");
        assert_eq!(observed.register("r0"), 9, "{word:#010x}");
        assert_eq!(observed.instructions(), 1, "{word:#010x}");
    }
}

const HELPER: u32 = 0x1040;

/// push {r11, lr}; bl HELPER; pop {r11, pc}.
fn identity_probe(identity: u32) -> Observed {
    // mrc p14, 0, r1, c2, c0, 0; movw r2, #0x4003; cmp r1, r2; moveq r0, #0; movne r0, #1; bx lr
    let helper = [MRC_P14_R0_IDENTITY | 1 << 12, 0xe304_2003, 0xe151_0002, 0x03a0_0000, 0x13a0_0001, BX_LR];
    let mut case = Case::new(&[PUSH_LR | 1 << 11, branch(CODE + 4, HELPER, true), POP_PC | 1 << 11])
        .code(HELPER, &helper)
        .function(HELPER, 4 * helper.len() as u32);
    for index in 0..13 {
        case.registers[index] = 0x5a5a_5a5a;
    }
    case.privileged(SVC_ENTRY, Some(identity)).run()
}

#[test]
fn an_identity_probe_returns_zero_only_for_identity_4003() {
    for (identity, expected) in [(0x4003, 0), (0x4002, 1)] {
        let observed = identity_probe(identity);
        observed.assert_returned();
        assert_eq!(observed.register("r0"), expected, "{identity:#x}");
        assert_eq!(observed.register("r1"), identity);
        assert_eq!(observed.register("r11"), 0x5a5a_5a5a);
        assert_eq!(observed.register("sp"), SP);
        assert_eq!(observed.register("cpsr") & 0xff, SVC_ENTRY & 0xff);
    }
}

#[test]
fn malformed_privileged_entries_are_invalid_cases() {
    let valid = Case::new(&[BX_LR]).privileged(SVC_ENTRY, Some(0x4003));
    assert_eq!(valid.run().status(), Status::Returned);
    let mut cases: Vec<Case> = [0x33, 0x113, 0x12, 0x17, 0x1b, 0x11, 0x0100_0013, 0x0000_0213]
        .into_iter()
        .map(|cpsr| valid.clone().privileged(cpsr, Some(0x4003)))
        .collect();
    let mut missing = valid.clone();
    missing.identity = None;
    let mut unknown = valid.clone();
    unknown.identity = Some("x".to_owned());
    let mut user = Case::new(&[BX_LR]);
    user.identity = Some("n".to_owned());
    cases.extend([missing, unknown, user]);
    for case in cases {
        let observed = case.run();
        assert_eq!(observed.status(), Status::InvalidCase, "{}", case.wire());
    }
}

const DATA: u32 = 0x4000;
const STOP: u32 = 0x10c0;
const BANK: u32 = 0xfffb_30cc;
const NOP: u32 = 0xe320_f000;
const LDREX_R1_R2: u32 = 0xe192_1f9f;
const STREX_R3_R1_R2: u32 = 0xe182_3f91;
const CLREX: u32 = 0xf57f_f01f;
const ADD_R1_1: u32 = 0xe281_1001;
const STR_R0_R2: u32 = 0xe582_0000;
const DMB_SY: u32 = 0xf57f_f05f;
const DSB_SY: u32 = 0xf57f_f04f;
const ISB_SY: u32 = 0xf57f_f06f;
/// `mcr p15, 0, r5, c7, c10, 5` and `, 4`.
const CP15_DMB_R5: u32 = 0xee07_5fba;
const CP15_DSB_R5: u32 = 0xee07_5f9a;
const TPIDRURW_TO_R4: u32 = 0xee1d_4f50;
const TPIDRURW_FROM_R6: u32 = 0xee0d_6f50;
const TPIDRURW_TO_R7: u32 = 0xee1d_7f50;
const CPACR_TO_R5: u32 = 0xee11_5f50;
const FPEXC_TO_R8: u32 = 0xeef8_8a10;
const FPEXC_FROM_R6: u32 = 0xeee8_6a10;
const FPEXC_EN: u32 = 1 << 30;

fn branch_ne(from: u32, to: u32) -> u32 {
    branch(from, to, false) & 0x0fff_ffff | 0x1000_0000
}

fn access(pc: u32, kind: Kind, address: u32, value: u32) -> Row {
    Row::Access(Provenance {
        pc: format!("0x{pc:08x}"),
        kind,
        address: format!("0x{address:08x}"),
        size: 4,
        value: format!("0x{value:016x}"),
    })
}

fn barrier(pc: u32, barrier: Barrier) -> Row {
    Row::Barrier(BarrierRow { pc: format!("0x{pc:08x}"), kind: BarrierTag::Barrier, barrier })
}

#[test]
fn an_exclusive_pair_updates_the_word_and_reports_success() {
    let observed = Case::new(&[LDREX_R1_R2, ADD_R1_1, STREX_R3_R1_R2, BX_LR])
        .kernel(Kernel::default())
        .region(DATA, READ_WRITE, &words(&[5]))
        .register(2, DATA)
        .register(3, 9)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r1"), 6);
    assert_eq!(observed.register("r3"), 0);
    assert_eq!(observed.bytes(DATA), "06000000");
    assert_eq!(observed.observation.memory_provenance, [access(0x1000, Kind::Read, DATA, 5), access(0x1008, Kind::Write, DATA, 6)]);
}

#[test]
fn a_store_exclusive_without_a_reservation_fails_without_a_store() {
    // strex alone; ldrex, clrex, strex
    for code in [vec![STREX_R3_R1_R2, BX_LR], vec![LDREX_R1_R2, CLREX, STREX_R3_R1_R2, BX_LR]] {
        let observed = Case::new(&code)
            .kernel(Kernel::default())
            .region(DATA, READ_WRITE, &words(&[5]))
            .register(1, 7)
            .register(2, DATA)
            .register(3, 9)
            .run();
        observed.assert_returned();
        assert_eq!(observed.register("r3"), 1, "{code:x?}");
        assert_eq!(observed.bytes(DATA), "05000000", "{code:x?}");
        assert!(observed.observation.memory_provenance.iter().all(|row| !matches!(row, Row::Access(Provenance { kind: Kind::Write, .. }))));
    }
    // ldrex; strexne with Z set is skipped and keeps the reservation; strex then stores
    let observed = Case::new(&[LDREX_R1_R2, STREX_R3_R1_R2 & 0x0fff_ffff | 0x1000_0000, 0xe182_4f91, BX_LR])
        .kernel(Kernel::default())
        .region(DATA, READ_WRITE, &words(&[5]))
        .register(2, DATA)
        .register(3, 9)
        .register(4, 9)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r3"), 9);
    assert_eq!(observed.register("r4"), 0);
    assert_eq!(observed.bytes(DATA), "05000000");
}

/// Two lock acquisitions over the word at r2, the second preceded by a `nop`.
fn acquisitions() -> [Vec<u32>; 2] {
    let acquire = |at: u32| {
        vec![
            LDREX_R1_R2,
            0xe351_0000, // cmp r1, #0
            branch_ne(at + 8, at),
            0xe3a0_1001, // mov r1, #1
            STREX_R3_R1_R2,
            0xe353_0000, // cmp r3, #0
            branch_ne(at + 24, at),
            BX_LR,
        ]
    };
    [acquire(CODE), [vec![NOP], acquire(CODE + 4)].concat()]
}

#[test]
fn a_spin_on_a_held_word_ends_on_the_budget_in_every_shape() {
    for code in acquisitions() {
        let mut case = Case::new(&code).kernel(Kernel::default()).region(DATA, READ_WRITE, &words(&[1])).register(2, DATA);
        case.instructions = 100;
        let observed = case.run();
        assert_eq!(observed.status(), Status::InstructionBudget, "{code:x?}");
        assert!(!observed.returned);
        assert_eq!(observed.instructions(), 100, "{code:x?}");
        assert_eq!(observed.bytes(DATA), "01000000");
        assert_eq!(observed.kernel().reserved, Some(format!("0x{DATA:08x}")), "{code:x?}");
    }
}

#[test]
fn the_last_ldrex_word_stays_reported_after_strex_and_clrex() {
    // ldrex then clrex; ldrex, add, strex; ldrex r1, [r2] then ldrex r1, [r4]
    for (code, reserved) in [
        (vec![LDREX_R1_R2, CLREX, BX_LR], Some(DATA)),
        (vec![LDREX_R1_R2, ADD_R1_1, STREX_R3_R1_R2, BX_LR], Some(DATA)),
        (vec![LDREX_R1_R2, 0xe194_1f9f, BX_LR], Some(DATA + 4)),
        (vec![CLREX, BX_LR], None),
    ] {
        let observed = Case::new(&code)
            .kernel(Kernel::default())
            .region(DATA, READ_WRITE, &words(&[0, 0]))
            .register(2, DATA)
            .register(4, DATA + 4)
            .run();
        observed.assert_returned();
        assert_eq!(observed.kernel().reserved, reserved.map(|address| format!("0x{address:08x}")), "{code:x?}");
    }
}

#[test]
fn a_free_word_is_acquired_in_every_shape() {
    for code in acquisitions() {
        let observed = Case::new(&code).kernel(Kernel::default()).region(DATA, READ_WRITE, &words(&[0])).register(2, DATA).run();
        observed.assert_returned();
        assert_eq!(observed.register("r3"), 0, "{code:x?}");
        assert_eq!(observed.bytes(DATA), "01000000", "{code:x?}");
    }
}

#[test]
fn stores_over_a_reserved_word_and_a_store_exclusive_elsewhere_are_refused_without_effect() {
    // ldrex r1, [r2] then: str r0, [r2]; stmia r4, {r0, r3} over it; strex r3, r1, [r4]
    for (second, r2) in [(STR_R0_R2, DATA), (0xe884_0009, DATA + 4), (0xe184_3f91, DATA)] {
        let observed = Case::new(&[LDREX_R1_R2, second, BX_LR])
            .kernel(Kernel::default())
            .region(DATA, READ_WRITE, &words(&[0x11, 0x22]))
            .register(0, 0xdead_beef)
            .register(2, r2)
            .register(3, 0x3333_3333)
            .register(4, if second == 0xe884_0009 { DATA } else { DATA + 4 })
            .run();
        observed.assert_stopped(Status::UnsupportedInstruction, CODE + 4);
        assert_eq!(observed.bytes(DATA), "1100000022000000", "{second:#010x}");
        assert_eq!(observed.register("r3"), 0x3333_3333, "{second:#010x}");
        assert_eq!(observed.observation.memory_provenance_total, "1", "{second:#010x}");
    }
}

#[test]
fn other_exclusive_forms_are_refused_before_they_execute() {
    for word in [
        0xe1d2_0f9f, // ldrexb r0, [r2]
        0xe1b2_0f9f, // ldrexd r0, r1, [r2]
        0xe1f2_0f9f, // ldrexh r0, [r2]
        0xe1e2_3f91, // strexh r3, r1, [r2]
        0xe192_ff9f, // ldrex pc, [r2]
        0xe19f_1f9f, // ldrex r1, [pc]
        0xe182_2f91, // strex r2, r1, [r2]
        0xe182_3f93, // strex r3, r3, [r2]
        0xe182_3f9f, // strex r3, pc, [r2]
        0xe102_0091, // swp r0, r1, [r2]
    ] {
        let case = Case::new(&[word, BX_LR])
            .kernel(Kernel::default())
            .region(DATA, READ_WRITE, &words(&[5, 6]))
            .register(0, 9)
            .register(1, 7)
            .register(2, DATA)
            .register(3, 4);
        assert_status_write_has_no_effect(&case, &case.run());
    }
}

#[test]
fn exclusives_outside_writable_aligned_ordinary_words_are_memory_guards() {
    let device = |case: Case| case.region(BANK, DEVICE, &[0; 4]);
    for (code, address, region) in [
        (vec![LDREX_R1_R2, BX_LR], DATA + 2, READ_WRITE),
        (vec![LDREX_R1_R2, BX_LR], DATA + 8, READ_WRITE),
        (vec![LDREX_R1_R2, STREX_R3_R1_R2, BX_LR], DATA, READ),
        (vec![STREX_R3_R1_R2, BX_LR], DATA, READ),
        (vec![LDREX_R1_R2, BX_LR], BANK, READ_WRITE),
        (vec![STREX_R3_R1_R2, BX_LR], BANK, READ_WRITE),
    ] {
        let observed = device(Case::new(&code).kernel(Kernel::default()))
            .region(DATA, region, &words(&[5, 6]))
            .register(1, 7)
            .register(2, address)
            .register(3, 9)
            .run();
        let at = if code.len() == 3 { CODE + 4 } else { CODE };
        observed.assert_stopped(Status::MemoryGuard, at);
        assert_eq!(observed.register("r3"), 9, "{code:x?} {address:#x}");
        assert_eq!(observed.bytes(DATA), "0500000006000000");
        assert_eq!(observed.bytes(BANK), "00000000");
    }
}

#[test]
fn barriers_are_ordered_markers_among_the_stores() {
    let observed = Case::new(&[STR_R0_R2, DMB_SY, 0xe582_1004, DSB_SY, ISB_SY, CP15_DMB_R5, CP15_DSB_R5, 0xf57f_f05b, BX_LR])
        .kernel(Kernel::default())
        .region(DATA, READ_WRITE, &[0; 8])
        .register(0, 0x11)
        .register(1, 0x22)
        .register(2, DATA)
        .register(5, 0x5555_5555)
        .run();
    observed.assert_returned();
    assert_eq!(observed.bytes(DATA), "1100000022000000");
    assert_eq!(observed.register("r5"), 0x5555_5555);
    assert_eq!(
        observed.observation.memory_provenance,
        [
            access(0x1000, Kind::Write, DATA, 0x11),
            barrier(0x1004, Barrier::Dmb),
            access(0x1008, Kind::Write, DATA + 4, 0x22),
            barrier(0x100c, Barrier::Dsb),
            barrier(0x1010, Barrier::Isb),
            barrier(0x1014, Barrier::Dmb),
            barrier(0x1018, Barrier::Dsb),
            barrier(0x101c, Barrier::Dmb),
        ]
    );
    assert_eq!(observed.observation.memory_provenance_total, "8");
}

#[test]
fn a_condition_false_cp15_barrier_leaves_no_marker() {
    // mcrne p15, 0, r5, c7, c10, 5 with Z set
    let observed = Case::new(&[CP15_DMB_R5 & 0x0fff_ffff | 0x1000_0000, BX_LR]).kernel(Kernel::default()).run();
    observed.assert_returned();
    assert!(observed.observation.memory_provenance.is_empty());
}

#[test]
fn reserved_barrier_options_and_other_cp15_c7_words_are_refused() {
    for word in [
        0xf57f_f050, // dmb #0
        0xf57f_f041, // dsb #1
        0xf57f_f06b, // isb #11
        0xee07_5f95, // mcr p15, 0, r5, c7, c5, 4
        0xee07_ff9a, // mcr p15, 0, pc, c7, c10, 4
        0xee07_5fda, // mcr p15, 0, r5, c7, c10, 6
        0xee27_5fba, // mcr p15, 1, r5, c7, c10, 5
    ] {
        let case = Case::new(&[word, BX_LR]).kernel(Kernel::default()).register(5, 3);
        assert_status_write_has_no_effect(&case, &case.run());
    }
}

#[test]
fn cache_words_are_refused_regardless_of_condition_without_a_cache_declaration() {
    for word in [
        0xee30_0f30, // mrc p15, 1, r0, c0, c0, 1
        0xee50_0f10, // mrc p15, 2, r0, c0, c0, 0
        0xee40_0f10, // mcr p15, 2, r0, c0, c0, 0
        0xee30_0f10, // mrc p15, 1, r0, c0, c0, 0
        0xee07_0f56, // mcr p15, 0, r0, c7, c6, 2
        0xee07_0f5a, // mcr p15, 0, r0, c7, c10, 2
        0xee07_0f5e, // mcr p15, 0, r0, c7, c14, 2
    ] {
        for condition in [0xe000_0000, 0x1000_0000] {
            let instruction = word & 0x0fff_ffff | condition;
            let case = Case::new(&[instruction, STR_R0_R2, BX_LR])
                .kernel(Kernel::default())
                .region(DATA, READ_WRITE, &words(&[0x1122_3344]))
                .register(0, 0xc000_0020)
                .register(2, DATA);
            assert_status_write_has_no_effect(&case, &case.run());
        }
    }
}

#[test]
fn nop_is_the_only_admitted_hint() {
    let observed = Case::new(&[NOP, ADD_R0_1, BX_LR]).kernel(Kernel::default()).run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 1);
    assert_eq!(observed.instructions(), 3);
    // yield, wfe, wfi, sev, dbg #0, nopne
    for word in [0xe320_f001, 0xe320_f002, 0xe320_f003, 0xe320_f004, 0xe320_f0f0, 0x1320_f000] {
        let case = Case::new(&[word, BX_LR]).kernel(Kernel::default());
        assert_status_write_has_no_effect(&case, &case.run());
    }
}

#[test]
fn kernel_words_are_refused_in_a_privileged_case_without_a_kernel_row() {
    for word in [NOP, LDREX_R1_R2, STREX_R3_R1_R2, CLREX, CP15_DMB_R5, TPIDRURW_TO_R4, CPACR_TO_R5, FPEXC_TO_R8] {
        let case = Case::new(&[word, BX_LR]).privileged(SVC_ENTRY, None).region(DATA, READ_WRITE, &[0; 4]).register(2, DATA);
        let observed = case.run();
        assert_status_write_has_no_effect(&case, &observed);
        assert!(observed.observation.kernel.is_none());
    }
}

#[test]
fn tpidrurw_serves_the_case_value_and_keeps_the_last_write() {
    let observed = Case::new(&[TPIDRURW_TO_R4, TPIDRURW_FROM_R6, TPIDRURW_TO_R7, BX_LR])
        .kernel(Kernel { tpidrurw: Some(0xabc), ..Kernel::default() })
        .register(6, 0x1234)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r4"), 0xabc);
    assert_eq!(observed.register("r7"), 0x1234);
    assert_eq!(observed.kernel(), &KernelRegisters { tpidrurw: Some("0x00001234".into()), fpexc: None, reserved: None });
    assert_eq!(observed.observation.memory_provenance, [system(CODE + 4, SystemRegister::Tpidrurw, 0x1234)]);
}

#[test]
fn cpacr_reads_serve_the_case_value() {
    let observed = Case::new(&[CPACR_TO_R5, BX_LR]).kernel(Kernel { cpacr: Some(0x00f0_0000), ..Kernel::default() }).run();
    observed.assert_returned();
    assert_eq!(observed.register("r5"), 0x00f0_0000);
    assert_eq!(observed.kernel(), &KernelRegisters { tpidrurw: None, fpexc: None, reserved: None });
}

#[test]
fn fpexc_serves_the_case_value_and_keeps_an_en_write() {
    for (initial, written) in [(FPEXC_EN, 0), (0, FPEXC_EN)] {
        for cpacr in [0x00f0_0000, 0x0050_0000] {
            let observed = Case::new(&[FPEXC_TO_R8, FPEXC_FROM_R6, BX_LR])
                .kernel(Kernel { cpacr: Some(cpacr), fpexc: Some(initial), ..Kernel::default() })
                .register(6, written)
                .run();
            observed.assert_returned();
            assert_eq!(observed.register("r8"), initial);
            assert_eq!(observed.kernel().fpexc, Some(format!("0x{written:08x}")));
            assert_eq!(observed.observation.memory_provenance, [system(CODE + 4, SystemRegister::Fpexc, written)]);
        }
    }
}

#[test]
fn fpexc_is_refused_unless_cpacr_grants_cp10_and_cp11_alike() {
    // no access; cp10 only; cp10 privileged with cp11 full; the reserved 0b10 in both
    for cpacr in [0, 0x0010_0000, 0x00d0_0000, 0x00a0_0000] {
        for word in [FPEXC_TO_R8, FPEXC_FROM_R6] {
            let case = Case::new(&[word, BX_LR]).kernel(Kernel { cpacr: Some(cpacr), fpexc: Some(FPEXC_EN), ..Kernel::default() });
            let observed = case.run();
            assert_status_write_has_no_effect(&case, &observed);
            assert_eq!(observed.kernel().fpexc, Some(format!("0x{FPEXC_EN:08x}")), "{cpacr:#x} {word:#010x}");
        }
    }
}

#[test]
fn mov_pc_lr_is_a_tracked_return_in_a_kernel_case_only() {
    // mov pc, lr; movle pc, lr with Z set
    for word in [0xe1a0_f00e, 0xd1a0_f00e] {
        Case::new(&[word]).kernel(Kernel::default()).run().assert_returned();
        let case = Case::new(&[word, BX_LR]).privileged(SVC_ENTRY, None);
        assert_status_write_has_no_effect(&case, &case.run());
    }
    // movne pc, lr with Z set falls through to bx lr
    Case::new(&[0x11a0_f00e, BX_LR]).kernel(Kernel::default()).run().assert_returned();
    // mov lr, #0; mov pc, lr leaves the tracked frame
    let observed = Case::new(&[0xe3a0_e000, 0xe1a0_f00e]).kernel(Kernel::default()).run();
    observed.assert_stopped(Status::UnknownCall, CODE + 4);
    // a nested callee returns with mov pc, lr
    let observed = Case::new(&[PUSH_LR, branch(CODE + 4, 0x1040, true), ADD_R0_1, POP_PC])
        .code(0x1040, &[ADD_R0_1, 0xe1a0_f00e])
        .function(0x1040, 8)
        .kernel(Kernel::default())
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 2);
    // movs pc, lr stays refused
    let case = Case::new(&[0xe1b0_f00e, BX_LR]).kernel(Kernel::default());
    assert_status_write_has_no_effect(&case, &case.run());
}

#[test]
fn undeclared_and_other_system_register_words_are_refused() {
    let declared = Kernel { tpidrurw: Some(1), cpacr: Some(2), fpexc: Some(FPEXC_EN), ..Kernel::default() };
    for (kernel, word) in [
        (Kernel::default(), TPIDRURW_TO_R4),
        (Kernel::default(), TPIDRURW_FROM_R6),
        (Kernel::default(), CPACR_TO_R5),
        (Kernel::default(), FPEXC_TO_R8),
        (Kernel::default(), FPEXC_FROM_R6),
        (declared, 0xee01_5f50), // mcr p15, 0, r5, c1, c0, 2
        (declared, 0xee1d_4f70), // mrc p15, 0, r4, c13, c0, 3
        (declared, 0xee1d_ff50), // mrc p15, 0, pc, c13, c0, 2
        (declared, 0xeef1_4a10), // vmrs r4, fpscr
        (declared, 0xeee1_6a10), // vmsr fpscr, r6
        (declared, FPEXC_FROM_R6), // r6 sets EX
        (declared, 0xfe1d_4f50), // mrc2 p15, 0, r4, c13, c0, 2
    ] {
        let case = Case::new(&[word, BX_LR]).kernel(kernel).register(6, 0x8000_0000);
        let observed = case.run();
        assert_status_write_has_no_effect(&case, &observed);
        assert_eq!(observed.kernel().fpexc, kernel.fpexc.map(|value| format!("0x{value:08x}")), "{word:#010x}");
        assert_eq!(observed.kernel().tpidrurw, kernel.tpidrurw.map(|value| format!("0x{value:08x}")), "{word:#010x}");
    }
}

#[test]
fn a_kernel_case_ends_at_its_stop_address_by_call_branch_return_or_load() {
    let stop = Kernel { stop: Some(STOP), ..Kernel::default() };
    let target = words(&[0, 0, 0, 0, 0, 0, 0, 0, 0, STOP]);
    for (code, lr, instructions) in [
        (vec![branch(CODE, STOP, true)], CODE + 4, 1),
        (vec![branch(CODE, STOP, false)], EXIT, 1),
        (vec![0xe1a0_e005, BX_LR], STOP, 2), // mov lr, r5; bx lr
        (vec![0xe594_f024, BX_LR], EXIT, 1), // ldr pc, [r4, #0x24]
    ] {
        let observed = Case::new(&code)
            .kernel(stop)
            .region(DATA, READ, &target)
            .register(4, DATA)
            .register(5, STOP)
            .register(9, 0x99)
            .run();
        observed.assert_stopped(Status::StopAddress, STOP);
        assert_eq!(observed.register("lr"), lr, "{code:x?}");
        assert_eq!(observed.register("r9"), 0x99);
        assert_eq!(observed.instructions(), instructions, "{code:x?}");
    }
    let returned = Case::new(&[BX_LR]).kernel(stop).run();
    returned.assert_returned();
}

#[test]
fn a_pc_load_of_anything_but_the_stop_address_is_refused() {
    // ldr pc, [r4, #0x24] loading CODE + 4; with no stop address; ldr pc, [r4, #0x24]!
    for (word, kernel, loaded) in [
        (0xe594_f024, Kernel { stop: Some(STOP), ..Kernel::default() }, CODE + 4),
        (0xe594_f024, Kernel::default(), STOP),
        (0xe5b4_f024, Kernel { stop: Some(STOP), ..Kernel::default() }, STOP),
    ] {
        let case = Case::new(&[word, BX_LR])
            .kernel(kernel)
            .region(DATA, READ, &words(&[0, 0, 0, 0, 0, 0, 0, 0, 0, loaded]))
            .register(4, DATA);
        assert_status_write_has_no_effect(&case, &case.run());
    }
}

#[test]
fn the_bank_words_take_word_stores_in_order_after_a_barrier() {
    for bank in [0xfffb_30cc, 0xfffb_40cc, 0xfffb_30ec, 0xfffb_40ec] {
        let observed = Case::new(&[DSB_SY, STR_R0_R2, BX_LR])
            .kernel(Kernel::default())
            .region(bank, DEVICE, &[0; 4])
            .register(0, 0x0100_0000)
            .register(2, bank)
            .run();
        observed.assert_returned();
        assert_eq!(observed.bytes(bank), "00000001");
        assert_eq!(observed.observation.memory_provenance, [barrier(CODE, Barrier::Dsb), access(CODE + 4, Kind::Write, bank, 0x0100_0000)]);
    }
}

#[test]
fn device_spans_take_aligned_word_reads_and_writes_logged_apart_from_ordinary_reads() {
    // ldr r3, [r2, #8]; str r0, [r2]; ldr r4, [r2]; ldr r5, [r6]
    for base in [0xfffb_3000, 0xfffb_4ff0] {
        let observed = Case::new(&[0xe592_3008, STR_R0_R2, 0xe592_4000, 0xe596_5000, BX_LR])
            .kernel(Kernel::default())
            .region(base, DEVICE, &words(&[0, 0, 0x5a5a_1234, 0]))
            .region(DATA, READ, &words(&[7]))
            .register(0, 0x0100_0000)
            .register(2, base)
            .register(6, DATA)
            .run();
        observed.assert_returned();
        assert_eq!((observed.register("r3"), observed.register("r4"), observed.register("r5")), (0x5a5a_1234, 0x0100_0000, 7));
        assert_eq!(observed.bytes(base), "000000010000000034125a5a00000000");
        assert_eq!(
            observed.observation.memory_provenance,
            [
                access(CODE, Kind::DeviceRead, base + 8, 0x5a5a_1234),
                access(CODE + 4, Kind::Write, base, 0x0100_0000),
                access(CODE + 8, Kind::DeviceRead, base, 0x0100_0000),
                access(CODE + 12, Kind::Read, DATA, 7),
            ]
        );
    }
}

#[test]
fn narrow_and_overrunning_device_accesses_are_memory_guards() {
    // ldrb r0, [r2]; strb r0, [r2]; strh r0, [r2]; ldrh r0, [r2]; strd r0, r1, [r2]; ldrd r0, r1, [r2]
    for word in [0xe5d2_0000, 0xe5c2_0000, 0xe1c2_00b0, 0xe1d2_00b0, 0xe1c2_00f0, 0xe1c2_00d0] {
        let observed = Case::new(&[word, BX_LR])
            .kernel(Kernel::default())
            .region(BANK, DEVICE, &[0; 4])
            .register(0, 0x77)
            .register(2, BANK)
            .run();
        observed.assert_stopped(Status::MemoryGuard, CODE);
        assert_eq!(observed.register("r0"), 0x77, "{word:#010x}");
        assert_eq!(observed.bytes(BANK), "00000000", "{word:#010x}");
        assert_eq!(observed.observation.memory_provenance_total, "0");
    }
}

#[test]
fn malformed_kernel_cases_are_invalid() {
    let valid = Case::new(&[BX_LR]).kernel(Kernel { stop: Some(STOP), ..Kernel::default() }).region(BANK, DEVICE, &[0; 4]);
    valid.run().assert_returned();
    let stop = |address| valid.clone().kernel(Kernel { stop: Some(address), ..Kernel::default() });
    let mut user = valid.clone();
    user.registers[15] = 0x10;
    user.identity = None;
    let mut privileged = valid.clone();
    privileged.kernel = None;
    let stubbed = valid.clone().stub(STOP, &[], &[(0, 1)]);
    let mut cases = vec![
        stop(CODE),
        stop(EXIT),
        stop(STOP + 2),
        stop(STACK),
        stubbed,
        valid.clone().kernel(Kernel { cpacr: Some(0x00f0_0000), fpexc: Some(0x8000_0000), ..Kernel::default() }),
        valid.clone().kernel(Kernel { fpexc: Some(FPEXC_EN), ..Kernel::default() }),
        valid.clone().kernel(Kernel { fpexc: Some(FPEXC_EN | 1), ..Kernel::default() }),
        user,
        privileged,
    ];
    // Outside either bank, unaligned, or not a whole number of words.
    for (address, size) in [(0xfffb_2ffc, 8), (0xfffb_4ffc, 8), (0xfffb_5000, 4), (0xfffb_3002, 4), (0xfffb_3000, 6)] {
        cases.push(valid.clone().region(address, DEVICE, &vec![0; size]));
    }
    let mut malformed = valid.clone();
    malformed.kernel = Some("k n n n".to_owned());
    cases.push(malformed);
    for case in cases {
        let observed = case.run();
        assert_eq!(observed.status(), Status::InvalidCase, "{}", case.wire());
    }
}

/// Stores R1 = 0, 1, ... R3 - 1 to the word at R2, then returns.
const STORE_LOOP: [u32; 5] = [0xe582_1000, 0xe281_1001, 0xe151_0003, 0x1aff_fffb, BX_LR];

fn store_loop(stores: u32) -> Case {
    let mut case = Case::new(&STORE_LOOP)
        .kernel(Kernel::default())
        .region(DATA, READ_WRITE, &[0; 4])
        .register(2, DATA)
        .register(3, stores);
    case.instructions = 4 * stores + 8;
    case
}

fn stored_values(observed: &Observed) -> Vec<u32> {
    observed
        .observation
        .memory_provenance
        .iter()
        .map(|row| match row {
            Row::Access(access) if access.kind == Kind::Write && word(&access.address) == DATA => word(&access.value),
            other => panic!("unexpected provenance row {other:?}"),
        })
        .collect()
}

#[test]
fn a_declared_provenance_retention_keeps_every_row_in_order() {
    let observed = store_loop(5000).provenance_row("l 8192").run();
    observed.assert_returned();
    assert_eq!(observed.observation.memory_provenance_total, "5000");
    assert_eq!(observed.observation.memory_provenance_limit.as_deref(), Some("8192"));
    assert_eq!(stored_values(&observed), (0..5000).collect::<Vec<_>>());

    let bounded = store_loop(5000).provenance_row("l 4097").run();
    bounded.assert_returned();
    assert_eq!(bounded.observation.memory_provenance_total, "5000");
    assert_eq!(stored_values(&bounded), (0..4097).collect::<Vec<_>>());
}

#[test]
fn an_undeclared_retention_keeps_the_first_4096_rows() {
    let observed = store_loop(5000).run();
    observed.assert_returned();
    assert_eq!(observed.observation.memory_provenance_total, "5000");
    assert_eq!(observed.observation.memory_provenance_limit, None);
    assert_eq!(stored_values(&observed), (0..4096).collect::<Vec<_>>());
}

#[test]
fn a_provenance_retention_outside_its_bounds_or_kernel_is_invalid() {
    let mut unprivileged = store_loop(1).provenance_row("l 8192");
    unprivileged.kernel = None;
    for case in [
        store_loop(1).provenance_row("l 4096"),
        store_loop(1).provenance_row("l 131073"),
        store_loop(1).provenance_row("l"),
        unprivileged,
    ] {
        assert_eq!(case.run().status(), Status::InvalidCase, "{}", case.wire());
    }
}

// ---------------------------------------------------------------------------
// Cache registers

const L1_SIZES: [(u32, u32); 2] = [(0, 0x700f_e01a), (1, 0x201f_e01a)];
/// `mrc p15, 1, r9, c0, c0, 0` (CCSIDR) and `mcr p15, 2, r8, c0, c0, 0` (CSSELR).
const CCSIDR_TO_R9: u32 = 0xee30_9f10;
const CSSELR_FROM_R8: u32 = 0xee40_8f10;
/// `mcr p15, 0, r0, c7, c14, 1` (DCCIMVAC).
const DCCIMVAC_R0: u32 = 0xee07_0f3e;

#[test]
fn declared_cache_registers_serve_reads_and_log_sctlr_and_csselr_writes() {
    // mrc SCTLR r4; mrc CLIDR r5; mrc CSSELR r7; mrc CCSIDR r9; mcr CSSELR r8;
    // mrc CCSIDR r10; mcr SCTLR r6; mrc SCTLR r11
    let observed = Case::new(&[0xee11_4f10, 0xee30_5f30, 0xee50_7f10, CCSIDR_TO_R9, CSSELR_FROM_R8, 0xee30_af10, 0xee01_6f10, 0xee11_bf10, BX_LR])
        .kernel(Kernel::default())
        .cache(0x00c5_0878, 0x0920_0003, 0, &L1_SIZES)
        .register(6, 0x00c5_187d)
        .register(8, 1)
        .run();
    observed.assert_returned();
    let read: Vec<u32> = ["r4", "r5", "r7", "r9", "r10", "r11"].iter().map(|label| observed.register(label)).collect();
    assert_eq!(read, [0x00c5_0878, 0x0920_0003, 0, 0x700f_e01a, 0x201f_e01a, 0x00c5_187d]);
    assert_eq!(
        observed.observation.memory_provenance,
        [system(CODE + 16, SystemRegister::Csselr, 1), system(CODE + 24, SystemRegister::Sctlr, 0x00c5_187d)]
    );
}

#[test]
fn maintenance_writes_are_logged_in_order_with_their_operands() {
    let operations = [
        (0xee07_0f15, Maintenance::Iciallu),
        (0xee07_0f35, Maintenance::Icimvau),
        (0xee07_0f36, Maintenance::Dcimvac),
        (0xee07_0f56, Maintenance::Dcisw),
        (0xee07_0f3a, Maintenance::Dccmvac),
        (0xee07_0f5a, Maintenance::Dccsw),
        (DCCIMVAC_R0, Maintenance::Dccimvac),
        (0xee07_0f5e, Maintenance::Dccisw),
        (0xee0f_0f15, Maintenance::InvalidateAllData),
    ];
    let mut code: Vec<u32> = operations.iter().map(|(word, _)| *word).collect();
    // mcrne DCCIMVAC with Z set; mcr DCCIMVAC r1; dsb sy
    code.extend([DCCIMVAC_R0 & 0x0fff_ffff | 0x1000_0000, 0xee07_1f3e, DSB_SY, BX_LR]);
    let observed = Case::new(&code).kernel(Kernel::default()).cache(0, 0, 0, &L1_SIZES).register(0, 0x4020).register(1, 0x4040).run();
    observed.assert_returned();
    let mut expected: Vec<Row> =
        operations.iter().enumerate().map(|(index, (_, operation))| maintenance(CODE + 4 * index as u32, *operation, 0x4020)).collect();
    expected.push(maintenance(CODE + 40, Maintenance::Dccimvac, 0x4040));
    expected.push(barrier(CODE + 44, Barrier::Dsb));
    assert_eq!(observed.observation.memory_provenance, expected);
}

#[test]
fn cache_words_without_a_declaration_or_with_pc_are_refused() {
    // SCTLR, CLIDR and CCSIDR reads, CSSELR write, ICIALLU, DCCISW and the c15 invalidate-all
    for word in [0xee11_4f10, 0xee30_5f30, CCSIDR_TO_R9, CSSELR_FROM_R8, 0xee07_0f15, 0xee07_0f5e, 0xee0f_0f15] {
        let case = Case::new(&[word, BX_LR]).kernel(Kernel::default());
        assert_status_write_has_no_effect(&case, &case.run());
    }
    // mrc CCSIDR pc; mcr DCCIMVAC pc; mcr2 DCCIMVAC; mcr p15, 0, r0, c7, c6, 0; mcr p15, 0, r0, c15, c5, 1
    for word in [0xee30_ff10, 0xee07_ff3e, 0xfe07_0f3e, 0xee07_0f16, 0xee0f_0f35] {
        let case = Case::new(&[word, BX_LR]).kernel(Kernel::default()).cache(0, 0, 0, &L1_SIZES);
        assert_status_write_has_no_effect(&case, &case.run());
    }
}

#[test]
fn a_ccsidr_read_at_an_undeclared_selector_stops_without_effect() {
    let selected = Case::new(&[CSSELR_FROM_R8, CCSIDR_TO_R9, BX_LR]).kernel(Kernel::default()).cache(0, 0, 0, &L1_SIZES).register(8, 5).run();
    selected.assert_stopped(Status::UnsupportedInstruction, CODE + 4);
    assert_eq!(selected.register("r9"), 0);
    assert_eq!(selected.observation.memory_provenance, [system(CODE, SystemRegister::Csselr, 5)]);
    let initial = Case::new(&[CCSIDR_TO_R9, BX_LR]).kernel(Kernel::default()).cache(0, 0, 3, &L1_SIZES);
    assert_status_write_has_no_effect(&initial, &initial.run());
}

#[test]
fn malformed_cache_register_rows_are_invalid() {
    let base = Case::new(&[BX_LR]).kernel(Kernel::default());
    let sixteen: Vec<(u32, u32)> = (0..16).map(|selector| (selector, 0x1000 + selector)).collect();
    base.clone().cache(0, 0, 0, &sixteen).run().assert_returned();
    let seventeen: Vec<(u32, u32)> = (0..17).map(|selector| (selector, 0)).collect();
    let mut privileged = base.clone().cache(0, 0, 0, &L1_SIZES);
    privileged.kernel = None;
    for case in [
        base.clone().cache(0, 0, 0, &[]),
        base.clone().cache(0, 0, 0, &seventeen),
        base.clone().cache(0, 0, 0, &[(1, 2), (1, 3)]),
        base.clone().cache_row("p 0 0 0 1 0"),
        base.clone().cache_row("p 0 0 0 1 0 G"),
        privileged,
    ] {
        assert_eq!(case.run().status(), Status::InvalidCase, "{}", case.wire());
    }
}

// ---------------------------------------------------------------------------
// Stack contexts

const WORKER: u32 = 0x1020;
const INNER: u32 = 0x1040;
const STACK_B: u32 = 0x3200;
const SP_B: u32 = 0x3300;

const PUSH_R4_R11_LR: u32 = 0xe92d_4ff0;
const POP_R4_R11_PC: u32 = 0xe8bd_8ff0;
const POP_R4_R11_LR: u32 = 0xe8bd_4ff0;
const MOV_PC_LR: u32 = 0xe1a0_f00e;
const LDR_SP_R4_0: u32 = 0xe594_d000;
const LDR_PC_R4_0: u32 = 0xe594_f000;
const LDR_PC_R4_4: u32 = 0xe594_f004;
const LDR_SP_R4_8: u32 = 0xe594_d008;
const LDR_PC_R4_12: u32 = 0xe594_f00c;
const LDR_LR_R4_16: u32 = 0xe594_e010;
const LDR_LR_R4_20: u32 = 0xe594_e014;

fn two_stack_program(main: [u32; 3], worker: [u32; 4], inner: [u32; 4]) -> Vec<u32> {
    let mut code = vec![0u32; 20];
    code[..3].copy_from_slice(&main);
    code[8..12].copy_from_slice(&worker);
    code[16..20].copy_from_slice(&inner);
    code
}

fn two_stack_case(code: &[u32], data: &[u32]) -> Case {
    let mut case = Case::new(code);
    case.functions = vec![(CODE, 0x10), (WORKER, 0x10), (INNER, 0x10)];
    case.kernel(Kernel::default())
        .stacks(&[(STACK, SP), (STACK_B, SP_B)])
        .stack_b()
        .region(DATA, READ, &words(data))
        .register(4, DATA)
}

#[test]
fn two_stack_contexts_switch_away_and_back_through_nested_frames() {
    let code = two_stack_program(
        [branch(CODE, INNER, true), LDR_LR_R4_16, BX_LR],
        [PUSH_R4_R11_LR, LDR_SP_R4_0, LDR_PC_R4_4, 0],
        [PUSH_R4_R11_LR, LDR_SP_R4_8, LDR_PC_R4_12, POP_R4_R11_PC],
    );
    let data = [SP - 36, INNER + 12, SP_B, WORKER, EXIT, CODE];
    let observed = two_stack_case(&code, &data).run();
    observed.assert_returned();
    assert_eq!(observed.register("sp"), SP);
    assert_eq!(
        observed.trace(),
        [CODE, INNER, INNER + 4, INNER + 8, WORKER, WORKER + 4, WORKER + 8, INNER + 12, CODE + 4, CODE + 8]
    );
}

#[test]
fn a_resumed_context_retires_the_frame_whose_return_address_it_resumes() {
    let code = two_stack_program(
        [branch(CODE, INNER, true), LDR_LR_R4_16, BX_LR],
        [LDR_SP_R4_0, LDR_PC_R4_4, 0, 0],
        [LDR_SP_R4_8, LDR_PC_R4_12, 0, 0],
    );
    let data = [SP, CODE + 4, SP_B, WORKER, EXIT];
    let observed = two_stack_case(&code, &data).run();
    observed.assert_returned();
    assert_eq!(observed.register("sp"), SP);
    assert_eq!(observed.trace(), [CODE, INNER, INNER + 4, WORKER, WORKER + 4, CODE + 4, CODE + 8]);
}

const RESUME: u32 = 0x1040;
const DISPATCH: u32 = 0x1060;
const SELECT: u32 = 0x1080;
const MANY: u32 = 0x5000;

fn many_stacks(count: usize) -> Vec<(u32, u32)> {
    let mut bounds = vec![(STACK, SP)];
    bounds.extend((0..count - 1).map(|index| {
        let low = MANY + 8 * index as u32;
        (low, low + 8)
    }));
    bounds
}

#[test]
fn sixteen_stack_contexts_are_the_declared_limit() {
    let observed = Case::new(&[BX_LR])
        .kernel(Kernel::default())
        .stacks(&many_stacks(16))
        .region(MANY, READ_WRITE, &[0; 0x100])
        .run();
    observed.assert_returned();
}

#[test]
fn two_stack_contexts_follow_the_stock_resume_stub_shape() {
    let mut code = vec![0u32; 36];
    code[0] = branch(CODE, DISPATCH, true);
    code[1] = LDR_LR_R4_16;
    code[2] = BX_LR;
    code[8] = LDR_SP_R4_0;
    code[9] = LDR_PC_R4_4;
    code[16] = POP_R4_R11_LR;
    code[17] = MOV_PC_LR;
    code[24] = PUSH_R4_R11_LR;
    code[25] = branch(DISPATCH + 4, SELECT, false);
    code[32] = LDR_SP_R4_8;
    code[33] = LDR_PC_R4_12;
    let data = [SP - 36, RESUME, SP_B, WORKER, EXIT];
    let mut case = two_stack_case(&code, &data);
    case.functions = vec![(CODE, 0x10), (WORKER, 0x10), (RESUME, 0x10), (DISPATCH, 0x10), (SELECT, 0x10)];
    let observed = case.run();
    observed.assert_returned();
    assert_eq!(observed.register("sp"), SP);
    assert_eq!(
        observed.trace(),
        [
            CODE,
            DISPATCH,
            DISPATCH + 4,
            SELECT,
            SELECT + 4,
            WORKER,
            WORKER + 4,
            RESUME,
            RESUME + 4,
            CODE + 4,
            CODE + 8,
        ]
    );
}

#[test]
fn a_fresh_context_starts_at_the_loaded_function_on_its_own_stack() {
    let code = two_stack_program(
        [branch(CODE, INNER, true), LDR_LR_R4_16, BX_LR],
        [PUSH_R4_R11_LR, LDR_LR_R4_16, BX_LR, 0],
        [LDR_SP_R4_8, LDR_PC_R4_12, BX_LR, 0],
    );
    let data = [SP, INNER + 8, SP_B, WORKER, EXIT, CODE];
    let observed = two_stack_case(&code, &data).run();
    observed.assert_returned();
    assert_eq!(observed.register("sp"), SP_B - 36);
    assert_eq!(observed.trace(), [CODE, INNER, INNER + 4, WORKER, WORKER + 4, WORKER + 8]);
}

#[test]
fn a_wrong_return_in_a_restored_context_is_refused() {
    let code = two_stack_program(
        [branch(CODE, INNER, true), LDR_LR_R4_16, BX_LR],
        [LDR_LR_R4_20, LDR_SP_R4_0, LDR_PC_R4_4, 0],
        [LDR_SP_R4_8, LDR_PC_R4_12, BX_LR, 0],
    );
    let data = [SP, INNER + 8, SP_B, WORKER, EXIT, CODE];
    let observed = two_stack_case(&code, &data).run();
    observed.assert_stopped(Status::UnknownCall, INNER + 8);
    assert_eq!(observed.register("sp"), SP);
}

#[test]
fn a_single_stack_self_dispatch_resumes_its_own_context() {
    let mut code = vec![0u32; 36];
    code[0] = branch(CODE, DISPATCH, true);
    code[1] = LDR_LR_R4_16;
    code[2] = BX_LR;
    code[16] = POP_R4_R11_LR;
    code[17] = MOV_PC_LR;
    code[24] = PUSH_R4_R11_LR;
    code[25] = branch(DISPATCH + 4, SELECT, false);
    code[32] = LDR_SP_R4_8;
    code[33] = LDR_PC_R4_12;
    let data = [SP - 36, RESUME, SP - 36, RESUME, EXIT];
    let mut case = Case::new(&code);
    case.functions = vec![(CODE, 0x10), (RESUME, 0x10), (DISPATCH, 0x10), (SELECT, 0x10)];
    let observed = case
        .kernel(Kernel::default())
        .stacks(&[(STACK, SP)])
        .region(DATA, READ, &words(&data))
        .register(4, DATA)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("sp"), SP);
    assert_eq!(
        observed.trace(),
        [CODE, DISPATCH, DISPATCH + 4, SELECT, SELECT + 4, RESUME, RESUME + 4, CODE + 4, CODE + 8]
    );
}

#[test]
fn a_self_dispatch_wrong_return_is_refused() {
    let mut code = vec![0u32; 36];
    code[0] = branch(CODE, DISPATCH, true);
    code[1] = LDR_LR_R4_16;
    code[2] = BX_LR;
    code[16] = LDR_LR_R4_20;
    code[17] = MOV_PC_LR;
    code[24] = PUSH_R4_R11_LR;
    code[25] = branch(DISPATCH + 4, SELECT, false);
    code[32] = LDR_SP_R4_8;
    code[33] = LDR_PC_R4_12;
    let data = [SP - 36, RESUME, SP - 36, RESUME, EXIT, CODE];
    let mut case = Case::new(&code);
    case.functions = vec![(CODE, 0x10), (RESUME, 0x10), (DISPATCH, 0x10), (SELECT, 0x10)];
    let observed = case
        .kernel(Kernel::default())
        .stacks(&[(STACK, SP)])
        .region(DATA, READ, &words(&data))
        .register(4, DATA)
        .run();
    observed.assert_stopped(Status::UnknownCall, RESUME + 4);
    assert_eq!(observed.register("sp"), SP - 36);
}

#[test]
fn a_pc_load_outside_every_declared_stack_domain_is_refused() {
    let case = Case::new(&[LDR_SP_R4_0, LDR_PC_R4_4, BX_LR])
        .function(WORKER, 4)
        .kernel(Kernel::default())
        .stacks(&[(STACK, SP), (STACK_B, SP_B)])
        .stack_b()
        .region(DATA, READ, &words(&[SP_B + 0x100, WORKER]))
        .register(4, DATA);
    let observed = case.run();
    observed.assert_stopped(Status::UnsupportedInstruction, CODE + 4);
}

#[test]
fn a_context_switch_needs_an_aligned_declared_function_target() {
    for (target, status) in [(WORKER + 2, Status::UnsupportedInstruction), (INNER + 0x40, Status::UnknownCall)] {
        let case = Case::new(&[LDR_SP_R4_0, LDR_PC_R4_4, BX_LR])
            .kernel(Kernel::default())
            .stacks(&[(STACK, SP), (STACK_B, SP_B)])
            .stack_b()
            .region(DATA, READ, &words(&[SP_B, target]))
            .register(4, DATA);
        let observed = case.run();
        observed.assert_stopped(status, CODE + 4);
    }
}

#[test]
fn a_context_load_from_unbacked_memory_is_a_memory_guard() {
    let case = Case::new(&[LDR_PC_R4_4, BX_LR])
        .function(WORKER, 4)
        .kernel(Kernel::default())
        .stacks(&[(STACK, SP), (STACK_B, SP_B)])
        .stack_b()
        .region(DATA + 8, READ, &words(&[WORKER]))
        .register(4, DATA);
    let observed = case.run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
}

#[test]
fn a_context_case_still_stops_at_its_declared_stop_address() {
    let observed = Case::new(&[LDR_PC_R4_0, BX_LR])
        .kernel(Kernel { stop: Some(STOP), ..Kernel::default() })
        .stacks(&[(STACK, SP), (STACK_B, SP_B)])
        .stack_b()
        .region(DATA, READ, &words(&[STOP]))
        .register(4, DATA)
        .run();
    observed.assert_stopped(Status::StopAddress, STOP);
}

#[test]
fn a_pc_load_without_declared_contexts_stays_refused() {
    let case = Case::new(&[LDR_SP_R4_0, LDR_PC_R4_4, BX_LR])
        .function(WORKER, 4)
        .kernel(Kernel::default())
        .region(STACK_B, READ_WRITE, &[0; 0x100])
        .region(DATA, READ, &words(&[SP_B, WORKER]))
        .register(4, DATA);
    let observed = case.run();
    observed.assert_stopped(Status::UnsupportedInstruction, CODE + 4);
}

#[test]
fn malformed_stack_context_declarations_are_invalid() {
    let valid = Case::new(&[BX_LR])
        .kernel(Kernel::default())
        .stacks(&[(STACK, SP), (STACK_B, SP_B)])
        .region(STACK_B, READ_WRITE, &[0; 0x100]);
    valid.run().assert_returned();
    let row = |row: &str| valid.clone().context_row(row);
    let seventeen: String =
        many_stacks(17).iter().map(|(low, high)| format!(" {low:x} {high:x}")).collect();
    let mut cases = vec![
        row("c 0"),
        row("c 3000 3100"),
        row("c 1 3001 3100"),
        row("c 1 3000 3104"),
        row("c 1 3100 3000"),
        row("c 1 3000 3200"),
        row("c 2 3000 3100 3080 3100"),
        row("c 1 1000 1080"),
        row("c 1 3200 3300"),
        row("c 1 3000 3100 3200 3300"),
        row("c 1 3000 3100 x"),
    ];
    cases.push(valid.clone().region(MANY, READ_WRITE, &[0; 0x100]).context_row(&format!("c 17{seventeen}")));
    let mut user = valid.clone();
    user.registers[15] = 0x10;
    user.identity = None;
    cases.push(user);
    let mut privileged = valid.clone();
    privileged.kernel = None;
    cases.push(privileged);
    for case in cases {
        let observed = case.run();
        assert_eq!(observed.status(), Status::InvalidCase, "{}", case.wire());
    }
}

const CACHE: u32 = 0x0100_0000;
const CACHE_BYTES: usize = 0x420000;

#[test]
fn instruction_limits_follow_each_case_envelope_for_both_service_wires() {
    for resource8 in [false, true] {
        let maximum = if resource8 { 16_000_000 } else { 4_000_000 };
        for scripted in [false, true] {
            let mut case = if scripted {
                Case::new(&[branch(CODE, STUB, false)]).script(STUB, vec![ScriptCall::default()])
            } else {
                Case::new(&[BX_LR])
            };
            case.resource8 = resource8;
            case.instructions = maximum;
            case.run().assert_returned();
            case.instructions = maximum + 1;
            assert_eq!(case.run().status(), Status::InvalidCase);
            case.instructions = 4_000_001;
            if resource8 {
                case.run().assert_returned();
            } else {
                assert_eq!(case.run().status(), Status::InvalidCase);
            }
        }
    }
}

#[test]
fn resource8_batches_do_not_raise_default_case_instruction_limits() {
    let mut resource = Case::new(&[BX_LR]);
    resource.resource8 = true;
    resource.instructions = 16_000_000;
    let mut default = Case::new(&[BX_LR]);
    default.instructions = 4_000_001;
    let mut excessive = resource.clone();
    excessive.instructions += 1;
    let mut output = Vec::new();
    let bodies = [batch_case(&resource), batch_case(&default), batch_case(&excessive)];
    assert!(native_case::run_batch(&batch_wire("FUJI_NATIVE_RESOURCE8_BATCH_V1", &resource.regions, &bodies), &mut output).unwrap());
    let text = String::from_utf8(output).unwrap();
    let statuses: Vec<_> = text.lines().skip(1).step_by(2)
        .map(|line| serde_json::from_str::<Observation>(line).unwrap().status).collect();
    assert_eq!(statuses, [Status::Returned, Status::InvalidCase, Status::InvalidCase]);
}

#[test]
fn resource8_executes_two_complete_calibration_cache_clears_beyond_default_budget() {
    let cache = vec![0x5a; CACHE_BYTES];
    let mut case = Case::new(&[
        STR_R0_R1_POST_4, 0xe252_2001, 0x1aff_fffc,
        0xe1a0_1003, 0xe1a0_2004,
        STR_R0_R1_POST_4, 0xe252_2001, 0x1aff_fffc, BX_LR,
    ])
    .region(CACHE, READ_WRITE, &cache)
    .register(1, CACHE)
    .register(2, (CACHE_BYTES / 4) as u32)
    .register(3, CACHE)
    .register(4, (CACHE_BYTES / 4) as u32);
    case.resource8 = true;
    case.instructions = 16_000_000;
    case.wall_ms = 10_000;
    let observed = case.run();
    observed.assert_returned();
    assert_eq!(observed.instructions(), 6_488_067);
    assert_eq!(observed.register("r1"), CACHE + CACHE_BYTES as u32);
    assert_eq!(observed.register("r2"), 0);
    assert!(observed.bytes(CACHE).bytes().all(|byte| byte == b'0'));
    case.resource8 = false;
    assert_eq!(case.run().status(), Status::InvalidCase);
}

#[test]
fn resource8_executes_against_the_whole_calibration_cache() {
    let mut cache = vec![0x5a; CACHE_BYTES];
    cache[..4].copy_from_slice(&7u32.to_le_bytes());
    cache[CACHE_BYTES - 4..].copy_from_slice(&11u32.to_le_bytes());
    let mut case = Case::new(&[
        LDR_R0_R1, ADD_R0_1, 0xe581_0000,
        0xe592_3000, 0xe283_3001, 0xe582_3000, BX_LR,
    ])
    .region(CACHE, READ_WRITE, &cache)
    .register(1, CACHE)
    .register(2, CACHE + CACHE_BYTES as u32 - 4)
    .register(4, 0x12345678)
    .register(11, 0x87654321);
    assert_eq!(case.run().status(), Status::InvalidCase);
    case.resource8 = true;
    let observed = case.run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 8);
    assert_eq!(observed.register("r3"), 12);
    for (register, expected) in [("r4", 0x12345678), ("r11", 0x87654321), ("sp", SP), ("lr", EXIT)] {
        assert_eq!(observed.register(register), expected);
    }
    let actual = observed.bytes(CACHE);
    assert_eq!(&actual[..8], "08000000");
    assert_eq!(&actual[8..actual.len() - 8], "5a".repeat(CACHE_BYTES - 8));
    assert_eq!(&actual[actual.len() - 8..], "0c000000");
    assert_eq!(observed.bytes(STACK), "00".repeat(0x100));
}

#[test]
fn resource8_mapped_boundary_is_exact_and_default_stays_bounded() {
    let mut case = Case::new(&[BX_LR]);
    case.resource8 = true;
    let bytes = 8 * 1024 * 1024 - 0x200;
    case.regions.push(Region { address: CACHE, size: bytes, permission: READ_WRITE, bytes: vec![0; bytes as usize] });
    case.run().assert_returned();
    case.regions.last_mut().unwrap().size += 1;
    case.regions.last_mut().unwrap().bytes.push(0);
    assert_eq!(case.run().status(), Status::InvalidCase);
    case.regions.last_mut().unwrap().size = 8 * 1024 * 1024 + 1;
    assert_eq!(case.run().status(), Status::InvalidCase);
    case.resource8 = false;
    case.regions.last_mut().unwrap().size = 2 * 1024 * 1024 + 1;
    assert_eq!(case.run().status(), Status::InvalidCase);
    case.regions.pop();
    for index in 0..2 {
        case.regions.push(Region {
            address: CACHE + index * 0x200000,
            size: 2 * 1024 * 1024,
            permission: READ_WRITE,
            bytes: vec![0; 2 * 1024 * 1024],
        });
    }
    assert_eq!(case.run().status(), Status::InvalidCase);
}

#[test]
fn resource8_script_writes_a_large_contract_through_its_far_end() {
    let mut effect = vec![0x6b; CACHE_BYTES];
    effect[CACHE_BYTES - 4..].copy_from_slice(&0x76543210u32.to_le_bytes());
    let mut case = Case::new(&[PUSH_LR, branch(CODE + 4, STUB, true), LDR_R0_R1, POP_PC])
        .region(CACHE, READ_WRITE, &vec![0x5a; CACHE_BYTES])
        .register(1, CACHE + CACHE_BYTES as u32 - 4)
        .script(STUB, vec![ScriptCall {
            writes: vec![ScriptMemory { target: MemoryTarget::Absolute(CACHE), offset: 0, bytes: effect }],
            ..ScriptCall::default()
        }]);
    assert_eq!(case.run().status(), Status::InvalidCase);
    case.resource8 = true;
    let observed = case.run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 0x76543210);
    let actual = observed.bytes(CACHE);
    assert_eq!(&actual[..actual.len() - 8], "6b".repeat(CACHE_BYTES - 4));
    assert_eq!(&actual[actual.len() - 8..], "10325476");
    assert_eq!(observed.register("sp"), SP);
}

#[test]
fn resource_envelopes_preserve_execution_refusals() {
    let cases = [
        (Case::new(&[LDR_R0_R1, BX_LR]).register(1, CACHE), Status::MemoryGuard),
        (Case::new(&[0xe581_0000, BX_LR]).register(1, CACHE).region(CACHE, READ, &[0; 4]), Status::MemoryGuard),
        (Case::new(&[branch(CODE, CODE + 0x80, false)]), Status::UnknownCall),
        (Case::new(&[0xef00_0000, BX_LR]), Status::UnsupportedInstruction),
        (Case::new(&[branch(CODE, STUB, false)])
            .register(1, u32::MAX - 1)
            .script(STUB, vec![ScriptCall {
                writes: vec![ScriptMemory::new(MemoryTarget::Indirect(1), 0, &[9; 4])],
                ..ScriptCall::default()
            }]), Status::MemoryGuard),
        (Case::new(&[LDREX_R1_R2, branch(CODE + 4, STUB, false)])
            .kernel(Kernel::default())
            .register(2, CACHE)
            .region(CACHE, READ_WRITE, &[0; 4])
            .script(STUB, vec![ScriptCall {
                writes: vec![ScriptMemory::new(MemoryTarget::Absolute(CACHE), 0, &[9; 4])],
                ..ScriptCall::default()
            }]), Status::UnsupportedInstruction),
    ];
    for (case, status) in cases {
        for resource8 in [false, true] {
            let mut case = case.clone();
            case.resource8 = resource8;
            let observed = case.run();
            assert_eq!(observed.status(), status);
            assert!(!observed.returned);
            assert!(observed.observation.events.is_empty());
            if let Some(memory) = observed.observation.memory.iter().find(|memory| memory.address == "0x01000000") {
                assert_eq!(memory.bytes.as_deref(), Some("00000000"));
            }
        }
    }
}

#[test]
fn resource8_contract_aggregate_boundary_is_exact() {
    let row = ScriptMemory { target: MemoryTarget::Absolute(CACHE), offset: 0, bytes: vec![0; 4 * 1024 * 1024] };
    let mut case = Case::new(&[branch(CODE, STUB, false)])
        .region(CACHE, READ_WRITE, &row.bytes)
        .script(STUB, vec![ScriptCall { reads: vec![row.clone(), row], ..ScriptCall::default() }]);
    case.resource8 = true;
    case.run().assert_returned();
    case.scripts[0].calls[0].reads.push(ScriptMemory::new(MemoryTarget::Absolute(CACHE), 0, &[0]));
    assert_eq!(case.run().status(), Status::InvalidCase);
    case.scripts[0].calls[0].reads[0].bytes.resize(8 * 1024 * 1024 + 1, 0);
    assert_eq!(case.run().status(), Status::InvalidCase);
}

fn batch_case(case: &Case) -> String {
    case.wire_with(|index, region| format!("s {index} 0 {}", region.bytes.len()))
}

fn batch_wire(header: &str, artifacts: &[Region], bodies: &[String]) -> Vec<u8> {
    let mut wire = format!("{header}\n{} {}\n", artifacts.len(), bodies.len()).into_bytes();
    for artifact in artifacts {
        wire.extend_from_slice(format!("{}\n", artifact.bytes.len()).as_bytes());
        wire.extend_from_slice(&artifact.bytes);
        wire.push(b'\n');
    }
    for body in bodies {
        wire.extend_from_slice(format!("{}\n", body.len()).as_bytes());
        wire.extend_from_slice(body.as_bytes());
        wire.push(b'\n');
    }
    wire
}

#[test]
fn resource8_batch_framing_is_opt_in_and_default_cases_keep_their_limits() {
    let mut resource = Case::new(&[LDR_R0_R1, BX_LR])
        .region(CACHE, READ_WRITE, &vec![0x5a; CACHE_BYTES])
        .register(1, CACHE + CACHE_BYTES as u32 - 4);
    resource.resource8 = true;
    let resource_body = batch_case(&resource);
    let default_body = batch_case(&Case::new(&[LDR_R0_R1, BX_LR])
        .register(1, STACK));
    let bodies = [resource_body.clone(), default_body];
    let mut output = Vec::new();
    assert!(!native_case::run_batch(&batch_wire("FUJI_NATIVE_BATCH_V1", &resource.regions, &bodies), &mut output).unwrap());
    output.clear();
    assert!(native_case::run_batch(&batch_wire("FUJI_NATIVE_RESOURCE8_BATCH_V1", &resource.regions, &bodies), &mut output).unwrap());
    let text = String::from_utf8(output).unwrap();
    let lines: Vec<_> = text.lines().collect();
    assert_eq!(lines[0], "FUJI_NATIVE_BATCH_CASE 0 0");
    let observation: Observation = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(observation.status, Status::Returned);
    assert_eq!(word(&observation.registers["r0"]), 0x5a5a5a5a);
    assert_eq!(lines[2], "FUJI_NATIVE_BATCH_CASE 1 0");
    let observation: Observation = serde_json::from_str(lines[3]).unwrap();
    assert_eq!(observation.status, Status::Returned);
    assert_eq!(word(&observation.registers["r0"]), 0);
    resource.resource8 = false;
    let body = batch_case(&resource);
    let mut output = Vec::new();
    assert!(native_case::run_batch(&batch_wire("FUJI_NATIVE_RESOURCE8_BATCH_V1", &resource.regions, &[body]), &mut output).unwrap());
    let text = String::from_utf8(output).unwrap();
    let observation: Observation = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(observation.status, Status::InvalidCase);
}

#[test]
fn resource8_wire_ceiling_does_not_widen_default_headers() {
    for scripted in [false, true] {
        let mut case = Case::new(&[BX_LR]);
        if scripted {
            case = case.script(STUB, Vec::new());
        }
        let mut wire = case.wire();
        wire.extend(std::iter::repeat_n(' ', 21 * 1024 * 1024));
        assert_eq!(observe(wire.as_bytes()).status(), Status::InvalidCase);
        case.resource8 = true;
        let mut wire = case.wire();
        wire.extend(std::iter::repeat_n(' ', 21 * 1024 * 1024));
        observe(wire.as_bytes()).assert_returned();
        let mut body = batch_case(&case);
        body.extend(std::iter::repeat_n(' ', 21 * 1024 * 1024));
        let mut output = Vec::new();
        assert!(!native_case::run_batch(&batch_wire("FUJI_NATIVE_BATCH_V1", &case.regions, std::slice::from_ref(&body)), &mut output).unwrap());
        output.clear();
        assert!(native_case::run_batch(&batch_wire("FUJI_NATIVE_RESOURCE8_BATCH_V1", &case.regions, &[body]), &mut output).unwrap());
        let text = String::from_utf8(output).unwrap();
        let observation: Observation = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
        assert_eq!(observation.status, Status::Returned);
        wire = case.wire();
        wire.extend(std::iter::repeat_n(' ', native_case::MAX_RESOURCE_WIRE_BYTES + 1 - wire.len()));
        assert_eq!(observe(wire.as_bytes()).status(), Status::InvalidCase);
    }
}

#[test]
fn resource8_batch_artifact_boundary_and_header_admission_are_exact() {
    let mut case = Case::new(&[BX_LR]);
    let default_body = batch_case(&case);
    case.resource8 = true;
    let resource_body = batch_case(&case);
    let mut output = Vec::new();
    assert!(native_case::run_batch(&batch_wire("FUJI_NATIVE_BATCH_V1", &case.regions, &[resource_body]), &mut output).unwrap());
    let text = String::from_utf8(output).unwrap();
    let observation: Observation = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(observation.status, Status::InvalidCase);
    let mut artifacts = case.regions;
    artifacts.push(Region { address: CACHE, size: 8 * 1024 * 1024, permission: READ, bytes: vec![0; 8 * 1024 * 1024] });
    let mut output = Vec::new();
    assert!(native_case::run_batch(&batch_wire("FUJI_NATIVE_RESOURCE8_BATCH_V1", &artifacts, std::slice::from_ref(&default_body)), &mut output).unwrap());
    let text = String::from_utf8(output).unwrap();
    let observation: Observation = serde_json::from_str(text.lines().nth(1).unwrap()).unwrap();
    assert_eq!(observation.status, Status::Returned);
    artifacts.last_mut().unwrap().bytes.push(0);
    let mut output = Vec::new();
    assert!(!native_case::run_batch(&batch_wire("FUJI_NATIVE_RESOURCE8_BATCH_V1", &artifacts, &[default_body]), &mut output).unwrap());
}

#[test]
fn executed_bitmaps_cover_a_straight_line_function() {
    let observed = Case::new(&[ADD_R0_1, ADD_R0_1, BX_LR]).run();
    observed.assert_returned();
    assert_eq!(
        observed.observation.executed,
        [ExecutedExtent {
            base: "0x00001000".into(),
            bytes: "12".into(),
            executed: "07".into(),
            condition_passed: "07".into(),
            condition_failed: "00".into(),
        }]
    );
    assert!(observed.observation.executed_unobserved.is_empty());
}

#[test]
fn condition_bitmaps_record_both_directions_within_one_case() {
    // mov r1,#2; subs r1,r1,#1; bne -3; bx lr
    let observed = Case::new(&[0xe3a0_1002, 0xe251_1001, 0x1aff_fffd, BX_LR]).run();
    observed.assert_returned();
    assert_eq!(observed.instructions(), 6);
    let extent = &observed.observation.executed[0];
    assert_eq!(extent.executed, "0f");
    assert_eq!(extent.condition_passed, "0f");
    assert_eq!(extent.condition_failed, "04", "the bne condition failed once");
}

#[test]
fn bitmaps_record_nothing_outside_declared_extents() {
    let mut case = Case::new(&[ADD_R0_1, ADD_R0_1, BX_LR]);
    case.functions = vec![(CODE, 8), (0x1040, 4)];
    let observed = case.run();
    observed.assert_stopped(Status::UnknownCall, 0x1008);
    assert_eq!(observed.trace(), [CODE, CODE + 4]);
    assert_eq!(
        observed.observation.executed,
        [
            ExecutedExtent {
                base: "0x00001000".into(),
                bytes: "8".into(),
                executed: "03".into(),
                condition_passed: "03".into(),
                condition_failed: "00".into(),
            },
            ExecutedExtent {
                base: "0x00001040".into(),
                bytes: "4".into(),
                executed: "00".into(),
                condition_passed: "00".into(),
                condition_failed: "00".into(),
            },
        ]
    );
    assert!(observed.observation.executed_unobserved.is_empty());
}

const ALIASED: u32 = 0x8000;
const ALIASED_VIEW: u32 = 0x4000_8000;
const PAGE_BYTES: usize = 0x1000;
const STR_R0_R1: u32 = 0xe581_0000;
const LDR_R3_R2: u32 = 0xe592_3000;
const LDR_R4_R5: u32 = 0xe595_4000;
const BLX_R12: u32 = 0xe12f_ff3c;

/// One page whose first word is `0x11223344`.
fn aliased_page() -> Vec<u8> {
    let mut page = vec![0; PAGE_BYTES];
    page[..4].copy_from_slice(&0x1122_3344u32.to_le_bytes());
    page
}

#[test]
fn a_write_through_either_view_is_read_through_the_other() {
    for (stored, loaded) in [(ALIASED_VIEW + 0x1b4, ALIASED + 0x1b4), (ALIASED + 0x1b4, ALIASED_VIEW + 0x1b4)] {
        let observed = Case::new(&[STR_R0_R1, LDR_R3_R2, LDR_R4_R5, BX_LR])
            .aliased(ALIASED, READ_WRITE, &aliased_page())
            .register(0, 0xcafe_f00d)
            .register(1, stored)
            .register(2, loaded)
            .register(5, ALIASED_VIEW)
            .run();
        observed.assert_returned();
        assert_eq!(observed.register("r3"), 0xcafe_f00d, "{stored:#x}");
        assert_eq!(observed.register("r4"), 0x1122_3344, "{stored:#x}");
        assert_eq!(&observed.bytes(ALIASED)[2 * 0x1b4..2 * 0x1b8], "0df0feca");
        assert!(observed.observation.memory.iter().all(|region| region.address != format!("0x{ALIASED_VIEW:08x}")));
        assert_eq!(
            observed.observation.memory_provenance,
            [
                access(CODE, Kind::Write, stored, 0xcafe_f00d),
                access(CODE + 4, Kind::Read, loaded, 0xcafe_f00d),
                access(CODE + 8, Kind::Read, ALIASED_VIEW, 0x1122_3344),
            ]
        );
    }
}

#[test]
fn both_views_carry_the_region_permission() {
    for stored in [ALIASED_VIEW, ALIASED] {
        let observed = Case::new(&[LDR_R3_R2, STR_R0_R1, BX_LR])
            .aliased(ALIASED, READ, &aliased_page())
            .register(1, stored)
            .register(2, ALIASED_VIEW)
            .run();
        observed.assert_stopped(Status::MemoryGuard, CODE + 4);
        assert_eq!(observed.register("r3"), 0x1122_3344);
        assert_eq!(observed.bytes(ALIASED), hex_bytes(&aliased_page()));
    }
    let mut callee = vec![0; PAGE_BYTES];
    callee[..8].copy_from_slice(&words(&[0xe3a0_0007, BX_LR]));
    let call = Case::new(&[PUSH_LR, BLX_R12, POP_PC]).function(0x4000_9000, 8).register(12, 0x4000_9000);
    let observed = call.clone().aliased(0x9000, READ_EXECUTE, &callee).run();
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 7);
    assert_eq!(call.region(0x9000, READ_EXECUTE, &callee).run().status(), Status::InvalidCase);
}

#[test]
fn alias_declarations_outside_the_alias_contract_are_refused() {
    Case::new(&[BX_LR]).aliased(ALIASED, READ_WRITE, &[0; PAGE_BYTES]).run().assert_returned();
    Case::new(&[BX_LR]).region(0x3fff_f000, READ_EXECUTE, &[0; PAGE_BYTES]).run().assert_returned();
    let refused = [
        Case::new(&[BX_LR]).aliased(ALIASED + 0x10, READ_WRITE, &[0; PAGE_BYTES]),
        Case::new(&[BX_LR]).aliased(ALIASED, READ_WRITE, &[0; PAGE_BYTES / 2]),
        Case::new(&[BX_LR]).aliased(ALIASED_VIEW, READ_WRITE, &[0; PAGE_BYTES]),
        Case::new(&[BX_LR]).aliased(0x3fff_f000, READ_WRITE, &[0; 2 * PAGE_BYTES]),
        Case::new(&[BX_LR]).aliased(0x3fff_f000, READ_EXECUTE, &[0; PAGE_BYTES]),
        Case::new(&[BX_LR]).region(ALIASED_VIEW + 0x100, READ, &[0; 4]).aliased(ALIASED, READ_WRITE, &[0; PAGE_BYTES]),
        Case::new(&[BX_LR]).aliased(ALIASED, READ_WRITE, &[0; PAGE_BYTES]).region(ALIASED_VIEW + 0xffc, READ, &[0; 4]),
    ];
    for (index, case) in refused.iter().enumerate() {
        assert_eq!(case.run().status(), Status::InvalidCase, "declaration {index}");
    }
}

#[test]
fn an_exclusive_reservation_covers_the_word_in_both_views() {
    // ldrex r1, [r2]; add r1, r1, #1; strex r3, r1, [r4]
    let observed = Case::new(&[LDREX_R1_R2, ADD_R1_1, 0xe184_3f91, BX_LR])
        .kernel(Kernel::default())
        .aliased(ALIASED, READ_WRITE, &aliased_page())
        .register(2, ALIASED_VIEW)
        .register(3, 9)
        .register(4, ALIASED)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r3"), 0);
    assert_eq!(&observed.bytes(ALIASED)[..8], "45332211");
    // ldrex r1, [r2]; str r0, [r4]
    let observed = Case::new(&[LDREX_R1_R2, 0xe584_0000, BX_LR])
        .kernel(Kernel::default())
        .aliased(ALIASED, READ_WRITE, &aliased_page())
        .register(0, 0xdead_beef)
        .register(2, ALIASED)
        .register(4, ALIASED_VIEW)
        .run();
    observed.assert_stopped(Status::UnsupportedInstruction, CODE + 4);
    assert_eq!(observed.bytes(ALIASED), hex_bytes(&aliased_page()));
}

/// The hex bitmap of the given byte spans: bit `i` of byte `i / 8` is byte `i`.
fn bitmap(size: u32, spans: &[(u32, u32)]) -> String {
    let mut bits = vec![0u8; (size as usize + 7) / 8];
    for &(start, len) in spans {
        for index in start..start + len {
            bits[(index / 8) as usize] |= 1 << (index % 8);
        }
    }
    hex_bytes(&bits)
}

#[test]
fn access_coverage_records_exact_plain_alias_transfer_exclusive_and_stub_bytes() {
    const OUTPUT: u32 = 0x9000;
    let mut pointer = [0u8; 4];
    pointer.copy_from_slice(&OUTPUT.to_le_bytes());
    let call = ScriptCall {
        inputs: vec![],
        outputs: vec![],
        reads: vec![],
        writes: vec![ScriptMemory::new(MemoryTarget::Indirect(9), 0, &[0xaa, 0xbb, 0xcc])],
    };
    let observed = Case::new(&[
        PUSH_LR,
        LDR_R0_R1,
        0xe595_3000, // ldr r3, [r5], the alias view at ALIASED_VIEW + 4
        STR_R0_R1,
        0xe894_0060, // ldmia r4, {r5, r6}
        0xe884_0060, // stmia r4, {r5, r6}
        0xe192_7f9f, // ldrex r7, [r2]
        0xe287_7001, // add r7, r7, #1
        0xe182_8f97, // strex r8, r7, [r2]
        branch(0x1024, STUB, true),
        POP_PC,
    ])
    .kernel(Kernel::default())
    .coverage()
    .aliased(ALIASED, READ_WRITE, &vec![0u8; PAGE_BYTES])
    .region(OUTPUT, READ_WRITE, &pointer)
    .script(STUB, vec![call])
    .register(1, ALIASED)
    .register(2, ALIASED)
    .register(5, ALIASED_VIEW + 4)
    .register(4, ALIASED + 8)
    .register(9, OUTPUT)
    .run();
    observed.assert_returned();
    assert_eq!(observed.observation.coverage.as_ref().unwrap().len(), 4);
    assert_eq!(observed.coverage("region2").read, bitmap(PAGE_BYTES as u32, &[(0, 16)]));
    assert_eq!(observed.coverage("region2").written, bitmap(PAGE_BYTES as u32, &[(0, 4), (8, 8)]));
    assert_eq!(observed.coverage("region2").exposed, bitmap(PAGE_BYTES as u32, &[(0, 16)]));
    assert_eq!(observed.coverage("region3").read, bitmap(4, &[(0, 4)]));
    assert_eq!(observed.coverage("region3").written, bitmap(4, &[(0, 3)]));
    assert_eq!(observed.coverage("region3").exposed, bitmap(4, &[(0, 4)]));
    assert_eq!(observed.coverage("region1").read, bitmap(0x100, &[(0xfc, 4)]));
    assert_eq!(observed.coverage("region1").written, bitmap(0x100, &[(0xfc, 4)]));
    assert_eq!(observed.coverage("region1").exposed, bitmap(0x100, &[]));
    assert_eq!(observed.coverage("region0").read, bitmap(0x100, &[]));
    assert_eq!(observed.coverage("region0").written, bitmap(0x100, &[]));
    assert_eq!(observed.coverage("region0").exposed, bitmap(0x100, &[]));
}

#[test]
fn access_coverage_exposes_only_bytes_read_before_their_first_write() {
    // strb r0, [r1]; ldr r2, [r1]; str r3, [r1]; ldr r4, [r1];
    // ldr r5, [r6]; str r5, [r6]; bx lr
    let observed = Case::new(&[
        0xe5c1_0000, // strb r0, [r1]
        0xe591_2000, // ldr r2, [r1]
        0xe581_3000, // str r3, [r1]
        0xe591_4000, // ldr r4, [r1]
        0xe596_5000, // ldr r5, [r6]
        0xe586_5000, // str r5, [r6]
        BX_LR,
    ])
    .coverage()
    .region(0x4000, READ_WRITE, &[0; 8])
    .region(0x5000, READ_WRITE, &[0; 4])
    .register(0, 0xaa)
    .register(1, 0x4000)
    .register(3, 0x1122_3344)
    .register(6, 0x5000)
    .run();
    observed.assert_returned();
    let first = observed.coverage("region2");
    assert_eq!(first.read, "0f");
    assert_eq!(first.written, "0f");
    // The byte written by strb is not exposed; the word read afterwards exposes only bytes 1-3.
    assert_eq!(first.exposed, "0e");
    let second = observed.coverage("region3");
    assert_eq!(second.read, "0f");
    assert_eq!(second.written, "0f");
    assert_eq!(second.exposed, "0f");
}

#[test]
fn access_coverage_is_absent_without_the_wire_marker() {
    let case = Case::new(&[LDR_R0_R1, BX_LR]).region(0x4000, READ_WRITE, &[1, 2, 3, 4]).register(1, 0x4000);
    let plain_wire = case.wire();
    assert!(!plain_wire.lines().next().unwrap().ends_with(" a"));
    let plain_text = String::from_utf8(native_case::run(plain_wire.as_bytes()).json).unwrap();
    assert!(!plain_text.contains("\"coverage\""));
    let plain: Observation = serde_json::from_str(&plain_text).unwrap();
    assert!(plain.coverage.is_none());

    let covered_wire = case.clone().coverage().wire();
    assert!(covered_wire.lines().next().unwrap().ends_with(" a"));
    let covered_text = String::from_utf8(native_case::run(covered_wire.as_bytes()).json).unwrap();
    let mut covered: serde_json::Value = serde_json::from_str(&covered_text).unwrap();
    assert_eq!(covered["coverage"].as_array().unwrap().len(), 3);
    covered.as_object_mut().unwrap().remove("coverage");
    covered.as_object_mut().unwrap().remove("elapsed_ns");
    let mut plain_value: serde_json::Value = serde_json::from_str(&plain_text).unwrap();
    plain_value.as_object_mut().unwrap().remove("elapsed_ns");
    assert_eq!(plain_value, covered);
}

#[test]
fn refused_accesses_set_no_coverage_bits() {
    let observed = Case::new(&[STR_R0_R1, BX_LR])
        .coverage()
        .region(0x4000, READ, &[0; 4])
        .register(1, 0x4000)
        .run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.coverage("region2").read, "00");
    assert_eq!(observed.coverage("region2").written, "00");
    assert_eq!(observed.coverage("region2").exposed, "00");
}

/// `vmov s1, r0`; `vmov r1, s1`.
const VMOV_S1_R0: u32 = 0xee00_0a90;
const VMOV_R1_S1: u32 = 0xee10_1a90;
/// `vmov s2, s3, r2, r3`; `vmov r4, r5, s2, s3`.
const VMOV_S2_S3_R2_R3: u32 = 0xec43_2a11;
const VMOV_R4_R5_S2_S3: u32 = 0xec55_4a11;
/// `vmov d1, r2, r3`; `vmov r4, r5, d1`.
const VMOV_D1_R2_R3: u32 = 0xec43_2b11;
const VMOV_R4_R5_D1: u32 = 0xec55_4b11;
/// `vmov.32 d2[0], r6`; `vmov.32 d2[1], r7`; `vmov.32 r4, d2[1]`; `vmov.32 r5, d2[0]`.
const VMOV_D2_0_R6: u32 = 0xee02_6b10;
const VMOV_D2_1_R7: u32 = 0xee22_7b10;
const VMOV_R4_D2_1: u32 = 0xee32_4b10;
const VMOV_R5_D2_0: u32 = 0xee12_5b10;
/// `vldr s4, [r2]`; `vstr s4, [r2, #4]`; `vmov r1, s4`.
const VLDR_S4_R2: u32 = 0xed92_2a00;
const VSTR_S4_R2_4: u32 = 0xed82_2a01;
const VMOV_R1_S4: u32 = 0xee12_1a10;
/// `vldr d3, [r2]`; `vstr d3, [r2, #8]`; `vmov r4, r5, d3`.
const VLDR_D3_R2: u32 = 0xed92_3b00;
const VSTR_D3_R2_8: u32 = 0xed82_3b02;
const VMOV_R4_R5_D3: u32 = 0xec55_4b13;
/// `vldmia r2, {d0-d1}`; `vstmia r3!, {s1-s2}`; `vstmia r3!, {d1}`.
const VLDMIA_R2_D0_D1: u32 = 0xec92_0b04;
const VSTMIA_R3_S1_S2: u32 = 0xece3_0a02;
const VSTMIA_R3_D1: u32 = 0xeca3_1b02;
/// `vmov d8, r0, r1`; `vpush {d8}`; `vpop {s0-s1}`; `vmov r2, r3, s0, s1`.
const VMOV_D8_R0_R1: u32 = 0xec41_0b18;
const VPUSH_D8: u32 = 0xed2d_8b02;
const VPOP_S0_S1: u32 = 0xecbd_0a02;
const VMOV_R2_R3_S0_S1: u32 = 0xec53_2a10;

fn hex(words: &[u32]) -> String {
    hex_bytes(&self::words(words))
}

impl Observed {
    fn vfp(&self) -> &Vfp {
        self.observation.vfp.as_ref().expect("a vfp row")
    }
}

#[test]
fn vfp_register_moves_round_trip_core_values() {
    // `vmov.f32 s2, s1`; `vmov r1, s2`, then `vmov d1, r2, r3`; `vmov.f64 d0, d1`; `vmov r4, r5, d0`.
    let copied = Case::new(&[VMOV_S1_R0, 0xeeb0_1a60, 0xee11_1a10, BX_LR]).register(0, 0x3f80_0000).run();
    copied.assert_returned();
    assert_eq!(copied.register("r1"), 0x3f80_0000);
    let copied = Case::new(&[VMOV_D1_R2_R3, 0xeeb0_0b41, 0xec55_4b10, BX_LR]).register(2, 0x1234_5678).register(3, 0x3ff0_0000).run();
    copied.assert_returned();
    assert_eq!((copied.register("r4"), copied.register("r5")), (0x1234_5678, 0x3ff0_0000));
    let single = Case::new(&[VMOV_S1_R0, VMOV_R1_S1, BX_LR]).register(0, 0x3f80_0000).run();
    single.assert_returned();
    assert_eq!(single.register("r1"), 0x3f80_0000);
    for (to, from) in [(VMOV_S2_S3_R2_R3, VMOV_R4_R5_S2_S3), (VMOV_D1_R2_R3, VMOV_R4_R5_D1)] {
        let observed = Case::new(&[to, from, BX_LR]).register(2, 0x4049_0fdb).register(3, 0xc000_0000).run();
        observed.assert_returned();
        assert_eq!((observed.register("r4"), observed.register("r5")), (0x4049_0fdb, 0xc000_0000), "{to:#010x}");
    }
    let scalar = Case::new(&[VMOV_D2_0_R6, VMOV_D2_1_R7, VMOV_R4_D2_1, VMOV_R5_D2_0, BX_LR])
        .register(6, 0xaaaa_0006)
        .register(7, 0xbbbb_0007)
        .run();
    scalar.assert_returned();
    assert_eq!((scalar.register("r4"), scalar.register("r5")), (0xbbbb_0007, 0xaaaa_0006));
    assert_eq!(scalar.vfp(), &Vfp { enabled_by: VfpEnable::Runner, touched: true });
}

#[test]
fn vfp_loads_and_stores_move_single_and_double_words() {
    let single = Case::new(&[VLDR_S4_R2, VSTR_S4_R2_4, VMOV_R1_S4, BX_LR])
        .region(DATA, READ_WRITE, &words(&[0x1234_5678, 0]))
        .register(2, DATA)
        .run();
    single.assert_returned();
    assert_eq!(single.register("r1"), 0x1234_5678);
    assert_eq!(single.bytes(DATA), hex(&[0x1234_5678, 0x1234_5678]));
    // A double at a word-aligned, not doubleword-aligned, address.
    let double = Case::new(&[VLDR_D3_R2, VSTR_D3_R2_8, VMOV_R4_R5_D3, BX_LR])
        .region(DATA, READ_WRITE, &words(&[0, 0x1122_3344, 0x5566_7788, 0, 0, 0]))
        .register(2, DATA + 4)
        .run();
    double.assert_returned();
    assert_eq!((double.register("r4"), double.register("r5")), (0x1122_3344, 0x5566_7788));
    assert_eq!(double.bytes(DATA), hex(&[0, 0x1122_3344, 0x5566_7788, 0x1122_3344, 0x5566_7788, 0]));
}

#[test]
fn vfp_multiple_transfers_write_back_their_base() {
    let (a, b, c, d) = (0x3f80_0000, 0x4000_0000, 0x4040_0000, 0x4080_0000);
    let observed = Case::new(&[VLDMIA_R2_D0_D1, VSTMIA_R3_S1_S2, VSTMIA_R3_D1, BX_LR])
        .region(DATA, READ_WRITE, &words(&[0, a, b, c, d, 0, 0, 0, 0]))
        .register(2, DATA + 4)
        .register(3, DATA + 20)
        .run();
    observed.assert_returned();
    assert_eq!(observed.register("r2"), DATA + 4);
    assert_eq!(observed.register("r3"), DATA + 36);
    assert_eq!(observed.bytes(DATA), hex(&[0, a, b, c, d, b, c, c, d]));
}

#[test]
fn vpush_and_vpop_round_trip_through_the_stack() {
    let observed = Case::new(&[VMOV_D8_R0_R1, VPUSH_D8, VPOP_S0_S1, VMOV_R2_R3_S0_S1, BX_LR])
        .register(0, 0x0123_4567)
        .register(1, 0x89ab_cdef)
        .run();
    observed.assert_returned();
    assert_eq!((observed.register("r2"), observed.register("r3")), (0x0123_4567, 0x89ab_cdef));
    assert_eq!(observed.register("sp"), SP);
    assert_eq!(&observed.bytes(STACK)[2 * (SP - STACK - 8) as usize..2 * (SP - STACK) as usize], hex(&[0x0123_4567, 0x89ab_cdef]));
}

#[test]
fn a_vfp_transfer_past_its_region_is_refused_before_any_word_moves() {
    let case = Case::new(&[VSTMIA_R3_D1, BX_LR]).region(DATA, READ_WRITE, &[0; 4]).register(3, DATA);
    let observed = case.run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.bytes(DATA), "00000000");
    assert_eq!(observed.register("r3"), DATA);
}

#[test]
fn a_vfp_load_past_its_region_is_refused_without_writeback() {
    /// `vldmia r2!, {d0-d1}`.
    const VLDMIA_R2_WB_D0_D1: u32 = 0xecb2_0b04;
    for word in [VLDR_D3_R2, VLDMIA_R2_WB_D0_D1] {
        let observed = Case::new(&[word, BX_LR]).region(DATA, READ_WRITE, &[0; 12]).register(2, DATA + 8).run();
        observed.assert_stopped(Status::MemoryGuard, CODE);
        assert_eq!(observed.register("r2"), DATA + 8, "{word:#010x}");
        assert_eq!(observed.observation.memory_provenance_total, "0", "{word:#010x}");
    }
}

#[test]
fn a_vfp_access_off_a_word_boundary_is_refused() {
    let observed = Case::new(&[VLDR_D3_R2, BX_LR]).region(DATA, READ_WRITE, &[0; 16]).register(2, DATA + 2).run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
}

/// `vldr s0, [pc, #4]` and `vstr s0, [pc, #4]`, which address the word after the next.
const VLDR_S0_LITERAL: u32 = 0xed9f_0a01;
const VSTR_S0_LITERAL: u32 = 0xed8f_0a01;

#[test]
fn a_pc_relative_vldr_reads_its_literal() {
    let observed = Case::new(&[VLDR_S0_LITERAL, 0xee10_1a10, BX_LR, 0x1234_5678]).run();
    observed.assert_returned();
    assert_eq!(observed.register("r1"), 0x1234_5678);
}

#[test]
fn a_pc_relative_vstr_into_code_is_refused() {
    let case = Case::new(&[VSTR_S0_LITERAL, BX_LR, BX_LR, 0x1234_5678]);
    let observed = case.run();
    observed.assert_stopped(Status::MemoryGuard, CODE);
    assert_eq!(observed.bytes(CODE), hex_bytes(&case.regions[0].bytes));
}

/// Line count and SHA-256 of the sorted `WORD load|store|core WORDS` lines for every
/// condition-E cp10/cp11 word LLVM 21 decodes as admitted VFP movement; the derivation is in
/// emulation/fixtures/PROVENANCE.md.
const VFP_GOLDEN_LINES: usize = 869_837;
const VFP_GOLDEN_SHA256: &str = "4cc798e24025aef021992f5b10974e5a2149fcf0ffefdb9ac4ef6e69e9f37034";

/// Bits 27:24 in 1100-1110 and bits 11:9 101, in ascending order.
fn vfp_space(condition: u32) -> impl Iterator<Item = u32> {
    [0xc, 0xd, 0xe].into_iter().flat_map(move |top| {
        (0..1 << 12).flat_map(move |middle| (0..1 << 9).map(move |low| condition << 28 | top << 24 | middle << 12 | 0xa00 | low))
    })
}

#[test]
fn vfp_movement_admits_exactly_the_llvm_golden_set_and_no_neighbour_outside_it() {
    use native_case::{VfpMovement, vfp_movement};
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let in_space = |word: u32| word >> 28 == 0xe && (0xc..=0xe).contains(&(word >> 24 & 15)) && word >> 9 & 7 == 5;
    let (mut digest, mut lines, mut line) = (Sha256::new(), 0, String::new());
    for word in vfp_space(0xe) {
        let Some(movement) = vfp_movement(word) else { continue };
        let (kind, words) = match movement {
            VfpMovement::Load(words) => ("load", words),
            VfpMovement::Store(words) => ("store", words),
            VfpMovement::Core => ("core", 0),
        };
        line.clear();
        writeln!(line, "{word:08x} {kind} {words}").unwrap();
        digest.update(line.as_bytes());
        lines += 1;
        for bit in 0..32 {
            let neighbour = word ^ 1 << bit;
            if !in_space(neighbour) {
                let expected = (bit >= 28 && neighbour >> 28 != 15).then_some(movement);
                assert_eq!(vfp_movement(neighbour), expected, "{neighbour:#010x}");
            }
        }
    }
    let hex: String = digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!((lines, hex.as_str()), (VFP_GOLDEN_LINES, VFP_GOLDEN_SHA256));
    assert!(vfp_space(0xf).all(|word| vfp_movement(word).is_none()));
}

#[test]
fn the_vfp_row_reports_only_condition_passing_vfp_words() {
    let plain = Case::new(&[ADD_R0_1, BX_LR]).run();
    plain.assert_returned();
    assert_eq!(plain.vfp(), &Vfp { enabled_by: VfpEnable::Runner, touched: false });
    // vmovne s1, r0 with Z set
    let skipped = Case::new(&[0x1e00_0a90, BX_LR]).register(15, 0x4000_0010).run();
    skipped.assert_returned();
    assert_eq!(skipped.vfp(), &Vfp { enabled_by: VfpEnable::Runner, touched: false });
    let privileged = Case::new(&[VMOV_S1_R0, VMOV_R1_S1, BX_LR]).privileged(SYS_ENTRY, None).register(0, 7).run();
    privileged.assert_returned();
    assert_eq!(privileged.register("r1"), 7);
    assert_eq!(privileged.vfp(), &Vfp { enabled_by: VfpEnable::Runner, touched: true });
}

#[test]
fn vfp_arithmetic_conversion_compare_status_and_malformed_moves_are_refused() {
    for word in [
        0xee30_0a20, // vadd.f32 s0, s0, s1
        0xee20_0b01, // vmul.f64 d0, d0, d1
        0xeeb4_0a60, // vcmp.f32 s0, s1
        0xeeb5_0a40, // vcmp.f32 s0, #0
        0xeebd_0ac0, // vcvt.s32.f32 s0, s0
        0xeeb7_0ac0, // vcvt.f64.f32 d0, s0
        0xeeb7_0a00, // vmov.f32 s0, #1.0
        0xeef1_0a10, // vmrs r0, fpscr
        0xeef1_fa10, // vmrs APSR_nzcv, fpscr
        0xeef8_0a10, // vmrs r0, fpexc
        0xeef0_0a10, // vmrs r0, fpsid
        0xeee1_0a10, // vmsr fpscr, r0
        0xeee8_0a10, // vmsr fpexc, r0
        0xee10_fa10, // vmov pc, s0
        0xee00_0a30, // vmov s0, r0 with bit 5 set
        0xee00_0a11, // vmov s0, r0 with bit 0 set
        0xec55_5b11, // vmov r5, r5, d1
        0xec4f_2b11, // vmov d1, r2, pc
        0xec43_2b31, // vmov d17, r2, r3
        0xec43_2a3f, // vmov s31, s32, r2, r3
        0xee02_6b90, // vmov.32 d18[0], r6
        0xee42_6b10, // vmov.8 d2[0], r6
        0xee92_6b10, // vmov.32 r6, d2[0] with U set
        0xee12_fb10, // vmov.32 pc, d2[0]
        0xedd2_0b00, // vldr d16, [r2]
        0xec92_0b05, // fldmiax r2, {d0-d1}
        0xec92_0a00, // vldmia r2, {} (no registers)
        0xec92_0b22, // vldmia r2, {d0-d16}
        0xec92_fa03, // vldmia r2, {s30-s32}
        0xec9f_0b02, // vldmia pc, {d0}
        0xedb2_0b02, // P, U and W all set
        0xec32_0b02, // P and U clear with W set
        0xec02_0a00, // P, U and W clear, not a register move
        0xfd92_0b00, // vldr d0, [r2] in the unconditional space
        0xfe00_0a10, // vmov s0, r0 in the unconditional space
        0xef13_3a90, // svc, a VMOV-with-S mask missing bit 24
        0xee13_3e90, // mrc p14, a VMOV-with-S mask missing bit 10
        0xec43_1f1f, // mcrr p15, a two-register VMOV mask missing bit 10
        0xed09_dede, // stc p14, a load/store mask missing bit 10
    ] {
        for privileged in [false, true] {
            let user = Case::new(&[word, BX_LR]).region(DATA, READ_WRITE, &[0; 0x100]).register(2, DATA);
            let case = if privileged { user.privileged(SVC_ENTRY, None) } else { user };
            let observed = case.run();
            assert_eq!(observed.status(), Status::UnsupportedInstruction, "{word:#010x}");
            assert_status_write_has_no_effect(&case, &observed);
            assert_eq!(observed.vfp(), &Vfp { enabled_by: VfpEnable::Runner, touched: false });
        }
    }
}

#[test]
fn kernel_vfp_movement_follows_the_case_cpacr_and_fpexc() {
    for kernel in [Kernel::default(), Kernel { cpacr: Some(0x00f0_0000), fpexc: Some(0), ..Kernel::default() }, Kernel { cpacr: Some(0x0010_0000), fpexc: Some(FPEXC_EN), ..Kernel::default() }] {
        let case = Case::new(&[VMOV_S1_R0, BX_LR]).kernel(kernel).register(0, 7);
        let observed = case.run();
        assert_status_write_has_no_effect(&case, &observed);
        assert_eq!(observed.vfp(), &Vfp { enabled_by: VfpEnable::Case, touched: false });
    }
    let enabled = Kernel { cpacr: Some(0x0050_0000), fpexc: Some(FPEXC_EN), ..Kernel::default() };
    let observed = Case::new(&[VMOV_S1_R0, VMOV_R1_S1, BX_LR]).kernel(enabled).register(0, 7).run();
    observed.assert_returned();
    assert_eq!(observed.register("r1"), 7);
    assert_eq!(observed.vfp(), &Vfp { enabled_by: VfpEnable::Case, touched: true });
    // vmsr fpexc, r6 clearing EN stops the next VFP word.
    let observed = Case::new(&[VMOV_S1_R0, FPEXC_FROM_R6, VMOV_R1_S1, BX_LR]).kernel(enabled).register(0, 7).run();
    observed.assert_stopped(Status::UnsupportedInstruction, CODE + 8);
    assert_eq!(observed.register("r1"), 0);
    assert_eq!(observed.kernel().fpexc, Some("0x00000000".into()));
}

/// `str r0, [r1]; ldr r2, [r1]; tst r2, #1; beq` back to the load, then `bx lr`.
const RESET_WAIT: [u32; 5] = [0xe581_0000, 0xe591_2000, 0xe312_0001, 0x0aff_fffc, BX_LR];

fn reset_wait(reset: &str) -> String {
    let case = Case::new(&RESET_WAIT).register(0, 0x80).register(1, LOCK).region(LOCK, READ_WRITE, &words(&[0x81]));
    case.wire().replace("4000 4 3 ", &format!("4000 4 3 {reset}"))
}

#[test]
fn a_reset_answers_after_its_pending_reads() {
    for pending in [0, 3] {
        let observed = observe(reset_wait(&format!("r 1 {pending} ")).as_bytes());
        observed.assert_returned();
        assert_eq!(observed.register("r2"), 0x81);
        assert_eq!(observed.instructions(), 1 + 3 * (pending + 1) + 1);
    }
    observe(reset_wait("").as_bytes()).assert_stopped(Status::InstructionBudget, CODE + 4);
    assert_eq!(observe(reset_wait("r 0 1 ").as_bytes()).status(), Status::InvalidCase);
}

const TIMER: u32 = 0xfff9_1000;
const LOCK: u32 = 0x4000;

/// `ldr r2, [r1]; ldr r0, [r3]; cmp r0, #0; bne` back to the first word, then `bx lr`: spins on the word at r3 while
/// reading the timer at r1.
const SPIN: [u32; 5] = [0xe591_2000, 0xe593_0000, 0xe350_0000, 0x1aff_fffb, BX_LR];

fn spin(timer: &str) -> String {
    let case = Case::new(&SPIN)
        .kernel(Kernel::default())
        .register(1, TIMER)
        .register(3, LOCK)
        .region(TIMER, READ, &[0; 8])
        .region(LOCK, READ_WRITE, &words(&[0x22]));
    case.wire().replace("fff91000 8 1 ", &format!("fff91000 8 1 {timer} "))
}

#[test]
fn a_timer_counts_reads_and_applies_the_other_masters_store_at_its_wrap() {
    // Four reads a wrap; the store at the third wrap frees the word read on the same pass.
    let observed = observe(spin("t 25 100 1 3 4000 0").as_bytes());
    observed.assert_returned();
    assert_eq!(observed.register("r0"), 0);
    assert_eq!(observed.register("r2"), 0, "the twelfth read wraps to 0");
    assert_eq!(observed.instructions(), 12 * 4 + 1);
    let held = observe(spin("t 25 100 0").as_bytes());
    held.assert_stopped(Status::InstructionBudget, CODE);
    assert_eq!(held.register("r0"), 0x22);
}

#[test]
fn a_timer_outside_its_contract_is_refused() {
    for timer in ["t 0 100 0", "t 100 100 0", "t 25 100 1 3 4001 0", "t 25 100 1 3 1000 0", "t 25 100 1 3 8000 0"] {
        assert_eq!(observe(spin(timer).as_bytes()).status(), Status::InvalidCase, "{timer}");
    }
    let user = Case::new(&[BX_LR]).region(LOCK, READ, &[0; 4]).wire().replace("4000 4 1 ", "4000 4 1 t 25 100 0 ");
    assert_eq!(observe(user.as_bytes()).status(), Status::InvalidCase, "a timer in a user case");
}
