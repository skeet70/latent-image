//! Cold-boots X-M1 1.50 on FujiMod's EXR II runtime and answers the
//! interactive protocol of `tools/probe_setup_menus.py`, so
//! `Emulation.FlashBootRoute.judgeProbeOutput` judges its transcript.
use fujimod_xm1::bridge::{CompanionBackup, companion_backup};
use fujimod_xm1::guest::Press;
use fujimod_xm1::machine::{KeyPulse, Machine, TICKS_PER_MS};
use fujimod_xm1::render::GateSample;
use fujimod_xm1::run::{self, RunDocument, ValidatedUpdate};
use fujimod_xm1::{peer_witness, power_hold::PowerHold, witness};
use fujimod_xm1::sd_ram_image::{RamImage, Substitution};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

const USAGE: &str = "Usage: fujimod-xm1 --run RUN.json --update DAT --boot-rom ROM --output DIR [--witness CONTRACT.json | --peer-witness CONTRACT.json | --sd-ram-image FFBOOT.bin | --nand-command-watch control]\n\
The caller validates DAT as X-M1 1.50-compatible. Commands on stdin:\n\
  key NAME HOLD RELEASE | key-ticks NAME HOLD RELEASE | run COUNT | render | backup | quit\n";

/// Largest single continuation the probe accepts.
const MAX_PHASE: u64 = 15_000_000;
const MAX_PULSE_TICKS: u64 = 1_000 * TICKS_PER_MS;

struct Arguments {
    run: PathBuf,
    update: PathBuf,
    boot_rom: PathBuf,
    output: PathBuf,
    witness: Option<PathBuf>,
    peer_witness: Option<PathBuf>,
    /// The receipt is `DIR/sd-ram-image.json`.
    sd_boot: Option<SdBoot>,
}

enum SdBoot {
    /// Swapped into DRAM at the ROM handoff.
    Image(PathBuf),
    /// The NAND boot with the same command watch.
    NandControl,
}

fn arguments() -> Result<Arguments, String> {
    let mut run = None;
    let mut update = None;
    let mut boot_rom = None;
    let mut output = None;
    let mut witness = None;
    let mut peer_witness = None;
    let mut sd_boot = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(flag) = args.next() {
        let value = args.next().map(PathBuf::from).ok_or_else(|| USAGE.to_owned())?;
        match flag.to_str() {
            Some("--run") => run = Some(value),
            Some("--update") => update = Some(value),
            Some("--boot-rom") => boot_rom = Some(value),
            Some("--output") => output = Some(value),
            Some("--witness") => witness = Some(value),
            Some("--peer-witness") => peer_witness = Some(value),
            Some("--sd-ram-image") => sd_boot = Some(SdBoot::Image(value)),
            Some("--nand-command-watch") if value.as_os_str() == "control" => sd_boot = Some(SdBoot::NandControl),
            _ => return Err(USAGE.into()),
        }
    }
    if [witness.is_some(), peer_witness.is_some(), sd_boot.is_some()].into_iter().filter(|given| *given).count() > 1 {
        return Err("first-stage witness, peer witness and SD boot watch are mutually exclusive".into());
    }
    match (run, update, boot_rom, output) {
        (Some(run), Some(update), Some(boot_rom), Some(output)) => {
            Ok(Arguments { run, update, boot_rom, output, witness, peer_witness, sd_boot })
        }
        _ => Err(USAGE.into()),
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

struct Driver {
    machine: Machine,
    output: PathBuf,
    frames: usize,
    render_samples: usize,
    backup_samples: usize,
}

#[derive(Clone, Copy)]
enum Snapshot { State, Render, Backup }

#[derive(Serialize)]
struct Frame {
    index: usize,
    sha256: String,
}

#[derive(Serialize)]
struct RenderSnapshot<'a> {
    instructions: u64,
    tick: u64,
    menu: Option<[u32; 3]>,
    frame: Option<&'a Frame>,
    consumer_finished: bool,
    gate: GateSample,
}

#[derive(Serialize)]
struct BackupSnapshot {
    instructions: u64,
    tick: u64,
    profile_header: [u8; 16],
    companion: CompanionBackup,
    seconds: u64,
}

/// One line per stop, without the separator words the transcript parser splits on.
fn one_line(text: &str) -> String {
    text.replace('\n', " ").replace(" error=", " error:").replace(" failure=", " failure:")
}

impl Driver {
    fn print_state(&mut self, out: &mut impl Write, snapshot: Snapshot) -> Result<(), String> {
        let menu = self.machine.menu();
        let frame = match self.machine.frame() {
            Ok(Some(png)) => {
                self.frames += 1;
                let path = self.output.join(format!("frame-{:03}.png", self.frames));
                std::fs::write(&path, &png).map_err(|e| format!("{}: {e}", path.display()))?;
                Some(Frame { index: self.frames, sha256: format!("{:x}", Sha256::digest(&png)) })
            }
            Ok(None) => None,
            Err(error) => {
                eprintln!("frame: {error}");
                None
            }
        };
        if matches!(snapshot, Snapshot::Render) {
            let gate = self.machine.document.firmware.render.sample(&self.machine)?;
            let menu = menu.as_ref().map_err(Clone::clone)?.map(|menu| [menu.menu_id, menu.setting_id, menu.cursor]);
            let receipt = RenderSnapshot { instructions: self.machine.instructions(), tick: self.machine.session.board.now(),
                menu, frame: frame.as_ref(), consumer_finished: gate.probe.consumer_finished(), gate };
            self.render_samples += 1;
            let path = self.output.join(format!("render-{:03}.json", self.render_samples));
            let bytes = serde_json::to_vec(&receipt).map_err(|error| error.to_string())?;
            std::fs::write(&path, bytes).map_err(|error| format!("{}: {error}", path.display()))?;
        }
        if matches!(snapshot, Snapshot::Backup) {
            let machine = &self.machine;
            let tick = machine.session.board.now();
            let mut profile_header = [0; 16];
            machine.session.board.read_physical(0x0096cc64, &mut profile_header)?;
            let companion = companion_backup(machine)?;
            let receipt = BackupSnapshot { instructions: machine.instructions(), tick, profile_header,
                seconds: companion.clock.seconds_at(tick), companion };
            self.backup_samples += 1;
            let path = self.output.join(format!("backup-{:03}.json", self.backup_samples));
            let bytes = serde_json::to_vec(&receipt).map_err(|error| error.to_string())?;
            std::fs::write(&path, bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        }
        let frame = frame.as_ref().map_or("None", |frame| frame.sha256.as_str());
        let failure = self.machine.failure.as_deref().map(one_line).unwrap_or_else(|| "None".into());
        let menu = match menu {
            Ok(Some(menu)) => format!("id={} setting={} cursor={}", menu.menu_id, menu.setting_id, menu.cursor),
            Ok(None) => "menu=None".into(),
            Err(error) => format!("menu-error={}", one_line(&error).replace(' ', "_")),
        };
        writeln!(
            out,
            "instructions={} failure={failure} error=None\n  ticks={} {menu}\n  frame={frame} output={}",
            self.machine.instructions(),
            self.machine.session.board.now(),
            self.output.display()
        )
        .map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())
    }
}

fn command(driver: &mut Driver, line: &str) -> Result<Option<Snapshot>, String> {
    let fields: Vec<&str> = line.split_whitespace().collect();
    let count = |text: &str, unit: &str, max: u64| -> Result<u64, String> {
        let value: u64 = text.parse().map_err(|_| format!("not a {unit} count: {text}"))?;
        if value > max {
            return Err(format!("{unit} count must be 0..{max}"));
        }
        Ok(value)
    };
    match fields.as_slice() {
        ["quit"] => Ok(None),
        ["render"] => Ok(Some(Snapshot::Render)),
        ["backup"] => Ok(Some(Snapshot::Backup)),
        ["run", limit] => {
            let limit = count(limit, "instruction", MAX_PHASE)?;
            driver.machine.run(limit);
            Ok(Some(Snapshot::State))
        }
        [command @ ("key" | "key-ticks"), name, hold, release] => {
            let key = Press::parse(name)?;
            let pulse = if *command == "key" {
                KeyPulse::instructions(count(hold, "instruction", MAX_PHASE)?, count(release, "instruction", MAX_PHASE)?)
            } else {
                KeyPulse::ticks(count(hold, "board tick", MAX_PULSE_TICKS)?, count(release, "board tick", MAX_PULSE_TICKS)?)
            };
            driver.machine.press_once(key, pulse)?;
            Ok(Some(Snapshot::State))
        }
        _ => Err(format!("unknown command: {line}")),
    }
}

fn drive() -> Result<(), String> {
    fujimod_emulator_exr2_board::register_board_builder();
    fujimod_emulator_models::register();
    let arguments = arguments()?;
    let run_bytes = read(&arguments.run)?;
    let update = ValidatedUpdate(read(&arguments.update)?);
    let boot_rom = read(&arguments.boot_rom)?;
    std::fs::create_dir_all(&arguments.output).map_err(|e| format!("{}: {e}", arguments.output.display()))?;
    let power_hold_log = std::env::var_os("XM1_POWER_HOLD_LOG").map(PathBuf::from);
    if power_hold_log.is_some() && (arguments.witness.is_some() || arguments.peer_witness.is_some() || arguments.sd_boot.is_some()) {
        return Err("XM1_POWER_HOLD_LOG applies only to the route driver without an SD RAM image".into());
    }
    if let Some(path) = &arguments.peer_witness {
        let contract = peer_witness::PeerContract::parse(&read(path)?)?;
        let machine = contract.open_machine(&run_bytes, &update, &boot_rom)?;
        return peer_witness::run(machine, contract, &arguments.output);
    }
    let document = RunDocument::parse(&run_bytes)?;
    let mut session = run::open(&document, &update, &boot_rom)?;
    session.board.set_execution_policy(document.execution_policy.into())?;
    let boot = document.boot_instructions;
    let mut machine = Machine::new(document, session)?;
    let output = arguments.output;
    if let Some(contract_path) = &arguments.witness {
        let contract = witness::WitnessContract::parse(&read(contract_path)?)?;
        return witness::run(machine, contract, &output);
    }
    let mut power_hold = match &power_hold_log {
        Some(path) => Some(PowerHold::begin(&machine, path)?),
        None => None,
    };
    let mut substitution = match &arguments.sd_boot {
        Some(SdBoot::Image(path)) => Some(Substitution::begin(&mut machine, &RamImage::read(path)?)?),
        Some(SdBoot::NandControl) => Some(Substitution::control(&machine)?),
        None => None,
    };
    let receipt = output.join("sd-ram-image.json");
    let mut driver = Driver { machine, output, frames: 0, render_samples: 0, backup_samples: 0 };
    let result = interact(&mut driver, boot, &mut power_hold, &mut substitution);
    let substituted = substitution.map(|open| open.finish(&driver.machine, &receipt));
    match (result, power_hold.map(|log| log.finish(&driver.machine)), substituted) {
        (Err(route), Some(Err(log)), _) => Err(format!("{route}; power-hold log: {log}")),
        (Err(route), _, _) => Err(route),
        (Ok(()), Some(Err(log)), _) => Err(format!("power-hold log: {log}")),
        (Ok(()), _, Some(Err(receipt))) => Err(format!("SD RAM image receipt: {receipt}")),
        (Ok(()), _, _) => Ok(()),
    }
}

fn interact(driver: &mut Driver, boot: u64, power_hold: &mut Option<PowerHold>, substitution: &mut Option<Substitution>) -> Result<(), String> {
    driver.machine.run(boot);
    if let Some(log) = power_hold {
        log.stop(&driver.machine, "boot");
    }
    if let Some(open) = substitution {
        open.stop(&driver.machine);
    }
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    driver.print_state(&mut out, Snapshot::State)?;
    writeln!(out, "Commands: key NAME HOLD RELEASE | key-ticks NAME HOLD RELEASE | run COUNT | render | backup | quit")
        .map_err(|e| e.to_string())?;
    for line in std::io::stdin().lock().lines() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let result = command(driver, &line);
        if let (Some(log), Ok(Some(_)) | Err(_)) = (power_hold.as_mut(), &result) {
            log.stop(&driver.machine, &line);
        }
        if let (Some(open), Ok(Some(_)) | Err(_)) = (substitution.as_mut(), &result) {
            open.stop(&driver.machine);
        }
        match result {
            Ok(None) => break,
            Ok(Some(snapshot)) => driver.print_state(&mut out, snapshot)?,
            Err(error) => writeln!(out, "{}", one_line(&error)).map_err(|e| e.to_string())?,
        }
    }
    Ok(())
}

fn main() -> ExitCode {
    match drive() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}
