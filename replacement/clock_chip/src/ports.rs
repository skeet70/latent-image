//! The pads' functions at the start, and their release with the power hold at the end.

/// Four configuration bytes a port, its register's highest first. Stock's table `0x7a2304` lists them in this order.
const FUNCTIONS: u32 = 0x9b00;
const PORTS: u32 = 18;
/// Stock leaves the last two alone.
const RELEASED_PORTS: u32 = 16;

const LATCHES: u32 = 0xfff8_9000;
const FUNCTION: u32 = 0x1c;
/// The upper half selects the pins a store changes.
const ALL_LOW: u32 = 0xffff_0000;
/// In stock's order, the output last.
const RELEASE: [(u32, u32); 6] = [(0x18, 0), (0x0c, ALL_LOW), (0x10, ALL_LOW), (0x08, ALL_LOW), (0x04, ALL_LOW), (0x00, ALL_LOW)];

const POWER: u32 = 0xfff8_8084;
const HOLD: u32 = 1 << 0;

pub trait Board {
    fn configuration(&mut self, item: u32) -> u8;
    fn write(&mut self, address: u32, value: u32);
    /// Clears the bits with core 0's interrupts masked.
    fn clear(&mut self, address: u32, bits: u32);
}

const fn port(number: u32) -> u32 {
    LATCHES + 0x40 * number
}

/// Stock `0x656788`.
pub fn configure(board: &mut impl Board) {
    for number in 0..PORTS {
        let functions = (0..4).fold(0, |word, byte| word << 8 | u32::from(board.configuration(FUNCTIONS + 4 * number + byte)));
        board.write(port(number) + FUNCTION, functions);
    }
}

/// Stock `0x6568ec`. The camera loses its power after it.
pub fn release(board: &mut impl Board) {
    for number in 0..RELEASED_PORTS {
        for (offset, value) in RELEASE {
            board.write(port(number) + offset, value);
        }
    }
    board.clear(POWER, HOLD);
}
