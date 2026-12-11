//! The renderer unit's halt: an entry that receives a class it has no handler for records the class in
//! `rb_unit_halt_record` and stops at `rb_unit_halt_site` (`adapter/entry.S`). Record layout in
//! `replacement/render_adapter/README.md`. After the site, `rb_unit_park` (`adapter/mod.rs`) parks a halting task
//! in the kernel when [`HaltingCpu::may_park`] and the kernel admit a wait, keeping every lock the task holds;
//! any other state, and a sleep that returns an error, ends in [`spin_masked`].

/// The taken-over entry or rewritten call site that halted.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum UnitEntry {
    /// `0x00bfb028`.
    Modal = 1,
    /// `0x00bf95c8`.
    MenuDispatch = 2,
    /// `0x01164e1c`.
    Tree = 3,
    /// `0x01163f2c`.
    Picker = 4,
    /// `0x011662a0`.
    Pane = 5,
    /// `0x006d7920`.
    FrameStep = 6,
    /// `0x0115815c`.
    DrawRoot = 7,
    /// The rewritten `0x816` presenter call sites.
    Presenter = 8,
    /// `0x0072b110`, the general heap's break extension.
    HeapBreak = 9,
}

/// Why the entry halted; the meaning of `argument` is per class.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HaltClass {
    /// A machine id past the stock tables; `argument` is the id.
    MachineId = 1,
    /// A return address outside the entry's callers in the stock bytes; `argument` is the address.
    Caller = 2,
    /// A draw whose report write left the 0x44-byte report; `argument` is the node.
    ReportRange = 3,
    /// A menu event state the composed tables cannot hold; `argument` is the refusal code.
    EngineState = 4,
    /// A presenter event other than `0x816`; `argument` is the event.
    PresenterEvent = 6,
    /// A presenter node id past the `0x816` switch; `argument` is the id.
    PresenterNode = 7,
    /// `rb_menu_engine_entry` entered while the engine stack is in use;
    /// `argument` is the entering call's return address.
    EngineBusy = 8,
    /// A guard band word changed when the engine returned; `argument` is its
    /// address.
    EngineStackGuard = 9,
    /// A heap extension stock's ceiling admits and the fixed image's does not; `argument` is the increment.
    HeapCeiling = 10,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Halt {
    pub entry: UnitEntry,
    pub class: HaltClass,
    pub argument: u32,
}

/// The CPSR and SP `rb_unit_park` reads before it enters the kernel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct HaltingCpu {
    pub cpsr: u32,
    pub sp: u32,
}

/// The ATCM window `[0x70000000, 0x70002000)`: the first-level IRQ stack (top loaded at `0x40250` from
/// `0x40370`) and the startup SVC stack below `0x70000800` (`emulation/fujimod-xm1/src/scanout_pair_laws.rs`,
/// `peer_witness_startup.rs`). Handler bodies run in SVC mode on it (`peer_witness_primary_root0.rs`).
pub const HANDLER_STACK: (u32, u32) = (0x7000_0000, 0x7000_2000);

const MODE: u32 = 0x1f;
const SUPERVISOR: u32 = 0x13;
const IRQ_MASKED: u32 = 0x80;

impl HaltingCpu {
    /// Whether the kernel may be entered to park: tasks run in A32 SVC with IRQ enabled on their own stacks
    /// (loader first-entry trampoline `0x43728`), so any other mode is an exception context, CPSR.I set admits no
    /// wait, and SVC on the ATCM handler stack is a handler body.
    pub const fn may_park(self) -> bool {
        self.cpsr & MODE == SUPERVISOR
            && self.cpsr & IRQ_MASKED == 0
            && !(HANDLER_STACK.0 <= self.sp && self.sp <= HANDLER_STACK.1)
    }
}

#[cfg(target_arch = "arm")]
impl HaltingCpu {
    #[inline(always)]
    pub fn read() -> Self {
        let (cpsr, sp): (u32, u32);
        unsafe { core::arch::asm!("mrs {0}, cpsr", "mov {1}, sp", out(reg) cpsr, out(reg) sp, options(nomem, nostack, preserves_flags)) };
        Self { cpsr, sp }
    }
}

/// Masks IRQ and FIQ and spins.
#[cfg(target_arch = "arm")]
#[inline(always)]
pub fn spin_masked() -> ! {
    unsafe { core::arch::asm!("cpsid if", "2: b 2b", options(noreturn, nostack)) }
}

#[cfg(test)]
mod park_tests {
    use super::*;

    const TASK_SP: u32 = 0x00a4_bf00;

    #[test]
    fn a_task_in_svc_with_irq_enabled_parks_with_fiq_either_way() {
        assert!(HaltingCpu { cpsr: 0x13, sp: TASK_SP }.may_park());
        assert!(HaltingCpu { cpsr: 0x6000_0053, sp: TASK_SP }.may_park());
    }

    #[test]
    fn irq_masked_spins() {
        assert!(!HaltingCpu { cpsr: 0x93, sp: TASK_SP }.may_park());
        assert!(!HaltingCpu { cpsr: 0xd3, sp: TASK_SP }.may_park());
    }

    #[test]
    fn every_mode_but_svc_spins() {
        for mode in [0x10, 0x11, 0x12, 0x16, 0x17, 0x1b, 0x1f] {
            assert!(!HaltingCpu { cpsr: mode, sp: TASK_SP }.may_park(), "mode {mode:#x}");
        }
    }

    #[test]
    fn svc_on_the_atcm_handler_stack_spins_up_to_its_top() {
        for sp in [0x7000_0000, 0x7000_0800, 0x7000_1fd4, 0x7000_2000] {
            assert!(!HaltingCpu { cpsr: 0x13, sp }.may_park(), "sp {sp:#x}");
        }
        assert!(HaltingCpu { cpsr: 0x13, sp: 0x6fff_fffc }.may_park());
        assert!(HaltingCpu { cpsr: 0x13, sp: 0x7000_2004 }.may_park());
    }
}

#[cfg(target_arch = "arm")]
unsafe extern "C" {
    fn rb_unit_halt(entry: u32, class: u32, argument: u32) -> !;
}

#[cfg(target_arch = "arm")]
pub fn halt(halt: Halt) -> ! {
    // C1: word 0 is `entry << 8 | class`, word 1 the argument (site 0x0401). The record is written after the terminal
    // entry's mask, which `rb_unit_halt` repeats.
    #[cfg(xm1_c1)]
    mask_unless_parking();
    #[cfg(xm1_c1)]
    xm1_trace::halt(0x0401, 0, (halt.entry as u32) << 8 | halt.class as u32, halt.argument);
    unsafe { rb_unit_halt(halt.entry as u32, halt.class as u32, halt.argument) }
}

/// The terminal entry's first step (`adapter/entry.S`): masks IRQ and FIQ, and restores the entry state only where
/// [`HaltingCpu::may_park`] holds, so a task's halt stays as open as the task was while a halt in a handler is not
/// nested upon from here to its spin. Masked again, it stays masked: a masked state never may park.
#[cfg(all(target_arch = "arm", xm1_c1))]
#[inline(always)]
fn mask_unless_parking() {
    let (cpsr, sp): (u32, u32);
    unsafe { core::arch::asm!("mrs {0}, cpsr", "cpsid if", "mov {1}, sp", out(reg) cpsr, out(reg) sp, options(nostack, preserves_flags)) };
    if (HaltingCpu { cpsr, sp }).may_park() {
        unsafe { core::arch::asm!("msr cpsr_c, {0}", in(reg) cpsr, options(nostack, preserves_flags)) };
    }
}
