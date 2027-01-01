//! The owned USB with the memory readback and the copying of pictures, in place of stock's USB. The session runs in stock's USB
//! task, 36. It borrows the memory of the owned player, so a computer gets a session in playback alone.

#![no_std]

mod link;
#[path = "../../picture_erase/src/order.rs"]
#[allow(dead_code)]
mod order;
mod services;

use core::ptr::{addr_of_mut, read_volatile};
use core::sync::atomic::{AtomicBool, Ordering::Relaxed};
use core::time::Duration;
use link::{Link, Received};
use services::*;
use xm1_usb::copy::{Message, Task};
use xm1_usb::descriptors::{Personality, LONGEST_PACKET};
use xm1_usb::device::{Device, Event};
use xm1_usb::readback::{Areas, Build};

const BUILD: Build = Build(u32::from_be_bytes(*b"C3\0\x01"));
/// Raises line 85.
const TRANSFER_UNIT: Source = Source(70);

unsafe extern "C" {
    fn usb_stock_dispatch();
}

struct Unit {
    device: Device<PastCache>,
    interrupt: u32,
    transfer_interrupt: u32,
    timer: u32,
}

/// Only inside `with_unit`.
static mut UNIT: Unit = Unit { device: Device::new(Personality::Camera, BUILD, Areas::new(&AREAS), PastCache), interrupt: 0, transfer_interrupt: 0, timer: 0 };

/// The task has something to look at.
static NEWS: AtomicBool = AtomicBool::new(false);
/// A message that says so is in queue 36.
static POSTED: AtomicBool = AtomicBool::new(false);

fn with_unit<R>(work: impl FnOnce(&mut Unit) -> R) -> R {
    let critical = unsafe { usb_critical_enter() };
    let result = work(unsafe { &mut *addr_of_mut!(UNIT) });
    unsafe { usb_critical_leave(critical) };
    result
}

/// In place of stock's reset of the controller, `0x00d7b2bc`, which its USB task calls once.
#[unsafe(no_mangle)]
pub extern "C" fn xm1_usb_start() {
    const PERIODIC: u32 = 1;
    with_unit(|unit| {
        if unsafe { usb_interrupt_acquire(CONTROLLER, controller, &mut unit.interrupt) } != DONE
            || unsafe { usb_interrupt_acquire(TRANSFER_UNIT, transferred, &mut unit.transfer_interrupt) } != DONE
            || unsafe { usb_timer_start(TICK_MILLISECONDS, PERIODIC, tick, &mut unit.timer) } != DONE
        {
            return;
        }
        unit.device.start(&mut Camera);
    });
}

extern "C" fn controller() {
    with_unit(|unit| unit.device.interrupt(&mut Camera));
    NEWS.store(true, Relaxed);
    wake();
}

extern "C" fn transferred() {
    with_unit(|unit| unit.device.transfer_interrupt(&mut Camera));
}

extern "C" fn tick() {
    with_unit(|unit| unit.device.tick(&mut Camera, Duration::from_millis(unsafe { read_volatile(NOW) }.into())));
    wake();
}

/// The next tick tries again when the queue is full.
fn wake() {
    if NEWS.load(Relaxed) && !POSTED.swap(true, Relaxed) && !link::post(link::Code::Look, [0; 2]) {
        POSTED.store(false, Relaxed);
    }
}

#[unsafe(link_section = ".copy.state")]
static mut COPIER: Option<(Task<'static>, Link)> = None;
#[unsafe(link_section = ".copy.state")]
static mut PACKET: [u8; LONGEST_PACKET] = [0; LONGEST_PACKET];

/// Takes the place of the call to stock's dispatcher in the receive loop of task 36.
///
/// # Safety
/// Only task 36 calls it, after a receive.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn xm1_usb_dispatch() {
    let Some(received) = Received::ours() else { return unsafe { usb_stock_dispatch() } };
    let (task, link) = unsafe { (*addr_of_mut!(COPIER)).get_or_insert_with(|| (Task::new(link::list(), link::front()), Link::new())) };
    if received.code == link::Code::Look {
        look(task, link);
    } else if let Some(message) = link.take(&received) {
        serve(task, link, message);
    }
}

fn look(task: &mut Task<'static>, link: &mut Link) {
    POSTED.store(false, Relaxed);
    NEWS.store(false, Relaxed);
    while let Some(event) = with_unit(|unit| unit.device.event()) {
        serve(task, link, match event {
            Event::Reset => Message::Reset,
            Event::Cancelled(transaction) => Message::Cancelled(transaction),
            Event::Sent => Message::Sent,
        });
    }
    let packet = unsafe { &mut *addr_of_mut!(PACKET) };
    let bytes = with_unit(|unit| {
        let bytes = unit.device.packet().map(|from| {
            packet[..from.len()].copy_from_slice(from);
            from.len()
        });
        unit.device.release_packet(&mut Camera);
        bytes
    });
    if let Some(bytes) = bytes {
        serve(task, link, Message::Packet(&packet[..bytes]));
    }
}

fn serve(task: &mut Task<'static>, link: &mut Link, message: Message<'_>) {
    task.handle(message, link);
    while let Some(answer) = link.answer() {
        task.handle(answer, link);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
