//! The serial driver's entries as a link to a chip kept in memory, in the machine and for the owned side.

use stock_compare::{DeviceWrite, Stock};
use xm1_clock_chip::chip::{Link, Part, Silent};

/// No device of the camera: what the link is asked for is stored here.
pub const LOG: u32 = 0xfff7_0000;
const OPENED: u32 = LOG + 0x10;
const CLOSED: u32 = LOG + 0x20;
const STARTED: u32 = LOG + 0x30;
const STOPPED: u32 = LOG + 0x40;
const SENT: u32 = LOG + 0x50;

/// Free memory: the chip's 128 registers, the last answer, and 1 while the chip answers.
const REGISTERS: u32 = 0x7001_2000;
const RECEIVED: u32 = 0x7001_2080;
const ANSWERS: u32 = 0x7001_2084;

const HANDLE: u32 = 1;
const DELAY: u32 = 1;

const RETURN: u32 = 0xe12f_ff1e;
const NO_ERROR: u32 = 0xe3a0_0000;

pub fn prepare(stock: &mut Stock) {
    stock.add_devices(LOG);
    // ldr r3, [pc, #20]; str r0, [r3]; str r1, [r3, #4]; mov r3, #1; str r3, [r2]
    stock.write_words(0x0064_a65c, &[0xe59f_3014, 0xe583_0000, 0xe583_1004, 0xe3a0_3001, 0xe582_3000, NO_ERROR, RETURN, OPENED]);
    for (entry, log) in [(0x0064_bd1c, CLOSED), (0x0064_c1cc, STOPPED)] {
        // ldr r3, [pc, #8]; str r0, [r3]
        stock.write_words(entry, &[0xe59f_3008, 0xe583_0000, NO_ERROR, RETURN, log]);
    }
    // ldr r3, [pc, #12]; str r0, [r3]; str r1, [r3, #4]
    stock.write_words(0x0064_bf40, &[0xe59f_300c, 0xe583_0000, 0xe583_1004, NO_ERROR, RETURN, STARTED]);
    // ldr r3, [pc, #44]; str r1, [r3]; lsr r2, r1, #8; and r2, r2, #127; ldr r3, [pc, #32]; add r3, r3, r2
    // tst r1, #0x8000; strbne r1, [r3]; ldrb r2, [r3]; ldr r3, [pc, #16]; str r2, [r3]
    stock.write_words(
        0x0064_c4e0,
        &[
            0xe59f_302c, 0xe583_1000, 0xe1a0_2421, 0xe202_207f, 0xe59f_3020, 0xe083_3002, 0xe311_0902, 0x15c3_1000, 0xe5d3_2000, 0xe59f_3010, 0xe583_2000,
            NO_ERROR, RETURN, SENT, REGISTERS, RECEIVED,
        ],
    );
    // ldr r3, [pc, #12]; ldr r3, [r3]; strh r3, [r1]
    stock.write_words(0x0064_d1f0, &[0xe59f_300c, 0xe593_3000, 0xe1c1_30b0, NO_ERROR, RETURN, RECEIVED]);
    // ldr r3, [pc, #20]; ldr r3, [r3]; str r3, [r1]; str r3, [r1, #4]; str r3, [r1, #12]
    stock.write_words(0x0064_d29c, &[0xe59f_3014, 0xe593_3000, 0xe581_3000, 0xe581_3004, 0xe581_300c, NO_ERROR, RETURN, ANSWERS]);
    answer(stock, true);
}

pub fn answer(stock: &Stock, answers: bool) {
    stock.write_words(ANSWERS, &[answers.into()]);
}

pub fn set_registers(stock: &Stock, registers: &[u8; 128]) {
    stock.write(REGISTERS, registers);
}

pub fn registers(stock: &Stock) -> Vec<u32> {
    stock.words(REGISTERS, 32)
}

/// The same chip and log for owned code outside the machine.
pub struct Bench {
    pub registers: [u8; 128],
    pub log: Vec<DeviceWrite>,
}

impl Bench {
    fn note(&mut self, address: u32, value: u32) {
        self.log.push(DeviceWrite { address, value });
    }
}

impl Link for Bench {
    fn open(&mut self, part: Part) -> Result<(), Silent> {
        let (descriptor, mode) = match part {
            Part::Clock => (9, 2),
            Part::Sound => (0, 0),
        };
        self.note(OPENED, descriptor);
        self.note(OPENED + 4, mode);
        Ok(())
    }

    fn transfer(&mut self, command: u16) -> Result<u8, Silent> {
        self.note(STARTED, HANDLE);
        self.note(STARTED + 4, DELAY);
        self.note(SENT, command.into());
        let register = &mut self.registers[usize::from(command >> 8 & 0x7f)];
        if command & 0x8000 != 0 {
            *register = command as u8;
        }
        let received = *register;
        self.note(STOPPED, HANDLE);
        Ok(received)
    }

    fn close(&mut self) {
        self.note(CLOSED, HANDLE);
    }
}
