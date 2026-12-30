#![cfg_attr(target_arch = "arm", no_std)]
#![cfg_attr(not(target_arch = "arm"), allow(dead_code))]

#[path = "../first_stage/engine.rs"]
mod engine;
#[cfg(target_arch = "arm")]
mod decoder_native;
#[cfg(target_arch = "arm")]
pub use decoder_native::{task60_feed, task60_finish, task60_init, task60_quarantine, xm1_decoder_init, xm1_decoder_feed, xm1_decoder_progress, xm1_decoder_complete, xm1_decoder_finish};
pub use engine::{Destination, Source};

#[allow(dead_code)]
#[path = "../embassy_platform/src/clock.rs"]
mod timer_contract;

use core::num::{NonZeroI32, NonZeroU64};
use engine::{Bus, Framing, JobLength};

pub struct RemainingCounts(NonZeroU64);

impl RemainingCounts {
    pub const fn new(counts: u64) -> Option<Self> {
        match NonZeroU64::new(counts) { Some(counts) => Some(Self(counts)), None => None }
    }
}

#[derive(Debug)]
pub enum DecoderFailure {
    Expired,
    AlreadyOwned,
    Kernel(NonZeroI32),
    Unproved,
    /// The record's header does not describe the expected image, or the engine produced another size.
    Malformed,
}

/// What the caller's segment table says of the image: its decoded size and the bytes its record may occupy.
#[derive(Clone, Copy)]
pub struct ImageExtent { pub decoded: u32, pub stored: u32 }

/// The standalone image keeps stock's arithmetic.
const BOUNDED: bool = cfg!(not(decoder_standalone));
const HEADER_BYTES: u32 = 20;

#[derive(Clone, Copy)]
struct Budget<'a>(Option<&'a dyn Fn() -> Option<RemainingCounts>>);

impl Budget<'_> {
    fn live(self) -> bool { self.0.is_none_or(|sample| sample().is_some()) }
    fn check(self) -> Result<(), DecoderFailure> {
        if self.live() { Ok(()) } else { Err(DecoderFailure::Expired) }
    }
    fn wait(self) -> Result<Wait, DecoderFailure> {
        match self.0 {
            Some(sample) => sample().map(Wait::within).ok_or(DecoderFailure::Expired),
            None => Ok(Wait::FOREVER),
        }
    }
    fn owned(self) -> bool { self.0.is_some() }
}

#[derive(Clone, Copy)]
struct Wait(u32);

impl Wait {
    const FOREVER: Self = Self(u32::MAX);
    fn within(remaining: RemainingCounts) -> Self {
        // The timer starts at the next tick and tests expiry before advancing.
        let ticks = (remaining.0.get() / u64::from(timer_contract::RELOAD)).saturating_sub(1);
        let ticks = ticks.min((i32::MAX / 10) as u64) as i32;
        Self((ticks * 10) as u32)
    }
}

#[derive(Clone, Copy)]
struct Address(u32);
#[derive(Clone, Copy)]
struct Bytes(u32);
#[derive(Clone, Copy)]
struct Task(u32);
#[derive(Clone, Copy)]
struct Handle(u32);
#[derive(Clone, Copy)]
#[repr(transparent)]
struct ServiceStatus(i32);

impl ServiceStatus {
    fn succeeded(self) -> bool { self.0 == 0 }
    fn check(self) -> Result<(), DecoderFailure> {
        match NonZeroI32::new(self.0) { Some(code) => Err(DecoderFailure::Kernel(code)), None => Ok(()) }
    }
}
#[derive(Clone, Copy)]
enum Flag { Clear, Set }

impl Flag {
    const CLEAR: Self = Self::Clear;
    const SET: Self = Self::Set;
    fn is_zero(self) -> bool { matches!(self, Self::Clear) }
    fn is_one(self) -> bool { matches!(self, Self::Set) }
}

trait Word: Copy {
    fn decode(value: u32) -> Self;
    fn encode(self) -> u32;
}

macro_rules! word {
    ($($name:ident),+) => { $(impl Word for $name {
        fn decode(value: u32) -> Self { Self(value) }
        fn encode(self) -> u32 { self.0 }
    })+ };
}
word!(Address, Bytes, Task, Handle, Source, Destination);

impl Word for Flag {
    fn decode(value: u32) -> Self { if value == 0 { Self::Clear } else { Self::Set } }
    fn encode(self) -> u32 { match self { Self::Clear => 0, Self::Set => 1 } }
}

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Stage { Idle, Legacy, Streaming, Complete, Quarantined }

impl Word for Stage {
    fn decode(value: u32) -> Self {
        match value { 0 => Self::Idle, 1 => Self::Legacy, 2 => Self::Streaming, 3 => Self::Complete, _ => Self::Quarantined }
    }
    fn encode(self) -> u32 { self as u32 }
}

#[repr(transparent)]
struct StateCell<T> { word: core::sync::atomic::AtomicU32, marker: core::marker::PhantomData<T> }
impl<T> StateCell<T> {
    const fn zero() -> Self { Self { word: core::sync::atomic::AtomicU32::new(0), marker: core::marker::PhantomData } }
}

#[repr(C)]
struct State {
    owned: StateCell<Flag>,
    stage: StateCell<Stage>,
    clock: StateCell<Handle>,
    final_started: StateCell<Flag>,
    consumed: StateCell<Bytes>,
    irq: StateCell<Handle>,
    header: StateCell<Address>,
    available: StateCell<Bytes>,
    output: StateCell<Destination>,
    input: StateCell<Source>,
    active: StateCell<Flag>,
    produced: StateCell<Bytes>,
    task: StateCell<Task>,
}

#[no_mangle]
static XM1_DECODER_STATE: State = State {
    owned: StateCell::zero(), stage: StateCell::zero(), clock: StateCell::zero(),
    final_started: StateCell::zero(), consumed: StateCell::zero(), irq: StateCell::zero(),
    header: StateCell::zero(), available: StateCell::zero(), output: StateCell::zero(),
    input: StateCell::zero(), active: StateCell::zero(), produced: StateCell::zero(), task: StateCell::zero(),
};

#[derive(Clone, Copy)]
struct StateOffset(usize);
struct Cell<T> { offset: StateOffset, marker: core::marker::PhantomData<T> }
impl<T> Copy for Cell<T> {}
impl<T> Clone for Cell<T> { fn clone(&self) -> Self { *self } }
impl<T> Cell<T> {
    const fn at(offset: usize) -> Self { Self { offset: StateOffset(offset), marker: core::marker::PhantomData } }
}

const OWNED: Cell<Flag> = Cell::at(core::mem::offset_of!(State, owned));
const STAGE: Cell<Stage> = Cell::at(core::mem::offset_of!(State, stage));
const CLOCK: Cell<Handle> = Cell::at(core::mem::offset_of!(State, clock));
const FINAL: Cell<Flag> = Cell::at(core::mem::offset_of!(State, final_started));
const CONSUMED: Cell<Bytes> = Cell::at(core::mem::offset_of!(State, consumed));
const IRQ: Cell<Handle> = Cell::at(core::mem::offset_of!(State, irq));
const HEADER: Cell<Address> = Cell::at(core::mem::offset_of!(State, header));
const AVAILABLE: Cell<Bytes> = Cell::at(core::mem::offset_of!(State, available));
const OUTPUT: Cell<Destination> = Cell::at(core::mem::offset_of!(State, output));
const INPUT: Cell<Source> = Cell::at(core::mem::offset_of!(State, input));
const ACTIVE: Cell<Flag> = Cell::at(core::mem::offset_of!(State, active));
const PRODUCED: Cell<Bytes> = Cell::at(core::mem::offset_of!(State, produced));
const TASK: Cell<Task> = Cell::at(core::mem::offset_of!(State, task));

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
enum Resource { Engine = 0x2b, Stream = 0x48 }
#[derive(Clone, Copy)]
enum Callback { Progress, Final }
#[derive(Clone, Copy)]
#[repr(u32)]
enum RouteLevel { Released = 0, Held = 8 }
#[derive(Clone, Copy)]
#[repr(u32)]
enum Marker { Wait = 0x7819d0, FinalWait = 0x7819d8, End = 0x7819e0 }

trait Port: Bus {
    fn load<T: Word>(&mut self, cell: Cell<T>) -> T;
    fn store<T: Word>(&mut self, cell: Cell<T>, value: T);
    fn word(&mut self, address: Address) -> u32;
    fn byte(&mut self, address: Address) -> u8;
    fn task(&mut self) -> Task;
    fn take(&mut self, resource: Resource, wait: Wait) -> ServiceStatus;
    fn give(&mut self, resource: Resource) -> ServiceStatus;
    fn route(&mut self, level: RouteLevel) -> ServiceStatus;
    fn reserve_clock(&mut self) -> ServiceStatus;
    fn release_clock(&mut self, handle: Handle) -> ServiceStatus;
    fn attach(&mut self, callback: Callback) -> ServiceStatus;
    fn detach(&mut self, handle: Handle) -> ServiceStatus;
    fn marker(&mut self, marker: Marker);
}

struct Decoder<P: Port> { port: P }
impl<P: Port> Decoder<P> {
    fn new(port: P) -> Self { Self { port } }

    fn ready(&mut self) -> Result<(), DecoderFailure> {
        if self.port.load(OWNED).is_one() && matches!(self.port.load(STAGE), Stage::Legacy | Stage::Streaming) { Ok(()) }
        else { Err(DecoderFailure::Unproved) }
    }

    #[inline(never)]
    fn take(&mut self, resource: Resource, budget: Budget<'_>) -> Result<(), DecoderFailure> {
        let status = self.port.take(resource, budget.wait()?);
        if resource == Resource::Engine && status.succeeded() { self.port.store(OWNED, Flag::SET); }
        budget.check()?;
        if budget.owned() || resource == Resource::Engine { status.check()?; }
        Ok(())
    }

    fn quarantine(&mut self) {
        self.port.store(STAGE, Stage::Quarantined);
    }

    fn stop(&mut self, budget: Budget<'_>) -> Result<(), DecoderFailure> {
        if self.port.load(OWNED).is_one() {
            if budget.owned() {
                budget.check()?;
                self.port.store(ACTIVE, Flag::CLEAR);
            } else {
                self.port.store(OWNED, Flag::CLEAR);
                self.port.store(STAGE, Stage::Idle);
            }
            engine::close(&mut self.port);
            budget.check()?;
            let route = self.port.route(RouteLevel::Released);
            if budget.owned() { route.check()?; }
            budget.check()?;
            let handle = self.port.load(CLOCK);
            let clock = self.port.release_clock(handle);
            if budget.owned() { clock.check()?; }
            self.port.store(CLOCK, Handle(0));
            budget.check()?;
            self.port.give(Resource::Engine).check()?;
            if budget.owned() { self.port.store(OWNED, Flag::CLEAR); }
        }
        Ok(())
    }

    fn program(&mut self, source: Source, destination: Destination, length: Bytes, framing: Framing) -> Result<(), DecoderFailure> {
        self.ready()?;
        engine::program(&mut self.port, source, destination, JobLength::from_register_field(length.0), framing);
        Ok(())
    }

    fn kick(&mut self) -> Result<(), DecoderFailure> {
        self.ready()?;
        engine::trigger(&mut self.port);
        Ok(())
    }

    fn length(&mut self) -> Bytes {
        let header = self.port.load(HEADER);
        Bytes(self.port.word(Address(header.0.wrapping_add(4))))
    }

    fn ready_length(&mut self, header: Address, available: Bytes) -> Result<Bytes, DecoderFailure> {
        let length = self.port.word(Address(header.0.wrapping_add(4)));
        if length <= available.0 { return Ok(Bytes(length.wrapping_sub(20))); }
        let page = self.port.word(Address(header.0.wrapping_add(12)));
        if page == 0 { return Err(DecoderFailure::Unproved); }
        Ok(Bytes((available.0 / page * page).wrapping_sub(20)))
    }

    fn admit(&mut self, loaded: Bytes, image: ImageExtent) -> Result<(), DecoderFailure> {
        let header = self.port.load(HEADER);
        let decoded = self.port.word(header);
        let length = self.length().0;
        let page = self.port.word(Address(header.0.wrapping_add(12)));
        if decoded == image.decoded && length > HEADER_BYTES && length <= image.stored && page > HEADER_BYTES && page <= loaded.0 { Ok(()) }
        else { Err(DecoderFailure::Malformed) }
    }

    /// `ready`, or the last page end before it that one job reaches from `consumed`.
    fn one_job(&mut self, ready: Bytes, consumed: Bytes) -> Result<Bytes, DecoderFailure> {
        if !BOUNDED || self.port.load(STAGE) != Stage::Streaming || ready.0.saturating_sub(consumed.0) <= JobLength::MAX { return Ok(ready); }
        let header = self.port.load(HEADER);
        let page = self.port.word(Address(header.0.wrapping_add(12)));
        let reach = consumed.0 + HEADER_BYTES + JobLength::MAX;
        match reach.checked_rem(page) { Some(over) => Ok(Bytes(reach - over - HEADER_BYTES)), None => Err(DecoderFailure::Malformed) }
    }

    #[cfg_attr(not(decoder_standalone), inline(always))]
    fn attach_next(&mut self, ready: Bytes, available: Bytes, total: Bytes) -> Result<(), DecoderFailure> {
        if total.0 == available.0 && (!BOUNDED || ready.0 == total.0.wrapping_sub(HEADER_BYTES)) {
            self.port.store(FINAL, Flag::SET);
            self.attach(Callback::Final)
        } else { self.attach(Callback::Progress) }
    }

    fn submit_tail(&mut self, length: Bytes) -> Result<(), DecoderFailure> {
        let source = self.port.load(INPUT);
        let consumed = self.port.load(CONSUMED);
        let output = self.port.load(OUTPUT);
        let produced = self.port.load(PRODUCED);
        let header = self.port.load(HEADER);
        let framing = Framing::from_header_mode(self.port.byte(Address(header.0.wrapping_add(16))));
        self.program(Source(source.0.wrapping_add(consumed.0)), Destination(output.0.wrapping_add(produced.0)), length, framing)
    }

    fn prepare_stream(&mut self, destination: Destination, staging: Source) {
        let staging = staging.0 | 0x40000000;
        self.port.store(HEADER, Address(staging));
        self.port.store(INPUT, Source(staging.wrapping_add(20)));
        self.port.store(OUTPUT, Destination(destination.0 | 0x40000000));
        self.port.store(PRODUCED, Bytes(0));
        self.port.store(AVAILABLE, Bytes(0));
        self.port.store(CONSUMED, Bytes(0));
        self.port.store(FINAL, Flag::CLEAR);
        self.port.store(ACTIVE, Flag::CLEAR);
        let task = self.port.task();
        self.port.store(TASK, task);
    }

    #[inline(never)]
    fn init(&mut self, destination: Destination, staging: Source, budget: Budget<'_>) -> Result<(), DecoderFailure> {
        let owned = self.port.load(OWNED).is_one();
        if (owned && budget.owned()) || self.port.load(STAGE) == Stage::Quarantined { return Err(DecoderFailure::AlreadyOwned); }
        budget.check()?;
        self.prepare_stream(destination, staging);
        self.take(Resource::Stream, budget)?;
        if !owned { self.take(Resource::Engine, budget)?; }
        let route = self.port.route(RouteLevel::Held);
        if budget.owned() { route.check()?; }
        budget.check()?;
        let clock = self.port.reserve_clock();
        if budget.owned() {
            clock.check()?;
            if self.port.load(CLOCK).0 == 0 { return Err(DecoderFailure::Unproved); }
        }
        if !engine::reset_before(&mut self.port, || budget.live()) { return Err(DecoderFailure::Expired); }
        self.port.store(STAGE, if budget.owned() { Stage::Streaming } else { Stage::Legacy });
        Ok(())
    }

    #[cfg_attr(not(decoder_standalone), inline(always))]
    fn attach(&mut self, kind: Callback) -> Result<(), DecoderFailure> {
        let status = self.port.attach(kind);
        if self.port.load(STAGE) == Stage::Streaming {
            status.check()?;
            if self.port.load(IRQ).0 == 0 { return Err(DecoderFailure::Unproved); }
        }
        Ok(())
    }

    fn feed(&mut self, loaded: Bytes, budget: Budget<'_>) -> Result<(), DecoderFailure> {
        budget.check()?;
        if self.port.load(AVAILABLE).0 > loaded.0 || loaded.0 <= 20 || !self.port.load(FINAL).is_zero() { return Ok(()); }
        let total = self.length();
        let loaded = Bytes(loaded.0.min(total.0));
        self.port.store(AVAILABLE, loaded);
        if !self.port.load(ACTIVE).is_zero() { return Ok(()); }
        let header = self.port.load(HEADER);
        let ready = self.ready_length(header, loaded)?;
        let consumed = self.port.load(CONSUMED);
        if ready.0 <= consumed.0 { return Ok(()); }
        let ready = self.one_job(ready, consumed)?;
        self.port.store(ACTIVE, Flag::SET);
        self.attach_next(ready, loaded, total)?;
        budget.check()?;
        self.submit_tail(Bytes(ready.0.wrapping_sub(consumed.0)))?;
        self.port.store(CONSUMED, ready);
        self.kick()
    }

    #[cfg_attr(not(decoder_standalone), inline(always))]
    fn account(&mut self) -> Result<(), DecoderFailure> {
        self.ready()?;
        let strict = self.port.load(STAGE) == Stage::Streaming;
        let complete = !strict || engine::completed(&mut self.port) == Ok(true);
        let count = engine::take_output(&mut self.port);
        let mut overrun = false;
        if complete {
            let produced = self.port.load(PRODUCED);
            let produced = Bytes(produced.0.wrapping_add(count));
            self.port.store(PRODUCED, produced);
            if BOUNDED && strict {
                let header = self.port.load(HEADER);
                overrun = produced.0 > self.port.word(header);
            }
        }
        let handle = self.port.load(IRQ);
        let status = self.port.detach(handle);
        if strict { status.check()?; }
        self.port.store(IRQ, Handle(0));
        if overrun { return Err(DecoderFailure::Malformed); }
        if complete { Ok(()) } else { Err(DecoderFailure::Unproved) }
    }

    fn acknowledge_quarantined_irq(&mut self) {
        if self.port.load(ACTIVE).is_one() && self.port.load(CLOCK).0 != 0 {
            engine::acknowledge(&mut self.port);
        }
    }

    fn progress(&mut self) -> Result<(), DecoderFailure> {
        self.account()?;
        let available = self.port.load(AVAILABLE);
        let consumed = self.port.load(CONSUMED);
        let mut active = Flag::CLEAR;
        if consumed.0 < available.0.wrapping_sub(20) {
            let header = self.port.load(HEADER);
            let ready = self.ready_length(header, available)?;
            if consumed.0 < ready.0 {
                let ready = self.one_job(ready, consumed)?;
                let total = self.length();
                self.attach_next(ready, available, total)?;
                self.submit_tail(Bytes(ready.0.wrapping_sub(consumed.0)))?;
                self.port.store(CONSUMED, ready);
                self.kick()?;
                active = Flag::SET;
            }
        }
        self.port.store(ACTIVE, active);
        Ok(())
    }

    fn complete(&mut self) -> Result<(), DecoderFailure> {
        self.account()?;
        if self.port.load(TASK).0 != 0 {
            let status = self.port.give(Resource::Stream);
            if self.port.load(STAGE) == Stage::Streaming {
                status.check()?;
                self.port.store(STAGE, Stage::Complete);
            }
        }
        Ok(())
    }

    fn await_owned_completion(&mut self, budget: Budget<'_>) -> Result<(), DecoderFailure> {
        budget.check()?;
        if !matches!(self.port.load(STAGE), Stage::Streaming | Stage::Complete)
            || self.port.load(ACTIVE).is_zero() || self.port.load(AVAILABLE).0 != self.length().0
        {
            return Err(DecoderFailure::Unproved);
        }
        self.port.marker(Marker::Wait);
        self.take(Resource::Stream, budget)?;
        if self.port.load(STAGE) != Stage::Complete { return Err(DecoderFailure::Unproved); }
        let header = self.port.load(HEADER);
        if self.port.load(PRODUCED).0 != self.port.word(header) { return Err(DecoderFailure::Malformed); }
        Ok(())
    }

    fn await_legacy_completion(&mut self) -> Result<(), DecoderFailure> {
        let budget = Budget(None);
        let total = self.length();
        self.port.store(AVAILABLE, total);
        if self.port.load(ACTIVE).is_one() {
            self.port.marker(Marker::Wait);
            self.take(Resource::Stream, budget)?;
        }
        if self.port.load(FINAL).is_zero() {
            self.attach(Callback::Final)?;
            let total = self.length();
            let consumed = self.port.load(CONSUMED);
            self.submit_tail(Bytes(total.0.wrapping_sub(consumed.0).wrapping_sub(20)))?;
            self.kick()?;
            self.port.marker(Marker::FinalWait);
            self.take(Resource::Stream, budget)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn finish(&mut self, budget: Budget<'_>) -> Result<(), DecoderFailure> {
        if budget.owned() { self.await_owned_completion(budget)?; }
        else { self.await_legacy_completion()?; }
        self.stop(budget)?;
        budget.check()?;
        let status = self.port.give(Resource::Stream);
        if budget.owned() {
            status.check()?;
            budget.check()?;
            self.port.store(STAGE, Stage::Idle);
        }
        self.port.marker(Marker::End);
        Ok(())
    }
}

#[cfg(test)]
#[path = "decoder_tests.rs"]
mod tests;
