#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Port {
    Zero = 0,
    One = 1,
    Two = 2,
    Three = 3,
}
impl Port {
    pub(crate) const ALL: [Self; 4] = [Self::Zero, Self::One, Self::Two, Self::Three];
    pub(crate) const fn index(self) -> usize { self as usize }
}

/// A chip select, low while its port is started: one bit of a write-masked output latch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Select {
    pub(crate) bank: u8,
    pub(crate) bit: u8,
}

/// Control bit 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Width {
    Byte = 0,
    Halfword = 1,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct Descriptor {
    pub(crate) port: Port,
    pub(crate) select: Option<Select>,
    /// Control bit 4.
    pub(crate) phase: bool,
    pub(crate) width: Width,
    pub(crate) divider: u16,
    /// Clock bits 16 and 17, equal in every row.
    pub(crate) clock_flags: bool,
    pub(crate) dma: bool,
}

const fn row(port: Port, width: Width, divider: u16) -> Descriptor {
    Descriptor { port, select: None, phase: false, width, divider, clock_flags: false, dma: false }
}
const LCD: Select = Select { bank: 11, bit: 3 };
const FLASH: Select = Select { bank: 11, bit: 2 };
const POWER: Select = Select { bank: 12, bit: 3 };

/// The one port whose devices use DMA.
pub(crate) const DMA_PORT: Port = Port::Two;
const _: () = {
    let mut number = 0;
    while number < DESCRIPTORS.len() {
        if let Some(descriptor) = &DESCRIPTORS[number] { assert!(!descriptor.dma || descriptor.port as u8 == DMA_PORT as u8); }
        number += 1;
    }
};

/// Stock's table at `0x7c884c`, by the number callers open. `None` where the row names port 4, which does not exist.
pub(crate) const DESCRIPTORS: [Option<Descriptor>; 14] = [
    Some(Descriptor { select: Some(POWER), clock_flags: true, ..row(Port::One, Width::Halfword, 2) }),
    Some(Descriptor { select: Some(LCD), ..row(Port::One, Width::Halfword, 3) }),
    None,
    Some(Descriptor { phase: true, ..row(Port::Zero, Width::Halfword, 1) }),
    Some(Descriptor { clock_flags: true, ..row(Port::Two, Width::Halfword, 1) }),
    None,
    None,
    None,
    None,
    Some(Descriptor { select: Some(POWER), ..row(Port::One, Width::Halfword, 3) }),
    Some(Descriptor { select: Some(FLASH), ..row(Port::Zero, Width::Byte, 0x18) }),
    Some(row(Port::Three, Width::Halfword, 3)),
    Some(Descriptor { phase: true, ..row(Port::Three, Width::Byte, 3) }),
    Some(Descriptor { dma: true, ..row(Port::Two, Width::Byte, 4) }),
];
