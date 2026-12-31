//! Reads files from the camera's card with the owned file code, on Task 28 while no stock write is open.

#![no_std]

#[path = "../../vendor_protocol/filesystem_card.rs"]
pub mod filesystem_card;
#[path = "../../vendor_protocol/filesystem_catalog.rs"]
pub mod filesystem_catalog;
#[path = "../../vendor_protocol/filesystem_exfat.rs"]
pub mod filesystem_exfat;
#[path = "../../vendor_protocol/filesystem_file_cpu.rs"]
pub mod filesystem_file_cpu;
#[path = "../../vendor_protocol/filesystem_format.rs"]
pub mod filesystem_format;
#[path = "../../vendor_protocol/filesystem_mount.rs"]
pub mod filesystem_mount;
#[path = "../../vendor_protocol/filesystem_sector.rs"]
pub mod filesystem_sector;
#[path = "../../vendor_protocol/filesystem_tables.rs"]
pub mod filesystem_tables;
#[cfg(card_reader_survey)]
#[path = "../../vendor_protocol/filesystem_survey.rs"]
pub mod filesystem_survey;

pub mod camera;
#[cfg(card_reader_probe)]
mod probe;
pub mod session;
#[cfg(card_reader_survey)]
mod survey_unit;
#[cfg(card_reader_trial)]
mod trial;

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: the undefined instruction does not return.
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
