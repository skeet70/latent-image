//! Refusal of behaviour a Cortex-R4F lacks or reports differently from the
//! Cortex-R5F that FujiMod opens (docs/principles.md, scope and evidence).
//!
//! Translation admission runs before generated code executes, and repeats
//! after code invalidation. MPU region state is checked after each run window.

use fujimod_emulator::board::Board;
use fujimod_emulator::board::observation::InstructionPoints;
use fujimod_emulator_cpu::arm::Coprocessor;
use fujimod_emulator_cpu::{Hook, HookId, HookRange};
use std::cell::RefCell;
use std::ffi::c_void;
use std::fmt;
use std::path::Path;

/// Cortex-R4 implements at most 12 MPU regions.
const R4_MPU_REGIONS: u32 = 12;
const R5_MPU_REGIONS: u32 = 16;

/// `1` opts a staged run into [`Substitution`]; unset leaves the guard refusing. A process that
/// has not called [`admit_substitution_flag`] refuses to stage a run while it is set.
pub const SUBSTITUTION_FLAG: &str = "XM1_R4F_SUBSTITUTION";

static SUBSTITUTION_ADMITTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Called by the RAM-push bridge, whose start record carries [`Guard::substitution`].
pub fn admit_substitution_flag() {
    SUBSTITUTION_ADMITTED.store(true, std::sync::atomic::Ordering::SeqCst);
}

/// The engine's answers while substitution is on, for privileged A32 only:
/// MIDR, MPUIR and MPIDR read `SYNTHETIC_ID_BASE | opc2`, PMSELR and
/// PMXEVTYPER are storage, and PMXEVCNTR reads 0. None is a Cortex-R4F value.
pub struct Substitution;

impl Substitution {
    pub const SYNTHETIC_ID_BASE: u32 = 0x5a5a_0000;

    fn admits(refusal: Refusal) -> bool {
        matches!(refusal, Refusal::IdRegisterRead { crm: 0, opc2: 0 | 4 | 5 })
    }

    pub fn record() -> serde_json::Value {
        let id = |opc2: u32| format!("{:#010x}", Self::SYNTHETIC_ID_BASE | opc2);
        serde_json::json!({
            "flag": SUBSTITUTION_FLAG,
            "privileged_a32_only": true,
            "midr": id(0), "mpuir": id(4), "mpidr": id(5),
            "pmselr": "storage", "pmxevtyper": "storage", "pmxevcntr": "0x00000000",
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    A32Divide,
    PreloadForWrite,
    IdRegisterRead { crm: u32, opc2: u32 },
    ImplementationRegister { opc1: u32, crm: u32, opc2: u32 },
    TcmSelector { crm: u32, opc2: u32 },
    MpuRegion(u32),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Refusal::A32Divide => write!(f, "A32 SDIV/UDIV"),
            Refusal::PreloadForWrite => write!(f, "PLDW (multiprocessing extensions)"),
            Refusal::IdRegisterRead { crm, opc2 } => write!(f, "CP15 ID register read c0,c{crm},{opc2}"),
            Refusal::ImplementationRegister { opc1, crm, opc2 } => write!(f, "CP15 c15 access {opc1},c{crm},{opc2}"),
            Refusal::TcmSelector { crm, opc2 } => write!(f, "CP15 TCM register c9,c{crm},{opc2}"),
            Refusal::MpuRegion(region) => write!(f, "enabled MPU region {region}"),
        }
    }
}

/// What one coprocessor transfer touches, from its A32 bits [27:0] layout.
fn coprocessor(word: u32) -> Option<Refusal> {
    if word & 0x0f00_0010 != 0x0e00_0010 || (word >> 8) & 15 != 15 {
        return None;
    }
    let (opc1, read, crn, crm, opc2) = ((word >> 21) & 7, word & (1 << 20) != 0, (word >> 16) & 15, word & 15, (word >> 5) & 7);
    match crn {
        0 if opc1 == 0 && read => Some(Refusal::IdRegisterRead { crm, opc2 }),
        15 if !(opc1 == 0 && crm == 5 && opc2 == 0 && !read) => Some(Refusal::ImplementationRegister { opc1, crm, opc2 }),
        9 if opc1 == 0 && (crm == 2 || crm == 1 && opc2 > 1) => Some(Refusal::TcmSelector { crm, opc2 }),
        _ => None,
    }
}

pub fn classify_a32(word: u32) -> Option<Refusal> {
    if word >> 28 != 15 && word & 0x0fd0_f0f0 == 0x0710_f010 {
        return Some(Refusal::A32Divide);
    }
    if word & 0xff70_f000 == 0xf510_f000 || word & 0xff70_f010 == 0xf710_f000 {
        return Some(Refusal::PreloadForWrite);
    }
    coprocessor(word)
}

/// Decodes one 32-bit T32 instruction, first halfword in the high bits.
/// T32 SDIV/UDIV exist on Cortex-R4 and are admitted.
pub fn classify_t32(word: u32) -> Option<Refusal> {
    if word & 0xef00_0010 == 0xee00_0010 {
        return coprocessor(word);
    }
    None
}

/// The Thumb instructions translated for a core, and the first one's address. A core translates only what it is about to
/// run and the rest of that block.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
pub struct Thumb { pub instructions: u64, pub first: Option<u64> }

#[derive(Default)]
struct Admission {
    substitution: bool,
    thumb: Thumb,
    refusal: Option<(Refusal, u64, u32)>,
}

struct CoreHook {
    core: usize,
    admission: Box<RefCell<Admission>>,
    hook: Option<HookId>,
    protected_fetches: Option<Box<InstructionPoints>>,
    protected_hit: Option<u64>,
}

unsafe fn admit(address: u64, word: u32, thumb: bool, data: *mut c_void) -> bool {
    let admission = unsafe { &*data.cast::<RefCell<Admission>>() };
    let refusal = if thumb { classify_t32(word) } else { classify_a32(word) };
    let mut admission = admission.borrow_mut();
    if thumb {
        admission.thumb.instructions += 1;
        admission.thumb.first.get_or_insert(address);
    }
    match refusal {
        Some(refusal) if !(admission.substitution && !thumb && Substitution::admits(refusal)) => {
            admission.refusal = Some((refusal, address, word));
            false
        }
        _ => true,
    }
}

#[derive(Default)]
pub struct Guard {
    cores: Vec<CoreHook>,
    protected_words: Vec<u64>,
    substitution: bool,
}

impl Guard {
    pub fn for_staged_run() -> Result<Self, String> {
        let substitution = match std::env::var(SUBSTITUTION_FLAG) {
            Err(std::env::VarError::NotPresent) => false,
            Ok(value) if value == "1" && SUBSTITUTION_ADMITTED.load(std::sync::atomic::Ordering::SeqCst) => true,
            Ok(value) if value == "1" => return Err(format!("{SUBSTITUTION_FLAG} is admitted only by the RAM-push e2e bridge")),
            _ => return Err(format!("{SUBSTITUTION_FLAG} must be unset or 1")),
        };
        let mut guard = match std::env::var_os("XM1_PROTECTED_FETCH_WORDS") {
            None => Self::default(),
            Some(path) => {
                let text = std::fs::read_to_string(Path::new(&path))
                    .map_err(|err| format!("protected loader fetch words {path:?}: {err}"))?;
                let physical: Vec<u64> = serde_json::from_str(&text)
                    .map_err(|err| format!("protected loader fetch words {path:?}: {err}"))?;
                Self::protect_loader_words(physical)?
            }
        };
        guard.substitution = substitution;
        Ok(guard)
    }

    /// The receipt record of an armed substitution; `None` while the guard refuses.
    pub fn substitution(&self) -> Option<serde_json::Value> {
        self.substitution.then(Substitution::record)
    }

    fn protect_loader_words(mut physical: Vec<u64>) -> Result<Self, String> {
        if physical.is_empty() || physical.len() > 1024 || physical.iter().any(|at|
            at % 4 != 0 || !((0x4_0000..0x4_dae0).contains(at) || (0xd_0000..0xd_daa0).contains(at))
        ) {
            return Err("protected loader fetch list must contain aligned physical loader words".into());
        }
        physical.sort_unstable();
        if physical.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("protected loader fetch list contains duplicate words".into());
        }
        let protected_words = physical.into_iter().flat_map(|at| [at, at + 2, at + 0x4000_0000, at + 0x4000_0002]).collect();
        Ok(Self { protected_words, ..Self::default() })
    }

    /// Admission installation invalidates previously translated code.
    pub fn arm(&mut self, board: &Board) -> Result<(), String> {
        if self.cores.is_empty() {
            self.cores = (0..board.instruction_counts().len())
                .map(|core| CoreHook { core, admission: Box::default(), hook: None, protected_fetches: None, protected_hit: None })
                .collect();
        }
        for core in &mut self.cores {
            if core.protected_fetches.is_none() && !self.protected_words.is_empty() {
                core.protected_fetches = Some(board.instruction_points_begin(core.core, self.protected_words.clone())?);
            }
            if core.hook.is_some() {
                continue;
            }
            if self.substitution {
                board.cpu(core.core)?.rprofile_substitution(Some(true))?;
                core.admission.borrow_mut().substitution = true;
            }
            let data = (&*core.admission as *const RefCell<Admission>).cast_mut().cast();
            let hook = unsafe { board.cpu(core.core)?.install_hook(Hook::TranslationAdmission { callback: admit, data, range: HookRange::All }) }?;
            core.hook = Some(hook);
        }
        Ok(())
    }

    pub fn disarm(&mut self, board: &Board) -> Result<(), String> {
        for core in &mut self.cores {
            if let Some(mut points) = core.protected_fetches.take() {
                board.instruction_points_end(core.core, &mut points)?;
            }
            if let Some(hook) = core.hook.take() {
                board.cpu(core.core)?.remove_hook(hook)?;
            }
            if self.substitution {
                board.cpu(core.core)?.rprofile_substitution(Some(false))?;
            }
        }
        Ok(())
    }

    /// Each core's Thumb translations.
    pub fn thumb(&self) -> Vec<Thumb> { self.cores.iter().map(|core| core.admission.borrow().thumb).collect() }

    pub fn scan(&mut self, board: &Board) -> Result<(), String> {
        for core in &mut self.cores {
            core.protected_hit = core.protected_hit.or_else(|| core.protected_fetches.as_ref().and_then(|points| points.event()));
            if let Some(at) = core.protected_hit {
                return Err(format!("protected stock instruction fetched at {at:#010x} on core {}", core.core));
            }
            if let Some((refusal, at, word)) = core.admission.borrow().refusal {
                return Err(format!("R4F guard: {refusal} at {at:#010x} (word {word:#010x}, core {})", core.core));
            }
        }
        self.check_regions(board)
    }

    /// Refuses an enabled region above the Cortex-R4 maximum on any core.
    fn check_regions(&self, board: &Board) -> Result<(), String> {
        let register = |crm, opc2| Coprocessor { cp: 15, opc1: 0, crn: 6, crm, opc2, secure: 0, wide: false };
        let (number, size) = (register(2, 0), register(1, 2));
        for core in &self.cores {
            let cpu = board.cpu(core.core)?;
            let saved = cpu.coprocessor(number, None)?;
            let mut enabled = None;
            for region in R4_MPU_REGIONS..R5_MPU_REGIONS {
                cpu.coprocessor(number, Some(u64::from(region)))?;
                if cpu.coprocessor(size, None)? & 1 != 0 {
                    enabled = Some(region);
                    break;
                }
            }
            cpu.coprocessor(number, Some(saved))?;
            if let Some(region) = enabled {
                return Err(format!("R4F guard: {} on core {}", Refusal::MpuRegion(region), core.core));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(word: u32) -> Option<Refusal> {
        classify_a32(word)
    }

    #[test]
    fn a32_divide_and_preload_for_write_are_refused() {
        assert_eq!(refused(0xe710_f312), Some(Refusal::A32Divide)); // sdiv r0, r2, r3
        assert_eq!(refused(0x1730_f112), Some(Refusal::A32Divide)); // udivne r0, r2, r1
        assert_eq!(refused(0xf590_f000), Some(Refusal::PreloadForWrite)); // pldw [r0]
        assert_eq!(refused(0xf5d0_f000), None); // pld [r0]
        assert_eq!(refused(0xe000_0291), None); // mul r0, r1, r2
    }

    #[test]
    fn id_register_reads_are_refused_and_cache_identification_is_admitted() {
        assert_eq!(refused(0xee10_0fb0), Some(Refusal::IdRegisterRead { crm: 0, opc2: 5 })); // mrc p15,0,r0,c0,c0,5 (MPIDR)
        assert_eq!(refused(0xee10_0f10), Some(Refusal::IdRegisterRead { crm: 0, opc2: 0 })); // mrc p15,0,r0,c0,c0,0 (MIDR)
        assert_eq!(refused(0xee30_0f30), None); // mrc p15,1,r0,c0,c0,1 (CLIDR)
        assert_eq!(refused(0xee40_0f10), None); // mcr p15,2,r0,c0,c0,0 (CSSELR)
    }

    #[test]
    fn only_the_stock_implementation_and_tcm_registers_are_admitted() {
        assert_eq!(refused(0xee0f_0f15), None); // mcr p15,0,r0,c15,c5,0
        assert_eq!(refused(0xee1f_0f10), Some(Refusal::ImplementationRegister { opc1: 0, crm: 0, opc2: 0 }));
        assert_eq!(refused(0xee09_0f31), None); // mcr p15,0,r0,c9,c1,1 (BTCM region)
        assert_eq!(refused(0xee09_0f12), Some(Refusal::TcmSelector { crm: 2, opc2: 0 }));
        assert_eq!(classify_a32(0xee06_0f12), None); // mcr p15,0,r0,c6,c2,0 (RGNR)
    }

    #[test]
    fn t32_coprocessor_reads_are_classified_and_t32_divide_is_admitted() {
        assert_eq!(classify_t32(0xee10_0fb0), Some(Refusal::IdRegisterRead { crm: 0, opc2: 5 }));
        assert_eq!(classify_t32(0xfb90_f0f1), None); // sdiv r0, r0, r1
    }

    #[test]
    fn protected_word_refuses_before_execution_at_either_loader_alias() {
        use fujimod_emulator::board::{
            bus::{Bus, Mode},
            factory::{Engine, Graph, MemoryMap, Options, Processor, Ram},
            memory::BusMapping,
        };
        use fujimod_emulator_cpu::{ExecutionPolicy, Model, Register, timeline::Ratio};
        let word = 0x4_4b0c;
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        for alias in [0, 0x4000_0000] {
            let graph = Graph {
                processors: vec![Processor {
                    model: Model::CortexR5F, rprofile: Some(Default::default()), mprofile: None,
                    released: true, registers: vec![(Register::Pc, alias + word - 4), (Register::Pstate, 0x13)],
                }],
                ram: vec![Ram { base: 0, size: 0x50000 }],
                peripherals: vec![], decoders: vec![],
                dma_mappings: vec![BusMapping::ram(0, 0x50000)],
                mappings: [0, 0x4000_0000].into_iter().map(|address| MemoryMap {
                    core: 0, address, physical: 0, size: 0x50000, permissions: 7,
                }).collect(),
                instructions_per_tick: Ratio::new(24, 1).unwrap(),
            };
            let mut board = graph.build(Options { engine: Engine::Unicorn, translation_cache_bytes: 1 << 20 },
                Bus::new(Mode::Strict), None).unwrap();
            board.set_execution_policy(ExecutionPolicy::Exact).unwrap();
            let code = [0xe3a0_0007_u32, 0xe3a0_0009, 0xeaff_fffe].into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>();
            board.write_physical(word - 4, &code).unwrap();
            let mut guard = Guard::protect_loader_words(vec![word]).unwrap();
            guard.arm(&board).unwrap();
            board.run_window(4, 4, None, None).unwrap();
            assert!(guard.scan(&board).unwrap_err().contains(&format!("{:#010x}", alias + word)));
            assert_eq!(board.read_register(0, Register::Arm32(fujimod_emulator_cpu::arm::Register::R(0))).unwrap(), 7);
            guard.disarm(&board).unwrap();
        }
    }

    #[test]
    fn identity_and_event_registers_are_refused_by_default_and_substituted_when_opted_in() {
        use fujimod_emulator::board::{
            bus::{Bus, Mode},
            factory::{Engine, Graph, MemoryMap, Options, Processor, Ram},
            memory::BusMapping,
        };
        use fujimod_emulator_cpu::{ExecutionPolicy, Model, Register, arm, timeline::Ratio};
        fujimod_emulator_exr2_board::register_board_builder();
        fujimod_emulator_models::register();
        let code = [
            0xee10_0f10_u32, // mrc p15,0,r0,c0,c0,0 (MIDR)
            0xee10_1f90,     // mrc p15,0,r1,c0,c0,4 (MPUIR)
            0xee10_2fb0,     // mrc p15,0,r2,c0,c0,5 (MPIDR)
            0xee09_3fbc,     // mcr p15,0,r3,c9,c12,5 (PMSELR)
            0xee19_4f5d,     // mrc p15,0,r4,c9,c13,2 (PMXEVCNTR)
            0xeaff_fffe,
        ];
        for substitution in [false, true] {
            let graph = Graph {
                processors: vec![Processor {
                    model: Model::CortexR5F, rprofile: Some(Default::default()), mprofile: None,
                    released: true, registers: vec![(Register::Pc, 0x1000), (Register::Pstate, 0x1d3)],
                }],
                ram: vec![Ram { base: 0, size: 0x50000 }],
                peripherals: vec![], decoders: vec![],
                dma_mappings: vec![BusMapping::ram(0, 0x50000)],
                mappings: vec![MemoryMap { core: 0, address: 0, physical: 0, size: 0x50000, permissions: 7 }],
                instructions_per_tick: Ratio::new(24, 1).unwrap(),
            };
            let mut board = graph.build(Options { engine: Engine::Unicorn, translation_cache_bytes: 1 << 20 },
                Bus::new(Mode::Strict), None).unwrap();
            board.set_execution_policy(ExecutionPolicy::Exact).unwrap();
            board.write_physical(0x1000, &code.into_iter().flat_map(u32::to_le_bytes).collect::<Vec<_>>()).unwrap();
            let mut guard = Guard { substitution, ..Guard::default() };
            assert_eq!(guard.substitution().is_some(), substitution);
            guard.arm(&board).unwrap();
            let _ = board.run_window(8, 8, None, None);
            let register = |n| board.read_register(0, Register::Arm32(arm::Register::R(n))).unwrap();
            if substitution {
                guard.scan(&board).unwrap();
                assert_eq!([register(0), register(1), register(2), register(4)], [0x5a5a_0000, 0x5a5a_0004, 0x5a5a_0005, 0]);
                guard.disarm(&board).unwrap();
            } else {
                assert!(guard.scan(&board).unwrap_err().contains("CP15 ID register read c0,c0,0"));
                assert_ne!(register(0), u64::from(Substitution::SYNTHETIC_ID_BASE));
            }
        }
    }
}
