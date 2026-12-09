//! The renderer unit's halt: an entry that receives a class it has no handler for records the class in
//! `rb_unit_halt_record` and stops at `rb_unit_halt_site` (`adapter/entry.S`). Record layout in
//! `replacement/render_adapter/README.md`.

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

#[cfg(target_arch = "arm")]
unsafe extern "C" {
    fn rb_unit_halt(entry: u32, class: u32, argument: u32) -> !;
}

#[cfg(target_arch = "arm")]
pub fn halt(halt: Halt) -> ! {
    // C1: word 0 is `entry << 8 | class`, word 1 the argument (site 0x0401).
    #[cfg(xm1_c1)]
    xm1_trace::halt(0x0401, 0, (halt.entry as u32) << 8 | halt.class as u32, halt.argument);
    unsafe { rb_unit_halt(halt.entry as u32, halt.class as u32, halt.argument) }
}
