//! What Task 47 asks of the sensor's side of the block: commands over the link, the frame timing, the routing and the planes.
use crate::channels::{self, Board, Channel, Memory};
use crate::link;
use crate::planes::Plane;
use crate::registers::Device;
use crate::timing;
use image_blocks::{Error, Half, Handle, await_device, within};

/// The channel that reads the commands from memory, and what lies there for it.
pub trait CommandMemory: Board {
    /// The handle that the last transfer left open, 0 before the first.
    fn transfer(&mut self) -> Handle;
    fn set_transfer(&mut self, handle: Handle);
    fn open(&mut self, channel: Channel) -> Result<Handle, Error>;
    /// Puts one command where the device reads it, and gives its address.
    fn place(&mut self, command: [u8; COMMAND_BYTES as usize]) -> u32;
}

/// The bytes of a command: the sensor's own address, a register's low address and its value.
pub const COMMAND_BYTES: u32 = 3;
const WRITE: u8 = 0x81;

/// When the link sends a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timing { Now, Upper1, Upper2, Upper3 }
impl Timing {
    /// Stock's word, of which it takes any but 1 to 3 for `Now`.
    pub const fn new(word: u32) -> Self { match word { 1 => Self::Upper1, 2 => Self::Upper2, 3 => Self::Upper3, _ => Self::Now } }
}

/// Commands at an address below `0x4000_0000`, which nothing holds back in a cache.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct List { address: u32, commands: u32 }
impl List {
    pub fn new(address: u32, commands: u16) -> Result<Self, Error> {
        within(commands.into(), 1, link::MOST_COMMANDS).map(|commands| Self { address, commands }).ok_or(Error::Argument)
    }
}

/// 100 ms, in ticks of 10 ms. No time has been measured on a camera; `Telemetry` measures it.
const LIMIT: u32 = 10;

/// Waits until the link shows `looks` times in a row that it rests.
#[inline(never)]
fn await_link(board: &mut impl Board, looks: u8) -> Result<(), Error> {
    let mut rested = 0;
    await_device(board, LIMIT, |board| {
        rested = if link::busy(board) { 0 } else { rested + 1 };
        rested == looks
    })
}

/// Ends the last transfer, whether or not the link is done with it.
fn end(board: &mut impl CommandMemory) -> Result<(), Error> {
    link::send(board, false);
    let handle = board.transfer();
    let stopped = channels::stop(board, handle);
    let closed = board.exclusively(|state| state.close(handle));
    stopped.and(closed)
}

/// Sets the form of the next transfer, once the last one is out of the way.
#[inline(never)]
fn form(board: &mut impl CommandMemory, timing: Timing, commands: u32) -> Result<(), Error> {
    if link::busy(board) { return Err(Error::Busy); }
    if board.transfer() != 0 { let _ = end(board); }
    link::write(board, timing as u32, commands, COMMAND_BYTES);
    Ok(())
}
#[inline(never)]
fn submit(board: &mut impl CommandMemory, address: u32) -> Result<(), Error> {
    let handle = board.open(Channel::Commands(Half::First))?;
    board.set_transfer(handle);
    Memory::Commands { address }.write(board);
    channels::start(board, handle, None)
}

/// Gives the link a list in place of the last one. `send` starts it.
pub fn prepare(board: &mut impl CommandMemory, list: List, timing: Timing) -> Result<(), Error> {
    form(board, timing, list.commands)?;
    submit(board, list.address)
}
pub fn send(board: &mut impl Device) { link::send(board, true); }

/// Writes one register of the sensor.
pub fn write_register(board: &mut impl CommandMemory, register: u8, value: u8) -> Result<(), Error> {
    form(board, Timing::Now, 1)?;
    let address = board.place([WRITE, register, value]);
    submit(board, address)?;
    send(board);
    await_link(board, 1)
}

/// Sends a list, and with `Timing::Now` waits until it is out.
pub fn send_list(board: &mut impl CommandMemory, list: List, timing: Timing) -> Result<(), Error> {
    prepare(board, list, timing)?;
    send(board);
    if timing == Timing::Now { await_link(board, 10) } else { Ok(()) }
}

/// Ends the last transfer at once. One that does not end in order keeps its handle, and the next transfer ends it again.
pub fn cancel(board: &mut impl CommandMemory) -> Result<(), Error> {
    if board.transfer() != 0 {
        end(board)?;
        board.set_transfer(0);
    }
    Ok(())
}
/// Ends the last transfer when the link is done with it, and all the same when it never is. The handle stays, as in stock:
/// the next transfer ends it again.
pub fn finish(board: &mut impl CommandMemory) -> Result<(), Error> {
    let rested = await_link(board, 1);
    rested.and(end(board))
}

/// Before the first frame: lets the generator go, unless the link or the generator runs.
pub fn release_generator(device: &mut impl Device) {
    let (sending, runs) = (link::busy(device), timing::runs(device));
    if !sending && !runs { timing::clear_hold(device); }
}

/// A set of the six planes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Planes(u8);
impl Planes {
    pub const COUNT: usize = 6;
    pub const ALL: Self = Self(0x3f);
    /// Stock's word, of which it looks at the six low bits.
    pub const fn new(word: u32) -> Self { Self(word as u8 & Self::ALL.0) }
    pub const fn word(self) -> u8 { self.0 }
    pub fn iter(self) -> impl Iterator<Item = Plane> { (0..Self::COUNT as u32).filter(move |plane| self.0 >> plane & 1 != 0).filter_map(Plane::new) }
    /// Hands the planes' settings to the device. One whose last setting it has not taken yet stays as it is.
    #[inline(never)]
    pub fn submit(self, device: &mut impl Device) { for plane in self.iter() { let _ = plane.submit(device); } }
}
