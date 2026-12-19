//! The Body B lamp code: which Task 59 input a stalled boot is missing, blinked from the line-56 handler.

/// The first pulse group: the first missing gate input in Task 59's test order, or the presenter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stall {
    /// Machine 5 still 1: no `0x4b04`.
    Channel5 = 1,
    /// Machine 2 at 1, 2, 3 or 4: steps 2a (output mode), 2b (first preset), 2c (display configuration), 2d (panel).
    OutputMode = 2,
    Preset = 3,
    Configuration = 4,
    Panel = 5,
    /// The gate passed (mask 0x3f), Task 1 not started.
    Task1 = 6,
    Other = 7,
}

/// The second pulse group: whether journal generation 2 reached the card, two more pulses when a capture's bank
/// reset wait expired.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Journal { NoGeneration = 1, Generation2 = 2, NoGenerationResetExpired = 3, Generation2ResetExpired = 4 }
impl Journal {
    pub fn new(generation2: bool, reset_expired: bool) -> Self {
        match (generation2, reset_expired) {
            (false, false) => Self::NoGeneration,
            (true, false) => Self::Generation2,
            (false, true) => Self::NoGenerationResetExpired,
            (true, true) => Self::Generation2ResetExpired,
        }
    }
}

/// The words the code is read from.
#[derive(Clone, Copy, Debug)]
pub struct Inputs {
    /// Task 59's machine 2 and machine 5 states, `0x972e8c` and `0x972e92`.
    pub machine2: u16,
    pub machine5: u16,
    /// Task 59's completion mask `0x9570ac` is 0x3f.
    pub gate_passed: bool,
    /// Task 1's task-record state byte is nonzero.
    pub task1_started: bool,
}

/// Kernel tick (10 ms) from which a boot whose gate or Task 1 has not started is stalled.
pub const ARM_TICK: u32 = 2000;
/// Ticks per code cycle, per pulse and dark per pulse, and between the groups.
pub const CYCLE: u32 = 4000;
pub const PULSE: u32 = 100;
pub const DARK: u32 = 50;
pub const GAP: u32 = 200;

/// `None` once the gate has passed and Task 1 has started.
pub fn stall(inputs: Inputs) -> Option<Stall> {
    if inputs.gate_passed && inputs.task1_started { return None; }
    Some(if inputs.machine5 == 1 {
        Stall::Channel5
    } else {
        match inputs.machine2 {
            1 => Stall::OutputMode,
            2 => Stall::Preset,
            3 => Stall::Configuration,
            4 => Stall::Panel,
            _ if inputs.gate_passed => Stall::Task1,
            _ => Stall::Other,
        }
    })
}

/// Whether the lamp is dark `elapsed` ticks into a code's cycles; it is lit between the pulses.
pub fn dark(stall: Stall, journal: Journal, elapsed: u32) -> bool {
    let at = elapsed % CYCLE;
    let first = stall as u32 * PULSE;
    if at < first { return at % PULSE < DARK; }
    let at = at - first;
    if at < GAP { return false; }
    let at = at - GAP;
    at < journal as u32 * PULSE && at % PULSE < DARK
}

/// The lamp's packed code word (`display_progress::LAMP_CODE`).
pub fn code_word(stall: Stall, journal: Journal) -> u32 { (stall as u32) << 8 | journal as u32 }
