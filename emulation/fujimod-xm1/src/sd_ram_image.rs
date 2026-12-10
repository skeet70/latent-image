//! SD-boot stage 3a: the captured ROM boots mode 4 to its handoff jump, DRAM `[0,len)` is
//! replaced by an `ffboot.bin` RAM image and the clock block's power hold is set as an
//! `ffsys.bin` with `+0x10` bit 0 leaves it. ROM mode 1's card transfer and FAT parse are not
//! modelled. From the swap on, every write to the NAND controller's command register is kept
//! and classified, with the row, column and setup registers it starts with.
use crate::bridge::sha256;
use crate::machine::{Machine, RunOutcome};
use crate::power_hold::HoldState;
use crate::provenance::{Guest, plan_windows};
use fujimod_emulator_devices::Device;
use fujimod_emulator_devices::exr2::clock::Clocks;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// `mov pc, r0` with `r0 = 0` in the captured ROM's handoff stub, after its `0xfff98008` store
/// (`reports/bootrom-window.md` section 1).
pub const ROM_HANDOFF: u32 = 0x8000_22c0;
const HANDOFF_BUDGET: u64 = 50_000_000;
const HANDOFF_LABEL: &str = "rom-handoff";
const RAM_BYTES: usize = 0x200_0000;
const CLOCK_HOLD: u32 = 0xfff8_8084;
/// Command and doorbell register of the NAND controller (`emulator-exr2-storage` `nand.rs`, offset 8).
pub const NAND_COMMAND: u64 = 0xfff5_2008;
/// The large-page setup (`+0x1c`), column (`+0x20`) and row (`+0x24`) registers a command starts with.
const NAND_ADDRESSING: (u64, u64) = (0xfff5_201c, 0xfff5_2028);
const COMMAND_LIMIT: usize = 65_536;
pub const PRELOADED_FLAG: u64 = 0x61c008;

/// A command-register write by what the controller model starts for it.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NandCommand {
    Program,
    Erase,
    /// Reads, resets and every other doorbell value.
    Other,
    /// A write without the `0x800000` doorbell bit, which starts nothing.
    Control,
}

impl NandCommand {
    pub fn classify(value: u64) -> Self {
        match value {
            0x88_2062 | 0x88_2004 | 0x80_2064 | 0x80_2362 | 0x80_2342 => Self::Program,
            0x80_0006 | 0x80_0046 | 0x80_2046 => Self::Erase,
            value if value & 0x80_0000 != 0 => Self::Other,
            _ => Self::Control,
        }
    }
}

/// A program or erase command as the bus saw it.
#[derive(Clone, Debug, Serialize)]
pub struct MutatingCommand {
    pub command: NandCommand,
    pub value: u64,
    pub core: usize,
    pub pc: u64,
    pub tick: u64,
}

/// A doorbell command with the addressing registers as the controller reads them when it starts.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SequencedCommand {
    pub command: u64,
    pub row: u64,
    pub column: u64,
    pub setup: u64,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct NandCommands {
    pub counts: BTreeMap<NandCommand, u64>,
    pub mutating: Vec<MutatingCommand>,
    /// Every doorbell command in bus order, reads included.
    pub sequence: Vec<SequencedCommand>,
    pub omitted: u64,
    #[serde(skip)]
    addressing: [u64; 3],
}

impl NandCommands {
    fn add(&mut self, rows: impl IntoIterator<Item = (usize, u64, u64, u64, u64)>, omitted: u64) {
        for (core, pc, address, value, tick) in rows {
            if address != NAND_COMMAND {
                self.addressing[((address - NAND_ADDRESSING.0) / 4) as usize] = value;
                continue;
            }
            let command = NandCommand::classify(value);
            *self.counts.entry(command).or_default() += 1;
            if matches!(command, NandCommand::Program | NandCommand::Erase) {
                self.mutating.push(MutatingCommand { command, value, core, pc, tick });
            }
            if command != NandCommand::Control {
                let [setup, column, row] = self.addressing;
                self.sequence.push(SequencedCommand { command: value, row, column, setup });
            }
        }
        self.omitted += omitted;
    }

    /// No program or erase was seen and none can have been dropped.
    pub fn none_mutating(&self) -> bool {
        self.mutating.is_empty() && self.omitted == 0
    }
}

fn watch_windows() -> Vec<(u64, u64)> {
    vec![(NAND_COMMAND, NAND_COMMAND + 4), NAND_ADDRESSING]
}

pub struct RamImage {
    bytes: Vec<u8>,
    sha256: String,
}

impl RamImage {
    pub fn new(bytes: Vec<u8>) -> Result<Self, String> {
        if bytes.is_empty() || bytes.len() > RAM_BYTES || bytes.len() % 4 != 0 {
            return Err("RAM image must be a nonempty word multiple of at most 32 MiB".into());
        }
        Ok(Self { sha256: sha256(&bytes), bytes })
    }

    pub fn read(path: &Path) -> Result<Self, String> {
        Self::new(std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?)
    }

    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Swap {
    pub image_sha256: String,
    pub image_bytes: usize,
    pub handoff_instructions: u64,
    pub hold_after_swap: HoldState,
}

#[derive(Serialize)]
pub struct Receipt<'a> {
    pub schema: u32,
    pub scope: &'static str,
    /// No program or erase command, an unchanged medium, no error and, with a swap, flag 1.
    pub passed: bool,
    /// Absent for the NAND-boot control.
    pub swap: Option<&'a Swap>,
    pub instructions: u64,
    pub failure: Option<String>,
    pub preloaded_flag: Option<u32>,
    pub nand_commands: &'a NandCommands,
    pub nand_medium_unchanged: bool,
    pub errors: &'a [String],
}

/// An open command watch, after the swap when there is one.
pub struct Substitution {
    swap: Option<Swap>,
    medium: serde_json::Value,
    commands: NandCommands,
    errors: Vec<String>,
}

fn medium_fingerprint(machine: &Machine) -> Result<serde_json::Value, String> {
    Ok(machine.session.nand_medium(&machine.document.nand.0)?.fingerprint())
}

fn store_hold(machine: &mut Machine) -> Result<(), String> {
    let windows = plan_windows(machine.document.devices.get())?;
    let node = windows
        .iter()
        .find(|(_, window)| CLOCK_HOLD.wrapping_sub(window.base.0) < window.size)
        .map(|(node, _)| node.clone())
        .ok_or_else(|| format!("no plan window holds {}", Guest(CLOCK_HOLD)))?;
    let node = machine.session.node(&node)?;
    machine.session.board.device_input::<Clocks, _>(node, |device, cx| {
        device.write(cx, CLOCK_HOLD.into(), 4, 1);
        Ok(())
    })
}

impl Substitution {
    /// Runs the unexecuted `machine` to [`ROM_HANDOFF`] on core 0, writes `image` at physical 0,
    /// sets the power hold and starts the command watch.
    pub fn begin(machine: &mut Machine, image: &RamImage) -> Result<Self, String> {
        Self::begin_at(machine, image, ROM_HANDOFF)
    }

    /// [`Substitution::begin`] with the swap at core 0's first entry of `handoff`.
    pub fn begin_at(machine: &mut Machine, image: &RamImage, handoff: u32) -> Result<Self, String> {
        if machine.instructions() != 0 {
            return Err("the SD RAM image substitution begins at reset".into());
        }
        let medium = medium_fingerprint(machine)?;
        machine.traces.arm(&machine.session, BTreeMap::from([(handoff, HANDOFF_LABEL.into())]))?;
        machine.traces.stop_labels = BTreeSet::from([HANDOFF_LABEL.into()]);
        if machine.run(HANDOFF_BUDGET) != RunOutcome::Stopped {
            return Err(format!("the ROM did not reach its handoff {} within {HANDOFF_BUDGET} instructions: {:?}", Guest(handoff), machine.failure));
        }
        let hit = machine.traces.hits.last().ok_or("ROM handoff hit absent")?;
        if hit.site != HANDOFF_LABEL || hit.core != 0 {
            return Err("the ROM handoff stop is not core 0's".into());
        }
        let handoff_instructions = machine.instructions();
        machine.traces.remove_sites(&machine.session, &[Guest(handoff)])?;
        machine.traces.stop_labels.clear();
        machine.session.board.write_physical(0, &image.bytes)?;
        store_hold(machine)?;
        let hold_after_swap = HoldState::read(machine)?;
        machine.session.board.transaction_watch_begin(watch_windows(), COMMAND_LIMIT)?;
        let swap = Swap { image_sha256: image.sha256.clone(), image_bytes: image.bytes.len(), handoff_instructions, hold_after_swap };
        Ok(Self { swap: Some(swap), medium, commands: NandCommands::default(), errors: Vec::new() })
    }

    /// The NAND-boot control: the same watch from reset with no swap.
    pub fn control(machine: &Machine) -> Result<Self, String> {
        if machine.instructions() != 0 {
            return Err("the NAND command watch begins at reset".into());
        }
        let medium = medium_fingerprint(machine)?;
        machine.session.board.transaction_watch_begin(watch_windows(), COMMAND_LIMIT)?;
        Ok(Self { swap: None, medium, commands: NandCommands::default(), errors: Vec::new() })
    }

    pub fn swap(&self) -> Option<&Swap> {
        self.swap.as_ref()
    }

    pub fn commands(&self) -> &NandCommands {
        &self.commands
    }

    fn drain(&mut self, machine: &Machine, restart: bool) {
        let board = &machine.session.board;
        match board.transaction_watch_end() {
            Ok(batch) => {
                let writes = batch.transactions.into_iter().filter(|row| row.operation == "write");
                self.commands.add(writes.map(|row| (row.cpu, row.pc, row.address, row.value, row.tick)), batch.omitted);
            }
            Err(error) => self.errors.push(error),
        }
        if restart && let Err(error) = board.transaction_watch_begin(watch_windows(), COMMAND_LIMIT) {
            self.errors.push(error);
        }
    }

    /// Classifies the commands since the previous stop and restarts the watch.
    pub fn stop(&mut self, machine: &Machine) {
        self.drain(machine, true);
    }

    /// Ends the watch and writes the receipt to `path`, returning its verdict. With a swap, the
    /// image's RAM extent at the end goes to `ram-at-finish.bin` beside the receipt.
    pub fn finish(mut self, machine: &Machine, path: &Path) -> Result<bool, String> {
        self.drain(machine, false);
        if let Some(swap) = &self.swap {
            let ram = machine.read(0, swap.image_bytes)?;
            let dump = path.with_file_name("ram-at-finish.bin");
            std::fs::write(&dump, ram).map_err(|error| format!("{}: {error}", dump.display()))?;
        }
        let preloaded_flag = machine.word(PRELOADED_FLAG).map_err(|error| self.errors.push(error)).ok();
        let nand_medium_unchanged = match medium_fingerprint(machine) {
            Ok(after) => after == self.medium,
            Err(error) => {
                self.errors.push(error);
                false
            }
        };
        let passed = self.errors.is_empty() && self.commands.none_mutating() && nand_medium_unchanged
            && (self.swap.is_none() || preloaded_flag == Some(1));
        let receipt = Receipt {
            schema: 1,
            scope: "captured ROM mode 4 to its handoff, then the SD RAM image swapped into DRAM 0 with the power hold set, or with no swap the NAND-boot control; ROM mode 1 card transfer not modelled",
            passed,
            swap: self.swap.as_ref(),
            instructions: machine.instructions(),
            failure: machine.failure.clone(),
            preloaded_flag,
            nand_commands: &self.commands,
            nand_medium_unchanged,
            errors: &self.errors,
        };
        let bytes = serde_json::to_vec_pretty(&receipt).map_err(|error| error.to_string())?;
        std::fs::write(path, bytes).map_err(|error| format!("{}: {error}", path.display()))?;
        Ok(passed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_classify_by_what_the_controller_starts() {
        for program in [0x88_2062, 0x88_2004, 0x80_2064, 0x80_2362, 0x80_2342] {
            assert_eq!(NandCommand::classify(program), NandCommand::Program);
        }
        for erase in [0x80_0006, 0x80_0046, 0x80_2046] {
            assert_eq!(NandCommand::classify(erase), NandCommand::Erase);
        }
        for other in [0x80_13b3, 0x80_0007, 0x80_2033, 0x80_27f3] {
            assert_eq!(NandCommand::classify(other), NandCommand::Other);
        }
        assert_eq!(NandCommand::classify(0), NandCommand::Control);
        assert_eq!(NandCommand::classify(0x2362), NandCommand::Control);
    }

    #[test]
    fn a_dropped_row_leaves_mutation_unproven() {
        let mut commands = NandCommands::default();
        commands.add([(0, 0x2b78, NAND_COMMAND, 0x80_13b3, 5)], 0);
        assert!(commands.none_mutating());
        commands.add([], 1);
        assert!(!commands.none_mutating());
        let mut erased = NandCommands::default();
        erased.add([(1, 0x6ddd08, NAND_COMMAND, 0x80_2046, 9)], 0);
        assert!(!erased.none_mutating());
        assert_eq!(erased.mutating[0].pc, 0x6ddd08);
    }

    #[test]
    fn each_command_keeps_the_addressing_it_started_with() {
        let mut commands = NandCommands::default();
        commands.add([
            (0, 0, 0xfff5_2024, 0x140, 1), (0, 0, 0xfff5_2020, 0, 2), (0, 0, 0xfff5_201c, 0x300004, 3),
            (0, 0, NAND_COMMAND, 0x80_13b3, 4), (0, 0, NAND_COMMAND, 0, 5),
            (0, 0, 0xfff5_2024, 0x141, 6), (0, 0, NAND_COMMAND, 0x80_2362, 7),
        ], 0);
        assert_eq!(commands.sequence, [
            SequencedCommand { command: 0x80_13b3, row: 0x140, column: 0, setup: 0x300004 },
            SequencedCommand { command: 0x80_2362, row: 0x141, column: 0, setup: 0x300004 },
        ]);
    }
}
