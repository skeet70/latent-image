//! Erases pictures from a card: the name first, the clusters afterwards. No picture that keeps its name loses data to a
//! cut between two writes.

#![no_std]
#![deny(unsafe_code)]

#[path = "../../vendor_protocol/filesystem_catalog.rs"]
pub mod filesystem_catalog;
#[allow(unsafe_code)]
#[path = "../../vendor_protocol/filesystem_exfat.rs"]
pub mod filesystem_exfat;
#[path = "../../vendor_protocol/filesystem_exfat_save.rs"]
pub mod filesystem_exfat_save;
#[path = "../../vendor_protocol/filesystem_file_cpu.rs"]
pub mod filesystem_file_cpu;
#[allow(unsafe_code)]
#[path = "../../vendor_protocol/filesystem_format.rs"]
pub mod filesystem_format;
#[path = "../../vendor_protocol/filesystem_mount.rs"]
pub mod filesystem_mount;
#[path = "../../vendor_protocol/filesystem_permit.rs"]
pub mod filesystem_permit;
#[path = "../../vendor_protocol/filesystem_sector.rs"]
pub mod filesystem_sector;
#[path = "../../vendor_protocol/filesystem_survey.rs"]
pub mod filesystem_survey;
#[path = "../../vendor_protocol/filesystem_tables.rs"]
pub mod filesystem_tables;
#[path = "../../vendor_protocol/filesystem_writer.rs"]
pub mod filesystem_writer;

pub mod chain;
pub mod erase;
mod exfat;
pub mod identity;
pub mod listing;
pub mod order;
