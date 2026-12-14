use crate::{modal_permit::CoreId, provenance::Guest, trace::{FixedStackFrame, Hit, RetainedProbeRoute, SiteRead}};
use fujimod_emulator::board::observation::{WatchKinds, WatchRange};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{collections::BTreeMap, ops::Range};

const HIGH: u32 = 0x4000_0000;
const ENTRY: u32 = 0x6b5b40;
const BX: u32 = ENTRY + 4;
const INTERIOR: Range<u32> = ENTRY + 8..0x6b5cc4;
const PROGRAM: u32 = 0x650738;
const PROGRAM_STATE: u32 = 0x6507ac;
const OSAL_PROGRAM: u32 = 0x7430b8;
const EXPECTED_CALLS: [u32; 2] = [0x6b642c, 0x6b6230];
const PROGRAM_MISS: u32 = 0x650790;
const PROGRAM_EXIT: u32 = 0x6513f8;
const ACQUIRE: u32 = 0x64fbc4;
const ACQUIRE_SLOT: u32 = 0x64fc28;
const ACQUIRE_HANDLE: u32 = 0x64fc90;
const ACQUIRE_EXIT: u32 = 0x64fcb4;
const OSAL_RETURN: u32 = OSAL_PROGRAM + 4;
const WRAPPER_PATH: [u32; 14] = [0x725dfc,0x725f08,0x725f68,0x725f78,0x725fa8,0x725fac,0x725fb4,
    0x726000,0x726024,0x726028,0x726040,0x726054,0x7233ac,0x723330];
const ROOTS: [u32; 2] = [0x4004dae0, 0x400ddaa0];
const TOP: [u32; 2] = [0x40063450, 0x400f3410];
const STACK_LOW: [u32; 2] = [0x62c54, 0xf2c14];
const CALLER: [u32; 10] = [0x6b5d08,0x6b5fc0,0x6b6008,0x6b609c,0x6b6130,0x6b6230,0x6b6324,0x6b642c,0x6b6544,0x6b659c];
const SPLICES: [(usize, u32, u32, u32); 7] = [(0,0xaca5fc,0x657184,76),(0,0xaca650,0x7221a0,68),
    (0,0xaca680,0x725a04,72),(0,0xaca71c,0x725dd8,160),(0,0xaca79c,0x725dd8,160),
    (1,0xaca848,0x725dd8,160),(1,0xaca8a8,0x725dd8,160)];
const LOG: [u32; 4] = [0x725e94,0x725fcc,0x726040,0x726074];
const ERROR: [u32; 4] = [0x725ea8,0x725fe0,0x726054,0x726088];
const INDIRECT: [(u32, [u32; 2]); 4] = [(0x725f08,[0x4d39c,0xdd360]),(0x725fa8,[0x4d094,0xdd054]),
    (0x726000,[0x412bc,0x412bc]),(0x726024,[0x44f2c,0xd4eec])];
const EXCEPTION: [u32; 14] = [4,8,0xc,0x10,0x18,0x1c,0x40204,0xd0204,0xffff0004,0xffff0008,0xffff000c,0xffff0010,0xffff0018,0xffff001c];
const LOG_TRACE_CALLBACK: u32 = 0x6470fc;
const ARM_MASKED: u32 = 0xd3;
const CPU_STATE: u32 = 0x3ff;

fn aliases(pc: u32) -> impl Iterator<Item = u32> {
    [Some(pc), (pc < HIGH).then_some(pc | HIGH)].into_iter().flatten()
}

pub(super) fn conditional_sites() -> impl Iterator<Item = u32> {
    [0x723398, LOG_TRACE_CALLBACK, 0x725e74, 0x725e78, 0x726064, 0x725e84, 0x44f2c, 0xd4eec].into_iter()
        .chain(WRAPPER_PATH).chain(LOG).chain(ERROR).chain(EXCEPTION).flat_map(aliases)
}

pub(super) fn routes() -> Vec<RetainedProbeRoute> {
    SPLICES.into_iter().map(|(core, branch, target, _)| RetainedProbeRoute {
        core: CoreId(core), branch: Guest(branch), target: Guest(target),
    }).collect()
}

pub(super) fn sites() -> BTreeMap<u32, String> {
    [ENTRY, BX, PROGRAM, PROGRAM_STATE, PROGRAM_MISS, PROGRAM_EXIT, OSAL_PROGRAM, OSAL_RETURN,
        ACQUIRE, ACQUIRE_SLOT, ACQUIRE_HANDLE, ACQUIRE_EXIT, 0x6b5edc, 0x6b5ef0]
        .into_iter().chain(CALLER).chain(CALLER.map(|pc| pc + 4)).flat_map(aliases).chain(conditional_sites())
        .map(|pc| (pc, format!("sd-no-charge-{pc:08x}"))).collect()
}

pub(super) fn site_reads() -> BTreeMap<u32, Vec<SiteRead>> {
    let reads = |addresses: &[(u64, usize)]| addresses.iter().map(|&(address, size)| SiteRead::Absolute([address, size as u64])).collect();
    let mut out = BTreeMap::new();
    let mut arm = |site, addresses: &[(u64, usize)]| for pc in [site, site | HIGH] { out.insert(pc, reads(addresses)); };
    for site in [ENTRY, BX] { arm(site, &[(u64::from(ENTRY),8), (0x7cbc28,12)]); }
    for site in [PROGRAM, OSAL_PROGRAM] { arm(site, &[(0x955a00,48), (0x955a60,48), (0x955bec,480)]); }
    arm(ACQUIRE, &[(0x7c9aa0,164)]);
    arm(ACQUIRE_HANDLE, &[(0x955a60,48)]);
    for site in INDIRECT.map(|(pc, _)| pc).into_iter().chain([0x725dfc,0x725e74]) {
        arm(site, &[(0x96bd20,8)]);
    }
    for site in LOG { arm(site, &[(0x4f5e4,256), (0x4f25c,4), (0x4f15c,4)]); }
    for site in ERROR { arm(site, &[(0x89ea8c,4)]); }
    out
}

pub(super) fn stack_sites() -> BTreeMap<u32, [FixedStackFrame; 2]> {
    LOG.into_iter().chain(ERROR).chain(INDIRECT.map(|(pc, _)| pc))
        .chain([0x725dfc, 0x725e74, 0x725f68, 0x725f78, 0x725fb4, 0x726064, 0x725e84])
        .flat_map(|pc| [pc, pc | HIGH].map(|pc| (pc, TOP.map(|top| FixedStackFrame { sp: Guest(top - 120), bytes: 56 }))))
        .collect()
}

pub(crate) const ROM_GUARD: WatchRange = WatchRange {
    start: ENTRY as u64, end: INTERIOR.end as u64, kinds: WatchKinds::CPU_FETCH,
};

pub(super) fn watch_ranges() -> Vec<WatchRange> {
    let range = |start, end, kinds| WatchRange { start, end, kinds };
    let mut out = vec![range(u64::from(ENTRY), u64::from(INTERIOR.end), WatchKinds::WRITES),
        range(u64::from(INTERIOR.start), u64::from(INTERIOR.end), WatchKinds::CPU_FETCH),
        range(0x64fbc4,0x64fcb8,WatchKinds::WRITES), range(0x650738,0x651400,WatchKinds::WRITES),
        range(0x743014,0x7430ec,WatchKinds::WRITES), range(0x7cbc28,0x7cbc34,WatchKinds::WRITES),
        range(0x7c9aa0,0x7c9b44,WatchKinds::WRITES), range(0x81accc,0x81ad6c,WatchKinds::WRITES),
        range(0x955a00,0x955ac4,WatchKinds::WRITES), range(0x955bec,0x955dcc,WatchKinds::WRITES),
        range(0x96bd20,0x96bd28,WatchKinds::WRITES), range(0x4f5e4,0x4f6e4,WatchKinds::WRITES),
        range(0x4f25c,0x4f260,WatchKinds::WRITES), range(0x4f15c,0x4f160,WatchKinds::WRITES),
        range(0x89ea8c,0x89ea90,WatchKinds::WRITES)];
    out.extend(TOP.into_iter().zip(STACK_LOW).map(|(top, low)| range(u64::from(low), u64::from((top & !HIGH) + 16), WatchKinds::WRITES)));
    out.extend(CALLER.into_iter().map(|pc| range(u64::from(pc),u64::from(pc)+4,WatchKinds::WRITES)));
    out.extend(RETAINED_CODE.into_iter().map(|(start,end)| range(u64::from(start),u64::from(end),WatchKinds::WRITES)));
    out
}

fn hex(s: &str) -> Option<u32> { u32::from_str_radix(s.strip_prefix("0x")?,16).ok() }
fn reg(hit: &Hit, register: &str) -> Option<u32> { hex(hit.registers.get(register)?) }
fn pc(hit: &Hit) -> Option<u32> { hex(&hit.address).map(|word| if word & 0xc000_0000 == HIGH { word & !HIGH } else { word }) }
fn word(hit: &Hit, sample: usize, at: usize) -> Option<u32> {
    let begin = at.checked_mul(2)?;
    Some(u32::from_str_radix(hit.memory.get(sample)?.get(begin..begin.checked_add(8)?)?, 16).ok()?.swap_bytes())
}
fn byte(hit: &Hit, sample: usize, at: u8) -> Option<u8> {
    let begin = usize::from(at) * 2;
    u8::from_str_radix(hit.memory.get(sample)?.get(begin..begin+2)?,16).ok()
}

const RETAINED_CODE: [(u32,u32);7] = [(0x41000,0x4d640),(0xd1000,0xdd640),(0x6470fc,0x6472b0),
    (0x657184,0x6571b0),(0x7221a0,0x7221c8),(0x723330,0x7233b4),(0x725a04,0x726098)];
const SELECTORS: [(u32,u32);5] = [(0x96bd20,0x96bd28),(0x4f5e4,0x4f6e4),(0x4f25c,0x4f260),(0x4f15c,0x4f160),(0x89ea8c,0x89ea90)];

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
enum AccessKind { CpuFetch, CpuWrite, HostWrite, ModelBusWrite, #[serde(other)] Other }
#[derive(Deserialize)]
struct Access { source: AccessKind, physical: u32, address: u32, size: u32, core: Option<usize>, pc: Option<u32>, tick: Option<u64> }
impl Access {
    fn within(&self, low: u32, high: u32) -> bool { self.physical < high && low < self.physical.saturating_add(self.size) }
    fn write(&self) -> bool { matches!(self.source, AccessKind::CpuWrite | AccessKind::HostWrite | AccessKind::ModelBusWrite) }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
enum Finding { MissingWatch, InteriorFetch, ChangedGuardOrSelector, UnknownEntry, MissingReturn, LeafEffects, Slot3Handle, UnresolvedHandle,
    MissingSplice, MissingNestedPath, UnexpectedNestedTarget, UnstableSelector, UnknownLogSelection, ExceptionOrMask, StackAliasOrInterference, MissingStackFrame, UnknownSpliceCoverage }

#[derive(Serialize)]
struct Pair { core: usize, entry_tick: u64, branch_tick: u64, return_tick: u64, args: [u32;2], lr: u32, sp: u32, cpsr: u32 }
#[derive(Serialize)]
struct StockRequest { core: usize, caller: u32, args: [u32;2], entry_tick: u64, return_tick: u64, status: u32 }

#[derive(Serialize)]
pub(super) struct ProgramInterval { core: usize, handle: u32, entry_tick: u64, return_tick: u64 }

impl ProgramInterval {
    pub(super) fn contains(&self, &(core,tick): &(usize,u64)) -> bool {
        self.core == core && (self.entry_tick..=self.return_tick).contains(&tick)
    }
}
#[derive(Serialize)]
struct Retained { core: usize, call: u32, source_bound: u32, observed_low: Option<u32>, path: Vec<u32> }

#[derive(Serialize)]
struct HandleFact { core: usize, site: u32, handle: Option<u32>, slot: Option<u32>, state: Option<u32>, status: u32 }

struct ProgramUse { handle: u32, index: Option<u32>, live: Option<u32>, state: Option<u32>, tick: u64, used: bool }
struct Allocation { slot: Option<u32>, resolved: bool, handle: Option<u32>, out: u32 }
#[derive(Serialize)]
pub(super) struct Audit {
    refusals: Vec<Pair>,
    stock_requests: Vec<StockRequest>,
    pub(super) stock_pwm: Vec<ProgramInterval>,
    retained: Vec<Retained>,
    handles: Vec<HandleFact>,
    registry_writes: usize,
    violations: Vec<Finding>,
    incomplete: Vec<Finding>,
}

impl Audit {
    pub(super) fn accepted(&self) -> bool { self.violations.is_empty() && self.incomplete.is_empty() }
    fn fail(&mut self, issue: Finding) { if !self.violations.contains(&issue) { self.violations.push(issue); } }
    fn missing(&mut self, issue: Finding) { if !self.incomplete.contains(&issue) { self.incomplete.push(issue); } }
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum RequestProfile { #[default] Guarded, Unguarded }

#[derive(Default)]
pub(super) struct Coverage<'a> {
    pub(super) rows: &'a [Value],
    pub(super) watch_fixed: bool,
    pub(super) stack_views_sampled: bool,
    pub(super) requests: RequestProfile,
}

pub(super) fn adjudicate(hits: &[Hit], coverage: Coverage<'_>) -> Audit {
    let guarded = coverage.requests == RequestProfile::Guarded;
    let mut audit = Audit { refusals:Vec::new(), stock_requests:Vec::new(), stock_pwm:Vec::new(), retained:Vec::new(), handles:Vec::new(),
        registry_writes:0, violations:Vec::new(), incomplete:Vec::new() };
    let mut rows = Vec::new();
    for row in coverage.rows {
        match Access::deserialize(row) {
            Ok(row) => rows.push(row),
            Err(_) => audit.missing(Finding::MissingWatch),
        }
    }
    if !coverage.watch_fixed { audit.missing(Finding::MissingWatch); }
    if !coverage.stack_views_sampled { audit.missing(Finding::UnknownSpliceCoverage); }
    for access in &rows {
        if guarded && access.source == AccessKind::CpuFetch && access.within(INTERIOR.start, INTERIOR.end) { audit.fail(Finding::InteriorFetch); }
        if access.write() && [ENTRY..INTERIOR.end,0x64fbc4..0x64fcb8,0x650738..0x651400,0x743014..0x7430ec,
            0x7cbc28..0x7cbc34,0x7c9aa0..0x7c9b44,0x81accc..0x81ad6c].into_iter().any(|range| access.within(range.start,range.end)) {
            audit.fail(Finding::ChangedGuardOrSelector);
        }
        if access.write() && (RETAINED_CODE.iter().any(|&(start,end)| access.within(start,end))
            || CALLER.iter().any(|&pc| access.within(pc,pc+4))) { audit.fail(Finding::ChangedGuardOrSelector); }
        if access.write() && (access.within(0x955a00,0x955ac4) || access.within(0x955bec,0x955dcc)) {
            audit.registry_writes += 1;
            if access.source != AccessKind::CpuWrite || access.address & !HIGH != access.physical || !access.core.is_some_and(|core| core < 2) {
                audit.fail(Finding::UnresolvedHandle);
            }
        }
    }
    let mut active: [Option<(&Hit, Option<&Hit>)>;2] = [None,None];
    let mut source = [None, None];
    let mut program: [Option<ProgramUse>;2] = [None,None];
    let mut allocation: [Option<Allocation>;2] = [None,None];
    let mut osal = [None, None];
    for hit in hits {
        let Some(site) = pc(hit) else { audit.missing(Finding::MissingWatch); continue; };
        if hit.core >= 2 { audit.fail(Finding::UnknownEntry); continue; }
        if guarded && INTERIOR.contains(&site) { audit.fail(Finding::InteriorFetch); }
        match site {
            site if CALLER.contains(&site) => {
                let completed = if guarded { audit.refusals.len() } else { audit.stock_requests.len() };
                let expected = EXPECTED_CALLS.get(completed).copied();
                if hit.core != 0 || expected != Some(site) || source[hit.core].is_some() || active[hit.core].is_some()
                    || reg(hit,"r0") != Some(0x7cbc28) || reg(hit,"r1") != Some(0x1e) {
                    audit.fail(Finding::UnknownEntry);
                }
                source[hit.core] = Some(hit);
            }
            ENTRY => {
                let known_lr = source[hit.core].take().zip(hex(&hit.lr)).is_some_and(|(caller, lr)| {
                    hex(&caller.address).and_then(|pc| pc.checked_add(4)) == Some(lr) && caller.instructions < hit.instructions
                        && reg(caller,"r0") == reg(hit,"r0") && reg(caller,"r1") == reg(hit,"r1")
                        && caller.sp == hit.sp && caller.cpsr == hit.cpsr
                });
                let exact_leaf = word(hit,0,0)==Some(0xe3a00000) && word(hit,0,4)==Some(0xe12fff1e);
                let descriptor = reg(hit,"r0") == Some(0x7cbc28) && reg(hit,"r1") == Some(0x1e);
                if !known_lr || !descriptor || active[hit.core].is_some() { audit.fail(Finding::UnknownEntry); }
                if word(hit,0,0).is_none() || word(hit,0,4).is_none() || guarded != exact_leaf
                    || word(hit,1,4)!=Some(0) || word(hit,1,8)!=Some(1) {
                    audit.missing(Finding::MissingWatch);
                }
                active[hit.core] = Some((hit,None));
            }
            BX if guarded => match &mut active[hit.core] {
                Some((entry, branch)) if branch.is_none() && stable_leaf(entry,hit) => *branch = Some(hit),
                _ => audit.fail(Finding::LeafEffects),
            },
            OSAL_PROGRAM => {
                let index = reg(hit,"r12").filter(|index| *index % 3 == 0 && *index < 120);
                if osal[hit.core].is_some() || program[hit.core].is_some() { audit.fail(Finding::UnresolvedHandle); }
                match reg(hit,"r0").zip(index) {
                    Some((handle,index)) if word(hit,2,index as usize*4)==Some(handle) && word(hit,2,index as usize*4+8)==Some(2) => {
                        osal[hit.core]=Some((handle,None));
                        if guarded && handle!=0 && word(hit,1,12)==Some(handle) && word(hit,0,12)==Some(1) { audit.fail(Finding::Slot3Handle); }
                    }
                    _ => audit.missing(Finding::UnresolvedHandle),
                }
            }
            PROGRAM => {
                if program[hit.core].is_some() { audit.fail(Finding::UnresolvedHandle); }
                let from_osal = hex(&hit.lr).is_some_and(|lr| lr & !HIGH==OSAL_RETURN);
                if let Some(handle)=reg(hit,"r0") {
                    if from_osal != osal[hit.core].is_some_and(|(expected,_)| expected==handle) { audit.fail(Finding::UnresolvedHandle); }
                    let observed = std::array::from_fn::<_,12,_>(|slot| (slot,word(hit,1,slot*4),word(hit,0,slot*4)));
                    if observed.iter().any(|(_,handle,state)| handle.is_none() || state.is_none()) { audit.missing(Finding::UnresolvedHandle); }
                    let mut selected=observed.into_iter().filter(|(_,live,_)| handle!=0 && *live==Some(handle));
                    let entry=selected.next();
                    if selected.next().is_some() { audit.fail(Finding::UnresolvedHandle); }
                    let (index,live,state)=entry.map_or((None,None,None),|(slot,h,s)|(Some(slot as u32),h,s));
                    program[hit.core]=Some(ProgramUse {handle,index,live,state,tick:hit.tick,used:false});
                } else { audit.missing(Finding::UnresolvedHandle); }
            }
            PROGRAM_STATE | PROGRAM_MISS => match &mut program[hit.core] {
                Some(use_) if !use_.used => {
                    let altered=rows.iter().any(|row| row.write() && row.within(0x955a00,0x955a90)
                        && row.tick.is_none_or(|tick| (use_.tick..=hit.tick).contains(&tick)));
                    if altered { audit.missing(Finding::UnresolvedHandle); }
                    if site==PROGRAM_STATE {
                        if guarded && reg(hit,"r2")==Some(3) && reg(hit,"r3")==Some(1) { audit.fail(Finding::Slot3Handle); }
                        if use_.index.is_none() || use_.state.is_none() || reg(hit,"r2")!=use_.index || reg(hit,"r3")!=use_.state
                            || use_.live!=Some(use_.handle) { audit.fail(Finding::UnresolvedHandle); }
                    } else if use_.index.is_some() || reg(hit,"r0")!=Some((-30i32) as u32) { audit.fail(Finding::UnresolvedHandle); }
                    use_.used=true;
                }
                _ => audit.missing(Finding::UnresolvedHandle),
            },
            PROGRAM_EXIT => match (program[hit.core].take(),reg(hit,"r0")) {
                (Some(use_),Some(status)) if use_.used => {
                    if use_.index.is_none() && status!=(-20i32) as u32 { audit.fail(Finding::UnresolvedHandle); }
                    if let Some((_,result))=&mut osal[hit.core] { *result=Some(status); }
                    audit.handles.push(HandleFact {core:hit.core,site:PROGRAM,handle:Some(use_.handle),slot:use_.index,state:use_.state,status});
                    if !guarded && use_.index==Some(3) && use_.state==Some(1) && status==0 {
                        audit.stock_pwm.push(ProgramInterval { core:hit.core, handle:use_.handle, entry_tick:use_.tick, return_tick:hit.tick });
                    }
                }
                _ => audit.missing(Finding::UnresolvedHandle),
            },
            OSAL_RETURN => match osal[hit.core].take() {
                Some((handle,Some(status))) if reg(hit,"r0")==Some(status) => {
                    audit.handles.push(HandleFact {core:hit.core,site:OSAL_PROGRAM,handle:Some(handle),slot:None,state:Some(2),status});
                }
                _ => audit.missing(Finding::UnresolvedHandle),
            },
            ACQUIRE => match (reg(hit,"r0"),reg(hit,"r1")) {
                (Some(resource),Some(out)) if allocation[hit.core].is_none() => {
                    let slot=(resource<=40).then(||word(hit,0,resource as usize*4)).flatten();
                    if resource<=40 && !slot.is_some_and(|slot|slot<12) { audit.missing(Finding::UnresolvedHandle); }
                    allocation[hit.core]=Some(Allocation {slot,resolved:false,handle:None,out});
                }
                _ => audit.fail(Finding::UnresolvedHandle),
            },
            ACQUIRE_SLOT => match &mut allocation[hit.core] {
                Some(acq) if !acq.resolved && acq.slot.is_some() && reg(hit,"r0")==acq.slot => {
                    acq.resolved=true;
                    if guarded && acq.slot==Some(3) { audit.fail(Finding::Slot3Handle); }
                }
                _ => audit.missing(Finding::UnresolvedHandle),
            },
            ACQUIRE_HANDLE => match &mut allocation[hit.core] {
                Some(acq) if acq.resolved && acq.handle.is_none() => {
                    let handle=reg(hit,"r2").filter(|handle| *handle!=0);
                    if handle.is_none() || reg(hit,"r3")!=Some(acq.out) || acq.slot.and_then(|slot|word(hit,0,slot as usize*4))!=handle {
                        audit.fail(Finding::UnresolvedHandle);
                    }
                    acq.handle=handle;
                }
                _ => audit.missing(Finding::UnresolvedHandle),
            },
            ACQUIRE_EXIT => match (allocation[hit.core].take(),reg(hit,"r0")) {
                (Some(acq),Some(status)) if (acq.slot.is_some()==acq.resolved) && (status==0)==acq.handle.is_some() => {
                    if acq.slot.is_none() && status!=(-30i32) as u32 { audit.fail(Finding::UnresolvedHandle); }
                    audit.handles.push(HandleFact {core:hit.core,site:ACQUIRE,handle:acq.handle,slot:acq.slot,state:(status==0).then_some(1),status});
                }
                _ => audit.missing(Finding::UnresolvedHandle),
            },
            _ => {
                if let Some((entry, branch)) = active[hit.core] {
                    if hex(&entry.lr) == hex(&hit.address) {
                        active[hit.core] = None;
                        if !guarded && entry.instructions<hit.instructions && entry.sp==hit.sp
                            && let Some((caller,(a0,a1))) = hex(&entry.lr).zip(reg(entry,"r0").zip(reg(entry,"r1")))
                            && let Some(status) = reg(hit,"r0") {
                            audit.stock_requests.push(StockRequest { core:hit.core, caller, args:[a0,a1], entry_tick:entry.tick, return_tick:hit.tick, status });
                            continue;
                        }
                        match (branch, hex(&entry.lr), hex(&entry.sp), reg(entry,"r0"), reg(entry,"r1")) {
                            (Some(branch), Some(lr), Some(sp), Some(a0), Some(a1)) if stable_leaf(entry,hit)
                                && entry.instructions < branch.instructions && branch.instructions < hit.instructions => {
                                audit.refusals.push(Pair {core:hit.core,entry_tick:entry.tick,branch_tick:branch.tick,return_tick:hit.tick,
                                    args:[a0,a1],lr,sp,cpsr:entry.cpsr});
                            }
                            _ => audit.fail(Finding::LeafEffects),
                        }
                    } else if EXCEPTION.contains(&site) { audit.fail(Finding::ExceptionOrMask); }
                    else if CALLER.contains(&site.wrapping_sub(4)) { audit.fail(Finding::LeafEffects); }
                } else if CALLER.contains(&site.wrapping_sub(4)) { audit.fail(Finding::LeafEffects); }
            }
        }
    }
    let completed = if guarded { audit.refusals.len() } else { audit.stock_requests.len() };
    if !guarded && (audit.stock_pwm.is_empty() || audit.stock_requests.iter().any(|request| request.status!=0)) {
        audit.missing(Finding::UnresolvedHandle);
    }
    if completed!=EXPECTED_CALLS.len() || active.iter().any(Option::is_some) || source.iter().any(Option::is_some) {
        audit.missing(Finding::MissingReturn);
    }
    if program.iter().any(Option::is_some) || allocation.iter().any(Option::is_some) || osal.iter().any(Option::is_some) {
        audit.missing(Finding::UnresolvedHandle);
    }
    retained_stack(hits,&rows,&mut audit);
    audit
}

fn stable_leaf(entry: &Hit, end: &Hit) -> bool {
    entry.cpsr & 0x20 == 0 && entry.cpsr == end.cpsr && entry.sp == end.sp && entry.lr == end.lr && reg(end,"r0")==Some(0)
        && ["r1","r2","r3","r4","r5","r6","r7","r8","r9","r10","r11","r12"].iter().all(|name| {
            reg(entry,name).is_some_and(|word| reg(end,name)==Some(word))
        })
}

fn retained_stack(hits: &[Hit], accesses: &[Access], audit: &mut Audit) {
    for (core, call, target, base_depth) in SPLICES {
        let mut starts = hits.iter().enumerate().filter(|(_,hit)| hit.core == core && pc(hit)==Some(call));
        let Some((start, entry)) = starts.next() else { audit.missing(Finding::MissingSplice); continue; };
        if starts.next().is_some() { audit.fail(Finding::MissingSplice); continue; }
        let mut after = hits[start+1..].iter().peekable();
        let inner: Vec<_> = after.by_ref().take_while(|hit| hit.core != core || pc(hit)!=Some(call + 4)).collect();
        let Some(returned) = hits[start+1+inner.len()..].first() else { audit.missing(Finding::MissingSplice); continue; };
        let p = TOP[core] - 64;
        if entry.cpsr & CPU_STATE != ARM_MASKED || returned.cpsr & CPU_STATE != ARM_MASKED
            || [entry,returned].into_iter().any(|hit| hex(&hit.sp)!=Some(p)) {
            audit.fail(Finding::ExceptionOrMask);
        }
        let mut selected = inner.iter().filter(|hit| hit.core == core && pc(hit)==Some(target));
        if !selected.next().is_some_and(|hit| hex(&hit.sp)==Some(p) && hex(&hit.lr).map(|lr| lr & !HIGH)==Some(call + 4)) || selected.next().is_some() {
            audit.missing(Finding::MissingSplice);
        }
        let mut depth = base_depth;
        let mut path=Vec::new();
        let mut log_callbacks=0;
        let mut replayed_callbacks=0;
        let mut observed_low=None;
        for hit in inner.into_iter().filter(|hit| hit.core==core) {
            let Some(site)=pc(hit) else { continue; };
            if EXCEPTION.contains(&site) || hit.cpsr & CPU_STATE != ARM_MASKED { audit.fail(Finding::ExceptionOrMask); }
            let Some(sp)=hex(&hit.sp) else { audit.missing(Finding::UnknownSpliceCoverage); continue; };
            if sp<TOP[core]-280 || sp>p { audit.fail(Finding::StackAliasOrInterference); }
            if WRAPPER_PATH.contains(&site) || matches!(site,0x44f2c|0xd4eec|0x725e74|0x725e78|LOG_TRACE_CALLBACK) { path.push(site); }
            if site==LOG_TRACE_CALLBACK { replayed_callbacks+=1; }
            if let Some((_, expected))=INDIRECT.iter().find(|entry| entry.0==site) {
                let root = if site==0x726000 { 0 } else { core };
                let target = reg(hit,"r3").map(|word| word & !HIGH);
                if target!=Some(expected[core]) || sp!=p-56 || word(hit,0,root*4)!=Some(ROOTS[root]) {
                    audit.fail(Finding::UnexpectedNestedTarget);
                }
                if !fixed_wrapper_frame(hit, p) { audit.missing(Finding::UnknownSpliceCoverage); }
            } else if LOG.contains(&site) {
                if !fixed_wrapper_frame(hit, p) { audit.missing(Finding::UnknownSpliceCoverage); }
                let log = reg(hit,"r0").and_then(|value| u8::try_from(value).ok()).and_then(|event| byte(hit,0,event));
                match (log,word(hit,1,0),word(hit,2,0)) {
                    (Some(0),_,_) => {},
                    (Some(_),Some(mode),_) if mode!=1 => {},
                    (Some(_),Some(1),Some(0)) => {},
                    (Some(_),Some(1),Some(callback)) if callback & !HIGH==LOG_TRACE_CALLBACK => { depth=280; log_callbacks+=1; }
                    _ => audit.missing(Finding::UnknownLogSelection),
                }
                if sp!=p-56 { audit.fail(Finding::StackAliasOrInterference); }
            } else if ERROR.contains(&site) {
                if word(hit,0,0).map(|word| word & !HIGH)!=Some(0x723330) || sp!=p-56 { audit.fail(Finding::UnexpectedNestedTarget); }
                if !fixed_wrapper_frame(hit, p) { audit.missing(Finding::UnknownSpliceCoverage); }
            } else if site==0x726028 && reg(hit,"r0")!=Some((-25i32) as u32)
                || matches!(site,0x725fac|0x725e78) && reg(hit,"r0")!=Some(0)
                || site==0x7233ac && reg(hit,"r3").map(|word|word & !HIGH)!=Some(0x723330) {
                audit.fail(Finding::UnexpectedNestedTarget);
            }
        }
        if target==0x725dd8 {
            if !wrapper_path(&path,core) || reg(returned,"r0")!=Some((-25i32) as u32) || log_callbacks!=replayed_callbacks {
                audit.missing(Finding::MissingNestedPath);
            }
            if accesses.iter().any(|row| row.write() && SELECTORS.iter().any(|&(a,b)| row.within(a,b))
                && row.tick.is_none_or(|tick| (entry.tick..=returned.tick).contains(&tick))) {
                audit.missing(Finding::UnstableSelector);
            }
        }
        let low=TOP[core]-depth;
        let mut frame=false;
        for row in accesses.iter().filter(|row| row.write() && row.within(STACK_LOW[core],(TOP[core]&!HIGH)+16)) {
            if let Some(tick)=row.tick && (entry.tick..=returned.tick).contains(&tick) {
                if row.source!=AccessKind::CpuWrite || row.core!=Some(core) || row.address!=(row.physical|HIGH)
                    || row.address < low || row.address.saturating_add(row.size)>p {
                    audit.fail(Finding::StackAliasOrInterference);
                }
                frame |= row.source==AccessKind::CpuWrite && row.core==Some(core)
                    && row.pc.is_some_and(|writer| writer & !HIGH==target) && row.address<p;
                observed_low=Some(observed_low.map_or(row.address,|old: u32| old.min(row.address)));
            } else if row.tick.is_none() { audit.missing(Finding::UnknownSpliceCoverage); }
        }
        if observed_low.is_some_and(|observed| observed<low || observed>=p) { audit.fail(Finding::StackAliasOrInterference); }
        if !frame { audit.missing(Finding::MissingStackFrame); }
        audit.retained.push(Retained {core,call,source_bound:depth,observed_low,path});
    }
}

fn wrapper_path(path: &[u32], core: usize) -> bool {
    let canonical = WRAPPER_PATH.into_iter().flat_map(|pc| {
        [Some(pc), (pc==0x726024).then_some([0x44f2c,0xd4eec][core])].into_iter().flatten()
    });
    let reserve=path.iter().filter(|&&pc| matches!(pc,0x725e74|0x725e78)).copied();
    (reserve.clone().next().is_none() || reserve.eq([0x725e74,0x725e78])) &&
        path.iter().copied().filter(|&pc| !matches!(pc,0x725e74|0x725e78|LOG_TRACE_CALLBACK)).eq(canonical)
}

fn fixed_wrapper_frame(hit: &Hit, caller: u32) -> bool {
    hit.stack_memory.iter().filter_map(|sample| sample.fixed_result()).any(|sample| {
        sample.as_ref().is_ok_and(|frame| frame.sp == Guest(caller - 56) && frame.bytes.len() == 56)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(address:u32,r0:u32,retired:u64)->Hit {
        let names=["r0","r1","r2","r3","r4","r5","r6","r7","r8","r9","r10","r11","r12"];
        let mut registers:BTreeMap<_,_>=names.into_iter().map(|name|(name,"0x0".to_owned())).collect();
        registers.insert("r0",format!("{r0:#x}"));
        Hit {site:"case".into(),address:format!("{address:#x}"),core:0,instructions:retired,tick:retired,task:None,
            render_object_provenance_sequence:None,registers,sp:"0x40063410".into(),lr:"0x6b6430".into(),cpsr:0xd3,
            code_word:None,memory:vec!["0000a0e31eff2fe1".into(),"000000000000000001000000".into()],stack_memory:vec![],observation:None}
    }

    #[test]
    fn leaf_evidence_checks_the_actual_return_and_rejects_interior_ingress() {
        let mut source=hit(0x6b642c,0x7cbc28,1);
        let mut entry=hit(ENTRY,0x7cbc28,2);
        for hit in [&mut source,&mut entry] { hit.registers.insert("r1","0x1e".into()); }
        let mut bx=hit(BX,0,3);
        bx.registers.insert("r1","0x1e".into());
        let mut returned=hit(0x6b6430,0,4);
        returned.registers.insert("r1","0x1e".into());
        let good=[source,entry,bx,returned];
        let result=adjudicate(&good,Coverage::default());
        assert_eq!(result.refusals.len(),1);
        assert!(result.incomplete.contains(&Finding::MissingReturn));
        let mut bad=good;
        bad[3].registers.insert("r3","0x1".into());
        assert!(adjudicate(&bad,Coverage::default()).violations.contains(&Finding::LeafEffects));
        let row=serde_json::json!({"source":"cpu-fetch","physical":INTERIOR.start,"address":INTERIOR.start|HIGH,"size":4,"core":1,"tick":1});
        assert!(adjudicate(&[],Coverage{rows:&[row],..Coverage::default()}).violations.contains(&Finding::InteriorFetch));
    }

    #[test]
    fn live_alternate_handle_fails_even_without_any_recorded_acquisition() {
        let mut attempt=hit(OSAL_PROGRAM,7,1);
        attempt.memory=vec![format!("{}01000000{}","00".repeat(12),"00".repeat(32)),
            format!("{}07000000{}","00".repeat(12),"00".repeat(32)),"070000000000000002000000".into()];
        attempt.registers.insert("r12","0x0".into());
        let report=adjudicate(&[attempt],Coverage::default());
        assert!(report.violations.contains(&Finding::Slot3Handle));
        assert_eq!(report.registry_writes,0);
        assert!(report.incomplete.contains(&Finding::UnresolvedHandle));
    }

    #[test]
    fn splice_window_does_not_treat_peer_alias_or_exception_as_a_valid_return() {
        let call = 0xaca5fc;
        let mut entry = hit(0x657184, 1, 2);
        entry.lr = format!("{:#x}", call+4);
        let complete = [hit(call,0,1),entry.clone(),hit(call+4,1,5)];
        let access = |core| serde_json::json!({"source":"cpu-write","physical":0x63408,"address":0x40063408,"size":4,"core":core,"pc":0x657184,"tick":3});
        let owner=adjudicate(&complete,Coverage{rows:&[access(0)],watch_fixed:true,stack_views_sampled:true,..Coverage::default()});
        assert!(!owner.violations.contains(&Finding::StackAliasOrInterference));
        let peer=adjudicate(&complete,Coverage{rows:&[access(1)],watch_fixed:true,stack_views_sampled:true,..Coverage::default()});
        assert!(peer.violations.contains(&Finding::StackAliasOrInterference));
        let aborting=[hit(call,0,1),entry,hit(0x10,0,4),hit(call+4,1,5)];
        assert!(adjudicate(&aborting,Coverage::default()).violations.contains(&Finding::ExceptionOrMask));
        let mut off_stack = hit(0x725dfc | HIGH, 0, 4);
        off_stack.sp = "0x40063000".into();
        let off_stack = [complete[0].clone(), complete[1].clone(), off_stack, complete[2].clone()];
        assert!(adjudicate(&off_stack,Coverage::default()).violations.contains(&Finding::StackAliasOrInterference));
    }

    #[test]
    fn logging_alone_cannot_stand_in_for_the_masked_activation_path() {
        let mut path=WRAPPER_PATH.to_vec();
        let at=path.iter().position(|&pc| pc==0x726028).unwrap();
        path.insert(at,0x44f2c);
        assert!(wrapper_path(&path,0));
        path.retain(|&pc| pc!=0x726024);
        assert!(!wrapper_path(&path,0));
        let call=0xaca5fc;
        let mut entry=hit(0x657184,1,2);
        entry.lr=format!("{:#x}",call+4);
        let hits=[hit(call,0,1),entry,hit(call+4,1,5)];
        let report=adjudicate(&hits,Coverage{watch_fixed:true,stack_views_sampled:true,..Coverage::default()});
        assert!(report.incomplete.contains(&Finding::MissingStackFrame));
    }
}
