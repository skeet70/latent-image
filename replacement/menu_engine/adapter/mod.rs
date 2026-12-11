//! The owned engine at the stock wrapper `0xbf95c8` (`entry.S`). The block and
//! the last-move pair stay the source of truth: every event decodes them, every
//! service call writes the in-progress state's changed words to them first, and
//! the transition's final state is written back before the result returns. A
//! state the composed tables cannot hold halts the unit.

#![no_std]

extern crate menu_engine;

use owned_menu::owned_menu;

#[cfg(target_arch = "arm")]
core::arch::global_asm!(include_str!("entry.S"), options(raw));

use core::ptr::{read_volatile, write_volatile};
use xm1_property_service::{
    Properties, PropertyId as ServicePropertyId, SettingsBank, ValueBits, WriteValue,
};

use crate::menu_engine::block::{
    self, decode_into, last_move_writes, mirror_word, BlockWords, RecordTable, BLOCK_ADDRESS, BLOCK_LEN,
    FIRST_DEPTH_SNAPSHOTS, LAST_MOVE_ADDRESS, ROOT_SNAPSHOT, SECOND_DEPTH_SNAPSHOTS, SNAPSHOT_LEN,
};
use crate::menu_engine::engine::{
    apply, Effect, EngineResult, EngineServices, StageEvent, StageKind, StageNode, UiStateWord,
};
use crate::menu_engine::frame::{FrameDepth, MenuClass, MenuFrameSnapshot, NodeId, RowToken};
use crate::menu_engine::halt::{halt, Halt, HaltClass, UnitEntry};
use crate::menu_engine::state::{EngineState, OpenNode, RowState};
use crate::menu_engine::tree::{NodeRef, Tree};
#[allow(unused_imports)]
use crate::menu_engine::{
    block::RecordAddress,
    frame::{NodeType, RowsPerPage},
    tree::{Availability, Label, Node, NodeWord10, Remember, Row, RowChild, StringId, TreeIdentity, Values, Wrap},
};

// `//replacement/modal_runtime:menu-engine-tree`: `TREE` and `RECORDS`.
include!(env!("RB_MENU_ENGINE_TREE"));
include!(env!("RB_MENU_ENGINE_RECORDS"));

/// The token returned by `FUN_00d588b8` for no selection.
const NO_SELECTION: u32 = 0x7fff_fffe;
/// The word `0xbfad04` reads before its seek-class mark.
const UI_STATE_WORD: u32 = 0x0094_4580;

unsafe extern "C" {
    /// `FUN_00d52684(class, token)`.
    fn rb_menu_engine_call_availability(class: u32, token: u32) -> u32;
    /// `FUN_00d588b8(kind, node, class)`.
    fn rb_menu_engine_call_initial_row(kind: u32, node: u32, class: u32) -> u32;
    /// `FUN_00d5b350(kind, node, id, class)`.
    fn rb_menu_engine_call_notify(kind: u32, node: u32, id: u32, class: u32);
}

#[cfg(not(rb_fixed_bank))]
unsafe extern "C" {
    /// The bank's page-entry visit at each `FUN_00bfa800` call site.
    fn rb_ui_probe_visit();
}

fn engine_halt(argument: u32) -> ! {
    halt(Halt { entry: UnitEntry::MenuDispatch, class: HaltClass::EngineState, argument })
}

/// `rb_unit_halt` and `rb_unit_panic` branch here. A task in SVC with IRQ enabled on its own stack
/// (`HaltingCpu::may_park`) that the kernel's dispatch-prohibited sense (slot `0x154`) admits sleeps (slot `0x24`)
/// again after every wakeup, keeping every lock it holds, the allocator's included; any other state, and a sleep's
/// error, masks IRQ and FIQ and spins. The terminal entry (`entry.S`) leaves interrupts open only where this may
/// park, so a handler arrives here already masked. Its owned frame is bounded by the bank's stack gates.
#[cfg(target_arch = "arm")]
#[no_mangle]
#[link_section = ".text.rb_menu_engine_unit_park"]
pub extern "C" fn rb_unit_park() -> ! {
    use crate::menu_engine::halt::{spin_masked, HaltingCpu};
    if HaltingCpu::read().may_park() {
        #[cfg(not(rb_park_control_sleep_panic))]
        let _ = unsafe { xm1_kernel::Kernel::stock() }.park();
        #[cfg(rb_park_control_sleep_panic)]
        park_control_sleep_panic();
    }
    spin_masked()
}

// The park controls (menu_engine/park_controls.bzl); none ships.

/// The `-park-control-menu-down` and `-park-control-sleep-panic` banks' halt argument, `PARK`: the engine halts on
/// task 1 at the first MoveDown stage event, so the park can be observed without a unit defect.
#[cfg(rb_park_control_menu_down)]
const PARK_CONTROL: u32 = 0x4b52_4150;

/// The `-park-control-sleep-panic` bank: the park's sleep panics, a panic from a task already in the terminal path.
#[cfg(rb_park_control_sleep_panic)]
#[inline(never)]
fn park_control_sleep_panic() {
    panic!("park control: sleep")
}

/// The `-park-control-handler-panic` bank: every MoveDown arms it; domain A's next handler-form flag set on the
/// handler stack disarms it and panics (rtos_objects `rtos_objects_control_handler_panic`).
#[cfg(rb_park_control_handler_panic)]
#[no_mangle]
#[allow(non_upper_case_globals)]
pub static mut rb_park_control_handler_trigger: u32 = 0;

struct Live;

impl BlockWords for Live {
    fn block_word(&self, offset: usize) -> u32 {
        unsafe { read_volatile((BLOCK_ADDRESS as usize + offset) as *const u32) }
    }

    fn last_move_word(&self, index: usize) -> u32 {
        unsafe { read_volatile((LAST_MOVE_ADDRESS as usize + 4 * index) as *const u32) }
    }
}

fn store_word(address: u32, value: u32) {
    unsafe { write_volatile(address as usize as *mut u32, value) }
}

fn load_word(address: u32) -> u32 {
    unsafe { read_volatile(address as usize as *const u32) }
}

/// Writes the words of `state` that differ from the block and the last-move
/// pair.
fn write_state(state: &EngineState) {
    for offset in (0..BLOCK_LEN).step_by(4) {
        let value = mirror_word(state, &RECORDS, offset);
        if Live.block_word(offset) != value {
            store_word(BLOCK_ADDRESS + offset as u32, value);
        }
    }
    let (class, token) = last_move_writes(state, [Live.last_move_word(0), Live.last_move_word(1)]);
    if let Some(class) = class {
        store_word(LAST_MOVE_ADDRESS, class);
    }
    if let Some(token) = token {
        store_word(LAST_MOVE_ADDRESS + 4, token);
    }
}

/// The owned frame writer's stores: the detached defaults, then the record.
/// Inlined so each store keeps its depth's constant base.
#[inline(always)]
fn write_record(address: u32, record: &MenuFrameSnapshot) {
    for words in [MenuFrameSnapshot::DETACHED.words(), record.words()].iter() {
        for (index, word) in words.iter().enumerate() {
            store_word(address.wrapping_add(4 * index as u32), *word);
        }
    }
}

/// `FUN_0061ceac`'s stores of `record` at `slot` of `depth`'s area.
#[inline(never)]
fn store_snapshot(depth: FrameDepth, slot: u32, record: &MenuFrameSnapshot) {
    let offset = slot.wrapping_mul(SNAPSHOT_LEN);
    match depth {
        FrameDepth::Root => write_record(ROOT_SNAPSHOT, record),
        FrameDepth::First => write_record(FIRST_DEPTH_SNAPSHOTS.wrapping_add(offset), record),
        FrameDepth::Second => write_record(SECOND_DEPTH_SNAPSHOTS.wrapping_add(offset), record),
    }
}

/// `FUN_0061c91c(property, value, 0)`.
#[inline(never)]
fn write_property(property: u32, value: u32) {
    if let Some(id) = ServicePropertyId::decode(property) {
        let mut properties = unsafe { Properties::stock() };
        properties.write(id, WriteValue::Value(ValueBits::new(value)), SettingsBank::Active);
    }
}

struct Stock;

impl EngineServices for Stock {
    fn perform(&mut self, state: &EngineState, effect: Effect) {
        write_state(state);
        match effect {
            Effect::Notify(notify) => {
                unsafe {
                    rb_menu_engine_call_notify(notify.kind.raw(), notify.node.get(), notify.id.get(), notify.class.get())
                }
            }
            Effect::StoreSnapshot { depth, slot, record } => store_snapshot(depth, slot.get(), &record),
            Effect::StoreFromBlock { slot } => {
                crate::owned_menu::frame::rb_menu_frame_store(NodeId::new(slot.get()));
            }
            #[cfg(not(rb_fixed_bank))]
            Effect::PageEntry => unsafe { rb_ui_probe_visit() },
            #[cfg(rb_fixed_bank)]
            Effect::PageEntry => {}
            Effect::PropertyWrite { property, value } => write_property(property.get(), value.get()),
            Effect::StoreBeyondBlock { offset, value } => store_word(BLOCK_ADDRESS.wrapping_add(offset), value.get()),
        }
    }

    fn availability(&mut self, state: &EngineState, class: MenuClass, token: RowToken) -> RowState {
        write_state(state);
        RowState::new(unsafe { rb_menu_engine_call_availability(class.get(), token.get()) })
    }

    fn initial_row(&mut self, state: &EngineState, kind: StageKind, node: StageNode, class: MenuClass) -> Option<RowToken> {
        write_state(state);
        match unsafe { rb_menu_engine_call_initial_row(kind.raw(), node.get(), class.get()) } {
            NO_SELECTION => None,
            token => Some(RowToken::new(token)),
        }
    }

    fn memory_word(&mut self, address: u32) -> u32 {
        load_word(address)
    }

    fn open_node(&mut self, record: RecordAddress) -> OpenNode {
        RECORDS.open_node(record)
    }

    fn record_address(&mut self, node: OpenNode) -> RecordAddress {
        RECORDS.record_of(node)
    }

    fn live_snapshot(&mut self, state: &EngineState) -> MenuFrameSnapshot {
        write_state(state);
        let mut record = MenuFrameSnapshot::DETACHED;
        unsafe { crate::owned_menu::frame::rb_menu_frame_snapshot(&mut record) };
        record
    }

    fn ui_state(&mut self) -> UiStateWord {
        UiStateWord::new(load_word(UI_STATE_WORD))
    }
}

/// The in-progress state, in bank data.
static mut ENGINE_STATE: EngineState = EngineState::EMPTY;

/// `ENGINE_STATE` by its link address, so the engine's frames carry no
/// pointer to it.
struct StaticState;

impl core::ops::Deref for StaticState {
    type Target = EngineState;

    fn deref(&self) -> &EngineState {
        // SAFETY: `rb_menu_engine_entry` admits one engine call at a time.
        unsafe { &*core::ptr::addr_of!(ENGINE_STATE) }
    }
}

impl core::ops::DerefMut for StaticState {
    fn deref_mut(&mut self) -> &mut EngineState {
        // SAFETY: as for `deref`.
        unsafe { &mut *core::ptr::addr_of_mut!(ENGINE_STATE) }
    }
}

/// `FUN_00bf95c8(kind, node, id, extra)`.
#[no_mangle]
pub extern "C" fn rb_menu_engine_apply(kind: u32, node: u32, id: u32, extra: u32) -> u32 {
    #[cfg(rb_park_control_menu_down)]
    if kind == StageKind::MoveDown as u32 {
        halt(Halt { entry: UnitEntry::MenuDispatch, class: HaltClass::EngineState, argument: PARK_CONTROL })
    }
    #[cfg(rb_park_control_task_panic)]
    if kind == StageKind::MoveDown as u32 {
        panic!("park control: task")
    }
    #[cfg(rb_park_control_handler_panic)]
    if kind == StageKind::MoveDown as u32 {
        unsafe { core::ptr::addr_of_mut!(rb_park_control_handler_trigger).write_volatile(1) }
    }
    let mut state = StaticState;
    if let Err(error) = decode_into(&Live, &TREE, &RECORDS, &mut state) {
        engine_halt(error.code())
    }
    match apply(&TREE, StaticState, StageEvent { kind, node, id, extra }, &mut Stock) {
        Err(refusal) => engine_halt(refusal.code()),
        Ok(result) => {
            write_state(&state);
            match result {
                EngineResult::Rejected => 0,
                EngineResult::Accepted => 1,
            }
        }
    }
}

const _: () = assert!(block::BLOCK_LEN % 4 == 0);
