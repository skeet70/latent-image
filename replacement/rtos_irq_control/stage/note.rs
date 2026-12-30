//! The in-place entries' counts and `LAST`, in the loader's `xm1_trace_wire::interrupt_progress` block.

use crate::irq::{layout::GuestAddress, Backend};
use crate::{bank, read, write, Cpu};
pub use xm1_trace_wire::interrupt_progress::{self as page, Operation};

/// `LAST`'s line when no line is active.
pub const NO_LINE: u32 = 0xff;

#[derive(Clone, Copy)]
pub struct Block(u32);

impl Block {
    #[cfg(feature = "domain-a")]
    pub const OWN: Self = Self(page::ALIAS | page::BLOCKS[0]);
    #[cfg(feature = "domain-b")]
    pub const OWN: Self = Self(page::ALIAS | (xm1_trace_wire::domain_b_progress::INTERRUPT + page::BLOCKS[1] - page::BASE));

    #[inline(always)]
    pub fn read(self, offset: u32) -> u32 {
        read(GuestAddress(self.0 + offset))
    }

    #[inline(always)]
    pub fn write(self, offset: u32, value: u32) {
        write(GuestAddress(self.0 + offset), value);
    }

    #[inline(always)]
    pub fn count(self, offset: u32) {
        self.write(offset, self.read(offset).wrapping_add(1));
    }

    #[inline(always)]
    pub fn last(self, operation: Operation, detail: u32) {
        self.write(page::LAST, (operation as u32) << page::LAST_OPERATION_SHIFT | detail);
    }

    /// A call that takes `line`: its count and `LAST`.
    #[inline(always)]
    pub fn call(self, counter: u32, operation: Operation, line: u32) {
        self.count(counter);
        self.last(operation, line & 0xff);
    }
}

/// `+0x160`: the packet's words `+4..+0x14` in configure's order, its `+4` word zero; a null packet resets the line.
#[inline(always)]
pub fn define(line: u32, packet: u32) -> i32 {
    let saved = Cpu.mask_irq_fiq();
    Block::OWN.call(page::DEFINES, Operation::Define, line);
    let line = (line & 0xffff) as i32;
    let result = if packet == 0 {
        bank::irq_reset(line);
        0
    } else {
        let word = |offset| read(GuestAddress(packet + offset));
        let descriptor = [word(0x04), 0, word(0x08), word(0x0c), word(0x10)];
        if bank::irq_configure(line, descriptor.as_ptr() as u32) == 0 { 0 } else { -17 }
    };
    Cpu.restore_irq_fiq(saved);
    result
}
