use fujimod_emulator::{board::bus::Bus, session::Session};
use fujimod_emulator_devices::checkpoint::Checkpoint;
use fujimod_emulator_devices::{Cx, Device};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const ADDRESS: u64 = 0xfff3_0010;
const PC: u64 = 0x0068_9490;
const WIDTH: u8 = 4;
const NODE: &str = "second-filter-save-software-v1";
const SCOPE: &str = "Differential qualification of DCF writing, EXIF writers and the save file machine only. Image content and capture timing are scenario-defined. This does not establish second-filter behaviour, valid image output or device acceptance.";

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub(crate) enum Scenario {
    SecondFilterSaveSoftwareV1,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Write {
    cpu: usize,
    pc: u64,
    address: u64,
    width: u8,
    value: u64,
}

impl Write {
    fn admitted(&self) -> bool {
        matches!(self.cpu, 0 | 1)
            && (self.pc, self.address, self.width, self.value) == (PC, ADDRESS, WIDTH, 0)
    }
}

#[derive(Default)]
struct Filter(Vec<Write>);

impl Device for Filter {
    fn name(&self) -> &'static str { NODE }

    fn read(&mut self, cx: &mut Cx<'_>, _: u64, _: u8) -> u64 {
        cx.unmodeled();
        0
    }

    fn write(&mut self, cx: &mut Cx<'_>, address: u64, width: u8, value: u64) {
        let write = Write { cpu: cx.cpu, pc: cx.pc, address, width, value };
        if write.admitted() {
            self.0.push(write);
        } else {
            cx.unmodeled();
        }
    }

    fn save(&self) -> Value { json!(self.0) }

    fn checkpoint(&self) -> Result<Checkpoint, String> {
        Checkpoint::encode(NODE, &self.0)
    }

    fn validate_checkpoint(&self, state: &Checkpoint) -> Result<(), String> {
        checkpoint_writes(state).map(|_| ())
    }

    fn restore_checkpoint(&mut self, state: &Checkpoint) -> Result<(), String> {
        self.0 = checkpoint_writes(state)?;
        Ok(())
    }

    fn fingerprint(&self) -> Result<Value, String> { Ok(self.save()) }
}

fn checkpoint_writes(state: &Checkpoint) -> Result<Vec<Write>, String> {
    let writes: Vec<Write> = state.decode(NODE)?;
    if state.blobs().is_empty() && state.children().is_empty() && writes.iter().all(Write::admitted) {
        Ok(writes)
    } else {
        Err("invalid second-filter scenario checkpoint".into())
    }
}

pub(crate) fn register(bus: &mut Bus, scenario: Option<Scenario>) -> Result<Option<(&'static str, usize)>, String> {
    match scenario {
        None => Ok(None),
        Some(Scenario::SecondFilterSaveSoftwareV1) => {
            let id = bus.register(ADDRESS, WIDTH.into(), Box::<Filter>::default())?;
            Ok(Some((NODE, id)))
        }
    }
}

fn report(writes: &[Write]) -> Value {
    json!({"scenario": Scenario::SecondFilterSaveSoftwareV1, "scope": SCOPE, "admitted_writes": writes})
}

pub fn receipt(session: &Session) -> Result<Option<Value>, String> {
    session.nodes.get(NODE).map(|&id| session.board.inspect_device::<Filter, _>(id, |filter| Ok(report(&filter.0)))).transpose()
}

#[derive(Deserialize)]
struct SessionReceipt<'a> {
    #[serde(borrow)]
    second_filter_scenario: ScenarioReceipt<'a>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScenarioReceipt<'a> {
    scenario: Scenario,
    scope: &'a str,
    admitted_writes: Vec<Write>,
}

pub fn compare_receipts(stock: &[u8], owned: &[u8]) -> Result<(), String> {
    let parse = |bytes: &[u8]| -> Result<(Scenario, Vec<Write>), String> {
        let receipt: SessionReceipt = serde_json::from_slice(bytes).map_err(|e| e.to_string())?;
        let receipt = receipt.second_filter_scenario;
        if receipt.scope != SCOPE || !receipt.admitted_writes.iter().all(Write::admitted) {
            return Err("invalid second-filter scenario receipt".into());
        }
        Ok((receipt.scenario, receipt.admitted_writes))
    };
    let (scenario, stock) = parse(stock).map_err(|e| format!("stock: {e}"))?;
    let (owned_scenario, owned) = parse(owned).map_err(|e| format!("owned: {e}"))?;
    if scenario != owned_scenario || stock != owned {
        return Err("capture-path difference: second-filter scenario or admitted write sequence differs".into());
    }
    if stock.is_empty() {
        return Err("neither role exercised the second-filter scenario".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use fujimod_emulator::board::bus::Mode;
    use fujimod_emulator_devices::test_host::TestHost;

    #[test]
    fn strict_bus_records_each_exact_store_and_refuses_every_variant() {
        let mut bus = Bus::new(Mode::Strict);
        let (_, id) = register(&mut bus, Some(Scenario::SecondFilterSaveSoftwareV1)).unwrap().unwrap();
        let mut host = TestHost::default();
        for (pc, address, size, value) in [
            (0x0068_9490, 0xfff3_0014, 4, Some(0)),
            (0x0068_9490, 0xfff3_0011, 4, Some(0)),
            (0x0068_9490, 0xfff3_0010, 1, Some(0)),
            (0x0068_9490, 0xfff3_0010, 2, Some(0)),
            (0x0068_9490, 0xfff3_0010, 8, Some(0)),
            (0x0068_9490, 0xfff3_0010, 4, Some(1)),
            (0x0068_9494, 0xfff3_0010, 4, Some(0)),
            (0x0068_9490, 0xfff3_0010, 4, None),
        ] {
            assert!(bus.access(&mut host, 0, pc, address, size, value).is_err());
        }
        for _ in 0..2 {
            assert_eq!(bus.access(&mut host, 0, 0x0068_9490, 0xfff3_0010, 4, Some(0)), Ok(0));
        }
        let rows = bus.device_dyn(id).unwrap().save();
        let exact = json!({"cpu": 0, "pc": 0x0068_9490u64, "address": 0xfff3_0010u64, "width": 4, "value": 0});
        assert_eq!(rows, json!([exact, exact]));
        assert!(host.effects.is_empty());
    }

    #[test]
    fn default_configuration_refuses_the_exact_store() {
        use crate::machine::{RunOutcome, tests::machine_with_code};
        use fujimod_emulator_cpu::{Register, arm};

        let mut machine = machine_with_code(&[]);
        let board = &machine.session.board;
        let pc = 0x0068_9490;
        // A32 STR r2, [r3].
        board.write_physical(pc, &0xe583_2000u32.to_le_bytes()).unwrap();
        for (register, value) in [
            (Register::Pc, pc),
            (Register::Arm32(arm::Register::R(2)), 0),
            (Register::Arm32(arm::Register::R(3)), 0xfff3_0010),
        ] {
            board.write_register(0, register, value).unwrap();
        }
        assert_eq!(machine.run(1), RunOutcome::Failed);
        let state = machine.session.board.state();
        let access = &state["bus"]["frontier"][0];
        assert_eq!(access["kind"], "unmodeled-mmio");
        assert_eq!(access["device"], Value::Null);
        assert_eq!(access["cpu"], 0);
        assert_eq!(access["pc"], pc);
        assert_eq!(access["address"], 0xfff3_0010u64);
        assert_eq!(access["size"], 4);
        assert_eq!(access["write"], true);
        assert_eq!(access["value"], 0);
    }

    #[test]
    fn comparison_rejects_different_counts_and_order() {
        let receipt = |cores: &[usize]| {
            let writes: Vec<_> = cores.iter().map(|&cpu| Write { cpu, pc: PC, address: ADDRESS, width: WIDTH, value: 0 }).collect();
            serde_json::to_vec(&json!({"second_filter_scenario": report(&writes)})).unwrap()
        };
        let stock = receipt(&[0, 1]);
        assert_eq!(compare_receipts(&stock, &receipt(&[0, 1])), Ok(()));
        assert!(compare_receipts(&stock, &receipt(&[0])).is_err());
        assert!(compare_receipts(&stock, &receipt(&[1, 0])).is_err());
        assert!(compare_receipts(&stock, b"{}").is_err());
        assert!(compare_receipts(&receipt(&[]), &receipt(&[])).is_err());
    }
}
