//! The camera's side of the sector read: controller registers, stock driver words and services.

use crate::sectors::{
    self, Address, Addressing, CardAddress, CardClock, CommandFailed, Half, Incident, Notify, Platform, Read, Registers, Sector, SectorCount, Ticks,
    Wait, Word,
};
use core::mem::MaybeUninit;
use core::ptr::{read_volatile, write_volatile};
use xm1_trace_wire::{card_reads, display_progress};

const CONTROLLER: u32 = 0xfff5_0000;
/// 0x64e918's table maps this resource to interrupt line 78, priority 12.
const INTERRUPT: u32 = 75;
const EVENT: u32 = 0x8000;
const NO_WAITER: u32 = u32::MAX;

const POWERED: u32 = 0x94_129c;
const ABORT: u32 = 0x91_660c;
const WAITER: u32 = 0x95_7054;
const CAPACITY: u32 = 0x95_7058;
const ERRORS: u32 = 0x97_4308;
const BOUNCE: u32 = 0x95_5dcc;
const CARD_ADDRESS: u32 = 0x91_654c;
const INCIDENTS: u32 = display_progress::ALIAS | (display_progress::BASE + display_progress::CARD_READS);

extern "C" {
    fn card_current_task() -> u32;
    fn card_clear_events();
    fn card_set_events(task: u32, events: u32) -> u32;
    fn card_wait_events(mask: u32, events: *mut u32, timeout: u32) -> u32;
    fn card_attach_interrupt(resource: u32, handler: extern "C" fn(), token: *mut u32) -> u32;
    fn card_detach_interrupt(token: u32) -> u32;
    fn card_clean_invalidate_cache(address: u32, length: u32);
    fn card_copy(to: u32, from: u32, length: u32);
    fn card_sleep(ticks: u32);
    fn card_delay(ticks: u32) -> u32;
    fn card_clock(selection: u32);
}

fn load(address: u32) -> u32 {
    unsafe { read_volatile(address as *const u32) }
}

fn store(address: u32, value: u32) {
    unsafe { write_volatile(address as *mut u32, value) }
}

struct Controller;

impl Registers for Controller {
    fn half(&mut self, register: Half) -> u16 {
        unsafe { read_volatile((CONTROLLER + register as u32) as *const u16) }
    }
    fn set_half(&mut self, register: Half, value: u16) {
        unsafe { write_volatile((CONTROLLER + register as u32) as *mut u16, value) }
    }
    fn word(&mut self, register: Word) -> u32 {
        load(CONTROLLER + register as u32)
    }
    fn set_word(&mut self, register: Word, value: u32) {
        store(CONTROLLER + register as u32, value)
    }
}

impl Notify for Controller {
    fn latch_errors(&mut self, errors: u16) {
        unsafe { write_volatile(ERRORS as *mut u16, errors) }
    }
    fn notify(&mut self, status: u16) {
        let task = load(WAITER);
        if task != NO_WAITER {
            store(WAITER, NO_WAITER);
            unsafe { card_set_events(task, u32::from(status) << 16 | EVENT) };
        }
    }
}

struct Camera {
    controller: Controller,
    /// 0x6f42d4's argument for the card's speed.
    selection: u32,
}

impl Registers for Camera {
    fn half(&mut self, register: Half) -> u16 {
        self.controller.half(register)
    }
    fn set_half(&mut self, register: Half, value: u16) {
        self.controller.set_half(register, value)
    }
    fn word(&mut self, register: Word) -> u32 {
        self.controller.word(register)
    }
    fn set_word(&mut self, register: Word, value: u32) {
        self.controller.set_word(register, value)
    }
}

impl Platform for Camera {
    type Route = u32;

    fn connect(&mut self) -> Result<u32, CommandFailed> {
        store(WAITER, unsafe { card_current_task() });
        unsafe { card_clear_events() };
        let mut token = MaybeUninit::<u32>::uninit();
        match unsafe { card_attach_interrupt(INTERRUPT, xm1_card_interrupt, token.as_mut_ptr()) } {
            0 => Ok(unsafe { token.assume_init() }),
            _ => Err(CommandFailed::Unusable),
        }
    }
    fn disconnect(&mut self, token: u32) -> Result<(), CommandFailed> {
        if unsafe { card_detach_interrupt(token) } == 0 { Ok(()) } else { Err(CommandFailed::Unusable) }
    }
    fn wait(&mut self, timeout: Ticks) -> Wait {
        let mut events = 0;
        match unsafe { card_wait_events(EVENT, &mut events, timeout.0) } {
            0 => Wait::Status((events >> 16) as u16),
            _ => Wait::Expired,
        }
    }
    fn latched_errors(&mut self) -> u16 {
        unsafe { read_volatile(ERRORS as *const u16) }
    }
    fn usable(&mut self) -> bool {
        unsafe { read_volatile(POWERED as *const u8) != 0 && load(ABORT) == 0 }
    }
    fn card_address(&mut self) -> CardAddress {
        CardAddress(load(CARD_ADDRESS) as u16)
    }
    fn capacity(&mut self) -> SectorCount {
        SectorCount(load(CAPACITY))
    }
    fn bounce(&mut self) -> Address {
        Address(load(BOUNCE))
    }
    fn copy_sector(&mut self, to: Address, from: Address) {
        unsafe { card_copy(to.0, from.0, 512) }
    }
    fn clean_invalidate_cache(&mut self) {
        unsafe { card_clean_invalidate_cache(0, 0) }
    }
    fn sleep(&mut self, time: Ticks) {
        unsafe { card_sleep(time.0) }
    }
    fn delay(&mut self, time: Ticks) {
        unsafe { card_delay(time.0) };
    }
    fn clock(&mut self, clock: CardClock) {
        let selection = match clock {
            CardClock::Off => 0,
            CardClock::Selected => self.selection,
        };
        unsafe { card_clock(selection) }
    }
    fn record(&mut self, incident: Incident) {
        count(incident)
    }
}

#[inline(never)]
#[link_section = ".text.card_incidents"]
fn count(incident: Incident) {
    let before = load(INCIDENTS);
    store(INCIDENTS, match incident {
        Incident::Failed(CommandFailed::Unusable) => return,
        Incident::Failed(CommandFailed::Silent) => card_reads::silent(before),
        Incident::Failed(CommandFailed::Reported(errors)) => card_reads::reported(before, errors),
        Incident::RefusedWhileReady => card_reads::refused(before),
        Incident::NeverReady => card_reads::never_ready(before),
    });
}

extern "C" fn xm1_card_interrupt() {
    sectors::interrupt(&mut Controller)
}

/// Entered at 0x6f4910 by 0x6fa278. Returns 0, or 6 or 11 as stock does.
#[no_mangle]
pub extern "C" fn xm1_card_read(first: u32, count: u32, buffer: u32, selection: u32, sector_addressed: u32) -> u32 {
    store(INCIDENTS, card_reads::entered(load(INCIDENTS)));
    let request = Read {
        first: Sector(first),
        count: SectorCount(count),
        buffer: Address(buffer),
        addressing: if sector_addressed == 1 { Addressing::Sectors } else { Addressing::Bytes },
    };
    match sectors::read(&mut Camera { controller: Controller, selection }, request) {
        Ok(()) => 0,
        Err(error) => error as u32,
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    extern "C" {
        fn card_read_must_not_panic() -> !;
    }
    unsafe { card_read_must_not_panic() }
}
