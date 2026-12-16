//! Image5 BSS clear and cache publication follow the load, as in the CPU path at `0x6a9810`.

use crate::nand::dma_read::{Deadline, Instant};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Bss {
    pub base: u32,
    pub bytes: u32,
}

pub trait FillPorts {
    fn zero(&mut self, range: Bss);
    fn publish(&mut self);
}

#[derive(Debug, Eq, PartialEq)]
pub struct ClearExpired;

const CHUNK_BYTES: u32 = 32 * 1024;

pub fn clear(bss: Bss, ports: &mut impl FillPorts, deadline: Deadline, mut now: impl FnMut() -> Instant) -> Result<(), ClearExpired> {
    let mut offset = 0;
    while offset < bss.bytes {
        if now() >= deadline.instant() { return Err(ClearExpired); }
        let bytes = (bss.bytes - offset).min(CHUNK_BYTES);
        ports.zero(Bss { base: bss.base + offset, bytes });
        offset += bytes;
    }
    if now() >= deadline.instant() { return Err(ClearExpired); }
    ports.publish();
    if now() >= deadline.instant() { return Err(ClearExpired); }
    Ok(())
}
