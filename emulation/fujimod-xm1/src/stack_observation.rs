//! A task stack's depth, observed from the machine's creation: on every CPU store that overlaps the declared stack
//! range, the storing core's sp when sp lies inside the range, and, for stores into the range's paint band, the
//! bytes that carry the paint value and the lowest byte any other store wrote. The RAM alias at `0x4000_0000`
//! is observed as the same memory, and addresses are reported in the low view.
use fujimod_emulator::session::Session;
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookId, HookRange, Register, arm};
use serde::{Deserialize, Serialize};
use std::{cell::RefCell, ffi::c_void, rc::Rc};

const ALIAS: u32 = 0x4000_0000;
const ALIAS_END: u32 = 0x6000_0000;

/// A half-open guest address range in the low RAM view.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(try_from = "[u32; 2]", into = "[u32; 2]")]
pub struct Extent { start: u32, end: u32 }

impl TryFrom<[u32; 2]> for Extent {
    type Error = String;
    fn try_from([start, end]: [u32; 2]) -> Result<Self, String> {
        if start >= end || end > ALIAS { return Err(format!("stack observation extent [{start:#x}, {end:#x}) is empty or outside low RAM")) }
        Ok(Self { start, end })
    }
}

impl From<Extent> for [u32; 2] {
    fn from(extent: Extent) -> Self { [extent.start, extent.end] }
}

impl Extent {
    fn contains(self, address: u32) -> bool { self.start <= address && address < self.end }
    fn within(self, outer: Extent) -> bool { outer.start <= self.start && self.end <= outer.end }
}

/// `band` lies inside `stack`; `paint` is the byte the stack's creator fills it with.
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Request { stack: Extent, band: Extent, paint: u8 }

impl Request {
    pub fn parse(text: &str) -> Result<Self, String> {
        let request: Self = serde_json::from_str(text).map_err(|error| format!("--stack-observation: {error}"))?;
        if !request.band.within(request.stack) { return Err("--stack-observation: the paint band lies outside the stack".into()) }
        Ok(request)
    }
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct Sp { pub sp: u32, pub pc: u32, pub core: usize }

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub struct Store { pub address: u32, pub size: u32, pub pc: u32, pub core: usize }

#[derive(Debug, Default, Serialize)]
pub struct BandWrites {
    pub paint_bytes: u64,
    pub stores: u64,
    /// The store whose lowest band byte is lowest; `address` is that byte.
    pub lowest: Option<Store>,
}

#[derive(Debug, Default)]
struct State { lowest_sp: Option<Sp>, band: BandWrites, failure: Option<String> }

#[derive(Debug, Serialize)]
pub struct Report<'a> {
    pub request: Request,
    pub lowest_sp: Option<Sp>,
    pub band_writes: &'a BandWrites,
    pub failure: Option<&'a str>,
}

struct Context { cpu: *const dyn Cpu, core: usize, request: Request, state: Rc<RefCell<State>> }

impl Context {
    fn register(&self, register: Register) -> Result<u32, String> {
        let mut bytes = [0; 4];
        if unsafe { &*self.cpu }.read_register(register, &mut bytes)? != 4 { return Err("stack observation register width differs".into()) }
        Ok(u32::from_le_bytes(bytes))
    }

    fn store(&self, address: u64, size: i32, value: i64) -> Result<(), String> {
        let size = u32::try_from(size).ok().filter(|size| (1..=8).contains(size)).ok_or("stack observation store width differs")?;
        let address = low(u32::try_from(address).map_err(|_| "stack observation store exceeds 32 bits")?);
        let cpu = unsafe { &*self.cpu };
        let pc = match cpu.instruction_entry() {
            Some(entry) => u32::try_from(entry.address).map_err(|_| "stack observation pc exceeds 32 bits")?,
            None => self.register(Register::Arm32(arm::Register::R(15)))?,
        };
        let sp = low(self.register(Register::Arm32(arm::Register::R(13)))?);
        let mut state = self.state.borrow_mut();
        if self.request.stack.contains(sp) && state.lowest_sp.is_none_or(|lowest| sp < lowest.sp) {
            state.lowest_sp = Some(Sp { sp, pc, core: self.core });
        }
        let band = self.request.band;
        let first = address.max(band.start);
        let end = address.saturating_add(size).min(band.end);
        if first >= end { return Ok(()) }
        let bytes = (value as u64).to_le_bytes();
        if bytes[..size as usize].iter().all(|&byte| byte == self.request.paint) {
            state.band.paint_bytes += u64::from(end - first);
        } else {
            state.band.stores += 1;
            if state.band.lowest.is_none_or(|lowest| first < lowest.address) {
                state.band.lowest = Some(Store { address: first, size, pc, core: self.core });
            }
        }
        Ok(())
    }
}

fn low(address: u32) -> u32 {
    if (ALIAS..ALIAS_END).contains(&address) { address - ALIAS } else { address }
}

unsafe fn stored(_access: Access, address: u64, size: i32, value: i64, data: *mut c_void) {
    // The boxed context outlives its installed hook.
    let context = unsafe { &*data.cast::<Context>() };
    if let Err(error) = context.store(address, size, value) {
        context.state.borrow_mut().failure.get_or_insert(error);
    }
}

pub struct Collector {
    request: Request,
    state: Rc<RefCell<State>>,
    contexts: Vec<Box<Context>>,
    hooks: Vec<(usize, HookId)>,
}

impl Collector {
    pub(crate) fn begin(session: &Session, request: Request) -> Result<Self, String> {
        let mut collector = Self { request, state: Rc::default(), contexts: Vec::new(), hooks: Vec::new() };
        collector.rearm(session)?;
        Ok(collector)
    }

    pub(crate) fn disarm(&mut self, session: &Session) -> Result<(), String> {
        while let Some(&(core, hook)) = self.hooks.last() {
            session.board.cpu(core)?.remove_hook(hook)?;
            self.hooks.pop();
        }
        self.contexts.clear();
        Ok(())
    }

    pub(crate) fn rearm(&mut self, session: &Session) -> Result<(), String> {
        let stack = self.request.stack;
        for core in 0..session.board.instruction_counts().len() {
            let cpu = session.board.cpu(core)?;
            // The CPU outlives the hook, which disarm removes.
            let pointer = unsafe { std::mem::transmute::<*const (dyn Cpu + '_), *const dyn Cpu>(cpu as *const dyn Cpu) };
            let context = Box::new(Context { cpu: pointer, core, request: self.request, state: self.state.clone() });
            let data = (&*context as *const Context).cast_mut().cast();
            self.contexts.push(context);
            for base in [0, ALIAS] {
                let range = HookRange::Inclusive { begin: u64::from(base + stack.start), end: u64::from(base + stack.end - 1) };
                match unsafe { cpu.install_hook(Hook::Memory { callback: stored, data, read: false, write: true, range }) } {
                    Ok(hook) => self.hooks.push((core, hook)),
                    Err(error) => { self.disarm(session)?; return Err(error) }
                }
            }
        }
        Ok(())
    }

    pub fn report(&self) -> Result<serde_json::Value, String> {
        let state = self.state.borrow();
        serde_json::to_value(Report { request: self.request, lowest_sp: state.lowest_sp, band_writes: &state.band,
            failure: state.failure.as_deref() }).map_err(|error| error.to_string())
    }

    pub(crate) fn restart(&self) {
        let mut state = self.state.borrow_mut();
        state.lowest_sp = None;
        state.band = BandWrites::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::{Machine, RunOutcome, tests::machine_with_code};
    use fujimod_emulator_cpu::Register;

    const STACK: [u32; 2] = [0x00a0_0000, 0x00a0_1000];
    const BAND: [u32; 2] = [0x00a0_0000, 0x00a0_0800];
    const CODE: u32 = 0x0010_0000;

    fn observed(code: &[u32], sp: u32) -> Machine {
        let mut machine = machine_with_code(&[0xeaff_fffe]);
        let request = Request::parse(&format!(r#"{{"stack":{STACK:?},"band":{BAND:?},"paint":43}}"#)).unwrap();
        machine.begin_stack_observation(request).unwrap();
        let bytes: Vec<u8> = code.iter().flat_map(|word| word.to_le_bytes()).collect();
        machine.session.board.write_physical(u64::from(CODE), &bytes).unwrap();
        machine.session.board.write_register(0, Register::Pc, u64::from(CODE)).unwrap();
        machine.session.board.write_register(0, Register::Arm32(arm::Register::R(13)), u64::from(sp)).unwrap();
        machine.session.board.write_register(0, Register::Arm32(arm::Register::R(1)), 0x2b2b_2b2b).unwrap();
        machine.session.board.write_register(0, Register::Arm32(arm::Register::R(4)), 0x1234).unwrap();
        assert_eq!(machine.run(code.len() as u64), RunOutcome::Completed);
        machine
    }

    fn report(machine: &Machine) -> serde_json::Value { machine.stack_observation_report(false).unwrap() }

    fn step(machine: &mut Machine, word: u32, sp: u32) {
        machine.session.board.write_physical(u64::from(CODE), &word.to_le_bytes()).unwrap();
        machine.session.board.write_register(0, Register::Pc, u64::from(CODE)).unwrap();
        machine.session.board.write_register(0, Register::Arm32(arm::Register::R(13)), u64::from(sp)).unwrap();
        assert_eq!(machine.run(1), RunOutcome::Completed);
    }

    #[test]
    fn the_lowest_sp_inside_the_stack_and_the_lowest_band_store_are_kept() {
        // push {r4, lr}; sub sp, sp, #0x800; str r4, [sp]; add sp, sp, #0x800; str r1, [sp, #-0x900]
        let machine = observed(&[0xe92d4010, 0xe24ddb02, 0xe58d4000, 0xe28ddb02, 0xe50d1900], 0x00a0_0c00);
        let report = report(&machine);
        assert_eq!(report["lowest_sp"]["sp"], 0x00a0_03f8);
        assert_eq!(report["lowest_sp"]["pc"], CODE + 8);
        assert_eq!(report["band_writes"]["stores"], 1);
        assert_eq!(report["band_writes"]["lowest"]["address"], 0x00a0_03f8);
        assert_eq!(report["band_writes"]["paint_bytes"], 4);
        assert!(report["failure"].is_null());
    }

    #[test]
    fn stores_through_the_alias_count_as_the_low_view() {
        // str r4, [sp, #-4]!
        let machine = observed(&[0xe52d4004], ALIAS + 0x00a0_0100);
        let report = report(&machine);
        assert_eq!(report["lowest_sp"]["sp"], 0x00a0_0100);
        assert_eq!(report["band_writes"]["lowest"]["address"], 0x00a0_00fc);
    }

    #[test]
    fn an_sp_outside_the_stack_is_not_a_depth() {
        // movw r0, #0x0100; movt r0, #0x00a0; str r4, [r0]
        let machine = observed(&[0xe3000100, 0xe34000a0, 0xe5804000], 0x0090_0000);
        let report = report(&machine);
        assert!(report["lowest_sp"].is_null());
        assert_eq!(report["band_writes"]["lowest"]["address"], 0x00a0_0100);
    }

    #[test]
    fn a_band_outside_the_stack_is_refused() {
        assert!(Request::parse(r#"{"stack":[10485760,10489856],"band":[10485756,10487808],"paint":43}"#).is_err());
        assert!(Request::parse(r#"{"stack":[10489856,10485760],"band":[10485760,10487808],"paint":43}"#).is_err());
    }

    #[test]
    fn a_restart_reports_the_earlier_depth_and_keeps_only_later_stores() {
        // push {r4, lr}; sub sp, sp, #0x800; str r4, [sp]; add sp, sp, #0x800; str r1, [sp, #-0x900]
        let mut machine = observed(&[0xe92d4010, 0xe24ddb02, 0xe58d4000, 0xe28ddb02, 0xe50d1900], 0x00a0_0c00);
        assert_eq!(machine.stack_observation_report(true).unwrap()["band_writes"]["lowest"]["address"], 0x00a0_03f8);
        // str r4, [sp, #-4]!
        step(&mut machine, 0xe52d4004, 0x00a0_0700);
        let report = report(&machine);
        assert_eq!(report["lowest_sp"]["sp"], 0x00a0_0700);
        assert_eq!(report["band_writes"]["lowest"]["address"], 0x00a0_06fc);
        assert_eq!(report["band_writes"]["paint_bytes"], 0);
    }

    #[test]
    fn the_observation_survives_a_checkpoint_disarm() {
        let mut machine = machine_with_code(&[0xeaff_fffe]);
        let request = Request::parse(&format!(r#"{{"stack":{STACK:?},"band":{BAND:?},"paint":43}}"#)).unwrap();
        machine.begin_stack_observation(request).unwrap();
        machine.disarm().unwrap();
        machine.rearm().unwrap();
        step(&mut machine, 0xe52d4004, 0x00a0_0200);
        assert_eq!(report(&machine)["band_writes"]["lowest"]["address"], 0x00a0_01fc);
    }
}
