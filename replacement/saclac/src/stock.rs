//! The stock boundary: the only module with guest addresses and stock memory layouts.

use crate::engine::{
    dispatch_raw, CellIndex, CellSource, Machine, MachineTable, Ports, Row, State, StockCodeWord,
    TableBase, Tables, WordIndex, WordSource,
};

const CELL_TABLES: u32 = 0xf12f70;
const ACTION_TABLES: u32 = 0xf133ec;
const SECOND_TABLES: u32 = 0xf12074;
const STATE_COUNTS: u32 = 0xf1158c;
const ROWS: u32 = 0x169d468;
const STATES: u32 = 0x169d4b4;
const TRACE: u32 = 0xf46c38;
#[cfg(xm1_c1)]
use xm1_saclac_root::{AttachedLens, ATTACHED_LENS};

#[derive(Clone, Copy)]
struct StockAddress(u32);

const RECEIVE: StockAddress = StockAddress(0x169d374);
const RECEIVE_PAYLOAD: StockAddress = StockAddress(0x169d380);
const COMMAND_FLAGS: StockAddress = StockAddress(0x169cf24);
const FAULT: u32 = 0xf46c20;

/// The cyclic wake post 0x3b4b.
#[cfg(any(saclac_wrong_driver_playback, xm1_c1))]
const CYCLIC_WAKE: u32 = 0x4b;
/// Above the 81 receives the boot leaves and below the playback window's 143.
#[cfg(saclac_wrong_driver_playback)]
const PLAYBACK_AFTER: u32 = 110;
#[cfg(saclac_wrong_driver_playback)]
static mut RECEIVED: u32 = 0;

#[cfg(not(xm1_c1))]
#[used]
#[no_mangle]
#[link_section = ".rodata.XM1_REQUIRES_LENS_SAFETY_CONTRACT"]
pub static XM1_REQUIRES_LENS_SAFETY_CONTRACT: u32 = 1;

/// 1 in a Root that sends nothing towards an attached lens; the stager marks its image `lens_absent_only`.
#[cfg(xm1_c1)]
#[used]
#[no_mangle]
#[link_section = ".rodata.XM1_LENS_ABSENT_ONLY"]
pub static XM1_LENS_ABSENT_ONLY: u32 = matches!(ATTACHED_LENS, AttachedLens::Refused) as u32;

/// 1 in a Root that drives an attached lens; its image needs the lens tasks that clamp and time every drive.
#[cfg(xm1_c1)]
#[used]
#[no_mangle]
#[link_section = ".rodata.XM1_LENS_BY_LAYER"]
pub static XM1_LENS_BY_LAYER: u32 = matches!(ATTACHED_LENS, AttachedLens::WithoutPhoto) as u32;

#[cfg(target_arch = "arm")]
#[used]
#[no_mangle]
pub static XM1_KERNEL_BOUNDARY: xm1_kernel::slot_table::Boundary<7, 26> =
    xm1_kernel::slot_table::FULL_BOUNDARY;

struct DriverPorts;

impl crate::driver::Ports for DriverPorts {
    fn event(&self, operation: u16) -> crate::driver::Event {
        crate::driver::Event::new(u32::from(operation).wrapping_sub(0x3b00))
    }

    fn command_capacity(&self, event: crate::driver::Event) -> Option<crate::driver::PayloadLimit> {
        xm1_saclac_interface::stock::PARAMETER_BLOCKS.get(event.code() as usize).map(|block| crate::driver::PayloadLimit::new(block.capacity))
    }

    fn stage(&mut self, header: xm1_kernel::Header, payload: &[u8]) {
        unsafe {
            core::ptr::write_volatile(RECEIVE.0 as *mut u16, header.operation);
            core::ptr::write_volatile((RECEIVE.0 + 2) as *mut u8, header.sender);
            core::ptr::write_volatile((RECEIVE.0 + 3) as *mut u8, header.destination);
            core::ptr::write_volatile((RECEIVE.0 + 4) as *mut u32, payload.len() as u32);
            core::ptr::write_volatile((RECEIVE.0 + 8) as *mut u32, RECEIVE_PAYLOAD.0);
            #[cfg(xm1_root_placed)]
            {
                // `root_image/soak.S` describes the record.
                extern "C" { static mut XM1_ROOT_RECORD: [u32; 8]; }
                let staged = &raw mut XM1_ROOT_RECORD as *mut u32;
                core::ptr::write_volatile(staged, core::ptr::read_volatile(staged).wrapping_add(1));
            }
            core::ptr::copy_nonoverlapping(payload.as_ptr(), RECEIVE_PAYLOAD.0 as *mut u8, payload.len());
        }
    }

    fn dispatch(&mut self, event: crate::driver::Event) {
        #[cfg(saclac_wrong_driver_store)]
        unsafe {
            core::ptr::write_volatile((COMMAND_FLAGS.0 + event.code()) as *mut u8, 1);
        }
        let block = xm1_saclac_interface::stock::PARAMETER_BLOCKS.get(event.code() as usize);
        if let Some(block) = block {
            let length = read_word(RECEIVE.0 + 4) as usize;
            unsafe {
                core::ptr::copy_nonoverlapping(RECEIVE_PAYLOAD.0 as *const u8, block.address as *mut u8, length);
                #[cfg(not(saclac_wrong_driver_store))]
                core::ptr::write_volatile((COMMAND_FLAGS.0 + event.code()) as *mut u8, 1);
            }
        }
        // The playback control: the cyclic wake is not routed after PLAYBACK_AFTER dispatches.
        #[cfg(saclac_wrong_driver_playback)]
        {
            let received = unsafe {
                RECEIVED = RECEIVED.wrapping_add(1);
                RECEIVED
            };
            if received > PLAYBACK_AFTER && event.code() == CYCLIC_WAKE {
                return;
            }
        }
        #[cfg(any(xm1_c1_panic_task, xm1_c1_fault_control))]
        if event.code() == CYCLIC_WAKE && crate::c1::xm1_trace_read_clock() >= crate::c1::TERMINAL_EVENT_TICK { terminal_event(); }
        #[cfg(xm1_c1)] if event.code() == CYCLIC_WAKE { xm1_trace::refresh_stack_marks(); } xm1_saclac_router(event.code(), u32::MAX);
    }

    fn fault(&mut self) { call3(FAULT, 0, 0, 0); }
}

/// The task-panic control (`-c1-panic-task`, never shipped): Root's task panics on its first cyclic
/// wake at or after `TERMINAL_EVENT_TICK`, through the bank's panic handler (panic record, then spin).
#[cfg(xm1_c1_panic_task)]
fn terminal_event() -> ! { panic!("C1 terminal-event control: task panic") }

/// The CPU-fault control (`-c1-fault`, never shipped): Root's task takes a prefetch abort on its first
/// cyclic wake at or after `TERMINAL_EVENT_TICK`. The emulator stops on an undefined instruction
/// and raises no alignment fault, and the stagers' walkers refuse `udf`, `bkpt`, `svc` and
/// coprocessor 6, so this enters the abort the way the core does: IFSR = 2 (debug event) and IFAR
/// = the instruction after the entry, Abort mode with the task's CPSR in SPSR and that address + 4
/// in LR, then image 4's prefetch-abort handler `0x61c73c` (vector slot 0x2c). Stock's handler,
/// its dispatcher with C1's exception hook and stock's report run unchanged, and the resume gate
/// `g_exception_resume` 0x4004f10c stays clear, so the dispatcher takes stock's terminal path.
#[cfg(xm1_c1_fault_control)]
fn terminal_event() {
    // SAFETY: deliberately faulting; with the resume gate clear the dispatcher never returns here.
    unsafe {
        core::arch::asm!(
            "mov r0, #2",
            "mcr p15, 0, r0, c5, c0, 1",
            "adr r1, 2f",
            "mcr p15, 0, r1, c6, c0, 2",
            "mrs r0, cpsr",
            "mov r2, #0xd7",
            "msr cpsr_c, r2",
            "msr spsr_fsxc, r0",
            "add lr, r1, #4",
            "ldr pc, 1f",
            "1: .word 0x0061c73c",
            "2:",
            out("r0") _, out("r1") _, out("r2") _, out("lr") _,
        )
    };
}

#[cfg(target_arch = "arm")]
#[no_mangle]
pub extern "C" fn xm1_saclac_driver() -> ! {
    // The SD route delivers BSS as zeros in the RAM image; `prepare` cleans and invalidates core
    // 0's lines over XM1_TRACE before the first record, so a later clean writes none of them back
    // over records or stub counts.
    #[cfg(xm1_c1)]
    { xm1_trace::prepare(); xm1_trace::install_exception_hooks(); }
    #[cfg(xm1_c1)]
    xm1_trace::milestone(xm1_trace::milestone::BANK_ENTRY, 0);
    for machine in 0..37 { write_half(STATES + machine * 2, 0); }
    let kernel = xm1_kernel::Kernel::new(xm1_kernel::SlotTable);
    let queue = xm1_kernel::MessageQueue::stock(xm1_kernel::QueueId::new(43).unwrap());
    loop {
        if let Some(caller) = kernel.task() {
            crate::driver::run(queue, &caller, &mut DriverPorts);
        }
        call3(FAULT, 0, 0, 0);
    }
}

fn read_word(address: u32) -> u32 {
    unsafe { core::ptr::read_volatile(address as *const u32) }
}

fn read_word_indexed(base: u32, index: u32) -> u32 {
    unsafe { core::ptr::read_volatile((base as *const u32).add(index as usize)) }
}

fn read_half(address: u32) -> u16 {
    unsafe { core::ptr::read_volatile(address as *const u16) }
}

fn write_half(address: u32, value: u16) {
    unsafe { core::ptr::write_volatile(address as *mut u16, value) }
}

fn call3(word: u32, a: u32, b: u32, c: u32) -> i32 {
    let entry: extern "C" fn(u32, u32, u32) -> i32 =
        unsafe { core::mem::transmute(word as usize as *const ()) };
    #[cfg(xm1_c1)]
    return crate::c1::traced(crate::c1::SACLAC_CALL3, word, || entry(a, b, c) as u32) as i32;
    entry(a, b, c)
}

fn entry(values: &[u16; 37], machine: Machine) -> u16 {
    values.get(machine.index() as usize).copied().unwrap_or(0)
}

/// Machine 0's event-to-row map, from the compare chain at 0xefcb88..0xefd2f8.
#[no_mangle]
#[used]
pub static SACLAC_ROW_MAP: [u16; 61] = [
    0, 1, 4, 5, 2, 3, 19, 20, 23, 24, 25, 26, 21, 16, 27, 28, 29, 30, 31, 32, 33, 34, 35, 6, 7,
    8, 9, 37, 10, 12, 11, 13, 14, 15, 18, 17, 38, 39, 42, 41, 22, 43, 44, 36, 45, 46, 47, 47, 47,
    47, 47, 47, 47, 47, 47, 47, 47, 47, 47, 47, 40,
];

/// Each machine's row count, from its cell table's bytes and state count.
#[no_mangle]
#[used]
pub static SACLAC_ROW_COUNTS: [u16; 37] = [
    48, 20, 9, 15, 5, 4, 8, 7, 28, 12, 6, 21, 51, 20, 6, 4, 7, 28, 8, 7, 3, 4, 13, 9, 8, 2, 52,
    9, 14, 6, 6, 6, 8, 4, 9, 6, 5,
];

/// Each machine's cell count, from its cell table's bytes.
#[no_mangle]
#[used]
pub static SACLAC_CELL_COUNTS: [u16; 37] = [
    528, 280, 54, 150, 15, 24, 24, 63, 84, 72, 42, 651, 1275, 120, 24, 16, 21, 504, 48, 49, 9, 8,
    104, 180, 40, 8, 676, 99, 252, 24, 24, 66, 56, 28, 144, 12, 20,
];

/// Each machine's action-table word count, from its table's bytes.
#[no_mangle]
#[used]
pub static SACLAC_ACTION_COUNTS: [u16; 37] = [
    46, 26, 13, 35, 8, 12, 11, 15, 45, 24, 12, 57, 95, 25, 13, 9, 14, 49, 17, 13, 8, 7, 33, 43,
    16, 8, 55, 24, 33, 13, 13, 14, 19, 16, 27, 11, 8,
];

/// Each machine's second-table word count, from its table's bytes.
#[no_mangle]
#[used]
pub static SACLAC_SECOND_COUNTS: [u16; 37] = [
    2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2,
    2, 2, 2, 2, 2, 2, 2,
];

struct RawCells {
    base: *const u8,
}

impl CellSource for RawCells {
    fn action(&self, index: CellIndex) -> u8 {
        unsafe { core::ptr::read_volatile(self.base.wrapping_add(index.get() as usize * 2)) }
    }

    fn next(&self, index: CellIndex) -> i8 {
        let raw = unsafe {
            core::ptr::read_volatile(self.base.wrapping_add(index.get() as usize * 2 + 1))
        };
        raw as i8
    }
}

struct RawWords {
    base: *const u32,
}

impl WordSource for RawWords {
    fn base(&self) -> TableBase {
        TableBase::new(self.base as u32)
    }

    fn word(&self, index: WordIndex) -> u32 {
        unsafe { core::ptr::read_volatile(self.base.wrapping_add(index.get() as usize)) }
    }
}

struct StockTables;

impl Tables for StockTables {
    type Cells = RawCells;
    type Words = RawWords;

    fn machine(&self, id: Machine) -> Option<MachineTable<RawCells, RawWords>> {
        let cells = read_word_indexed(CELL_TABLES, id.index());
        if cells == 0 {
            return None;
        }
        let actions = read_word(ACTION_TABLES + id.index() * 4);
        let seconds = read_word(SECOND_TABLES + id.index() * 4);
        let state_count = read_half(STATE_COUNTS + id.index() * 2);
        Some(MachineTable {
            cells: RawCells {
                base: cells as *const u8,
            },
            actions: RawWords {
                base: actions as *const u32,
            },
            seconds: RawWords {
                base: seconds as *const u32,
            },
            state_count,
            row_count: entry(&SACLAC_ROW_COUNTS, id),
            cell_count: entry(&SACLAC_CELL_COUNTS, id),
            action_count: u32::from(entry(&SACLAC_ACTION_COUNTS, id)),
            second_count: u32::from(entry(&SACLAC_SECOND_COUNTS, id)),
        })
    }
}

struct StockPorts;

impl Ports for StockPorts {
    fn row(&self, id: Machine) -> u16 {
        read_half(ROWS + id.index() * 2)
    }

    fn state(&self, id: Machine) -> u16 {
        read_half(STATES + id.index() * 2)
    }

    fn set_row(&mut self, id: Machine, row: u16) {
        write_half(ROWS + id.index() * 2, row)
    }

    fn set_state(&mut self, id: Machine, state: u16) {
        write_half(STATES + id.index() * 2, state)
    }

    fn trace(&mut self, id: Machine, state: State, row: Row) {
        call3(TRACE, id.index(), state.get() as u32, row.get() as u32);
    }

    fn enter(&mut self, word: StockCodeWord, table: TableBase, a1: u32, a2: u32) -> i32 {
        enter_word(a1, a2, table.get(), word.get())
    }
}

/// A stock code word called with four words: the callee sees the table base in r2 and the word in r3.
#[cfg(not(saclac_wrong_r3))]
#[inline(always)]
fn enter_word(a1: u32, a2: u32, table: u32, word: u32) -> i32 {
    let entry: extern "C" fn(u32, u32, u32, u32) -> i32 =
        unsafe { core::mem::transmute(word as usize as *const ()) };
    // Records only where the dispatcher runs a machine's action or second word.
    #[cfg(xm1_c1)]
    return crate::c1::traced(crate::c1::SACLAC_ENTER_WORD, word, || entry(a1, a2, table, word) as u32) as i32;
    entry(a1, a2, table, word)
}

/// The comparison's wrong variant: r3 carries the table base.
#[cfg(saclac_wrong_r3)]
#[inline(always)]
fn enter_word(a1: u32, a2: u32, table: u32, word: u32) -> i32 {
    let entry: extern "C" fn(u32, u32, u32, u32) -> i32 =
        unsafe { core::mem::transmute(word as usize as *const ()) };
    entry(a1, a2, table, table)
}

/// The dispatcher entry retained stock callers enter at 0xefca6c.
#[no_mangle]
pub extern "C" fn xm1_saclac_dispatch(machine: u32, a1: u32, a2: u32) -> i32 {
    dispatch_raw(&StockTables, &mut StockPorts, machine, a1, a2)
}

/// Machine 0's router entry retained stock callers enter at 0xefcb88.
#[no_mangle]
pub extern "C" fn xm1_saclac_router(event: u32, _record: u32) -> i32 {
    #[cfg(target_arch = "arm")]
    {
        let length = read_word(RECEIVE.0 + 4) as usize;
        let parameters = unsafe { core::slice::from_raw_parts(RECEIVE_PAYLOAD.0 as *const u8, length) };
        #[cfg(not(xm1_c1))]
        let marker = &XM1_REQUIRES_LENS_SAFETY_CONTRACT;
        #[cfg(xm1_c1)]
        let marker = match ATTACHED_LENS { AttachedLens::Refused => &XM1_LENS_ABSENT_ONLY, AttachedLens::WithoutPhoto => &XM1_LENS_BY_LAYER };
        xm1_saclac_root::stock::composition::dispatch(event, parameters, marker)
    }
    #[cfg(not(target_arch = "arm"))]
    { let _ = event; panic!("native saclac router requires ARM"); }
}
