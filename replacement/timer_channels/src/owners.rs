use core::num::NonZeroU32;

/// What gives an owner the use of its channel. 0 is nobody's.
pub(crate) type Handle = u32;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// A request the driver has no setting for.
    Request,
    /// A channel that has an owner, or a handle that is none's.
    Handle,
    Running,
    Idle,
    /// The kernel's answer about an interrupt.
    Interrupt(NonZeroU32),
}

/// The address of an owner's function.
pub(crate) type Callback = NonZeroU32;

/// The owners of `N` channels. All zeros as the image is loaded.
#[repr(C)]
pub(crate) struct Owners<const N: usize> {
    handles: [Handle; N],
    /// 0 for a channel without an interrupt.
    interrupts: [Handle; N],
    running: [bool; N],
}
impl<const N: usize> Owners<N> {
    pub(crate) const fn new() -> Self { Self { handles: [0; N], interrupts: [0; N], running: [false; N] } }
    pub(crate) fn handle(&self, channel: usize) -> Handle { self.handles[channel] }
    /// `allocate` gives the channel's place, if it is free, a handle no other place has.
    pub(crate) fn acquire(&mut self, channel: usize, allocate: impl FnOnce(&mut [Handle; N]) -> bool) -> Result<Handle, Refused> {
        if allocate(&mut self.handles) { self.handles.get(channel).copied() } else { None }.ok_or(Refused::Handle)
    }
    fn find(&self, handle: Handle) -> Result<usize, Refused> {
        if handle == 0 { return Err(Refused::Handle); }
        self.handles.iter().position(|held| *held == handle).ok_or(Refused::Handle)
    }
    pub(crate) fn release(&mut self, handle: Handle) -> Result<(), Refused> {
        let channel = self.find(handle)?;
        self.handles[channel] = 0;
        self.running[channel] = false;
        Ok(())
    }
}

/// A block of channels with its registers, its interrupts and its owners.
pub(crate) trait Board<const N: usize> {
    /// Without the other core and without interrupts.
    fn exclusively<T>(&mut self, act: impl FnOnce(&mut Self, &mut Owners<N>) -> T) -> T;
    fn read(&mut self, address: u32) -> u32;
    fn write(&mut self, address: u32, value: u32);
    fn detach(&mut self, interrupt: Handle) -> Result<(), NonZeroU32>;
}

/// Begins `request` on the owner's channel: `program` before its interrupt is attached, `run` after. A channel whose interrupt
/// the kernel refuses runs without one, as in stock.
pub(crate) fn start<const N: usize, B: Board<N>, R>(
    board: &mut B, handle: Handle, request: Option<R>,
    program: impl FnOnce(&mut B, usize, &R), attach: impl FnOnce(&mut B, usize, &R) -> Option<Result<Handle, NonZeroU32>>, run: impl FnOnce(&mut B, usize, &R),
) -> Result<(), Refused> {
    let (channel, request) = board.exclusively(|board, owners| {
        let channel = owners.find(handle)?;
        if owners.running[channel] { return Err(Refused::Running); }
        let request = request.ok_or(Refused::Request)?;
        owners.running[channel] = true;
        program(board, channel, &request);
        Ok((channel, request))
    })?;
    let attached = attach(board, channel, &request);
    if let Some(Ok(interrupt)) = attached { board.exclusively(|_, owners| owners.interrupts[channel] = interrupt); }
    run(board, channel, &request);
    match attached { Some(Err(refused)) => Err(Refused::Interrupt(refused)), _ => Ok(()) }
}
/// `halt` stops the channel before its interrupt is detached.
pub(crate) fn stop<const N: usize, B: Board<N>>(board: &mut B, handle: Handle, halt: impl FnOnce(&mut B, usize)) -> Result<(), Refused> {
    let interrupt = board.exclusively(|board, owners| {
        let channel = owners.find(handle)?;
        if !owners.running[channel] { return Err(Refused::Idle); }
        halt(board, channel);
        Ok(core::mem::take(&mut owners.interrupts[channel]))
    })?;
    let detached = if interrupt == 0 { Ok(()) } else { board.detach(interrupt) };
    board.exclusively(|_, owners| if let Ok(channel) = owners.find(handle) { owners.running[channel] = false; });
    detached.map_err(Refused::Interrupt)
}
