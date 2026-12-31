/// Which part a pin feeds is inferred from stock's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pin { port: u8, bit: u8 }
impl Pin {
    /// The first supply, on first and off last.
    pub const MAIN: Self = Self { port: 5, bit: 7 };
    pub const SECOND: Self = Self { port: 4, bit: 0 };
    /// Low holds the sensor in reset.
    pub const RESET: Self = Self { port: 5, bit: 1 };
    /// The sensor's clocks, which the image unit drives while the sensor is on.
    pub const CLOCKS: [Self; 2] = [Self { port: 5, bit: 10 }, Self { port: 5, bit: 8 }];
    /// The command link, which the readout control gives to the image unit.
    pub const LINK: [Self; 4] = [Self { port: 5, bit: 0 }, Self { port: 5, bit: 2 }, Self { port: 5, bit: 4 }, Self { port: 5, bit: 6 }];
    /// High from the boot record on, low from the first switch-on. What it does is not known.
    pub const UNKNOWN: Self = Self { port: 15, bit: 3 };

    const fn register(self, offset: u32) -> u32 { 0xfff8_9000 + 0x40 * self.port as u32 + offset }
    /// Its place in the port's inputs, and whether `inputs` has it high.
    pub const fn input(self) -> u32 { self.register(0x14) }
    pub const fn reads_high(self, inputs: u32) -> bool { inputs >> self.bit & 1 == 1 }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner { Port = 0, ImageUnit = 1 }

/// A store to a port, whose upper half selects the bits it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Store { pub address: u32, pub value: u32 }
impl Pin {
    pub const fn drive(self, high: bool) -> Store { Store { address: self.register(0), value: 1 << (16 + self.bit) | (high as u32) << self.bit } }
    pub const fn give_to(self, owner: Owner) -> Store {
        let (offset, shift) = if self.bit < 8 { (0x0c, 2 * self.bit) } else { (0x10, 2 * (self.bit - 8)) };
        Store { address: self.register(offset), value: 3 << (16 + shift) | (owner as u32) << shift }
    }
}
