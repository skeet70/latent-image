//! The lane the stock boundary modules record through; the non-journal build's is empty.

#[cfg(file_service_journal_startup_probe)]
pub(crate) use crate::journal_writer::Lane;

/// One retained call: enter, call, return with the result read from the returned value.
#[macro_export]
macro_rules! retained {
    ($lane:expr, $site:expr, $target:expr, $call:expr, $result:expr) => {{
        let target = $target as *const () as u32;
        $lane.retained_enter($site, target);
        let value = $call;
        $lane.retained_return($site, target, $result(&value));
        value
    }};
}

#[cfg(not(file_service_journal_startup_probe))]
#[derive(Clone, Copy)]
pub(crate) struct Lane;

#[cfg(not(file_service_journal_startup_probe))]
impl Lane {
    pub(crate) fn enter(_header: u32) -> Lane { Lane }
    pub(crate) fn owned_return(&self, _residue: u32) {}
    pub(crate) fn retained_enter(&self, _site: u16, _target: u32) {}
    pub(crate) fn retained_return(&self, _site: u16, _target: u32, _result: u32) {}
}
