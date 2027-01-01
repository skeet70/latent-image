//! Replays the live view callbacks and messages of a `native-run` trace through stock's code and, given a link, through
//! the owned code: the recorded memory after each call, every word written, register access and outward call must agree.
use fujimod_emulator_cpu::{Access, Cpu, Hook, HookRange, Mmio, Model, Run, arm, memory::Backing};
use fujimod_emulator_cpu_unicorn::Library;
use fujimod_replay::{files::{read, sha256, write}, linked_unit::{Elf, Fault, fault}, replay::{get, on_threads, put, set, words}};
use serde::Serialize;
use std::{cell::UnsafeCell, collections::{BTreeMap, BTreeSet, btree_map}, ffi::c_void, ops::Range, path::Path, process::ExitCode, ptr::NonNull};

type Result<T, E = String> = std::result::Result<T, E>;
const USAGE: &str = "live-view-replay KERNEL0 IMAGE4 IMAGE5 PLAIN PLAN_JSON RUN_JSON LINK_ELF|- OUTPUT_JSON EXPECTED_MESSAGE[,..] [INTERRUPT_ROUNDS]";

const IMAGES: [(u32, &str); 4] = [
    (0x40000, "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882"),
    (0x61c400, "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16"),
    (0xbf1a00, "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a"),
    (0x1100000, "ee211bdaad39005b4f72e3443a76ca194905381a967cab787d6a4ef14e2d889d"),
];
const RAM_BYTES: usize = 0x2000000;
const ALIAS: u32 = 0x40000000;
const SHARED: (u32, usize) = (0x5ff00000, 0x100000);
const DEVICES: (u32, usize) = (0xff000000, 0x1000000);
const END: u32 = 0x60000000;
const CALLBACK: u32 = 0x60000100;
const STACK: u32 = 0x60020000;
const STACK_BYTES: u32 = 0x10000;
/// Between an interrupted call's stack and the callback's.
const RED_ZONE: u32 = 0x400;
const STATE: u32 = 0x16fec34;
/// The task's received message, which a woken task fills before `Shown` returns.
const MAILBOX: Range<u32> = 0x16fea2c..0x16fea34;
/// Where stock marks a leaving display buffer when none was shown: index `0xffff` of a pool of seven.
const OUTSIDE_POOL: u32 = 0x187ed14;
/// Stock's second copy of the message that the task handles. Ours reads the first.
const SNAPSHOT: Range<u32> = 0x16feb2c..0x16fec30;
/// The payload of the first copy.
const PAYLOAD: u32 = 0x16fea38;
/// The controller's own state, which its services write.
const CONTROLLER_STATE: Range<u32> = 0x1698a34..0x169cefc;
/// The tables that stock makes of the display's registers for the focus copies, and its note of a copy, which the copy's interrupt changes.
const FOCUS_TABLES: [Range<u32>; 3] = [0x1705684..0x1705784, 0x1705788..0x170588c, 0x17058b4..0x17058b8];
/// Where stock notes the time.
const CLOCKS: [u32; 1] = [0x170390c];
/// The handles of the two field callbacks, which the stub of `Service::Attach` gives.
const HANDLES: [u32; 2] = [STATE, STATE + 4];
const VARIATIONS: u64 = 200;
const REFUSALS: u64 = 2_000;
/// Past every seed of a variation.
const REFUSALS_FROM: u64 = 1 << 32;
/// The longest calls of each handler, each of another length.
const INTERRUPTED_CASES: usize = 16;
/// Of the handler alone. Each is one run.
const INTERRUPTED_STEPS: usize = 3_000;
const RETURN: u32 = 0xe12fff1e;
/// Grants coprocessors 10 and 11 and sets FPEXC.EN, for stock's copies through the VFP registers.
const ENABLE_VFP: [u32; 5] = [0xe3a0060f, 0xee010f50, 0xe3a00101, 0xeee80a10, RETURN];
/// Stock's fatal stop and a wait for a device end here. The processor's timer stopped 1 run in 200,000 at random.
const INSTRUCTIONS: usize = 400_000;
const PROLOGUE: u32 = 0x60000200;
const TOKEN: u32 = 0x53;
/// What the clock says. Its driver is not in the recording.
const TICKS: u32 = 0xad8;
/// The task that shows a frame.
const SENDER: u32 = 0x31;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Service { EnterCritical, LeaveCritical, CurrentTask, Send, ReduceFrame, ReducePlane, StartDisplaySignals, Attach, Detach, WaitForEngine, SignalEngine, OpenEngine, StartCopy, RunEngine, StopEngine, CloseEngine, AttachEngine, DetachEngine, BeginPressFrames, StartMovieReadout, StopMovieReadout, StartReadout, StartWideReadout, StartShotReadout, StartScaler, ClearFrameMemory, StopReadout, StopShotReadout, StopDisplaySignals, SetSelection, ResetSceneSearchInputs, StopScalerJob, ClearOverlayCounts, Ticks, Callback }
impl Service {
    const ALL: [(u32, Self); 35] = [(0x7235d8, Self::EnterCritical), (0x7236b0, Self::LeaveCritical), (0x723cb8, Self::CurrentTask), (0x72503c, Self::Send),
        (0x10547b8, Self::ReduceFrame), (0x10547ec, Self::ReducePlane), (0xeeb7c0, Self::StartDisplaySignals), (0x7411c4, Self::Attach), (0x74140c, Self::Detach),
        (0x724b68, Self::WaitForEngine), (0x724c00, Self::SignalEngine), (0x659164, Self::OpenEngine), (0x6591ac, Self::StartCopy), (0x65950c, Self::RunEngine), (0x65954c, Self::StopEngine), (0x6595ac, Self::CloseEngine), (0x741100, Self::AttachEngine), (0x74116c, Self::DetachEngine),
        (0xed98d4, Self::BeginPressFrames), (0xed9864, Self::StartMovieReadout), (0xed9594, Self::StopMovieReadout),
        (0xed9040, Self::StartReadout), (0xed95cc, Self::StartWideReadout), (0xed9af0, Self::StartShotReadout), (0xeed7e4, Self::StartScaler), (0x1042c38, Self::ClearFrameMemory),
        (0xed9514, Self::StopReadout), (0xed9edc, Self::StopShotReadout), (0xeeb83c, Self::StopDisplaySignals), (0xed8bac, Self::SetSelection), (0xf4ec04, Self::ResetSceneSearchInputs), (0x105182c, Self::StopScalerJob), (0x10393b4, Self::ClearOverlayCounts), (0x7257a8, Self::Ticks), (CALLBACK, Self::Callback)];
    /// The words behind the pointer in one of the arguments, with the bits the caller sets.
    fn described(self) -> &'static [u32] {
        const ALL: u32 = u32::MAX;
        const HALF: u32 = 0xffff;
        match self {
            Self::Send => &[ALL; 3],
            Self::ReduceFrame => &[ALL, HALF, 0, ALL, HALF, 0, ALL, HALF, 0, ALL, HALF, 0, ALL, HALF, 0, ALL, HALF],
            Self::ReducePlane => &[ALL, ALL, HALF, 0, ALL, HALF, ALL, 0xff_ffff],
            Self::StartShotReadout => &[ALL, ALL, 0xff, ALL, ALL, ALL, ALL, ALL, ALL, ALL, ALL],
            _ => &[],
        }
    }
    fn is_an_effect(self) -> bool { self.arguments() > 0 || self.is_controllers() || matches!(self, Self::OpenEngine | Self::RunEngine | Self::StopEngine | Self::CloseEngine | Self::ClearFrameMemory | Self::ResetSceneSearchInputs | Self::StopScalerJob | Self::ClearOverlayCounts) }
    fn described_by(self) -> usize { usize::from(self != Self::StartShotReadout) }
    /// Of the controller. Its starts wait for the sensor, the display or the scaler, so nothing of them runs here.
    fn is_controllers(self) -> bool { matches!(self, Self::BeginPressFrames | Self::StartMovieReadout | Self::StopMovieReadout | Self::StartReadout | Self::StartWideReadout | Self::StartShotReadout | Self::StartScaler | Self::StartDisplaySignals
        | Self::StopReadout | Self::StopShotReadout | Self::StopDisplaySignals | Self::SetSelection) }
    /// The argument that is a function of the caller's.
    fn callback(self) -> Option<usize> {
        match self {
            Self::ReduceFrame | Self::StartDisplaySignals => Some(0),
            Self::Attach | Self::StartShotReadout => Some(1),
            Self::StartReadout | Self::StartWideReadout | Self::StartMovieReadout => Some(2),
            _ => None,
        }
    }
    fn arguments(self) -> usize {
        match self { Self::Attach | Self::StartReadout | Self::StartWideReadout | Self::StartMovieReadout | Self::StartScaler | Self::StartCopy => 3, Self::StartShotReadout | Self::Detach | Self::WaitForEngine | Self::AttachEngine => 2, Self::SignalEngine | Self::DetachEngine | Self::Send | Self::ReduceFrame | Self::ReducePlane | Self::StartDisplaySignals | Self::SetSelection | Self::Callback => 1, _ => 0 }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Effect { Service { service: Service, arguments: Vec<u32>, described: Vec<u32> }, Register { address: u32, write: bool, value: u32 } }

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Entry { FirstField, FieldStage, SecondField, Display, Shown, PressFirst, PressSecond, PressDisplay, PressMovieDisplay, MeteredFirst, MeteredSecond, MeteredDisplay, ShotFirst, ShotSecond, Message(u32) }
impl Entry {
    fn address(self) -> u32 {
        match self { Self::FirstField => 0x1031ad4, Self::FieldStage => 0x1031a88, Self::SecondField => 0x1031b78, Self::Display => 0x1031c54, Self::Shown => 0x102dec8,
            Self::PressFirst => 0x1032c34, Self::PressSecond => 0x1032cb0, Self::PressDisplay => 0x1032b40, Self::PressMovieDisplay => 0x1032b94,
            Self::MeteredFirst => 0x1033844, Self::MeteredSecond => 0x103357c, Self::MeteredDisplay => 0x1033344, Self::ShotFirst => 0x1028a80, Self::ShotSecond => 0x10289ec, Self::Message(handler) => handler }
    }
}
#[derive(Clone)]
struct Event { entry: Entry, arguments: [u32; 2], focus: u16,
    /// Added to the configuration's focus limits, once more for each one.
    limits: u8,
    /// The sensor mode that the exposure record names when stock's setter gets it, if not the record's own.
    set_mode: Option<u32>, before: Vec<Vec<u8>>, after: Vec<Vec<u8>> }
struct Recording { digest: String, memory: Vec<(u32, Vec<u8>)>, pieces: Vec<(u32, usize)>, events: Vec<Event> }

impl Recording {
    fn byte(&self, address: u32) -> Result<u8> {
        let address = address & !ALIAS;
        self.memory.iter().find_map(|(start, bytes)| bytes.get(address.checked_sub(*start)? as usize).copied()).ok_or_else(|| format!("{address:#x} is not in the recording"))
    }
    fn word(&self, address: u32) -> Result<u32> { Ok(u32::from_le_bytes([self.byte(address)?, self.byte(address + 1)?, self.byte(address + 2)?, self.byte(address + 3)?])) }
}

fn number(value: &serde_json::Value) -> Result<u32> {
    let text = value.as_str().ok_or_else(|| format!("{value} is no number"))?;
    u32::from_str_radix(text.trim_start_matches("0x"), 16).map_err(|error| format!("{text}: {error}"))
}
fn unhex(value: &serde_json::Value) -> Result<Vec<u8>> {
    let text = value.as_str().ok_or("a read without bytes")?.as_bytes();
    let digit = |byte: u8| char::from(byte).to_digit(16).map(|digit| digit as u8).ok_or("a byte that is not hexadecimal");
    text.chunks_exact(2).map(|pair| Ok(digit(pair[0])? << 4 | digit(pair[1])?)).collect()
}

/// The run's trace, with the ranges its plan names for every site.
fn recording(plan: &Path, run: &Path) -> Result<Recording> {
    let bytes = read(run)?;
    let parse = |bytes: &[u8]| serde_json::from_slice::<serde_json::Value>(bytes).map_err(|error| error.to_string());
    let (document, plan) = (parse(&bytes)?, parse(&read(plan)?)?);
    let traces = |sample: &&serde_json::Value| !sample["action"]["trace"].is_null();
    let traced = plan["samples"].as_array().and_then(|samples| samples.iter().find(traces)).ok_or("no trace in the plan")?;
    let sample = document["samples"].as_array().and_then(|samples| samples.iter().find(|sample| sample["label"] == traced["label"])).ok_or("the run has no sample of the plan's trace")?;
    let memory = sample["reads"].as_array().ok_or("no memory in the trace's sample")?.iter()
        .map(|part| Ok((number(&part["address"])?, unhex(&part["bytes"])?))).collect::<Result<Vec<_>>>()?;
    let reads = traced["action"]["trace"]["reads"].as_object().and_then(|reads| reads.values().next()).and_then(|reads| reads.as_array()).ok_or("a trace without reads")?;
    let pieces: Vec<(u32, usize)> = reads.iter().map(|read| Some((read[0].as_u64()? as u32, read[1].as_u64()? as usize))).collect::<Option<_>>().ok_or("a read without a fixed address")?;
    let rows = document["sites"].as_array().ok_or("no trace rows")?;
    let state = |row: &serde_json::Value| row[5].as_array().ok_or("a row without reads")?.iter().map(unhex).collect::<Result<Vec<_>>>();
    let label = |row: &serde_json::Value| row[2].as_str().unwrap_or_default().to_owned();
    let mut events = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        let name = label(row);
        let entry = match name.as_str() {
            "first" => Entry::FirstField, "stage" => Entry::FieldStage, "second" => Entry::SecondField, "display" => Entry::Display, "shown" | "reduced" => Entry::Shown,
            "p1" => Entry::PressFirst, "p2" => Entry::PressSecond, "p3" => Entry::PressDisplay,
            "m1" => Entry::MeteredFirst, "m2" => Entry::MeteredSecond, "m3" => Entry::MeteredDisplay, "s2" => Entry::ShotFirst, "s1" => Entry::ShotSecond,
            "message" => Entry::Message(0),
            _ => continue,
        };
        // The post that ends a shown frame wakes the task before the call returns.
        let ends = rows[index + 1..].iter().take_while(|row| label(row) == format!("{name}-done")).last()
            .or_else(|| rows.get(index + 1).filter(|_| entry == Entry::Shown));
        let Some(end) = ends else { continue };
        let mut event = Event { entry, arguments: [number(&row[3])?, number(&row[4])?], focus: 0, limits: 0, set_mode: None, before: state(row)?, after: state(end)? };
        event.focus = word_before(&event, &pieces, FOCUS_POSITION) as u16;
        events.push(event);
    }
    Ok(Recording { digest: sha256(&bytes), memory, pieces, events })
}

/// A deterministic source of choices.
struct Dice(u64);
impl Dice {
    fn new(seed: u64) -> Self { Self(0x9e37_79b9_7f4a_7c15 ^ (seed + 1).wrapping_mul(0x2545_f491_4f6c_dd1d)) }
    fn below(&mut self, end: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 20) % end as u64) as usize
    }
    fn of(&mut self, choices: &[u32]) -> u32 { choices[self.below(choices.len())] }
}

/// Words of the state block with the values that decide a branch.
const WORDS: [(u32, &[u32]); 74] = [
    (0x8, &[0, 1, 2, 5]), (0xc, &[0, 1, 2]), (0x10, &[0, 1]), (0x18, &[1, 2, 3, 3, 4, 5, 6, 7, 8, 9, 14]), (0x4eec, &[0, 1, 2]), (0x4534, &[0, 1]), (0x453c, &[0, 0x0102_0304]), (0x4438, &[0, 1]), (0x4460, &[0, 1]), (0x446c, &[0, 7]), (0x4470, &[0, 9]), (0x4480, &[0, 2]),
    (0x449c, &[0, 1, 2]), (0x44a8, &[0x40003, 0x100009, 0x30002, 0x10001, 0]), (0x44b0, &[0, 1, 2, 3, 4, 10]), (0x44b8, &[0, 1, 2]), (0x44d0, &[0, 1, 2]), (0x44dc, &[0, 1, 3]),
    (0x44e0, &[0, 1]), (0x4524, &[0, 1]), (0x4568, &[0, 1]), (0x4570, &[0, 1, 2, 3, 4]), (0x4590, &[0, 1, 2, 3]), (0x4630, &[0, 1]), (0x4640, &[0, 1]), (0x4644, &[0, 1]), (0x4648, &[0, 1]),
    (0x4668, &[0, 1]), (0x466c, &[0, 1, 2, 3, 4, 6, 9]), (0x46fc, &[0, 1]), (0x4b9c, &[0, 1]), (0x4bb4, &[0, 1, 2]), (0x4bb8, &[0, 1]), (0x4bd0, &[0, 12, 15, 18, 20, 31, 34]), (0x4cc8, &[0, 1]),
    (0x4d94, &[0, 1]), (0x4da0, &[0, 1]), (0x4ef0, &[0, 1]), (0x4670, &[0, 1]),
    (0x4cd4, &[0, 1, 2, 3]), (0x44d8, &[0, 1, 3]), (0x44ac, &[0, 1]), (0x4528, &[0, 1, 45]), (0x46e8, &[0, 1]), (0x452c, &[0, 0, 1]), (0x4458, &[640, 1280]), (0x4468, &[0, 2, 5]), (0x4538, &[0, 77]), (0x4608, &[0, 21]), (0x4614, &[0, 24]), (0x462c, &[0, 31]), (0x4634, &[0, 32]), (0x4b7c, &[0, 1]), (0x4ef4, &[0, 1]), (0x44b4, &[3, 4, 6, 8, 10]),
    (0x445c, &[0, 1]), (0x4560, &[0, 1]), (0x4564, &[0, 1]), (0x456c, &[0, 1]), (0x45f8, &[0, 0, 1]), (0x4624, &[0, 0x4310_0000]), (0x4654, &[0, 1]), (0x465c, &[0, 1]), (0x4694, &[0, 0, 1]),
    (0x46f8, &[0, 1]), (0x4b80, &[0, 1]), (0x4b84, &[0, 1]), (0x4b88, &[0, 1]), (0x4b98, &[0, 1, 2]), (0x4ba0, &[0, 1]), (0x4ba4, &[0, 1]), (0x4ba8, &[0, 1]), (0x4ef8, &[0, 1]), (0x4568, &[0, 1]),
];
const BYTES: [(u32, &[u8]); 8] = [(0x4ecc, &[0, 1, 2]), (0x44bc, &[0, 1, 2]), (0x44d4, &[0, 1, 2]), (0x4521, &[0, 0, 4, 5, 6, 14]), (0x4546, &[0, 1]), (0x4545, &[0, 1]), (0x4547, &[0, 1]), (0x46f4, &[0, 1])];
/// Words that a start, a shot or a stop resets, with their count. They are mostly 0 already in the recordings.
const RESET: [(u32, u32); 25] = [(0x4488, 1), (0x4ee4, 2), (0x14, 1), (0x443c, 1), (0x4484, 1), (0x4498, 1), (0x45f4, 1), (0x4638, 1), (0x464c, 1), (0x4658, 1), (0x4660, 1), (0x4664, 1), (0x4684, 1), (0x468c, 2), (0x46a0, 2), (0x4700, 1), (0x4704, 146),
    (0x4bac, 1), (0x4c64, 1), (0x4ccc, 2), (0x4ce0, 1), (0x4e9c, 1), (0x4434, 1), (0x4f0c, 261), (0x4478, 2)];
/// Where the settings lie in the payload of a start.
const SETTINGS: u32 = 0x48;
/// The settings' last fields, by offset in them, with values that differ from one another.
const LAST_SETTINGS: [(u32, &[u8]); 4] = [(0x2a, &[0, 16, 200]), (0x2e, &[0, 50, 100]), (0x34, &[0, 1]), (0x36, &[0, 1])];
/// Bytes of a shot's message, by offset in the payload.
const SHOT_PAYLOAD: [(u32, &[u8]); 28] = [(0x38, &[0, 1]), (0x3d, &[0, 2]), (0x40, &[0, 3]), (0x44, &[0, 4]), (0x0, &[0, 1]), (0x4, &[0, 3]), (0x8, &[0, 7]), (0xc, &[0, 4]), (0x10, &[0, 5]), (0x14, &[2, 9]), (0x18, &[0, 6]), (0x24, &[0, 0, 1]), (0x28, &[0, 8]), (0x2c, &[0, 9]), (0x30, &[0, 11]), (0x3c, &[1, 2]),
    (0x48, &[0, 1, 3]), (0x4c, &[0, 1, 2, 3]), (0x50, &[0, 1]), (0x58, &[0, 1]), (0x5c, &[0, 2]), (0x60, &[0, 3]), (0x64, &[0, 1]), (0x68, &[0, 1]), (0x6c, &[0, 2]), (0x78, &[0, 1]), (0x7c, &[10, 40]), (0x8d, &[0, 0, 4])];
/// Bytes of the messages that start a view, by offset in the payload: the picture's size, the overlay and the words behind the configuration.
const START_PAYLOAD: [(u32, &[u8]); 37] = [(0x28, &[0, 1]), (0x2c, &[0, 2]), (0x30, &[0, 3]), (0x34, &[0, 4]), (0x0, &[0, 2, 5]), (0x4, &[0, 3]), (0x8, &[0, 7]), (0x6c, &[10, 40]), (0x6e, &[20, 50]), (0x70, &[30, 60]), (0x88, &[0, 1]), (0xa1, &[0, 1]), (0xb4, &[0, 9]),
    (SETTINGS, &[0, 1]), (SETTINGS + 0x4, &[0, 2]), (SETTINGS + 0x8, &[0, 3]), (SETTINGS + 0xc, &[0, 1]), (SETTINGS + 0x10, &[0, 1]), (SETTINGS + 0x14, &[0, 2]), (SETTINGS + 0x18, &[2, 3]), (SETTINGS + 0x1c, &[2, 1]), (SETTINGS + 0x20, &[0, 1]),
    (0x84, &[0, 0, 1]), (0x24, &[3, 4, 6, 8, 9]), (0x20, &[0, 2, 3, 4]), (0x3c, &[0, 1, 2, 3]), (0x9f, &[0, 1]), (0x80, &[0, 45, 0x33, 0x34]), (0xb8, &[0, 1]), (0xbc, &[0, 1]), (0xc0, &[0, 1]), (0xc4, &[1]), (0xc8, &[0, 1]), (0xcc, &[0, 1]),
    (0x9d, &[0, 1]), (0x7d, &[0, 0, 0, 6]), (0x90, &[0, 9])];
/// The controller's sensor mode. It and the live view's own note of it vary over modes that have a frame time: for the others stock keeps a stack word
/// as the time and ours the last one.
const MODE: u32 = 0x169953c;
/// Its display size, its lens words and the stamp on its readout settings.
const CONTROLLER: [u32; 8] = [0x16995b8, 0x16995bc, 0x1699548, 0x1699558, 0x1699610, 0x1699614, 0x1699618, 0x169961c];
/// The callbacks of the start and of the three delayed changes, the overlay's hold and the face search's head.
const CALLBACKS: [u32; 6] = [0x16fe9bc, 0x16fe9f8, 0x16fe9fc, 0x16fea04, 0x16fe9cc, 0x16fe9d4];
const METERED: u32 = 0x16fe9c8;
const START: u32 = 0x10324e8;
const START_METERED: u32 = 0x1033b90;
const START_PRESS: u32 = 0x1032d4c;
/// Of a half press that focuses: its view runs, and the focus search has a new copy.
const PRESSED: u32 = 0x16fe9c0;
const PICTURE_COPIED: u32 = 0x16fe9c4;
/// Bytes of its message, by offset in the payload.
const PRESS_PAYLOAD: [(u32, &[u8]); 33] = [(0x0, &[0, 2, 5]), (0x4, &[0, 3]), (0x8, &[0, 7]), (0x10, &[0, 2, 2, 3, 4, 10]), (0x14, &[0, 1]), (0x18, &[0, 2]), (0x1c, &[0, 3]), (0x20, &[0, 4]), (0x24, &[0, 1, 3]), (0x28, &[0, 1, 2, 3]), (0x2c, &[0, 1]),
    (0x34, &[0, 1]), (0x38, &[0, 2]), (0x3c, &[0, 3]), (0x40, &[0, 1]), (0x44, &[0, 1]), (0x48, &[0, 2]), (0x4c, &[2, 3]), (0x50, &[2, 1]), (0x54, &[0, 1]), (0x58, &[10, 40]), (0x5a, &[20, 50]), (0x5c, &[30, 60]), (0x69, &[0, 0, 4, 6, 14]),
    (0x6c, &[0, 45, 0x33]), (0x70, &[0, 0, 0, 1]), (0x78, &[0, 1]), (0x7c, &[0, 9]), (0x80, &[0, 5]), (0x88, &[0, 6]), (0x8b, &[0, 1]), (0xa0, &[0, 7]), (0xa4, &[0, 1, 2])];
const STOP: u32 = 0x1028c4c;
const SHOT: u32 = 0x1029d00;
const DOUBLE_BALANCE: u32 = 0x102d4e8;
const RATE: u32 = 0x102d1d8;
/// Where stock keeps the place of the configuration, and the focus limits in it.
const CONFIGURATION: u32 = 0x96ca50;
const FOCUS_LIMITS: [Range<u32>; 2] = [0x51d7..0x51da, 0x51e6..0x51ef];
/// Where the lens last said that its focus stands. Without a lens it is 0.
const FOCUS_POSITION: u32 = 0x942b84;
const HELD: u32 = 0x17037cc;
const MOVIE: u32 = 0x452c;
const FACE_SEARCH: (u32, u32) = (0x170332c, 0x1703336);
const BUFFER_STATES: [u32; 8] = [0, 1, 2, 3, 5, 6, 13, 27];
const REDUCTION_STATES: [u32; 4] = [0, 13, 21, 23];

/// The byte in the message of a start that asks for overlapping frames, and where ours counts the half presses refused for it.
const OVERLAPPED: u32 = 0x9d;
const REFUSED: u32 = STATE + 0x44bd;
/// The function to be told, in the message of a half press and of a start.
const METERED_ANSWER: u32 = 0xcc;
const STARTED_ANSWER: u32 = 0xc4;
/// Where each part of a start's message lies in the state after a stop, with its bytes, and then in the controller's readout.
const HELD_CONFIGURATION: [(u32, u32, usize); 11] = [(0x0, STATE + 0x4468, 0x10), (0x10, STATE + 0x44a0, 0x18), (0x28, STATE + 0x44c0, 0x10), (0x38, STATE + 0x44d8, 0x10), (0x48, STATE + 0x44ec, 0x38), (0x80, STATE + 0x4528, 0x38),
    (0xb8, STATE + 0x4c50, 4), (0xbc, STATE + 0x4c58, 4), (0xc0, STATE + 0x4c60, 4), (0xc8, STATE + 0x4630, 4), (0xcc, STATE + 0x4668, 4)];
const TOLD: [(u32, u32, usize); 7] = [(0x80, 0x10, 4), (0xb4, 0xc4, 2), (0x48, 0x14, 4), (0x54, 0x5c, 4), (0x5c, 0x64, 4), (0x60, 0x68, 8), (0x24, 0x9c, 4)];
const READOUT: u32 = 0x1699584;
/// The controller's words that a restart takes over, and the requests that the last stop put aside.
const TOLD_VALUES: [(u32, [u32; 3]); 11] = [(READOUT + 0x10, [0, 45, 0x33]), (READOUT + 0xc4, [0, 0xf2, 7]), (READOUT + 0x14, [0, 1, 1]), (READOUT + 0x5c, [0, 1, 2]), (READOUT + 0x64, [0, 1, 3]), (READOUT + 0x68, [1, 2, 3]), (READOUT + 0x6c, [1, 2, 3]),
    (READOUT + 0x9c, [3, 4, 6]), (STATE + 0x4c50, [0, 41, 42]), (STATE + 0x4c58, [0, 43, 44]), (STATE + 0x4c60, [0, CALLBACK, CALLBACK + 4])];
/// Stock's setter of the exposure record, whose first word is the sensor mode.
const SET_EXPOSURE: u32 = 0xed8b2c;

/// The bytes of `before` at `address`.
fn held<'a>(before: &'a mut [Vec<u8>], pieces: &[(u32, usize)], address: u32, count: usize) -> &'a mut [u8] {
    let piece = pieces.iter().position(|(start, size)| (*start..*start + *size as u32).contains(&address)).expect("an address outside the recorded ranges");
    let at = (address - pieces[piece].0) as usize;
    &mut before[piece][at..at + count]
}

/// The word of the recorded memory at `address` before `event`, 0 outside the ranges.
fn word_before(event: &Event, pieces: &[(u32, usize)], address: u32) -> u32 {
    pieces.iter().zip(&event.before).find(|((start, size), _)| (*start..*start + *size as u32).contains(&address))
        .and_then(|((start, _), bytes)| bytes.get((address - start) as usize..)?.first_chunk::<4>().copied()).map_or(0, u32::from_le_bytes)
}

/// A half press that ours refuses, and the start that stock has to be given for the same live view.
fn refused(event: &Event, pieces: &[(u32, usize)], seed: u64) -> (Event, Event) {
    let mut press = varied(event, pieces, seed);
    let mut dice = Dice::new(!seed);
    for (address, choices) in TOLD_VALUES { if dice.below(2) == 0 { held(&mut press.before, pieces, address, 4).copy_from_slice(&dice.of(&choices).to_le_bytes()); } }
    held(&mut press.before, pieces, PAYLOAD + OVERLAPPED, 1)[0] = 1;
    held(&mut press.before, pieces, REFUSED, 1)[0] = [0, 7, u8::MAX][seed as usize % 3];
    let metered = [0x44, 0x03, 0x00, 0x60];
    held(&mut press.before, pieces, PAYLOAD + METERED_ANSWER, 4).copy_from_slice(&metered);
    let overlapping = seed % 4 == 0;
    if overlapping { held(&mut press.before, pieces, MODE, 4).copy_from_slice(&21u32.to_le_bytes()); }
    let mut start = press.clone();
    start.set_mode = overlapping.then_some(20);
    held(&mut start.before, pieces, PAYLOAD + STARTED_ANSWER, 4).copy_from_slice(&metered);
    start.entry = Entry::Message(START);
    for (part, from, count) in HELD_CONFIGURATION.into_iter().chain(TOLD.map(|(part, from, count)| (part, READOUT + from, count))) {
        let bytes = held(&mut start.before, pieces, from, count).to_vec();
        held(&mut start.before, pieces, PAYLOAD + part, count).copy_from_slice(&bytes);
    }
    (press, start)
}

/// The recorded call with some of the state's switches and buffers at other values.
fn varied(event: &Event, pieces: &[(u32, usize)], seed: u64) -> Event {
    let (mut event, mut dice) = (event.clone(), Dice::new(seed));
    let mut before = std::mem::take(&mut event.before);
    let mut poke = |address: u32, bytes: &[u8]| {
        let piece = pieces.iter().position(|(start, size)| (*start..*start + *size as u32).contains(&address)).expect("a varied word outside the recorded ranges");
        let at = (address - pieces[piece].0) as usize;
        before[piece][at..at + bytes.len()].copy_from_slice(bytes);
    };
    for (offset, choices) in WORDS { if dice.below(4) == 0 { poke(STATE + offset, &dice.of(choices).to_le_bytes()); } }
    for (offset, choices) in BYTES { if dice.below(4) == 0 { poke(STATE + offset, &[choices[dice.below(choices.len())]]); } }
    for word in CONTROLLER { if dice.below(3) == 0 { poke(word, &dice.of(&[0, 2, 5]).to_le_bytes()); } }
    if dice.below(4) == 0 { poke(MODE, &dice.of(&[0, 12, 15, 18, 20, 31, 34]).to_le_bytes()); }
    if dice.below(2) == 0 {
        for (index, buffer) in (0..4).map(|index| (index, STATE + 0x94 + 0x18 * index)) {
            for (offset, value) in [(0, 0x4300_0000 + 0x2_0000 * index), (8, 640), (12, 426)] { poke(buffer + offset, &value.to_le_bytes()); }
        }
    }
    // The movie's pools are empty in a recording without one, and its shown buffer is none.
    poke(STATE + 0x4412, &(dice.below(7) as u16).to_le_bytes());
    for (first, count) in [(0x214, 7), (0x427c, 3)] {
        for (index, buffer) in (0..count).map(|index| (index, STATE + first + 0x18 * index)) {
            for (offset, value) in [(0, 0x4320_0000 + 0x10_0000 * index), (4, dice.of(&BUFFER_STATES)), (8, 640), (12, 480)] { poke(buffer + offset, &value.to_le_bytes()); }
        }
    }
    for (first, count) in [(0xf4, 7), (0x19c, 5), (0x4350, 4), (0x43b0, 4)] {
        if dice.below(2) == 0 { continue; }
        for buffer in (0..count).map(|index| STATE + first + 0x18 * index) {
            poke(buffer + 4, &dice.of(&BUFFER_STATES).to_le_bytes());
            poke(buffer + 0x10, &dice.of(&[0, 0, 0x10, 0x20, 0x200, 0x210, 0x40000, 0x40010]).to_le_bytes());
        }
        if dice.below(4) == 0 { poke(STATE + first, &[0; 4]); }
    }
    if dice.below(2) == 0 {
        for reduction in (0..5).map(|index| STATE + 0x42c4 + 0x1c * index) {
            poke(reduction, &dice.of(&REDUCTION_STATES).to_le_bytes());
            poke(reduction + 4, &dice.of(&[0, 0x20, 0x100, 0x400, 0x500]).to_le_bytes());
        }
    }
    if dice.below(2) == 0 {
        let second = dice.below(1000) as u32;
        poke(STATE + 0x4450, &second.to_le_bytes());
        poke(STATE + 0x444c, &(second + dice.below(4) as u32).to_le_bytes());
    }
    if dice.below(3) == 0 { poke(STATE + 0x4bb0, &(dice.of(&[0, 1, 0x800, 0x801]) as u16).to_le_bytes()); }
    for callback in CALLBACKS { poke(callback, &dice.of(&[0, CALLBACK, CALLBACK]).to_le_bytes()); }
    // Stock calls these without a look.
    poke(PICTURE_COPIED, &dice.of(&[0, CALLBACK]).to_le_bytes());
    for callback in [CALLBACKS[0], METERED, PRESSED] { poke(callback, &CALLBACK.to_le_bytes()); }
    if let Entry::Message(START | START_METERED | START_PRESS | SHOT | STOP) = event.entry {
        for (first, count) in RESET {
            if dice.below(2) == 0 { for index in 0..count { poke(STATE + first + 4 * index, &dice.of(&[0, 1, 0x0503_0102]).to_le_bytes()); } }
        }
        for first in [0x4350, 0x43b0] { for index in 0..8 { poke(STATE + first + 12 * index + 4, &dice.of(&[0, 1, 5]).to_le_bytes()); } }
    }
    match event.entry {
        Entry::Message(handler @ (START | START_METERED)) => {
            for (offset, choices) in START_PAYLOAD { if dice.below(3) == 0 { poke(PAYLOAD + offset, &[choices[dice.below(choices.len())]]); } }
            for (offset, choices) in LAST_SETTINGS { poke(PAYLOAD + SETTINGS + offset, &[choices[dice.below(choices.len())]]); }
            if handler == START { poke(CALLBACKS[0], &[0; 4]); }
            // Ours refuses a half press with overlapping frames.
            if handler == START_METERED { poke(PAYLOAD + OVERLAPPED, &[0]); }
            poke(PAYLOAD + if handler == START { 0xc4 } else { 0xcc }, &CALLBACK.to_le_bytes());
        }
        Entry::Message(START_PRESS) => {
            for (offset, choices) in PRESS_PAYLOAD { if dice.below(3) == 0 { poke(PAYLOAD + offset, &[choices[dice.below(choices.len())]]); } }
            for (offset, choices) in LAST_SETTINGS { poke(PAYLOAD + 0x34 + offset, &[choices[dice.below(choices.len())]]); }
            poke(PAYLOAD + 0xa8, &CALLBACK.to_le_bytes());
        }
        Entry::Message(SHOT) => {
            for (offset, choices) in SHOT_PAYLOAD { if dice.below(3) == 0 { poke(PAYLOAD + offset, &[choices[dice.below(choices.len())]]); } }
            for (offset, choices) in LAST_SETTINGS { poke(PAYLOAD + 0x58 + offset, &[choices[dice.below(choices.len())]]); }
            // The two records that the message points to, behind it.
            for (pointer, record, words) in [(0x20, 0xa0, 5), (0x34, 0xb8, 4)] {
                for index in 0..words { poke(PAYLOAD + record + 4 * index, &(0x4330_0000 + 0x100 * index + record).to_le_bytes()); }
                let present = pointer == 0x34 || dice.below(2) == 0;
                poke(PAYLOAD + pointer, &(if present { PAYLOAD + record } else { 0 }).to_le_bytes());
            }
            poke(PAYLOAD + 0x90, &dice.of(&[0, CALLBACK]).to_le_bytes());
        }
        Entry::Message(STOP) => {
            for (offset, choices) in [(0, [0, 1]), (4, [0, 1]), (8, [0, CALLBACK])] { poke(PAYLOAD + offset, &dice.of(&choices).to_le_bytes()); }
            if dice.below(4) == 0 { poke(STATE + 0x18, &dice.of(&[5, 6, 11, 13]).to_le_bytes()); }
        }
        Entry::Message(RATE) => {
            poke(PAYLOAD, &dice.of(&[0x10_0000, 0x64_0010, 0x32_ffc8]).to_le_bytes());
            for (offset, choices) in [(0x4ece, [0, 2, 4]), (0x4ecf, [0, 3, 5])] { poke(STATE + offset, &[dice.of(&choices) as u8]); }
        }
        Entry::Message(DOUBLE_BALANCE) => poke(PAYLOAD, &dice.of(&[0, 1]).to_le_bytes()),
        Entry::ShotSecond => event.arguments[0] = dice.of(&[0, 0, 0, 1]),
        _ => {}
    }
    if dice.below(2) == 0 {
        for first in [0x34, 0x94] { for buffer in (0..4).map(|index| STATE + first + 0x18 * index) { poke(buffer + 4, &dice.of(&[0, 0, 1, 2, 3, 5, 6]).to_le_bytes()); } }
        poke(STATE + 0x45f4, &(dice.of(&[0, 1, 3, 0xffff]) as u16).to_le_bytes());
        poke(STATE + 0x4410, &(dice.of(&[0, 3, 6, 0xffff]) as u16).to_le_bytes());
    }
    if dice.below(2) == 0 { poke(HELD, &dice.of(&[0, 0, 1]).to_le_bytes()); }
    poke(FACE_SEARCH.0, &dice.of(&[0, 1, 2]).to_le_bytes());
    poke(FACE_SEARCH.1, &[dice.below(2) as u8]);
    // Only a reduction of ours ends there, and it takes the movie's frames through stock's code.
    if event.entry == Entry::Shown { poke(STATE + MOVIE, &[0; 4]); }
    event.before = before;
    if event.entry == Entry::PressDisplay && held(&mut event.before, pieces, STATE + MOVIE, 1)[0] != 0 { event.entry = Entry::PressMovieDisplay; }
    event.focus = [0, 0x123, 0x7ff][dice.below(3)];
    event.limits = dice.below(2) as u8;
    event
}

#[derive(Default)]
struct State { effects: Vec<Effect>,
    steps: usize,
    /// Lets the interrupt into critical sections too.
    unmasked: bool,
    /// The lowest stack pointer seen, if it is measured.
    lowest: Option<u32>,
    /// The step at which the run stops for an interrupt; a masked step puts it off.
    interrupt_at: Option<usize>,
    interrupted: bool,
    set_mode: Option<u32>,
    /// Each word written, with what it held before.
    written: BTreeMap<u32, u32>, executed: BTreeSet<u32>, critical: i32, failure: Option<String> }
struct Context { cpu: *const dyn Cpu, state: UnsafeCell<State>, services: BTreeMap<u32, Service> }
impl Context {
    /// # Safety
    /// `data` is the context the hook was installed with, and no other borrow of its state is alive.
    unsafe fn of<'a>(data: *mut c_void) -> (&'a dyn Cpu, &'a mut State, &'a BTreeMap<u32, Service>) {
        let context = unsafe { &*data.cast::<Context>() };
        unsafe { (&*context.cpu, &mut *context.state.get(), &context.services) }
    }
}

unsafe fn load(offset: u64, _: u32, data: *mut c_void) -> u64 {
    let (_, state, _) = unsafe { Context::of(data) };
    state.effects.push(Effect::Register { address: DEVICES.0 + offset as u32, write: false, value: 0 });
    0
}
unsafe fn store(offset: u64, _: u32, value: u64, data: *mut c_void) {
    let (_, state, _) = unsafe { Context::of(data) };
    state.effects.push(Effect::Register { address: DEVICES.0 + offset as u32, write: true, value: value as u32 });
}
unsafe fn written(_: Access, address: u64, bytes: i32, _: i64, data: *mut c_void) {
    let (cpu, state, _) = unsafe { Context::of(data) };
    let address = address as u32;
    if address >= END { return; }
    let address = if address >= SHARED.0 { address } else { address & !ALIAS };
    for word in (address & !3..address + bytes as u32).step_by(4) {
        if let btree_map::Entry::Vacant(first) = state.written.entry(word) { first.insert(words(cpu, word, 4).map_or(0, |words| words[0])); }
    }
}
unsafe fn instruction(address: u64, _: u32, data: *mut c_void) {
    let (cpu, state, services) = unsafe { Context::of(data) };
    let pc = address as u32;
    state.executed.insert(pc);
    state.steps += 1;
    if let Some(lowest) = &mut state.lowest { *lowest = get(cpu, arm::CORE[13]).map_or(*lowest, |pointer| pointer.min(*lowest)); }
    if (state.critical == 0 || state.unmasked) && state.interrupt_at.is_some_and(|step| step <= state.steps) {
        state.interrupt_at = None;
        state.interrupted = true;
        let _ = cpu.stop();
        return;
    }
    if pc == SET_EXPOSURE && let Some(mode) = state.set_mode {
        if let Err(error) = get(cpu, arm::CORE[0]).and_then(|record| put(cpu, record, &[mode])) { state.failure.get_or_insert(error); let _ = cpu.stop(); }
    }
    let Some(service) = services.get(&pc) else { return };
    let mut answer = || -> Result<()> {
        let registers = [get(cpu, arm::CORE[0])?, get(cpu, arm::CORE[1])?, get(cpu, arm::CORE[2])?];
        let result = match service {
            Service::EnterCritical => { state.critical += 1; TOKEN }
            Service::LeaveCritical => { state.critical -= 1; 0 }
            Service::CurrentTask => SENDER,
            Service::Attach => { cpu.write_memory(u64::from(get(cpu, arm::CORE[3])?), &(0x100 + registers[0]).to_le_bytes())?; 0 }
            Service::Ticks => { cpu.write_memory(u64::from(registers[0]), &TICKS.to_le_bytes())?; 0 }
            _ => 0,
        };
        if service.is_an_effect() {
            let described = words(cpu, registers[service.described_by()], 4 * service.described().len())?.into_iter().zip(service.described()).map(|(word, set)| word & set).collect();
            let mut described: Vec<u32> = described;
            if *service == Service::Send && (STACK - STACK_BYTES..STACK).contains(&described[2]) {
                // Only stock's own code sends one; it leaves some of the payload unset.
                described[2] = STACK;
            }
            let mut arguments = registers[..service.arguments()].to_vec();
            // A record on the caller's stack.
            for argument in &mut arguments { if (STACK - STACK_BYTES..STACK).contains(argument) { *argument = STACK; } }
            state.effects.push(Effect::Service { service: *service, arguments, described });
        }
        set(cpu, arm::CORE[0], result)
    };
    if let Err(error) = answer() { state.failure.get_or_insert(error); let _ = cpu.stop(); }
}

#[derive(Clone, Copy, Debug, Serialize)]
struct Mutation { address: u32, word: u32, fault: Fault }
struct Inputs { stock: Vec<(u32, Vec<u8>)>, recording: Recording, link: Option<Elf> }
/// The CPU drops first: its hooks and mappings point into the other fields.
struct Guest<'a> { cpu: Box<dyn Cpu>, context: Box<Context>, _ram: Backing, inputs: &'a Inputs, clean: BTreeMap<u32, u32>, steps: usize, unmasked: bool,
    /// The deepest stack of each interrupt callback, in bytes.
    depths: BTreeMap<Entry, u32> }
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Left { memory: Vec<(u32, u32)>, effects: Vec<Effect> }

impl<'a> Guest<'a> {
    fn open(inputs: &'a Inputs, owned: bool, mutation: Option<Mutation>) -> Result<Self> {
        let cpu: Box<dyn Cpu> = Box::new(Library::linked()?.open(Model::CortexR5F, 1 << 22)?);
        let ram = Backing::aligned_zeros(RAM_BYTES, 0x1000)?;
        let pointer = NonNull::new(ram.as_ptr()).ok_or("null RAM")?;
        for base in [0, u64::from(ALIAS)] { unsafe { cpu.map_backing(base, RAM_BYTES, 7, pointer)? }; }
        cpu.map_zeroed(u64::from(SHARED.0), SHARED.1, 7)?;
        cpu.map_zeroed(u64::from(END), 0x30000, 7)?;
        for (address, bytes) in inputs.stock.iter().chain(&inputs.recording.memory) { cpu.write_memory(u64::from(*address), bytes)?; }
        if owned {
            let link = inputs.link.as_ref().ok_or("no owned link")?;
            for (address, bytes) in &link.sections { cpu.write_memory(u64::from(*address), bytes)?; }
        }
        if let Some(Mutation { address, word, .. }) = mutation { put(&*cpu, address, &[word])?; }
        let services = Service::ALL.into_iter().collect::<BTreeMap<_, _>>();
        for entry in services.keys().chain([&END]) { put(&*cpu, *entry, &[RETURN])?; }
        let context = Box::new(Context { cpu: &raw const *cpu, state: UnsafeCell::default(), services });
        let data = (&raw const *context).cast_mut().cast::<c_void>();
        unsafe {
            cpu.map_mmio(u64::from(DEVICES.0), DEVICES.1, Mmio { read: load, write: store, data })?;
            cpu.install_hook(Hook::Instruction { callback: instruction, data, range: HookRange::All })?;
            cpu.install_hook(Hook::Memory { callback: written, data, read: false, write: true, range: HookRange::All })?;
        }
        put(&*cpu, PROLOGUE, &ENABLE_VFP)?;
        set(&*cpu, arm::CPSR, 0x13)?;
        set(&*cpu, arm::CORE[14], END)?;
        cpu.run(Run { begin: u64::from(PROLOGUE), until: Some(u64::from(END)), watchdog_us: 0, instructions: Some(1_000) }).map_err(|error| format!("VFP: {error:?}"))?;
        Ok(Self { cpu, context, _ram: ram, inputs, clean: BTreeMap::new(), steps: 0, unmasked: false, depths: BTreeMap::new() })
    }

    /// Runs from the recorded memory. What earlier calls wrote is taken back first.
    fn call(&mut self, event: &Event, entry: u32) -> Result<Left> { Ok(self.call_interrupted(event, entry, None)?.0) }

    /// As `call`, with the callback `interrupt.0` run to its end before step `interrupt.1`. Also says whether it ran.
    fn call_interrupted(&mut self, event: &Event, entry: u32, interrupt: Option<(u32, usize)>) -> Result<(Left, bool)> {
        let cpu = &*self.cpu;
        for (address, word) in std::mem::take(&mut self.clean) { put(cpu, address, &[word])?; }
        for ((address, _), bytes) in self.inputs.recording.pieces.iter().zip(&event.before) { cpu.write_memory(u64::from(*address), bytes)?; }
        cpu.write_memory(u64::from(FOCUS_POSITION), &event.focus.to_le_bytes())?;
        for (count, address) in (1..).zip(FOCUS_LIMITS.into_iter().flatten()) {
            let address = self.inputs.recording.word(CONFIGURATION)? + address;
            cpu.write_memory(u64::from(address), &[self.inputs.recording.byte(address)?.wrapping_add(event.limits.wrapping_mul(count))])?;
        }
        let state = self.context.state.get_mut();
        *state = State { executed: std::mem::take(&mut state.executed), interrupt_at: interrupt.map(|(_, step)| step), set_mode: event.set_mode, unmasked: self.unmasked, lowest: (!matches!(event.entry, Entry::Message(_))).then_some(STACK), ..State::default() };
        for index in 0..13 { set(cpu, arm::CORE[index], event.arguments.get(index).copied().unwrap_or(0))?; }
        set(cpu, arm::CPSR, 0x13)?;
        set(cpu, arm::CORE[13], STACK)?;
        set(cpu, arm::CORE[14], END)?;
        let run = |begin: u32| cpu.run(Run { begin: u64::from(begin), until: Some(u64::from(END)), watchdog_us: 0, instructions: Some(INSTRUCTIONS) });
        let mut ran = run(entry);
        let interrupted = self.context.state.get_mut().interrupted;
        if let Some((callback, _)) = interrupt.filter(|_| interrupted && ran.is_ok()) {
            let mut registers = Vec::new();
            for register in arm::CORE.into_iter().chain([arm::CPSR]) { registers.push((register, get(cpu, register)?)); }
            set(cpu, arm::CORE[13], registers[13].1 - RED_ZONE)?;
            set(cpu, arm::CORE[14], END)?;
            // The controller's result for the callback of a shot's second field: none of its errors.
            set(cpu, arm::CORE[0], 0)?;
            ran = run(callback);
            if ran.is_ok() && get(cpu, arm::PC)? == END {
                for (register, value) in &registers { set(cpu, *register, *value)?; }
                ran = run(registers[15].1);
            }
        }
        let state = self.context.state.get_mut();
        self.clean = std::mem::take(&mut state.written);
        // The write that ended the run has nothing to be taken back.
        if ran.is_err() { self.clean.retain(|address, _| words(cpu, *address, 4).is_ok()); }
        self.steps = state.steps;
        if let (Some(lowest), None) = (state.lowest, interrupt) {
            let depth = self.depths.entry(event.entry).or_default();
            *depth = (*depth).max(STACK - lowest);
        }
        if let Some(failure) = state.failure.take() { return Err(failure); }
        ran.map_err(|error| format!("{error:?} at {:#x}", get(cpu, arm::PC).unwrap_or(0)))?;
        let at = get(cpu, arm::PC)?;
        if at != END { return Err(format!("stops at {at:#x}")); }
        if state.critical != 0 { return Err("returns inside a critical section".into()); }
        if get(cpu, arm::CORE[13])? != STACK { return Err("returns with another stack pointer".into()); }
        let effects = std::mem::take(&mut state.effects);
        let memory = self.clean.keys().map(|address| Ok((*address, words(cpu, *address, 4)?[0]))).collect::<Result<Vec<_>>>()?;
        Ok((Left { memory, effects }, interrupted))
    }

    /// What `address` held when `event` began.
    fn before(&self, address: u32, event: &Event) -> Option<u32> {
        let recorded = self.inputs.recording.pieces.iter().zip(&event.before).find(|((start, size), _)| (*start..*start + *size as u32).contains(&address));
        match recorded {
            Some(((start, _), bytes)) => bytes.get((address - start) as usize..)?.first_chunk::<4>().map(|word| u32::from_le_bytes(*word)),
            None => self.clean.get(&address).copied(),
        }
    }

    /// The words that differ from the recording: address, ours, recorded.
    fn against_recording(&self, event: &Event) -> Result<Vec<[u32; 3]>> {
        let mut found = Vec::new();
        for ((address, bytes), after) in self.inputs.recording.pieces.iter().zip(&event.after) {
            let recorded = after.chunks_exact(4).map(|word| u32::from_le_bytes(word.try_into().unwrap()));
            found.extend(words(&*self.cpu, *address, *bytes)?.into_iter().zip(recorded).zip((*address..).step_by(4)).filter(|((ours, theirs), _)| ours != theirs).map(|((ours, theirs), at)| [at, ours, theirs]));
        }
        Ok(found)
    }
}

#[derive(Serialize)]
struct Difference { event: usize, seed: Option<u64>, entry: Entry, what: String }
#[derive(Default, Serialize)]
struct Report {
    recording: String, events: BTreeMap<String, usize>, changed_words: usize,
    /// Words of stock's result that are not the recorded ones, by address.
    stock_differs: BTreeMap<String, usize>, stock_failures: Vec<Difference>,
    varied: usize,
    /// Varied calls that stock's own code does not finish on this memory, by entry and reason.
    /// Half presses that ours refuses.
    refused: usize, unfinished: BTreeMap<String, usize>,
    /// Calls in which stock marks a buffer outside its pool.
    outside_pool: usize,
    services: BTreeMap<String, usize>, registers: BTreeMap<String, usize>,
    /// What the first recorded call of each entry writes to registers, in order: address and value.
    first_writes: BTreeMap<String, Vec<[String; 2]>>, messages: Vec<(usize, u32)>,
    owned_differences: Vec<Difference>,
    interrupted: Interrupted,
    /// Pairs in which an interrupt inside our critical sections gives a result that stock never does.
    noticed_without_masking: usize,
    /// Bytes below each interrupt callback's first instruction, stock's and ours, with everything it calls.
    stack: BTreeMap<String, [u32; 2]>, /// The instructions that stock's calls went through, as ranges.
    stock_executed: Vec<[u32; 2]>, unexecuted: Vec<u32>, faults: usize, noticed_on_the_recording: usize, unnoticed: Vec<Mutation>, passed: bool,
}

#[derive(Default, Serialize)]
struct Interrupted { pairs: usize, runs: usize, results: usize, differences: Vec<Difference>,
    /// The first stop of each pair, by role.
    stops: Vec<String> }

/// A call from recorded or varied memory and what stock's code leaves after it.
///
/// `refused` is a half press that ours refuses; `stock` is then what stock's start leaves with the message that `resumed` gives it.
struct Case { seed: Option<u64>, index: usize, event: Event, stock: Left, steps: usize, refused: bool }

fn own_stage(inputs: &Inputs) -> Option<u32> { inputs.link.as_ref()?.symbols.get("xm1_live_stage").copied() }
/// A callback of ours by the address of stock's. Ours has one for the display's signal where stock has another for a movie.
fn stock_name(entries: &BTreeMap<u32, u32>, own_stage: Option<u32>, address: u32) -> u32 {
    if Some(address) == own_stage || STAGES.contains(&address) { return Entry::FieldStage.address(); }
    if address == Entry::PressMovieDisplay.address() { return Entry::PressDisplay.address(); }
    entries.iter().find(|(_, owned)| **owned == address).map_or(address, |(stock, _)| *stock)
}

/// Each message handler, and the display's callback, with each interrupt that can come in between run before every one of its instructions. A result of ours that no
/// place in stock's code gives is reported. `unmasked` lets the interrupt into our critical sections, which must show.
fn interrupted(inputs: &Inputs, entries: &BTreeMap<u32, u32>, cases: &[Case], unmasked: bool) -> Result<Interrupted> {
    let callbacks = |entry: Entry| -> &[u32] {
        const LIVE: [u32; 3] = [0x1031ad4, 0x1031b78, 0x1031c54];
        const PRESS: [u32; 3] = [0x1032c34, 0x1032cb0, 0x1032b40];
        const METERED: [u32; 3] = [0x1033844, 0x103357c, 0x1033344];
        // The fields' lines have priority 10, the display's 11.
        match entry {
            Entry::Display => &LIVE[..2],
            Entry::PressDisplay | Entry::PressMovieDisplay => &PRESS[..2],
            Entry::MeteredDisplay => &METERED[..2],
            Entry::Message(START) => &LIVE[1..2],
            Entry::Message(START_PRESS) => &PRESS[1..2],
            Entry::Message(0x1033004 | 0x10330c0 | 0x1033240) => &PRESS,
            Entry::Message(0x1033e00 | 0x1033e40 | 0x1033ee8) => &METERED,
            Entry::Message(0x1029d00 | 0x1029584 | 0x102a058) => &[0x1028a80, 0x10289ec],
            _ => &LIVE,
        }
    };
    let mut longest: BTreeMap<Entry, Vec<&Case>> = BTreeMap::new();
    for case in cases.iter().filter(|case| !case.refused && matches!(case.event.entry, Entry::Message(_) | Entry::Display | Entry::PressDisplay | Entry::PressMovieDisplay | Entry::MeteredDisplay) && case.steps < INTERRUPTED_STEPS) { longest.entry(case.event.entry).or_default().push(case); }
    for cases in longest.values_mut() {
        cases.sort_by_key(|case| std::cmp::Reverse(case.steps));
        cases.dedup_by_key(|case| case.steps);
        cases.truncate(INTERRUPTED_CASES);
    }
    let movie = |event: &Event| word_before(event, &inputs.recording.pieces, STATE + MOVIE) != 0;
    let of_case = |event: &Event, callback: u32| if callback == Entry::PressDisplay.address() && movie(event) { Entry::PressMovieDisplay.address() } else { callback };
    let chosen: Vec<_> = longest.values().flatten().flat_map(|case| callbacks(case.event.entry).iter().map(move |callback| (*case, of_case(&case.event, *callback)))).collect();
    let own_stage = own_stage(inputs);
    let runs = on_threads(chosen.len(), |index| -> Result<(usize, usize, Option<Difference>, Vec<String>)> {
        let (Case { seed, index: event_index, event, stock: plain, .. }, callback) = &chosen[index];
        // `None`: the callback or the handler ends in stock's fatal stop.
        let mut stops = Vec::new();
        let mut results = |owned: bool| -> Result<(usize, BTreeSet<Option<(Vec<(u32, u32)>, Vec<Effect>)>>)> {
            let mut guest = Guest::open(inputs, owned, None)?;
            guest.unmasked = owned && unmasked;
            let mut runs = 0;
            let address = |stock: u32| if owned { entries[&stock] } else { stock };
            let mut found = BTreeSet::new();
            for step in 1..2 * INTERRUPTED_STEPS {
                let (mut left, interrupted) = match guest.call_interrupted(event, address(event.entry.address()), Some((address(*callback), step))) {
                    Ok(result) => result,
                    Err(error) => {
                        if !found.contains(&None) { stops.push(format!("{} event {event_index} seed {seed:?} {callback:#x} step {step}: {error}", if owned { "ours" } else { "stock" })); }
                        found.insert(None);
                        runs += 1;
                        continue;
                    }
                };
                if !interrupted {
                    if !owned && left != *plain { return Err("an uninterrupted call gives another result".into()); }
                    break;
                }
                for effect in &mut left.effects {
                    if let Effect::Service { service, arguments, .. } = effect && let Some(index) = service.callback() {
                        arguments[index] = stock_name(entries, own_stage, arguments[index]);
                    }
                }
                let changed = left.memory.into_iter().filter(|(address, value)| *address != OUTSIDE_POOL && !SNAPSHOT.contains(address) && guest.before(*address, event) != Some(*value)).collect();
                found.insert(Some((changed, left.effects)));
                runs += 1;
            }
            Ok((runs, found))
        };
        let ((_, stock), (runs, owned)) = (results(false)?, results(true)?);
        let extra = owned.difference(&stock).next().map(|result| {
            let Some((memory, effects)) = result else { return Difference { event: *event_index, seed: *seed, entry: event.entry, what: format!("{callback:#x}: only ours stops") } };
            let nearest = stock.iter().flatten().min_by_key(|(other, _)| memory.iter().filter(|word| !other.contains(word)).count() + other.iter().filter(|word| !memory.contains(word)).count());
            let words = nearest.map(|(other, _)| (memory.iter().filter(|word| !other.contains(word)).collect::<Vec<_>>(), other.iter().filter(|word| !memory.contains(word)).collect::<Vec<_>>()));
            Difference { event: *event_index, seed: *seed, entry: event.entry, what: format!("{callback:#x}: {} results, stock {}; ours alone and stock's nearest {words:x?}, effects {:x?} and {:x?}", owned.len(), stock.len(), effects, nearest.map(|(_, effects)| effects)) }
        });
        Ok((runs, owned.len(), extra, stops))
    });
    let mut report = Interrupted { pairs: chosen.len(), ..Interrupted::default() };
    for run in runs {
        let (runs, results, difference, stops) = run?;
        report.runs += runs;
        report.results += results;
        report.differences.extend(difference);
        report.stops.extend(stops);
    }
    Ok(report)
}

/// As `Entry::FieldStage`, without an effect.
const STAGES: [u32; 2] = [0x1032be8, 0x10332f8];

const ENTRY_SYMBOLS: [(&str, u32); 32] = [("xm1_live_press_first_field", 0x1032c34), ("xm1_live_press_second_field", 0x1032cb0), ("xm1_live_press_display", 0x1032b40), ("xm1_live_press_display", 0x1032b94), ("xm1_live_on_start_press", 0x1032d4c),
    ("xm1_live_on_press_first_field", 0x1033004), ("xm1_live_on_press_second_field", 0x10330c0), ("xm1_live_on_press_display", 0x1033240), ("xm1_live_first_field", 0x1031ad4), ("xm1_live_second_field", 0x1031b78), ("xm1_live_display", 0x1031c54),
    ("xm1_live_shown", 0x102dec8), ("xm1_live_on_first_field", 0x103243c), ("xm1_live_on_second_field", 0x1031ca8), ("xm1_live_on_display", 0x1031dc0), ("xm1_live_on_shown", 0x1031928),
    ("xm1_live_metered_first_field", 0x1033844), ("xm1_live_metered_second_field", 0x103357c), ("xm1_live_metered_display", 0x1033344), ("xm1_live_shot_first_field", 0x1028a80), ("xm1_live_on_start", 0x10324e8),
    ("xm1_live_on_start_metered", 0x1033b90), ("xm1_live_on_shot", 0x1029d00), ("xm1_live_on_stop", 0x1028c4c), ("xm1_live_on_double_balance", 0x102d4e8), ("xm1_live_on_rate", 0x102d1d8), ("xm1_live_on_shot_first_field", 0x1029584),
    ("xm1_live_on_shot_second_field", 0x102a058), ("xm1_live_on_metered_first_field", 0x1033e00), ("xm1_live_on_metered_second_field", 0x1033e40), ("xm1_live_on_metered_display", 0x1033ee8), ("xm1_live_shot_second_field", 0x10289ec),

];

fn report() -> Result<bool> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let (arguments, rounds) = match arguments.split_at_checked(9) {
        Some((arguments, [])) => (arguments, None),
        Some((arguments, [rounds])) => (arguments, Some(rounds.parse::<usize>().map_err(|error| error.to_string())?)),
        _ => return Err(USAGE.into()),
    };
    let [kernel0, image4, image5, plain, plan, run, link, output, expected] = arguments else { return Err(USAGE.into()) };
    let mut stock = Vec::new();
    for ((base, digest), path) in IMAGES.into_iter().zip([kernel0, image4, image5, plain]) {
        let bytes = read(Path::new(path))?;
        if sha256(&bytes) != digest { return Err(format!("{path} is not the pinned image")); }
        stock.push((base, bytes));
    }
    let mut recording = recording(Path::new(plan), Path::new(run))?;
    let link = if link == "-" { None } else { Some(Elf::parse(&read(Path::new(link))?)?) };
    let entries: BTreeMap<u32, u32> = match &link {
        Some(link) => ENTRY_SYMBOLS.iter().map(|(name, stock)| link.symbols.get(*name).map(|at| (*stock, *at)).ok_or_else(|| format!("no {name} in the link"))).collect::<Result<_>>()?,
        None => BTreeMap::new(),
    };
    // A message's row in the state's table gives its handler.
    let word = |address: u32| stock.iter().find_map(|(base, bytes)| bytes.get(address.wrapping_sub(*base) as usize..)?.first_chunk::<4>()).map(|word| u32::from_le_bytes(*word));
    let mut handled = BTreeSet::new();
    for event in &mut recording.events {
        if event.entry != Entry::Message(0) { continue; }
        let [operation, handler] = [0, 4].map(|offset| word(event.arguments[0] + offset));
        handled.insert(operation.ok_or("a message row outside the images")? & 0xffff);
        event.entry = Entry::Message(handler.ok_or("a message row outside the images")?);
    }
    for expected in expected.split(',') {
        let operation = u32::from_str_radix(expected, 16).map_err(|error| format!("{expected}: {error}"))?;
        if !handled.contains(&operation) { return Err(format!("the recording has no message {expected}; it has {handled:x?}")); }
    }
    let inputs = Inputs { stock, recording, link };
    let mut report = Report { recording: inputs.recording.digest.clone(), ..Report::default() };
    let (events, pieces) = (&inputs.recording.events, &inputs.recording.pieces);
    let mut guest = Guest::open(&inputs, false, None)?;
    let mut cases: Vec<Case> = Vec::new();
    for (index, event) in events.iter().enumerate() {
        *report.events.entry(format!("{:x?}", event.entry)).or_default() += 1;
        match guest.call(event, event.entry.address()) {
            Err(what) => report.stock_failures.push(Difference { event: index, seed: None, entry: event.entry, what }),
            Ok(left) => {
                let started = left.effects.iter().any(|effect| matches!(effect, Effect::Service { service, .. } if service.is_controllers()));
                for [address, ..] in guest.against_recording(event)? {
                    if started && CONTROLLER_STATE.contains(&address) || CLOCKS.contains(&address) || FOCUS_TABLES.iter().any(|table| table.contains(&address)) { continue; }
                    if (event.entry != Entry::Shown || !MAILBOX.contains(&address)) && !HANDLES.contains(&address) { *report.stock_differs.entry(format!("{:x?} {address:#x}", event.entry)).or_default() += 1; }
                }
                report.changed_words += left.memory.len();
                report.first_writes.entry(format!("{:x?}", event.entry)).or_insert_with(|| {
                    left.effects.iter().filter_map(|effect| if let Effect::Register { address, write: true, value } = effect { Some([address, value].map(|word| format!("{word:#x}"))) } else { None }).collect()
                });
                for effect in &left.effects {
                    match effect {
                        Effect::Service { service, described, .. } => {
                            *report.services.entry(format!("{:x?} {service:?}", event.entry)).or_default() += 1;
                            if *service == Service::Send { report.messages.push((index, described[0] & 0xffff)); }
                        }
                        Effect::Register { address, write, .. } => *report.registers.entry(format!("{:x?} {} {address:#x}", event.entry, if *write { "write" } else { "read" })).or_default() += 1,
                    }
                }
                cases.push(Case { seed: None, index, event: event.clone(), stock: left, steps: guest.steps, refused: false });
            }
        }
    }
    let originals = cases.len();
    for seed in 0..VARIATIONS * events.len() as u64 {
        let index = seed as usize % events.len();
        let event = varied(&events[index], pieces, seed);
        match guest.call(&event, event.entry.address()) {
            Err(what) => *report.unfinished.entry(format!("{:x?} {}", event.entry, what.split(':').next().unwrap_or_default())).or_default() += 1,
            Ok(left) => {
                report.varied += 1;
                report.outside_pool += usize::from(left.memory.iter().any(|(address, _)| *address == OUTSIDE_POOL));
                cases.push(Case { seed: Some(seed), index, event, stock: left, steps: guest.steps, refused: false });
            }
        }
    }
    for (index, event) in events.iter().enumerate().filter(|(_, event)| event.entry == Entry::Message(START_METERED)) {
        for seed in 0..REFUSALS {
            let (mut press, start) = refused(event, pieces, REFUSALS_FROM + seed);
            let Ok(mut left) = guest.call(&start, START) else { continue };
            let count = held(&mut press.before, pieces, REFUSED & !3, 4);
            let word = u32::from_le_bytes([count[0], count[1].saturating_add(1), count[2], count[3]]);
            left.memory.push((REFUSED & !3, word));
            report.refused += 1;
            cases.push(Case { seed: Some(REFUSALS_FROM + seed), index, event: press, stock: left, steps: guest.steps, refused: true });
        }
    }
    for address in &guest.context.state.get_mut().executed {
        match report.stock_executed.last_mut() {
            Some([_, end]) if end == address => *end += 4,
            _ => report.stock_executed.push([*address, address + 4]),
        }
    }
    if inputs.link.is_some() {
        let own_stage = own_stage(&inputs);
        let stock_name = |address: u32| stock_name(&entries, own_stage, address);
        let compare = |guest: &mut Guest<'_>, event: &Event, expected: &Left| -> Option<String> {
            let Some(owned) = entries.get(&event.entry.address()) else {
                return (!expected.effects.is_empty() || !expected.memory.is_empty()).then(|| "stock's call has an effect".into());
            };
            // Through the link's branch at stock's entry. The end of a reduction has none.
            match guest.call(event, if event.entry == Entry::Shown { *owned } else { event.entry.address() }) {
                Err(what) => Some(what),
                Ok(mut left) => {
                    let mut expected_effects = expected.effects.clone();
                    for effect in left.effects.iter_mut().chain(&mut expected_effects) {
                        if let Effect::Service { service, arguments, .. } = effect && let Some(index) = service.callback() { arguments[index] = stock_name(arguments[index]); }
                    }
                    if left.effects != expected_effects {
                        let at = left.effects.iter().zip(&expected_effects).take_while(|(ours, theirs)| ours == theirs).count();
                        return Some(format!("effect {at}: ours {:x?}, stock's {:x?}", left.effects.get(at), expected_effects.get(at)));
                    }
                    let theirs: BTreeMap<_, _> = expected.memory.iter().copied().filter(|(address, _)| *address != OUTSIDE_POOL && !SNAPSHOT.contains(address)).collect();
                    let read = |address: u32| stock_name(words(&*guest.cpu, address, 4).map_or(0, |words| words[0]));
                    theirs.iter().find(|(address, value)| read(**address) != **value).map(|(address, value)| format!("{address:#x}: ours {:#x}, stock's {value:#x}", read(*address)))
                        .or_else(|| left.memory.iter().find(|(address, value)| !theirs.contains_key(address) && guest.before(*address, event) != Some(*value)).map(|(address, value)| format!("{address:#x}: only ours writes it, {value:#x}")))
                }
            }
        };
        let mut owned = Guest::open(&inputs, true, None)?;
        for Case { seed, index, event, stock, .. } in &cases {
            if let Some(what) = compare(&mut owned, event, stock) { report.owned_differences.push(Difference { event: *index, seed: *seed, entry: event.entry, what }); }
        }
        report.stack = guest.depths.iter().map(|(entry, depth)| (format!("{entry:?}"), [*depth, owned.depths.get(entry).copied().unwrap_or(0)])).collect();
        if let Some(rounds) = rounds {
            let rounds = (0..rounds).map(|_| Ok([interrupted(&inputs, &entries, &cases, false)?, interrupted(&inputs, &entries, &cases, true)?])).collect::<Result<Vec<_>>>()?;
            write(Path::new(output), &serde_json::to_vec_pretty(&rounds).map_err(|error| error.to_string())?)?;
            return Ok(true);
        }
        report.interrupted = interrupted(&inputs, &entries, &cases, false)?;
        report.noticed_without_masking = interrupted(&inputs, &entries, &cases, true)?.differences.len();
        if report.owned_differences.is_empty() {
            let executed = &owned.context.state.get_mut().executed;
            let link: Vec<(u32, u32)> = inputs.link.iter().flat_map(|link| &link.sections)
                .flat_map(|(base, bytes)| bytes.chunks_exact(4).zip((*base..).step_by(4)).map(|(word, address)| (address, u32::from_le_bytes(word.try_into().unwrap())))).collect();
            report.unexecuted = link.iter().map(|(address, _)| *address).filter(|address| !executed.contains(address)).collect();
            let faults: Vec<Mutation> = link.iter().filter(|(address, _)| executed.contains(address))
                .filter_map(|(address, word)| fault(*word).map(|(fault, word)| Mutation { address: *address, word, fault })).collect();
            report.faults = faults.len();
            let noticed = on_threads(faults.len(), |index| {
                let mut guest = Guest::open(&inputs, true, Some(faults[index])).ok()?;
                cases.iter().position(|case| compare(&mut guest, &case.event, &case.stock).is_some())
            });
            report.noticed_on_the_recording = noticed.iter().flatten().filter(|case| **case < originals).count();
            report.unnoticed = faults.iter().zip(noticed).filter(|(_, noticed)| noticed.is_none()).map(|(fault, _)| *fault).collect();
        }
    }
    report.passed = report.stock_differs.is_empty() && report.stock_failures.is_empty() && report.owned_differences.is_empty() && report.interrupted.differences.is_empty() && (inputs.link.is_none() || report.noticed_without_masking > 0);
    write(Path::new(output), &serde_json::to_vec_pretty(&report).map_err(|error| error.to_string())?)?;
    Ok(report.passed)
}

fn main() -> ExitCode {
    match report() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(error) => { eprintln!("live-view-replay: {error}"); ExitCode::from(2) }
    }
}
