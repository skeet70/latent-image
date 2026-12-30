//! The entries, each in the section the link script places at its stock address.

#[cfg(feature = "domain-a")]
use crate::mailbox;
use crate::log;
#[cfg(feature = "domain-a")]
use crate::target::Address;

#[no_mangle]
#[link_section = ".log.start"]
extern "C" fn xm1_log_start(phase: u32) {
    log::start(phase)
}

#[no_mangle]
#[link_section = ".log.note"]
extern "C" fn xm1_log_note(sub: u32, half: u32, word: u32) {
    log::note(sub, half, word)
}

#[no_mangle]
#[link_section = ".log.exception"]
extern "C" fn xm1_log_exception(kind: u32, pc: u32) {
    log::exception(kind, pc)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.set_hook"]
extern "C" fn xm1_log_set_hook(hook: u32) {
    log::set_hook(hook)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.report"]
extern "C" fn xm1_log_report(service: u32, object: u32, result: u32) {
    log::report(service, object, result)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.trace"]
extern "C" fn xm1_log_trace(_unused: u32, word: u32, high: u32, low: u32) {
    log::trace(word, high, low)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.text"]
extern "C" fn xm1_log_text(text: Address) {
    log::text(text)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.pair"]
extern "C" fn xm1_log_pair(first: u32, second: u32) {
    log::pair(first, second)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.other_pair"]
extern "C" fn xm1_log_other_pair(first: u32, second: u32) {
    log::other_pair(first, second)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.name"]
extern "C" fn xm1_log_name(name: Address) {
    log::name(name)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.copy"]
extern "C" fn xm1_log_copy(to: Address) {
    log::copy(to)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".log.enable"]
extern "C" fn xm1_log_enable(on: u32) {
    log::enable(on)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".mailbox.send"]
extern "C" fn xm1_mailbox_send(id: i32) -> i32 {
    mailbox::send(id)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".mailbox.receive"]
extern "C" fn xm1_mailbox_receive(id: i32) -> i32 {
    mailbox::receive(id)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".mailbox.poll"]
extern "C" fn xm1_mailbox_poll(id: i32) -> i32 {
    mailbox::poll(id)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".mailbox.timed_receive"]
extern "C" fn xm1_mailbox_timed_receive(id: i32, _unused: u32, ticks: i32) -> i32 {
    mailbox::timed_receive(id, ticks)
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".mailbox.create"]
extern "C" fn xm1_mailbox_create() -> ! {
    mailbox::create()
}

#[cfg(feature = "domain-a")]
#[no_mangle]
#[link_section = ".mailbox.delete"]
extern "C" fn xm1_mailbox_delete() -> i32 {
    mailbox::delete()
}
