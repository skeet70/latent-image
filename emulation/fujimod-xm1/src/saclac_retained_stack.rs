use super::{Address, DiagnosticRange, Stop, cycle_task_context, parse_hex, require, stop_register};
use super::saclac_cycle_route::{ROOT_TASK_NODE, task_cell_physical};
use fujimod_xm1::machine::Machine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const INVOCATION_LIMIT: usize = 16_384;
const RETAINED_SITE_LIMIT: usize = 128;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Declaration { site: String, returns: Vec<String>, targets: Vec<String> }

#[derive(Clone, Debug, Serialize)]
struct Site { returns: BTreeSet<Address>, targets: BTreeSet<Address> }

#[derive(Clone, Debug, Serialize)]
struct Write {
    physical: u32,
    instructions: u64,
    pc: u32,
}

#[derive(Clone, Debug, Serialize)]
struct Entry {
    site: Address,
    target: Address,
    continuation: Address,
    instructions: u64,
    sp: u32,
}

#[derive(Clone, Debug, Serialize)]
struct Active {
    entry: Entry,
    deepest: Option<Write>,
}

#[derive(Clone, Debug, Serialize)]
struct Completed {
    #[serde(flatten)]
    active: Active,
    return_instructions: u64,
    return_sp: u32,
    touched_below_entry_sp: u32,
}

#[derive(Clone, Debug, Serialize)]
pub(super) struct Calls {
    sites: BTreeMap<Address, Site>,
    stack: DiagnosticRange,
    active: Vec<Active>,
    completed: Vec<Completed>,
}

impl Calls {
    pub(super) fn parse(declarations: Vec<Declaration>, stack: DiagnosticRange) -> Result<Self, String> {
        fn aligned(value: &str) -> Result<Address, String> {
            let address = parse_hex(value)?;
            require(address != 0 && address % 4 == 0, "retained stack: invalid A32 address")?;
            Ok(Address(address))
        }
        fn addresses(values: Vec<String>) -> Result<BTreeSet<Address>, String> {
            let addresses = values.iter().map(|value| aligned(value)).collect::<Result<BTreeSet<_>, _>>()?;
            require(!addresses.is_empty() && addresses.len() == values.len() && addresses.len() <= RETAINED_SITE_LIMIT,
                "retained stack: empty, duplicate or too many addresses")?;
            Ok(addresses)
        }
        require(declarations.len() <= RETAINED_SITE_LIMIT, "retained stack: too many sites")?;
        let mut sites = BTreeMap::new();
        for declared in declarations {
            let site = aligned(&declared.site)?;
            let returns = addresses(declared.returns)?;
            let targets = addresses(declared.targets)?;
            require(!returns.contains(&site) && sites.insert(site, Site { returns, targets }).is_none(),
                "retained stack: duplicate or self-returning call site")?;
        }
        Ok(Self { sites, stack, active: Vec::new(), completed: Vec::new() })
    }

    pub(super) fn sites(&self) -> impl Iterator<Item = Address> + '_ {
        self.sites.keys().copied().chain(self.sites.values().flat_map(|site| site.returns.iter().copied()))
    }

    pub(super) fn hit(&mut self, machine: &Machine, stop: &Stop) -> Result<(), String> {
        let address = Address(stop.address);
        let at_return = self.active.iter().any(|call| call.entry.continuation == address);
        let site = self.sites.get(&address);
        if stop.core != 0 || (!at_return && site.is_none()) { return Ok(()) }
        if cycle_task_context(machine)? != (ROOT_TASK_NODE, 0) { return Ok(()) }
        let sp = task_cell_physical(parse_hex(&stop.sp)?);
        if at_return { self.leave(address, sp, stop.instructions)?; }
        if let Some(site) = self.sites.get(&address) {
            let mut bytes = [0; 4];
            machine.session.board.read_memory(stop.core, u64::from(stop.address), &mut bytes)?;
            let word = u32::from_le_bytes(bytes);
            let target = if word & 0x0e00_0000 == 0x0a00_0000 {
                stop.address.wrapping_add(8).wrapping_add(((word << 8) as i32 >> 6) as u32)
            } else if matches!(word & 0x0fff_fff0, 0x012f_ff10 | 0x012f_ff30 | 0x01a0_f000) {
                match word & 15 {
                    register @ 0..=12 => stop_register(stop, super::STOP_REGISTERS[register as usize])?,
                    13 => parse_hex(&stop.sp)?,
                    14 => parse_hex(&stop.lr)?,
                    _ => return Err("retained stack: PC is not a target register".into()),
                }
            } else {
                return Err("retained stack: declared site is not an admitted A32 transfer".into());
            };
            if !condition(word, stop.cpsr)? || !site.targets.contains(&Address(target)) { return Ok(()) }
            let links = if word & 0x0e00_0000 == 0x0a00_0000 { word & (1 << 24) != 0 }
                else { word & 0x0fff_fff0 == 0x012f_ff30 };
            let continuation = Address(if links { stop.address + 4 } else { parse_hex(&stop.lr)? });
            require(site.returns.contains(&continuation), "retained stack: taken call has undeclared return address")?;
            self.enter(Entry { site: address, target: Address(target), continuation, instructions: stop.instructions, sp })?;
        }
        Ok(())
    }

    fn enter(&mut self, entry: Entry) -> Result<(), String> {
        require((self.stack.start.0..=self.stack.end.0).contains(&entry.sp), "retained stack: entry SP outside task43 stack")?;
        require(self.completed.len() + self.active.len() < INVOCATION_LIMIT, "retained stack: invocation limit exceeded")?;
        self.active.push(Active { entry, deepest: None });
        Ok(())
    }
    fn leave(&mut self, address: Address, sp: u32, instructions: u64) -> Result<(), String> {
        let Some(index) = self.active.iter().rposition(|call| call.entry.continuation == address) else {
            return Ok(());
        };
        require(index + 1 == self.active.len(), "retained stack: non-LIFO return")?;
        let active = self.active.pop().ok_or("retained stack: missing active call")?;
        let touched_below_entry_sp = active.deepest.as_ref().map_or(0, |write| active.entry.sp - write.physical);
        self.completed.push(Completed { active, return_instructions: instructions, return_sp: sp, touched_below_entry_sp });
        Ok(())
    }

    pub(super) fn store(&mut self, address: u64, row: &serde_json::Value) -> Result<(), String> {
        if self.active.is_empty() || row["core"].as_u64() != Some(0) { return Ok(()) }
        let physical = u32::try_from(address.max(u64::from(self.stack.start.0))).map_err(|_| "retained stack: write address wraps")?;
        let instructions = row["instructions"].as_u64().ok_or("retained stack: write lacks instructions")?;
        let pc = row["pc"].as_u64().and_then(|pc| u32::try_from(pc).ok()).ok_or("retained stack: write lacks PC")?;
        for call in &mut self.active {
            if physical < call.entry.sp && instructions > call.entry.instructions && call.deepest.as_ref()
                .is_none_or(|old| (physical, instructions) < (old.physical, old.instructions)) {
                call.deepest = Some(Write { physical, instructions, pc });
            }
        }
        Ok(())
    }
}

fn condition(word: u32, cpsr: u32) -> Result<bool, String> {
    let (n, z, c, v) = (cpsr >> 31 != 0, cpsr >> 30 & 1 != 0, cpsr >> 29 & 1 != 0, cpsr >> 28 & 1 != 0);
    let cond = word >> 28;
    let pass = match cond >> 1 {
        0 => z, 1 => c, 2 => n, 3 => v, 4 => c && !z, 5 => n == v, 6 => !z && n == v,
        7 if cond == 14 => true,
        _ => return Err("retained stack: unsupported A32 transfer condition".into()),
    };
    Ok(pass != (cond & 1 != 0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn retains_per_invocation_extrema_across_nested_and_unrelated_writes() {
        let mut calls = Calls::parse(vec![], DiagnosticRange { label: "stack".into(), start: Address(0x1000), end: Address(0x2000) }).unwrap();
        let entry = |site, continuation, instructions, sp| Entry { site: Address(site), target: Address(0x200), continuation: Address(continuation), instructions, sp };
        let row = |core, instructions, pc| json!({"core":core,"instructions":instructions,"pc":pc});
        calls.enter(entry(0x100, 0x104, 10, 0x1ff0)).unwrap();
        calls.store(0x1fe0, &row(0, 12, 0x204)).unwrap();
        calls.enter(entry(0x300, 0x304, 15, 0x1fe0)).unwrap();
        calls.store(0x1fc0, &row(0, 16, 0x208)).unwrap();
        calls.store(0x1000, &row(1, 17, 0x208)).unwrap();
        calls.leave(Address(0x304), 0x1fe0, 18).unwrap();
        calls.store(0x1fe0, &row(0, 19, 0x218)).unwrap();
        calls.leave(Address(0x104), 0x1ff0, 20).unwrap();
        calls.enter(entry(0x100, 0x104, 30, 0x1ff0)).unwrap();
        calls.leave(Address(0x104), 0x1ff0, 35).unwrap();
        let report = serde_json::to_value(calls).unwrap();
        assert_eq!(report["completed"].as_array().unwrap().iter().map(|call| (
            call["entry"]["instructions"].as_u64(), call["return_sp"].as_u64(), call["touched_below_entry_sp"].as_u64(), call["deepest"]["pc"].as_u64()
        )).collect::<Vec<_>>(), vec![(Some(15), Some(0x1fe0), Some(32), Some(0x208)),
            (Some(10), Some(0x1ff0), Some(48), Some(0x208)), (Some(30), Some(0x1ff0), Some(0), None)]);
    }
}
