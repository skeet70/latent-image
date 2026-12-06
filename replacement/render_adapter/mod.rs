#![no_std]

extern crate menu_engine;
extern crate menu_engine_adapter;
extern crate menu_widgets;
extern crate render_commands;

#[cfg(all(target_arch = "arm", not(rb_render_frame_owned)))]
core::arch::global_asm!(include_str!("entry.S"), options(raw));
#[cfg(all(target_arch = "arm", rb_render_frame_owned))]
core::arch::global_asm!(concat!(include_str!("entry.S"), include_str!("frame.S")), options(raw));

pub(crate) mod class;
mod picker;
mod tree;
mod pane;
mod calls;
mod present;
#[cfg(rb_render_frame_owned)]
mod frame;

use class::{BankText, ReturnAddress};
use crate::menu_engine::halt::{Halt, HaltClass, UnitEntry};
use crate::menu_widgets::value_picker::{value_picker, DrawArgs, DrawMode, LabelBound};
use crate::render_commands::{DrawReport, NodeId};
use core::ptr::read_volatile;

unsafe extern "C" {
    /// `FUN_01166200(kind)`, through the bank's trampoline.
    fn rb_call_draw_root_prepare(kind: u32);
}

#[cfg(not(rb_fixed_bank))]
unsafe extern "C" {
    static __rb_image_start: u8;
    static __rb_image_end: u8;
}

/// The stock draw root's state block (`I44:1158168-115817c`).
const DRAW_ROOT_BLOCK: u32 = 0x015e_46c4;

#[repr(C)]
pub struct EntryRegisters { arguments: [u32; 4] }

fn halt(entry: UnitEntry, class: HaltClass, argument: u32) -> ! {
    crate::menu_engine::halt::halt(Halt { entry, class, argument })
}

#[cfg(not(rb_fixed_bank))]
fn bank_text() -> BankText {
    BankText { start: (&raw const __rb_image_start) as u32, end: (&raw const __rb_image_end) as u32 }
}

/// The fixed bank links no bank code.
#[cfg(rb_fixed_bank)]
fn bank_text() -> BankText {
    BankText { start: 0, end: 0 }
}

#[no_mangle]
pub unsafe extern "C" fn rb_render_picker_apply(registers: &EntryRegisters, stack: &[u32; 7], caller: u32, report: *mut DrawReport) {
    if ReturnAddress(caller).picker().is_none() { halt(UnitEntry::Picker, HaltClass::Caller, caller); }
    let [node, x, y, width] = registers.arguments;
    let args = DrawArgs {
        node: NodeId(node), x: x as u16, y: y as u16, width: width as i16,
        column_step: stack[0], row_step: stack[1], style: stack[2], scrolling: stack[3] != 0,
        hide_help: stack[4] as u8, mode: DrawMode(stack[5]), label_bound: LabelBound::RecipeBank,
    };
    if value_picker(&mut picker::StockServices, args, unsafe { &mut *report }).is_err() {
        halt(UnitEntry::Picker, HaltClass::ReportRange, node);
    }
}

#[no_mangle]
pub unsafe extern "C" fn rb_render_tree_apply(registers: &EntryRegisters, stack: &[u32; 7], caller: u32, report: *mut DrawReport) {
    if ReturnAddress(caller).tree().is_none() { halt(UnitEntry::Tree, HaltClass::Caller, caller); }
    let [node, first, second, first_step] = registers.arguments;
    let args = crate::menu_widgets::tree_list::DrawArgs {
        node: NodeId(node), first: first as u16, second: second as u16, first_step,
        nested: crate::menu_widgets::tree_list::NestedGrid {
            first: stack[1] as u16, second: stack[2] as u16,
            first_step: stack[3], second_step: stack[4],
        },
        second_step: stack[0], mode: crate::menu_widgets::tree_list::DrawMode(stack[5]),
    };
    if crate::menu_widgets::tree_list::tree_list(&mut tree::StockServices, args, unsafe { &mut *report }).is_err() {
        halt(UnitEntry::Tree, HaltClass::ReportRange, node);
    }
}

#[no_mangle]
pub unsafe extern "C" fn rb_render_pane_apply(registers: &EntryRegisters, _stack: *const u32, caller: u32, _report: *mut DrawReport) {
    if ReturnAddress(caller).pane(bank_text()).is_none() { halt(UnitEntry::Pane, HaltClass::Caller, caller); }
    let [node, mode, _, _] = registers.arguments;
    draw_pane(node, mode);
}

fn draw_pane(node: u32, mode: u32) {
    let drawn = crate::menu_widgets::pane_drawer::pane_drawer(&mut pane::StockServices, NodeId(node), crate::menu_widgets::pane_drawer::DrawMode(mode));
    if drawn.is_err() { halt(UnitEntry::Pane, HaltClass::ReportRange, node); }
}

/// The stock draw root `0x0115815c` for every page the bank does not draw itself.
#[no_mangle]
pub extern "C" fn rb_render_draw_root(root: u32) {
    unsafe { rb_call_draw_root_prepare(read_volatile((DRAW_ROOT_BLOCK + 0x1d0) as *const u32)); }
    draw_pane(root, unsafe { read_volatile((DRAW_ROOT_BLOCK + 0x1d8) as *const u32) });
}
