//! Both directions of [`DMA_PORT`] at once, by two DMA channels.
use super::{update, update_masked, Descriptor, DmaKind, DmaStatus, Error, Pause, Platform, Port, Register, Table, Transfer, Word, ACKNOWLEDGE, BEFORE_ACKNOWLEDGE, BEFORE_UPDATE, DESCRIPTORS, ENABLE};

/// The order in which they are set and cleared.
const END_INTERRUPTS: [u32; 4] = [1 << 24, 1 << 27, 1 << 16, 1 << 19];

const BEFORE_ENABLE: Pause = Pause(80);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Buffers { pub(crate) sent: u32, pub(crate) received: u32, pub(crate) bytes: u32 }

/// The address of the function to call at the end, 0 for none.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct End(pub(crate) u32);

pub(crate) trait Exchanges: Platform {
    fn dma_program(&mut self, channel: &Word, transfer: &Transfer) -> DmaStatus;
    /// The receiving channel's end calls [`Table::end_exchange`].
    fn dma_start(&mut self, kind: DmaKind, channel: &Word) -> DmaStatus;
    fn dma_finish(&mut self, channel: &Word);
}

impl Table {
    fn channels(&self, port: Port) -> (&Word, &Word) { (&self.transmit_channels[port.index()], &self.receive_channels[port.index()]) }
    fn descriptor(&self, port: Port) -> Option<&'static Descriptor> { DESCRIPTORS.get(self.descriptors[port.index()].get() as usize)?.as_ref() }

    pub(crate) fn exchange(&self, platform: &mut impl Exchanges, handle: u32, buffers: Buffers, end: End) -> Result<(), Error> {
        let port = self.usable(handle)?;
        if !self.descriptor(port).is_some_and(|descriptor| descriptor.dma) { return Err(Error::Argument); }
        ready(platform, port);
        let started = self.start_channels(platform, port, buffers, end);
        if started != DmaStatus::OK {
            let (transmit, receive) = self.channels(port);
            platform.dma_close(transmit);
            platform.dma_close(receive);
        }
        update_masked(platform, port, BEFORE_ENABLE, Register::Control, 0, ENABLE);
        if started == DmaStatus::OK { Ok(()) } else { Err(Error::Kernel) }
    }

    fn start_channels(&self, platform: &mut impl Exchanges, port: Port, buffers: Buffers, end: End) -> DmaStatus {
        let (transmit, receive) = self.channels(port);
        self.transmit.source.set(buffers.sent);
        self.receive.destination.set(buffers.received);
        for transfer in [&self.transmit, &self.receive] { transfer.unwritten[0].set(buffers.bytes); }
        for (channel, transfer) in [(transmit, &self.transmit), (receive, &self.receive)] {
            let status = platform.dma_program(channel, transfer);
            if status != DmaStatus::OK { return status; }
        }
        self.completions[port.index()].set(end.0);
        let status = platform.dma_start(DmaKind::Transmit, transmit);
        if status != DmaStatus::OK { return status; }
        let status = platform.dma_start(DmaKind::Receive, receive);
        if status != DmaStatus::OK { platform.dma_stop(transmit); }
        status
    }

    /// What the caller of [`Table::exchange`] wants called now.
    pub(crate) fn end_exchange(&self, platform: &mut impl Exchanges) -> Option<End> {
        let port = super::DMA_PORT;
        for interrupt in END_INTERRUPTS { update_masked(platform, port, BEFORE_UPDATE, Register::Interrupts, interrupt, 0); }
        let (transmit, receive) = self.channels(port);
        platform.dma_finish(receive);
        platform.dma_finish(transmit);
        let completion = &self.completions[port.index()];
        let end = End(completion.get());
        if end == End(0) { return None; }
        completion.set(0);
        Some(end)
    }
}

#[inline(never)]
fn ready(platform: &mut impl Exchanges, port: Port) {
    if platform.read(port, Register::Control) & ENABLE != 0 { update_masked(platform, port, BEFORE_UPDATE, Register::Control, ENABLE, 0); }
    platform.pause(BEFORE_ACKNOWLEDGE);
    update(platform, port, Register::Fifo, 0xffff, ACKNOWLEDGE.into_iter().fold(0, |all, flag| all | flag));
    update_masked(platform, port, BEFORE_UPDATE, Register::DmaRequests, 0x700, 0x400);
    update_masked(platform, port, BEFORE_UPDATE, Register::DmaRequests, 7, 0);
    for interrupt in END_INTERRUPTS { update_masked(platform, port, BEFORE_UPDATE, Register::Interrupts, 0, interrupt); }
}
