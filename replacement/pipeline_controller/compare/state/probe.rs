//! Stock's settings entries and the third operation's beside the port's, call after call from the same controller state.
#![no_std]
#![allow(static_mut_refs)]

mod channel;
mod ports;
mod record;

use channel::{Action, Request};
use ports::{Ram, StockPorts};
use record::Calls;
use xm1_saclac_profile_geometry::{
    controller::ProfileGeometry,
    profile::Profiles,
    stock::{Parameters, StatusSnapshot, StockTables},
};

const STATE: *mut State = 0x1698a34 as *mut State;
const STATE_WORDS: usize = (0x169cefc - 0x1698a34) / 4;
type State = [u32; STATE_WORDS];

/// The value is the address of stock's entry. The judge writes it.
#[allow(dead_code)]
#[repr(u32)]
#[derive(Clone, Copy)]
enum Entry {
    Parameters = 0xed8b2c,
    Status = 0xed8b6c,
    StartThird = 0xed9f54,
    UpdateThird = 0xeda1f4,
    StopThirdAfterFrame = 0xeda3c8,
    StopThird = 0xeda448,
    CompleteThirdFrame = 0xedb25c,
    StartPrimary = 0xedb630,
    StopPrimary = 0xed8d20,
    CompletePrimary = 0xed84cc,
}

impl Entry {
    const fn action(self) -> Option<Action> {
        match self {
            Entry::Parameters | Entry::Status => None,
            Entry::StartThird => Some(Action::Start),
            Entry::UpdateThird => Some(Action::Update),
            Entry::StopThirdAfterFrame => Some(Action::StopAfterFrame),
            Entry::StopThird => Some(Action::Stop),
            Entry::CompleteThirdFrame => Some(Action::CompleteFrame),
            Entry::StartPrimary => Some(Action::StartPrimary),
            Entry::StopPrimary => Some(Action::StopPrimary),
            Entry::CompletePrimary => Some(Action::CompletePrimary),
        }
    }
}

const RECORD_BYTES: usize = 0x12c;

#[repr(C, align(4))]
pub struct Record([u8; RECORD_BYTES]);

const _: () = assert!(size_of::<Request>() == RECORD_BYTES);

impl Record {
    fn request(&self) -> &Request { unsafe { &*(self as *const Self).cast() } }

    fn first<const N: usize>(&self) -> [u8; N] {
        let mut bytes = [0; N];
        bytes.copy_from_slice(&self.0[..N]);
        bytes
    }
}

#[repr(C)]
pub struct Step {
    entry: Entry,
    refused: u32,
    record: Record,
}

#[repr(C)]
pub struct Report {
    steps: u32,
    different: u32,
    outgoing: u32,
    /// The first step with a difference.
    step: u32,
    /// Byte offset in the state, or `IN_CALLS` plus the word's number in the calls.
    place: u32,
    stock: u32,
    owned: u32,
}

const IN_CALLS: usize = 0x10_0000;

#[no_mangle]
pub static mut XM1_REPORT: Report = Report { steps: 0, different: 0, outgoing: 0, step: 0, place: 0, stock: 0, owned: 0 };

static mut BEFORE: State = [0; STATE_WORDS];
static mut AFTER_STOCK: State = [0; STATE_WORDS];
static mut CALLS_OF_STOCK: Calls = Calls::NONE;

#[no_mangle]
#[inline(never)]
extern "C" fn xm1_owned(entry: Entry, record: &Record) {
    if let Some(action) = entry.action() {
        return channel::on_port(action, record.request());
    }
    let mut controller = ProfileGeometry::new(Ram, StockPorts, Profiles::new(StockTables));
    let _ = match entry {
        Entry::Parameters => controller.apply_parameters(&Parameters::from_bytes(record.first())),
        _ => controller.apply_status(&StatusSnapshot::from_bytes(record.first())),
    };
}

fn words(calls: &Calls) -> &[u32] { unsafe { core::slice::from_raw_parts((calls as *const Calls).cast(), size_of::<Calls>() / 4) } }

/// The place and both values of the first word that differs.
fn difference(stock: &[u32], owned: &[u32]) -> Option<(usize, u32, u32)> {
    stock.iter().zip(owned).enumerate().find(|(_, (a, b))| a != b).map(|(index, (a, b))| (index, *a, *b))
}

/// Leaves the state as stock's last step left it.
#[no_mangle]
pub unsafe extern "C" fn xm1_compare(steps: *const Step, count: u32) {
    let report = &mut XM1_REPORT;
    for index in 0..count {
        let step = &*steps.add(index as usize);
        BEFORE = STATE.read();
        record::begin(step.refused);
        match step.entry.action() {
            Some(action) => channel::on_stock(action, step.record.request()),
            None => {
                let stock: extern "C" fn(*const Record) -> u32 = core::mem::transmute(step.entry as usize);
                stock(&step.record);
            }
        }
        AFTER_STOCK = STATE.read();
        CALLS_OF_STOCK = *record::made();

        STATE.write(BEFORE);
        record::begin(step.refused);
        xm1_owned(step.entry, &step.record);
        let in_state = difference(&AFTER_STOCK, &*STATE).map(|(word, a, b)| (word * 4, a, b));
        let in_calls = difference(words(&CALLS_OF_STOCK), words(record::made())).map(|(word, a, b)| (word + IN_CALLS, a, b));
        if let Some((place, stock, owned)) = in_state.or(in_calls) {
            if report.different == 0 {
                (report.step, report.place, report.stock, report.owned) = (index, place as u32, stock, owned);
            }
            report.different += 1;
        }
        report.outgoing += CALLS_OF_STOCK.count;
        report.steps += 1;
        STATE.write(AFTER_STOCK);
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { record::unexpected() }
