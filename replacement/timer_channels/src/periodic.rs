use crate::owners::{self, Board, Callback, Handle, Refused};
use core::num::NonZeroU32;

pub(crate) const TIMERS: usize = 4;
/// One of the four timers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Timer(usize);
impl Timer {
    pub(crate) const ALL: [Self; TIMERS] = [Self(0), Self(1), Self(2), Self(3)];
    pub(crate) fn new(number: u32) -> Option<Self> { Self::ALL.get(number as usize).copied() }
    pub(crate) const fn index(self) -> usize { self.0 }
    /// Its place in the kernel's list of interrupts.
    pub(crate) const fn pad(self) -> u32 { 5 + self.0 as u32 }
}
#[derive(Clone, Copy)]
enum Register { Count = 0x0, Reload = 0x4, Control = 0x8 }
const fn at(timer: usize, register: Register) -> u32 { 0xfff9_1000 + 0x10 * timer as u32 + register as u32 }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    reload: NonZeroU32,
    /// The power of two that divides the 12 MHz.
    divider: u32,
    pub(crate) once: bool,
    pub(crate) callback: Option<Callback>,
}
/// Stock's words for a request.
#[repr(C)]
pub(crate) struct RequestWords { period: u32, unit: u32, repeats: u32, callback: u32 }

/// The longest period of each divider, stock's.
const MILLISECONDS: [u32; 8] = [0x5_7619, 0xa_ec33, 0x15_d867, 0x2b_b0cf, 0x57_619e, 0xae_c33d, 0x15d_867b, 0x2bb_0cf7];
const MICROSECONDS: [u32; 5] = [0x1555_5554, 0x2aaa_aaaa, 0x5555_5554, 0xaaaa_aaa9, u32::MAX];
impl RequestWords {
    pub(crate) fn request(&self) -> Option<Request> {
        let (longest, counts): (&[u32], u32) = match self.unit { 0 => (&MILLISECONDS, 12_000), 1 => (&MICROSECONDS, 12), 2 => return self.nanoseconds(), _ => return None };
        let divider = longest.iter().position(|longest| self.period <= *longest)? as u32;
        self.of((u64::from(self.period) * u64::from(counts) >> divider) as u32, divider)
    }
    fn nanoseconds(&self) -> Option<Request> {
        if self.period > u32::MAX / 12 { return None; }
        // A thousandth, without the runtime's division.
        self.of((u64::from(self.period * 12) * 0x1062_4dd3 >> 38) as u32, 0)
    }
    fn of(&self, reload: u32, divider: u32) -> Option<Request> { Some(Request { reload: NonZeroU32::new(reload)?, divider, once: self.repeats == 0, callback: Callback::new(self.callback) }) }
}

pub(crate) fn start<B: Board<TIMERS>>(board: &mut B, handle: Handle, request: Option<Request>, attach: impl FnOnce(&mut B, usize, &Request) -> Option<Result<Handle, NonZeroU32>>) -> Result<(), Refused> {
    owners::start(board, handle, request
        , |board, timer, request| {
            board.write(at(timer, Register::Count), 0);
            board.write(at(timer, Register::Reload), request.reload.get());
        }
        , attach
        , |board, timer, request| board.write(at(timer, Register::Control), request.divider << 4 | 3))
}
pub(crate) fn stop(board: &mut impl Board<TIMERS>, handle: Handle) -> Result<(), Refused> {
    owners::stop(board, handle, |board, timer| {
        board.write(at(timer, Register::Control), 0);
        board.write(at(timer, Register::Reload), 0);
    })
}
