//! The cross-core start. The words and their values are stock's.

use crate::page::{PEER_ARRIVED, WAIT_BEGAN};
use crate::startup::layout::GuestAddress;
use crate::startup::{shared, Machine, RELEASE_POLL_PAUSES, TICK_RELOAD, TIMER_COUNTS_PER_TICK};

pub const RELEASED: GuestAddress = GuestAddress(0x400c_0808);
pub const OPEN: GuestAddress = GuestAddress(0x400c_080c);
pub const PRIMARY_HERE: GuestAddress = GuestAddress(0x400c_0810);
pub const PEER_HERE: GuestAddress = GuestAddress(0x400c_0814);
pub const KEY: u32 = 0x8765_4321;

const fn seconds(count: u32) -> u32 {
    count * 187_500
}

pub const PEER_LIMIT: u32 = seconds(10);
const STALLED_HALF_BITS: u32 = 4;
const SHORTEST_STALL: u32 = seconds(2);
const LONGEST_STALL: u32 = seconds(40);
/// Polls that read an unchanged count before a tick is taken to have passed. A poll takes about 0.3 us.
const STILL_POLLS: u32 = 1 << 15;

#[derive(Clone, Copy)]
enum CounterMode {
    BootFreeRunning,
    KernelPeriodic,
}

impl CounterMode {
    const fn counts_per_tick(self) -> u32 {
        match self {
            Self::BootFreeRunning => TIMER_COUNTS_PER_TICK,
            Self::KernelPeriodic => TICK_RELOAD,
        }
    }
}

/// How long core 1's fault frame may stand still, for half-bits of `ticks` ticks.
#[inline(always)]
fn stalled_frame(ticks: u32, mode: CounterMode) -> u32 {
    let scale = mode.counts_per_tick() / TIMER_COUNTS_PER_TICK;
    ticks.saturating_mul(STALLED_HALF_BITS * mode.counts_per_tick())
        .clamp(SHORTEST_STALL * scale, LONGEST_STALL * scale)
}

pub trait Lamp {
    /// Takes the witness's lamp owner word for core 0; false while another sender holds it.
    fn claim(&self) -> bool;
    /// The word core 1's fault frame changes with every half-bit.
    fn peer_frame_step(&self) -> u32;
    /// The witness's setting, in ticks; 0 stands for its default.
    fn half_bit(&self) -> u32;
}

#[inline(always)]
pub fn open<M: Machine>(machine: &M) {
    for word in [RELEASED, PRIMARY_HERE, PEER_HERE] {
        machine.store(word, 0);
    }
    machine.store(OPEN, KEY);
    machine.barrier();
    machine.store(shared::CORE1_RELEASE, 1);
    machine.barrier();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct PeerMissing;

/// Time on timer 0, which also passes, slower, while the timer stands still.
struct Elapsed {
    last: u32,
    counts: u32,
    still: u32,
    mode: CounterMode,
}

impl Elapsed {
    #[inline(always)]
    fn start<M: Machine>(machine: &M, mode: CounterMode) -> Self {
        Elapsed { last: machine.load(shared::TIMER_COUNT), counts: 0, still: 0, mode }
    }

    #[inline(always)]
    fn now<M: Machine>(&mut self, machine: &M) -> u32 {
        let count = machine.load(shared::TIMER_COUNT);
        let mut passed = match self.mode {
            CounterMode::BootFreeRunning => count.wrapping_sub(self.last),
            CounterMode::KernelPeriodic if count < self.last => TICK_RELOAD - self.last + count,
            CounterMode::KernelPeriodic => count - self.last,
        };
        self.last = count;
        self.still += 1;
        if passed != 0 {
            self.still = 0;
        } else if self.still == STILL_POLLS {
            self.still = 0;
            passed = self.mode.counts_per_tick();
        }
        self.counts = self.counts.saturating_add(passed);
        self.counts
    }
}

/// After an error `RELEASED` stays 0, and a late core 1 waits on it.
#[inline(always)]
pub fn meet<M: Machine>(machine: &M) -> Result<(), PeerMissing> {
    machine.store(PRIMARY_HERE, 1);
    let mut elapsed = Elapsed::start(machine, CounterMode::BootFreeRunning);
    machine.store(WAIT_BEGAN, elapsed.last);
    loop {
        // An arrival at the limit still counts.
        let expired = elapsed.now(machine) >= PEER_LIMIT;
        if machine.load(PEER_HERE) == 1 {
            break;
        }
        if expired {
            return Err(PeerMissing);
        }
    }
    machine.store(PEER_ARRIVED, machine.load(shared::TIMER_COUNT));
    machine.barrier();
    machine.store(RELEASED, KEY);
    machine.store(OPEN, 0);
    Ok(())
}

/// Core 1's wait for a word of core 0's, without a limit.
#[inline(always)]
pub fn await_word<M: Machine>(machine: &M, word: GuestAddress, value: u32) {
    while machine.load(word) != value {
        for _ in 0..RELEASE_POLL_PAUSES {
            machine.pause();
        }
    }
    machine.barrier();
}

/// Core 1's half of [`meet`].
#[inline(always)]
pub fn arrive<M: Machine>(machine: &M) {
    machine.barrier();
    machine.store(PEER_HERE, 1);
    machine.barrier();
    await_word(machine, RELEASED, KEY);
}

/// Waits until core 1's fault frame has left the lamp or stands still before the tick timer starts.
#[inline(never)]
pub fn take_lamp<M: Machine + Lamp>(machine: &M) {
    take_lamp_with_mode(machine, CounterMode::BootFreeRunning);
}

/// Waits after timer 0 begins wrapping at the kernel tick reload.
#[inline(never)]
pub fn take_lamp_after_tick<M: Machine + Lamp>(machine: &M) {
    take_lamp_with_mode(machine, CounterMode::KernelPeriodic);
}

fn take_lamp_with_mode<M: Machine + Lamp>(machine: &M, mode: CounterMode) {
    let mut step = machine.peer_frame_step();
    let mut still = Elapsed::start(machine, mode);
    let limit = stalled_frame(machine.half_bit(), mode);
    while !machine.claim() && still.now(machine) < limit {
        let now = machine.peer_frame_step();
        if now != step {
            step = now;
            still = Elapsed::start(machine, mode);
        }
    }
}
