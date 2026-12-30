//! The S2 progress words (`xm1_trace_wire::display_progress`). Without `xm1_display_progress` every
//! function is empty.

use crate::WaitEvent;

#[derive(Clone, Copy)]
pub(crate) enum Entry {
    IsrOne, IsrZero, SchedulerRegister, Capture, ItemConfiguration, RangePacket, RangeEnabled,
    GroupOptions, Commit, CommitZero, CommitOne, Blank,
}

#[cfg(xm1_display_progress)]
mod live {
    use super::Entry;
    use core::ptr::{read_volatile, write_volatile};
    use xm1_trace_wire::display_progress::*;

    const TICK: *const u32 = 0x400c_0800 as *const u32;

    pub(super) fn tick() -> u32 { unsafe { read_volatile(TICK) } }
    fn cell(offset: u32) -> *mut u32 { (ALIAS | (BASE + offset)) as *mut u32 }
    pub(super) fn get(offset: u32) -> u32 { unsafe { read_volatile(cell(offset)) } }
    pub(super) fn put(offset: u32, value: u32) { unsafe { write_volatile(cell(offset), value) } }
    pub(super) fn add(offset: u32) -> u32 { let value = get(offset).wrapping_add(1); put(offset, value); value }

    pub(super) fn row(entry: Entry) -> u32 {
        ENTRY_ROW_BYTES * match entry {
            Entry::IsrOne => SCANOUT_ISR_ONE,
            Entry::IsrZero => SCANOUT_ISR_ZERO,
            Entry::SchedulerRegister => SCANOUT_SCHEDULER_REGISTER,
            Entry::Capture => SCANOUT_CAPTURE,
            Entry::ItemConfiguration => SCANOUT_ITEM_CONFIGURATION,
            Entry::RangePacket => SCANOUT_RANGE_PACKET,
            Entry::RangeEnabled => SCANOUT_RANGE_ENABLED,
            Entry::GroupOptions => SCANOUT_GROUP_OPTIONS,
            Entry::Commit => SCANOUT_COMMIT,
            Entry::CommitZero => SCANOUT_COMMIT_ZERO,
            Entry::CommitOne => SCANOUT_COMMIT_ONE,
            Entry::Blank => SCANOUT_BLANK,
        }
    }
    pub(super) use xm1_trace_wire::display_progress as layout;
}

/// Counts an entry when made and its return when dropped.
pub(crate) struct Scope(#[cfg_attr(not(xm1_display_progress), allow(dead_code))] Entry);
impl Scope {
    #[inline(always)]
    pub(crate) fn enter(entry: Entry) -> Self { enter(entry); Self(entry) }
}
impl Drop for Scope {
    #[inline(always)]
    fn drop(&mut self) { leave(self.0); }
}

#[inline(always)]
pub(crate) fn enter(_entry: Entry) {
    #[cfg(xm1_display_progress)]
    {
        let row = live::row(_entry);
        let now = live::tick();
        if live::add(row) == 1 { live::put(row + 8, now); }
        live::put(row + 12, now);
    }
}

#[inline(always)]
pub(crate) fn leave(_entry: Entry) {
    #[cfg(xm1_display_progress)]
    { live::add(live::row(_entry) + 4); }
}

/// Counts capture's reset waits and expiries and keeps the last wait's elapsed timer counts.
pub(crate) fn wait(_event: WaitEvent) {
    #[cfg(xm1_display_progress)]
    {
        use live::layout::*;
        match _event {
            WaitEvent::Started => live::put(CAPTURE_RESETS, live::get(CAPTURE_RESETS).wrapping_add(1)),
            WaitEvent::Read(_) => {}
            WaitEvent::Ready(elapsed) => live::put(CAPTURE_RESET_ELAPSED, elapsed),
            WaitEvent::Expired(elapsed) => {
                live::put(CAPTURE_RESETS, live::get(CAPTURE_RESETS).wrapping_add(0x1_0000));
                live::put(CAPTURE_RESET_ELAPSED, elapsed);
            }
        }
    }
}

pub(crate) fn commit_registered(_result: i32) {
    #[cfg(xm1_display_progress)]
    { live::add(live::layout::COMMIT_REGISTRATIONS); live::put(live::layout::COMMIT_REGISTRATION_RESULT, _result as u32); }
}

pub(crate) fn isr_registered(_result: i32) {
    #[cfg(xm1_display_progress)]
    { live::add(live::layout::ISR_REGISTRATIONS); live::put(live::layout::ISR_REGISTRATION_RESULT, _result as u32); }
}

pub(crate) fn timing_status(_status: u32) {
    #[cfg(xm1_display_progress)]
    {
        use live::layout::*;
        if live::get(ISR_TIMING_STATUS_FIRST) == 0 { live::put(ISR_TIMING_STATUS_FIRST, _status | 0x8000_0000); }
        live::put(ISR_TIMING_STATUS_LAST, _status);
    }
}

pub(crate) fn buffer_published() {
    #[cfg(xm1_display_progress)]
    {
        use live::layout::*;
        let now = live::tick();
        if live::add(BUFFERS_PUBLISHED) == 1 { live::put(BUFFERS_PUBLISHED_FIRST_TICK, now); }
    }
}

#[cfg_attr(not(xm1_display_storage), allow(dead_code))]
pub(crate) fn pending_skipped() {
    #[cfg(xm1_display_progress)]
    { live::add(live::layout::PENDING_SKIPS); }
}

#[cfg_attr(not(xm1_display_panel_link), allow(dead_code))]
pub(crate) fn panel_write_enter(_register: u8, _value: u16) {
    #[cfg(xm1_display_progress)]
    {
        use live::layout::*;
        let now = live::tick();
        if live::add(PANEL_WRITES_ENTERED) == 1 { live::put(PANEL_WRITE_FIRST_TICK, now); }
        live::put(PANEL_WRITE_LAST_TICK, now);
        live::put(PANEL_LAST_WRITE, u32::from(_register) << 16 | u32::from(_value));
    }
}

#[cfg_attr(not(xm1_display_panel_link), allow(dead_code))]
pub(crate) fn panel_configure_failed() {
    #[cfg(xm1_display_progress)]
    { live::add(live::layout::PANEL_CONFIGURE_FAILURES); }
}

#[cfg_attr(not(xm1_display_panel_link), allow(dead_code))]
pub(crate) fn panel_residue(_residue: u32) {
    #[cfg(xm1_display_progress)]
    { live::put(live::layout::PANEL_LAST_RESIDUE, _residue); }
}

#[cfg_attr(not(xm1_display_panel_link), allow(dead_code))]
pub(crate) fn panel_write_leave(_result: i32) {
    #[cfg(xm1_display_progress)]
    { live::add(live::layout::PANEL_WRITES_RETURNED); live::put(live::layout::PANEL_LAST_RESULT, _result as u32); }
}
