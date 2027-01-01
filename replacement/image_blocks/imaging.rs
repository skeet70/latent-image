//! The blocks whose settings `xm1_saclac_imaging` makes. Root drives them too, through the same crate, so their session records
//! stay where stock has them and in stock's form until Root uses these types: `0x820f30` output channels, `0x820f40`
//! statistics, `0x820f88` levels. Every change is inside the cross-core critical section, by `driver::acquire` and
//! `driver::release` alone:
//!
//! | Word | Changed by |
//! | --- | --- |
//! | holder | who begins or ends a session |
//! | last operation | the same, and Root at each request, outside the critical section; only stock's log reads it |
//! | active session | who begins one, and the holder who ends it |
//! | next session | who begins one |
//!
//! A start-up or a stop leaves them alone. Nobody waits for a session: a second caller is refused and goes on without one.
use crate::{Error, Handle, Telemetry, Waiting};
use bounded_wait::{camera, Timer};
use xm1_saclac_imaging::driver::{self, Client, Event, Exclusion, Fault, Isp, Operation, ParameterFault, Record, Refusal, Register, Unit};
use xm1_saclac_imaging::stock::{parse_session, session_word, StockIsp};

/// A block's cross-core critical section and its telemetry.
pub trait Place: Exclusion + Copy {
    /// Inside the critical section.
    fn telemetry(self, act: impl FnOnce(&mut Telemetry));
}
/// The blocks' registers and records.
pub struct Blocks<P>(StockIsp<P>);
impl<P: Place> Blocks<P> {
    pub const fn new(place: P) -> Self { Self(StockIsp { exclusion: place }) }
    /// Counts a request the block does not take.
    #[inline(never)]
    pub fn refused(&mut self) -> i32 {
        self.0.exclusion.telemetry(Telemetry::refuse);
        Error::Argument as i32
    }
}
impl<P: Place> Timer for Blocks<P> {
    fn count(&mut self) -> u32 { camera::count() }
    fn reload(&mut self) -> u32 { camera::reload() }
}
impl<P: Place> Waiting for Blocks<P> {
    fn note(&mut self, act: impl FnOnce(&mut Telemetry)) { self.0.exclusion.telemetry(act); }
}
impl<P: Place> Isp for Blocks<P> {
    fn read(&mut self, register: Register) -> u32 { self.0.read(register) }
    fn write(&mut self, register: Register, value: u32) { self.0.write(register, value); }
    fn record(&mut self, unit: Unit) -> Record { self.0.record(unit) }
    fn set_record(&mut self, unit: Unit, record: Record) { self.0.set_record(unit, record); }
    /// Only stock's log reads a record's last operation.
    fn note(&mut self, _: Unit, _: Operation) {}
    /// Stock logs all of them. A session that is not the holder's changes nothing: stock's callers go on without it.
    fn log(&mut self, event: Event) {
        if let Event::Refused { fault: Fault::Parameter, .. } = event { self.0.exclusion.telemetry(Telemetry::refuse); }
    }
    fn exclusive<R>(&mut self, body: impl FnOnce(&mut Self) -> R) -> R {
        let place = self.0.exclusion;
        place.run(|| body(self))
    }
}

/// Stock's session: who asks, and the handle.
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct SessionWords { pub caller: u32, pub handle: Handle }
#[inline(never)]
pub fn acquire<P: Place>(blocks: &mut Blocks<P>, unit: Unit, session: &mut SessionWords) -> i32 {
    let acquired = driver::acquire(blocks, unit, Client(session.caller));
    session.handle = session_word(acquired.ok());
    logged(acquired.map(|_| ()))
}
#[inline(never)]
pub fn release<P: Place>(blocks: &mut Blocks<P>, unit: Unit, caller: u32, handle: Handle) -> i32 { logged(driver::release(blocks, unit, Client(caller), parse_session(handle))) }

/// The driver has counted its refusal.
pub fn logged(result: Result<(), Refusal>) -> i32 { result.err().map_or(0, |refusal| match refusal { Refusal::Parameter => Error::Argument, Refusal::Busy | Refusal::WrongSession => Error::Handle } as i32) }
/// Carries out a request, or counts it as refused.
pub fn on_request<P: Place, T>(blocks: &mut Blocks<P>, request: Result<T, ParameterFault>, act: impl FnOnce(&mut Blocks<P>, T) -> Result<(), Refusal>) -> i32 {
    match request { Ok(request) => logged(act(blocks, request)), Err(_) => blocks.refused() }
}
