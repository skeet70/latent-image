#![cfg_attr(not(test), no_std)]
#![deny(unsafe_op_in_unsafe_fn)]

//! C1's persistence lock: owned refusers for every stock entry that programs or erases the NAND or
//! writes the power IC's backup registers. The C1 stager publishes `b xm1_c1_guard_<name>` over
//! each entry's first word (`replacement/saclac` `guardEntries`), so a stock caller reaches the
//! refuser instead of the writer. The refuser writes nothing to the device, performs the output
//! stores the stock function performs on its failure path, returns that function's own failure
//! status, and records the refusal: `RetainedEnter` (entry, caller LR) and `PersistRefused` (`op`,
//! kind 0xf, bank = the guard's layer, length; offset), both at the guard's site.
//!
//! Layers: the NAND driver's write and erase request entries, the five named writers (firmware,
//! raw erase/program, adjustment-area commit), the five NAND command issuers (the only packers of
//! program `0x80…0x10` and erase `0x60…0xd0` commands into the command register `0xfff5201c`),
//! and the backup-register writer `0x6a59b8`. Outside persistence, the same mechanism holds the
//! built-in flash's main-capacitor charger off: `flash_start_output` 0x6b5b40 is the only code that
//! turns the charger's output on (GPIO 0xfff891c0) and programs its timer resource 0x14
//! (`driver_program_timer_request` 0x650738), and the lens link stays closed: lens communication's
//! only transition into its link state, the state-1 action `0x6b8f78` that opens the link for a
//! `0x7200`, is refused. `writers.md` (C1Writers) lists the evidence per persistence entry. With the
//! `guard_issuers_only` cfg only the issuer layer is compiled: the control image that shows the
//! issuer layer alone refuses the power-off route's settings programs.

/// The persist-refused operation codes of `xm1_trace::persist`.
pub const PROGRAM: u8 = 1;
pub const ERASE: u8 = 2;
/// The operation code of a refused flash-charger start (decoded as `persist 3`).
pub const CHARGE: u8 = 3;
/// The operation code of a refused lens-link open (decoded as `persist 4`).
pub const LINK: u8 = 4;
/// Record kind of every non-record-store refusal (`writers.md`, refusal codes).
pub const RECORD_KIND: u8 = 0xf;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum Layer {
    Request = 1,
    Named = 2,
    Issuer = 3,
    Backup = 4,
    Charger = 5,
    Spi = 6,
    Lens = 7,
}

/// One guarded stock entry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Guard {
    WritePhysicalBlocks,
    ErasePhysicalBlocks,
    WriteMappedBlocks,
    EraseMappedBlocks,
    WriteMappedBlocksDefault,
    WriteMappedBytes,
    RawErase,
    RawWrite,
    TrailerErase,
    FirmwareWrite,
    ConfigurationFlushAll,
    ConfigurationFlush,
    WritePages,
    WritePagesDma,
    WriteTransfer,
    EraseBlock,
    EraseRepeated,
    BackupWrite,
    FlashStartOutput,
    FifoControl,
    LensLinkOpen,
}

/// Static facts of a guard; `status` is the stock function's own failure return.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Entry {
    pub guard: Guard,
    pub symbol: &'static str,
    pub address: u32,
    pub layer: Layer,
    pub op: u8,
    pub site: u16,
    pub status: i32,
}

const fn entry(guard: Guard, symbol: &'static str, address: u32, layer: Layer, op: u8, site: u16, status: i32) -> Entry {
    Entry { guard, symbol, address, layer, op, site, status }
}

/// `-255`: the request wrappers' and storage service's device-failure return (`mvn rN, #254`).
pub const DEVICE_FAILURE: i32 = -255;
/// `11`: the NAND issuers' return when the status byte read after the operation has bit 0 set.
pub const OPERATION_FAILED: i32 = 11;
/// `0`: `0x6a59b8`'s success return (`mov r0, #0` at 0x6a5a20), which the backup guard reports for
/// a write it accepts without performing.
pub const BACKUP_ACCEPTED: i32 = 0;
/// `0`: `flash_start_output`'s only return (`mov r0, #0` at 0x6b5cb4, every path, including its
/// duty-out-of-range path at 0x6b5b54..0x6b5b64).
pub const CHARGER_RETURN: i32 = 0;

/// `driver_write_output_word_1c` 0x64c4e0 (x70view c44204c8c1 `output_route_initialization.c`,
/// exact) ORs 0x3311 into a local it never initialises (`[r11, #-0x10]`, 0x64c554..0x64c598) and
/// stores `(FIFO_CONTROL & 0xffff0000) | local` at 0x64c5e4. An interrupt taken just before the
/// function's prologue leaves a nonzero upper half in that slot, and it reaches the SPI0 FIFO
/// control register (SpiExclusion; E-XM1-SPI0-FIFO-CONTROL-UNINITIALISED-150). The C1 trampoline
/// replaces the `orr r3, r3, r1` at 0x64c5e0. With the local's upper half zero it stores exactly
/// what stock computes. Otherwise the whole local is treated as contaminated and the store gets
/// stock's value from a clean local, which is this.
pub const fn fifo_control_value(register_high: u32) -> u32 {
    (register_high & 0xffff_0000) | FIFO_CONTROL_CLEAN_LOCAL
}

/// The bits the function ORs into its local (0x64c558..0x64c594): 1, 0x10, 0x100, 0x200, 0x1000,
/// 0x2000.
pub const FIFO_CONTROL_CLEAN_LOCAL: u32 = 0x3311;

/// Lens communication (queue 98, task 0x6b9c68) receives each message into `0x0091a548`: the
/// halfword opcode, the sender byte at `+2`, the queue byte at `+3`, the payload from `+0xc`
/// (x70view c44204c8c1 `tu_006b7a8c.c`, bytes `0x6b9c70..0x6b9c98`). `0x7200`'s first payload word
/// is the sender's completion callback (`0x6bd934` stores its first argument there; lens watch
/// passes `0x6c4a84`, the update flows 0).
pub const LENS_COM_MESSAGE: u32 = 0x0091_a548;
pub const LENS_COM_CALLBACK: u32 = LENS_COM_MESSAGE + 0xc;

/// The lens-link guard's return to lens communication's machine `0x6b9b8c` (NONMATCHING; bytes):
/// a nonzero action return is dispatched as the next event in the same state (`0x6b9c30`
/// `subs r2, r0, #0`, `bne 0x6b9bac`), so table `0x7cbe10`'s next state 2 is never applied. State
/// 1's event 5 row (`0x7cbe28`, `0x7cbe2c`) is `{0, 0}`: no action (`0x6b9c24`) and no next state
/// (`0x6b9c40` `popeq`), so the machine returns with the state words untouched and the message
/// consumed. Its history ring `0x957a1c` shows (1, 2) then (1, 5) for each refusal, never written
/// otherwise for one message (an `0x7251` shows (1, 1) then (1, 5)).
pub const LINK_REFUSED_EVENT: i32 = 5;

// The guard refuses every `0x7200` (stock's only poster `0x6bd934`; event 2 comes only from that
// opcode, jump table `0x6b7e5c`). Its producers: lens watch `0x6c31f0` (return `0x6c3570`), and
// four update flows that are not on the transport's path. `0xdbb3a4` (return `0xdbb45c`) and
// `0xdc52b8` (`0xdc53a0`) are USB-update machine 2's rows 13 and 106 (dispatcher `0xec9b50`,
// handlers `0xecdf7c`), which `0xeca4c0` selects only for queue-7 `0x1707` with payload 14
// (`0xeca6c0`) or 0xc0 (`0xecb2a4`); `storage_service_write_image` (`0xdc9db4`) is row 143, only
// for `0x1708` (`0xecb75c`). `0x1707`'s only poster `0xed1300` is called only from `0xdc7564`,
// the config `0x1a0002` function-3 callback, for a write at index 0x80; `0x1708`'s only poster
// `0xed1328` is called only from `storage_service_request_pair` `0xdc7848`, a registered storage
// update request. The transport's `read-ram` and `press-key` make no function-3 config write and
// no storage request; `commit-f7`'s 0x22 at 0x80 selects row 26 (`0xecc66c`). `0xdc85a0`
// (`0xdc86d8`) is reached from syscont machine 9's row 3 (handler `0xec34a0`, set by
// `0xec1b5c` for syscont message `0x0603`), whose only poster `0xdb5988` is called only from UI
// machine 46's action 2 (`0xc32588`, the firmware-update write start); the transport reaches none.

/// Stock-caller stack bytes a refuser uses: the trampoline's r4/r5 save before it moves to its
/// core's guard stack. `guard-check` holds every guarded entry's stock frame to at least this.
pub const CALLER_STACK_BYTES: u32 = 8;
/// Each core's guard stack, which the refusal itself runs on (the bank stack check bounds it).
pub const GUARD_STACK_BYTES: usize = 512;

pub const ENTRIES: [Entry; 21] = [
    entry(Guard::WritePhysicalBlocks, "xm1_c1_guard_write_physical_blocks", 0x006f_af5c, Layer::Request, PROGRAM, 0x0384, DEVICE_FAILURE),
    entry(Guard::ErasePhysicalBlocks, "xm1_c1_guard_erase_physical_blocks", 0x006f_b13c, Layer::Request, ERASE, 0x0385, DEVICE_FAILURE),
    entry(Guard::WriteMappedBlocks, "xm1_c1_guard_write_mapped_blocks", 0x006f_b38c, Layer::Request, PROGRAM, 0x0386, DEVICE_FAILURE),
    entry(Guard::EraseMappedBlocks, "xm1_c1_guard_erase_mapped_blocks", 0x006f_b57c, Layer::Request, ERASE, 0x0387, DEVICE_FAILURE),
    entry(Guard::WriteMappedBlocksDefault, "xm1_c1_guard_write_mapped_blocks_default", 0x006f_b644, Layer::Request, PROGRAM, 0x0388, DEVICE_FAILURE),
    entry(Guard::WriteMappedBytes, "xm1_c1_guard_write_mapped_bytes", 0x006f_b7c8, Layer::Request, PROGRAM, 0x0389, DEVICE_FAILURE),
    entry(Guard::RawErase, "xm1_c1_guard_raw_erase", 0x006a_9010, Layer::Named, ERASE, 0x038a, DEVICE_FAILURE),
    entry(Guard::RawWrite, "xm1_c1_guard_raw_write", 0x006a_9268, Layer::Named, PROGRAM, 0x038b, DEVICE_FAILURE),
    entry(Guard::TrailerErase, "xm1_c1_guard_trailer_erase", 0x006a_9aa4, Layer::Named, ERASE, 0x038c, DEVICE_FAILURE),
    entry(Guard::FirmwareWrite, "xm1_c1_guard_firmware_write", 0x006a_b4cc, Layer::Named, PROGRAM, 0x038d, DEVICE_FAILURE),
    entry(Guard::ConfigurationFlushAll, "xm1_c1_guard_configuration_flush_all", 0x0069_fea8, Layer::Named, PROGRAM, 0x038e, DEVICE_FAILURE),
    entry(Guard::ConfigurationFlush, "xm1_c1_guard_configuration_flush", 0x006a_9fdc, Layer::Named, PROGRAM, 0x038f, DEVICE_FAILURE),
    entry(Guard::WritePages, "xm1_c1_guard_write_pages", 0x006e_fbac, Layer::Issuer, PROGRAM, 0x0390, OPERATION_FAILED),
    entry(Guard::WritePagesDma, "xm1_c1_guard_write_pages_dma", 0x006f_0278, Layer::Issuer, PROGRAM, 0x0391, OPERATION_FAILED),
    entry(Guard::WriteTransfer, "xm1_c1_guard_write_transfer", 0x006f_0f6c, Layer::Issuer, PROGRAM, 0x0392, OPERATION_FAILED),
    entry(Guard::EraseBlock, "xm1_c1_guard_erase_block", 0x006f_0670, Layer::Issuer, ERASE, 0x0393, OPERATION_FAILED),
    entry(Guard::EraseRepeated, "xm1_c1_guard_erase_repeated", 0x006f_0e18, Layer::Issuer, ERASE, 0x0394, OPERATION_FAILED),
    entry(Guard::BackupWrite, "xm1_c1_guard_backup_write", 0x006a_59b8, Layer::Backup, PROGRAM, 0x0395, BACKUP_ACCEPTED),
    entry(Guard::FlashStartOutput, "xm1_c1_guard_flash_start_output", 0x006b_5b40, Layer::Charger, CHARGE, 0x0396, CHARGER_RETURN),
    entry(Guard::FifoControl, "xm1_c1_guard_fifo_control", 0x0064_c5e0, Layer::Spi, 0, 0x0397, 0),
    entry(Guard::LensLinkOpen, "xm1_c1_guard_lens_link_open", 0x006b_8f78, Layer::Lens, LINK, 0x0398, LINK_REFUSED_EVENT),
];

impl Guard {
    pub const fn index(self) -> usize {
        self as usize
    }

    pub const fn entry(self) -> Entry {
        ENTRIES[self.index()]
    }
}

/// Whether `ENTRIES[index]` is the guard published as `symbol`; the trampolines assert it.
pub const fn symbol_is(index: usize, symbol: &str) -> bool {
    if index >= ENTRIES.len() {
        return false;
    }
    let (a, b) = (ENTRIES[index].symbol.as_bytes(), symbol.as_bytes());
    if a.len() != b.len() {
        return false;
    }
    let mut i = 0;
    while i < a.len() {
        if a[i] != b[i] {
            return false;
        }
        i += 1;
    }
    ENTRIES[index].guard as usize == index
}

/// The trampoline's view of the stock call: r0-r3 as passed, the caller's LR, and the address of
/// the first stack argument (`sp` at the call).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Frame {
    pub args: [u32; 4],
    pub lr: u32,
    pub stack: u32,
}

/// Word access to guest memory: request structures, out-parameters and stock constants.
pub trait Memory {
    fn read(&self, address: u32) -> u32;
    fn write(&mut self, address: u32, value: u32);
    fn write_byte(&mut self, address: u32, value: u8);
}

/// Where refusal records go. Each guard site is budgeted (`xm1_trace::Budgeted`): every call is
/// counted, the first eight per core per boot reach the rings.
pub trait Sink {
    /// `RetainedEnter` (entry, caller LR) then `PersistRefused`, one budget slot.
    fn persist_refused_from(&mut self, site: u16, return_address: u32, target: u32, op: u8, record_kind: u8, layer: u8, offset: u32, length: u32);
    /// `RetainedEnter` (entry, caller LR) alone: a stock write a backup admission lets through.
    fn admitted(&mut self, site: u16, return_address: u32, target: u32);
    fn storage_untrusted(&mut self, site: u16, command: u32, detail: u32);
    /// `RetainedEnter` (site address, contaminated local): a masked FIFO-control store.
    fn masked(&mut self, site: u16, target: u32, local: u32);
}

/// The backup writes the guard lets stock perform, as (field key, value, mode, caller LR); every
/// other backup write is accepted without being performed: the guard reports stock's success (0),
/// leaves the device untouched and records it. Keys map to registers through table 0x7c9b54.
/// - Boot's register 0x68 = 0x00: key 0x22, mode 0, from the call at 0x69d20c in the boot callback
///   0x69d160 (bytes 0x69d200..0x69d20c); observed (C1Lens, run 20261209T183323Z, wire 0xe800).
/// - Power-off's register 0x60 = 0xf0 (power control): key 0x05, mode 0, from `power_pin_write_f0`
///   0x6a5c08's call at 0x6a5c8c; observed (C1Lens, run 20261209T181124Z-scen-c1-stock-power-off).
/// - Boot's clear of register 0x60 bit 2 (power control): key 0x07 (register 0x60, shift 2, width
///   1), value 0, mode 1, a masked write with mask 0x04 (0x6a5a28..0x6a5a98), from the two boot
///   calls C1Lens observed, returning to 0x6a5b34 and 0x69d0c0.
///
/// `//replacement/persistence_check` requires exactly these rows in this table.
#[no_mangle]
pub static XM1_C1_GUARD_BACKUP_ADMITTED: [[u32; 4]; 4] = [
    [0x22, 0x00, 0, 0x0069_d210],
    [0x05, 0xf0, 0, 0x006a_5c90],
    [0x07, 0x00, 1, 0x006a_5b34],
    [0x07, 0x00, 1, 0x0069_d0c0],
];

/// The refusal routine's answer that hands the call to stock: the backup trampoline restores the
/// caller's registers, stack and interrupt mask, replays the displaced `push {r4, r5, r11, lr}` and
/// continues at 0x6a59bc, so stock runs in the caller's context. Stock's own returns are -30 and 0.
pub const ADMIT: i32 = i32::MIN;

/// The backup guard's answer for `0x6a59b8(key, value, mode)` called from `lr`: `ADMIT` for an
/// admitted row, else stock's success without the write.
pub fn backup_decision(key: u32, value: u32, mode: u32, lr: u32) -> i32 {
    if XM1_C1_GUARD_BACKUP_ADMITTED.iter().any(|admitted| *admitted == [key, value, mode, lr]) {
        ADMIT
    } else {
        BACKUP_ACCEPTED
    }
}

/// The stock words the refusers read for what the stock function would have touched.
/// `0x7c8c6c + 0x24`: the trailer erase's block count (`0x6a9ab8`); `0x96ca50`: the configuration
/// cache pointer `0x69fea8` flushes (`0x69feb0..0x69feb8`) with length `0x420000` (`0x69febc`).
pub const TRAILER_COUNT_WORD: u32 = 0x007c_8c90;
pub const TRAILER_BLOCK: u32 = 0x125;
pub const CONFIGURATION_CACHE_WORD: u32 = 0x0096_ca50;
pub const CONFIGURATION_CACHE_BYTES: u32 = 0x0042_0000;

/// The extent the stock call names (offset, length) and the failure-path output stores.
fn extent(guard: Guard, frame: &Frame, memory: &mut dyn Memory) -> (u32, u32) {
    let [r0, r1, r2, _r3] = frame.args;
    let word = |memory: &dyn Memory, base: u32, index: u32| memory.read(base.wrapping_add(4 * index));
    match guard {
        // `nand_write_physical_blocks_request(request)`: request[0] block, [1] count; stock stores
        // the bad-block count, 0 when the driver is not entered, to request[5] on every path.
        Guard::WritePhysicalBlocks => {
            let extent = (word(memory, r0, 0), word(memory, r0, 1));
            memory.write(r0.wrapping_add(4 * 5), 0);
            extent
        }
        // `nand_erase_physical_blocks_request(request)`: likewise, the count to request[2].
        Guard::ErasePhysicalBlocks => {
            let extent = (word(memory, r0, 0), word(memory, r0, 1));
            memory.write(r0.wrapping_add(4 * 2), 0);
            extent
        }
        Guard::WriteMappedBlocks | Guard::EraseMappedBlocks | Guard::WriteMappedBlocksDefault => {
            (word(memory, r0, 0), word(memory, r0, 1))
        }
        // request[0] block, [1] byte offset in it, [2] byte count (`storage_write_bytes` fills
        // block, offset, length, buffer); the record's offset is block << 20 | byte offset.
        Guard::WriteMappedBytes => {
            let block = word(memory, r0, 0);
            let byte = word(memory, r0, 1);
            (block << 20 | (byte & 0xf_ffff), word(memory, r0, 2))
        }
        // `0x6a9010(block, count)`, `0x6a9268(block, count, buffer)`.
        Guard::RawErase | Guard::RawWrite => (r0, r1),
        // `0x6a9aa4()`: `0x6a9010(0x125, [0x7c8c90])`.
        Guard::TrailerErase => (TRAILER_BLOCK, memory.read(TRAILER_COUNT_WORD)),
        // `0x6ab4cc(selection, source, …)`: the selection (0: logical blocks [0,0x126), 1: [7,0x126)).
        Guard::FirmwareWrite => (r0, 0),
        // `0x69fea8()`: `0x6a9fdc([0x96ca50], 0x420000)`.
        Guard::ConfigurationFlushAll => (memory.read(CONFIGURATION_CACHE_WORD), CONFIGURATION_CACHE_BYTES),
        // `0x6a9fdc(cache, length)`.
        Guard::ConfigurationFlush => (r0, r1),
        // `nand_write_pages(page, count, buffer)`, `nand_write_transfer(page, sectors, …)`.
        Guard::WritePages | Guard::WriteTransfer => (r0, r1),
        // `nand_write_pages_dma(pages, rows, count, source, errors)`: stock stores `*errors = 0`
        // first; the first page of the vector and the count.
        Guard::WritePagesDma => {
            let errors = memory.read(frame.stack);
            if errors != 0 {
                memory.write_byte(errors, 0);
            }
            let first = if r0 != 0 && r2 != 0 { memory.read(r0) } else { 0 };
            (first, r2)
        }
        // `nand_erase_block(block)`, `nand_erase_repeated(row, …)`.
        Guard::EraseBlock | Guard::EraseRepeated => (r0, 1),
        // `0x6a59b8(key, value, mode)`: offset key << 8 | value (as settings_storage's 0x0380).
        Guard::BackupWrite => ((r0 & 0xff) << 8 | (r1 & 0xff), 1),
        // `flash_start_output(flash, duty)`: the flash descriptor and the requested duty percent
        // (0x1e from `flash_restart_trickle_charge`). The refusal stores nothing: the charger GPIO,
        // its timer and the driver state (0x4089ea84, 0x8e1f30) stay as they were.
        Guard::FlashStartOutput => (r0, r1),
        // `orr r3, r3, r1` at 0x64c5e0: r1 is the function's local, r3 FIFO_CONTROL's upper half.
        Guard::FifoControl => (r1, 0),
        // `0x6b8f78(event)`, entered by lens communication's machine for a received `0x7200`: the
        // sender's callback (offset) and the sender's task byte (length). The refusal stores
        // nothing: the link gate and power words 0xfff89000/0xfff89004, the link open 0x6bf380,
        // the sender's callback and the state words stay as they were.
        Guard::LensLinkOpen => (memory.read(LENS_COM_CALLBACK), memory.read(LENS_COM_MESSAGE) >> 16 & 0xff),
    }
}

/// The guarded entries in `ENTRIES` order: the one place the image holds their addresses, which
/// `//replacement/persistence_check` admits by this name.
#[no_mangle]
pub static XM1_C1_GUARD_ADDRESSES: [u32; ENTRIES.len()] = {
    let mut addresses = [0; ENTRIES.len()];
    let mut index = 0;
    while index < ENTRIES.len() {
        addresses[index] = ENTRIES[index].address;
        index += 1;
    }
    addresses
};

/// What a refusal records and returns, without the entry address.
#[derive(Clone, Copy)]
struct Refusal {
    guard: Guard,
    site: u16,
    op: u8,
    layer: u8,
    status: i32,
}

static REFUSALS: [Refusal; ENTRIES.len()] = {
    let mut refusals = [Refusal { guard: Guard::WritePages, site: 0, op: 0, layer: 0, status: 0 }; ENTRIES.len()];
    let mut index = 0;
    while index < ENTRIES.len() {
        let entry = ENTRIES[index];
        refusals[index] = Refusal { guard: entry.guard, site: entry.site, op: entry.op, layer: entry.layer as u8, status: entry.status };
        index += 1;
    }
    refusals
};

/// Refuses one call: records it and returns the stock function's failure status.
pub fn refuse(guard: Guard, frame: &Frame, memory: &mut dyn Memory, sink: &mut dyn Sink) -> i32 {
    refuse_at(guard.index(), frame, memory, sink)
}

/// The first command byte an issuer packs: program `0x80` (0x6efdb8, 0x6f0484, 0x6f1138), erase
/// `0x60` (0x6f07b0, 0x6f0e40).
pub const fn issuer_command(op: u8) -> u32 {
    if op == PROGRAM { 0x80 } else { 0x60 }
}

/// [`refuse`] by `ENTRIES` index, as the trampolines pass it. An issuer refusal also marks the
/// session's storage untrusted (`xm1_trace::storage_untrusted`): a program or erase reached the
/// device boundary past every request guard.
pub fn refuse_at(index: usize, frame: &Frame, memory: &mut dyn Memory, sink: &mut dyn Sink) -> i32 {
    // Each trampoline passes a literal its `symbol_is` assertion ties to `ENTRIES`. The clamp only
    // lets the compiler drop the bounds checks, so no panic path hangs off the 480-byte guard stack.
    let index = if index < ENTRIES.len() { index } else { ENTRIES.len() - 1 };
    let refusal = REFUSALS[index];
    // Loaded from the table at run time, so no code literal pool holds a writer entry.
    let address = core::hint::black_box(&XM1_C1_GUARD_ADDRESSES)[index];
    if refusal.guard == Guard::FifoControl {
        sink.masked(refusal.site, address, frame.args[1]);
        return fifo_control_value(frame.args[3]) as i32;
    }
    let status = if refusal.guard == Guard::BackupWrite {
        backup_decision(frame.args[0], frame.args[1], frame.args[2], frame.lr)
    } else {
        refusal.status
    };
    if status == ADMIT {
        sink.admitted(refusal.site, frame.lr, address);
        return ADMIT;
    }
    let (offset, length) = extent(refusal.guard, frame, memory);
    sink.persist_refused_from(refusal.site, frame.lr, address, refusal.op, RECORD_KIND, refusal.layer, offset, length);
    if refusal.layer == Layer::Issuer as u8 {
        sink.storage_untrusted(refusal.site, issuer_command(refusal.op), offset);
    }
    status
}

#[cfg(target_arch = "arm")]
mod target;

#[cfg(test)]
mod tests;

// `CHARGER_RETURN`: the one charger write C1 lets through is stock's stop path:
// `flash_stop_trickle_charge` 0x6b4fa8, reached on entering playback, writes the charger output pin
// off at 0xfff891c0 (0x6b4fc0/0x6b4fd0). It is in the safe direction and expected in traces. Under
// the refusal the strobe state stays at 9 (polling) for the whole session. (Kept at the end of the
// file so no panic location above moves.)
