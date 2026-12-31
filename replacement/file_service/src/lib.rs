#![cfg_attr(not(test), no_std)]
#![deny(unsafe_code)]

mod boundary;
pub mod catalog;
#[cfg(file_service_cold_receipt)]
#[allow(unsafe_code)]
mod cold_receipt;
#[cfg(file_service_journal_read_probe)]
#[allow(unsafe_code)]
mod journal_probe;
#[cfg(file_service_journal_write_probe)]
#[allow(unsafe_code)]
mod journal_writer;
#[cfg(any(test, file_service_journal_startup_probe))]
pub mod journal_area;
pub mod journal_rows;
pub mod completion;
#[allow(unsafe_code)]
pub mod raw_card;
pub mod counts;
pub mod handles;
pub mod media_io;
pub mod paths;
pub mod requests;
pub mod routing;
pub mod search;
pub mod selection;
#[allow(unsafe_code)]
pub mod stock;
#[allow(unsafe_code)]
pub mod stock_catalog;
#[allow(unsafe_code)]
pub mod stock_counts;
#[allow(unsafe_code)]
pub mod stock_media_io;
#[allow(unsafe_code)]
pub mod stock_paths;
#[allow(unsafe_code)]
pub mod stock_requests;
#[allow(unsafe_code)]
pub mod stock_search;
#[allow(unsafe_code)]
pub mod stock_selection;
#[allow(unsafe_code)]
pub mod stock_volume;
#[allow(unsafe_code)]
pub mod stock_workers;
pub mod volume;
pub mod workers;

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod counts_tests;
#[cfg(test)]
mod journal_area_tests;
#[cfg(test)]
mod journal_rows_tests;
#[cfg(test)]
mod media_io_tests;
#[cfg(test)]
mod paths_tests;
#[cfg(test)]
mod routing_tests;
#[cfg(test)]
mod search_tests;
#[cfg(test)]
mod selection_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod volume_tests;
#[cfg(test)]
mod workers_tests;
