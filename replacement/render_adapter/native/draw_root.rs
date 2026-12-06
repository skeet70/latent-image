#![no_std]
#![no_main]

extern crate render_commands;
#[path = "../../menu_widgets/src/pane_drawer.rs"]
pub mod pane_drawer;
mod menu_widgets { pub use crate::pane_drawer; }
#[path = "../pane.rs"]
mod pane;
#[path = "../calls.rs"]
mod calls;

core::arch::global_asm!(include_str!("../entry.S"), options(raw));

#[no_mangle]
pub extern "C" fn owned_draw_root(root: u32) {
    let _ = pane::draw_root(&mut pane::StockServices, root);
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! { loop { core::hint::spin_loop(); } }
