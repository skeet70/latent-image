use core::num::NonZeroU32;

/// How the sensor's clock comes from the AV clock: bits 0 to 2 of a register that also holds clock 9's level and the display's
/// selections.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Divider { First = 1, Second = 2 }
impl Divider {
    pub const FIELD: u32 = 7;
    /// By configuration byte `0x18ff`, which is 2 on both cameras. For 4 stock takes the clock from an output that this camera
    /// does not have.
    pub const fn configured(byte: u8) -> Self { if byte == 2 { Self::Second } else { Self::First } }
}

/// The sensor's requests to the clocks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Request { Clock9(Load), Clock2(Load) }
/// One of eight steps, the first without a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Load(u8);
impl Load {
    pub const NONE: Self = Self(0);
    pub const fn new(number: u32) -> Option<Self> { if number < 8 { Some(Self(number as u8)) } else { None } }
}
impl Request {
    pub fn level(self) -> u32 {
        const CLOCK_9: [u8; 8] = [0, 3, 5, 6, 7, 8, 10, 11];
        const CLOCK_2: [u8; 8] = [0, 1, 2, 4, 5, 6, 7, 8];
        let (levels, load) = match self { Self::Clock9(load) => (&CLOCK_9, load), Self::Clock2(load) => (&CLOCK_2, load) };
        levels[usize::from(load.0 & 7)].into()
    }
}

/// A clock service that refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused;
pub type Gate = NonZeroU32;

pub trait Board {
    fn divider(&mut self) -> Divider;
    fn set_av_clock(&mut self, on: bool) -> Result<(), Refused>;
    fn select(&mut self, divider: Divider);
    fn request(&mut self, request: Request);
    fn gate(&mut self) -> Option<Gate>;
    /// Opens the sensor's gate and keeps it, if it opens.
    fn open_gate(&mut self) -> Result<(), Refused>;
    /// Gives the gate back, or keeps one that does not close.
    fn close_gate(&mut self, gate: Gate) -> Result<(), Refused>;
}

/// Without the AV clock the sensor gets no clock.
pub fn start(board: &mut impl Board) -> Result<(), Refused> {
    switch(board, true)?;
    if board.gate().is_none() { board.open_gate() } else { Ok(()) }
}
/// Goes on whatever a step answers.
pub fn stop(board: &mut impl Board) -> Result<(), Refused> {
    board.request(Request::Clock9(Load::NONE));
    board.request(Request::Clock2(Load::NONE));
    // The clocks count an AV clock that is not ready.
    let _ = switch(board, false);
    if let Some(gate) = board.gate() { board.close_gate(gate) } else { Ok(()) }
}
#[inline(never)]
fn switch(board: &mut impl Board, on: bool) -> Result<(), Refused> {
    let divider = board.divider();
    let switched = board.set_av_clock(on);
    if !on || switched.is_ok() { board.select(divider); }
    switched
}
