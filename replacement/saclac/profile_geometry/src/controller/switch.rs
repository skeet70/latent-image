#![forbid(unsafe_code)]

//! Opening the initialized controller and closing it again, without the timer of stock's
//! diagnostic overlay (0xeeb1d4, 0xeea814).

use super::{Lifecycle, ProfileGeometry, Refusal, Status, Tables};
use crate::memory::Memory;
use crate::ports::SwitchPorts;

impl<M: Memory, P: SwitchPorts, T: Tables> ProfileGeometry<M, P, T> {
    /// 0xed8a38.
    pub fn open(&mut self) -> Status {
        match self.lifecycle() {
            Some(Lifecycle::Open) => Err(Refusal::AlreadyThere),
            Some(Lifecycle::Closed) => {
                self.ports.forget_pipeline();
                self.set_lifecycle(Lifecycle::Open);
                Ok(())
            }
            _ => Err(Refusal::WrongState),
        }
    }

    /// 0xed8a98.
    pub fn close(&mut self) -> Status {
        match self.lifecycle() {
            Some(Lifecycle::Closed) => Err(Refusal::AlreadyThere),
            Some(Lifecycle::Open) => {
                self.set_lifecycle(Lifecycle::Closed);
                Ok(())
            }
            _ => Err(Refusal::WrongState),
        }
    }
}
