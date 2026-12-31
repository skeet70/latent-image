//! The third and the primary operation's entries, called on stock and on the port.

use core::mem::transmute;

use xm1_saclac_profile_geometry::{
    controller::{
        channel::{Parts, ThirdRecords},
        primary::{CropMode, RawRequest},
        status_code, ProfileGeometry,
    },
    ports::StockCode,
    profile::Profiles,
    stock::StockTables,
};

use crate::{
    ports::{Ram, StockPorts},
    record,
};

const RAW_BYTES: usize = 56;

/// For the primary operation `parts` is the crop mode and `extended` starts with the raw frame's request.
#[repr(C)]
pub struct Request {
    parts: u32,
    payloads: u32,
    /// Bits 0 to 3 name the records that are handed over.
    present: u32,
    tracked: u32,
    completion: u32,
    unused: [u32; 3],
    compact: [u8; 10],
    padding: [u8; 2],
    extended: [u8; 68],
    record: [u8; 24],
    fixed: [u8; 164],
}

impl Request {
    fn has(&self, index: u32) -> bool { self.present >> index & 1 != 0 }

    fn raw(&self) -> RawRequest {
        let mut bytes = [0; RAW_BYTES];
        bytes.copy_from_slice(&self.extended[..RAW_BYTES]);
        RawRequest(bytes)
    }

    fn records(&self) -> ThirdRecords<'_> {
        ThirdRecords {
            compact: self.has(0).then_some(&self.compact),
            extended: self.has(1).then_some(&self.extended),
            record: self.has(2).then_some(&self.record),
            fixed: self.has(3).then_some(&self.fixed),
        }
    }

    fn addresses(&self) -> [u32; 4] {
        let records = self.records();
        let address = |bytes: Option<*const u8>| bytes.map_or(0, |at| at as u32);
        [
            address(records.compact.map(|bytes| bytes.as_ptr())),
            address(records.extended.map(|bytes| bytes.as_ptr())),
            address(records.record.map(|bytes| bytes.as_ptr())),
            address(records.fixed.map(|bytes| bytes.as_ptr())),
        ]
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Action {
    Start,
    Update,
    StopAfterFrame,
    Stop,
    CompleteFrame,
    StartPrimary,
    StopPrimary,
    CompletePrimary,
}

type Entry = extern "C" fn(u32, u32, u32, u32, u32, u32, u32, u32) -> u32;

pub fn on_stock(action: Action, request: &Request) {
    let enter = |at: usize| -> Entry { unsafe { transmute(at) } };
    let [compact, extended, rectangles, fixed] = request.addresses();
    let code = match action {
        Action::Start => enter(0xed9f54)(request.parts, request.payloads, compact, extended, rectangles, fixed, request.completion, 0),
        Action::Update => {
            let flags = [0u32, request.tracked << 7];
            enter(0xeda1f4)(flags.as_ptr() as u32, compact, extended, rectangles, fixed, 0, 0, 0)
        }
        Action::StopAfterFrame => enter(0xeda3c8)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::Stop => enter(0xeda448)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::CompleteFrame => {
            enter(0xedb25c)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
        Action::StartPrimary => enter(0xedb630)(request.parts, 0, request.extended.as_ptr() as u32, request.completion, 0, 0, 0, 0),
        Action::StopPrimary => enter(0xed8d20)(0, 0, 0, 0, 0, 0, 0, 0),
        Action::CompletePrimary => {
            enter(0xed84cc)(0, 0, 0, 0, 0, 0, 0, 0);
            0
        }
    };
    record::returned(code);
}

pub fn on_port(action: Action, request: &Request) {
    let mut controller = ProfileGeometry::new(Ram, StockPorts, Profiles::new(StockTables));
    let status = match action {
        Action::Start => controller.start_third(Parts(request.parts), request.payloads == 1, &request.records(), StockCode(request.completion)),
        Action::Update => controller.update_third(request.tracked != 0, &request.records()),
        Action::StopAfterFrame => controller.stop_third_after_frame(),
        Action::Stop => controller.stop_third(),
        Action::CompleteFrame => {
            controller.complete_third_frame();
            Ok(())
        }
        Action::StartPrimary => controller.start_primary(CropMode(request.parts), &request.raw(), StockCode(request.completion)),
        Action::StopPrimary => controller.stop_primary_after_frame(),
        Action::CompletePrimary => {
            controller.complete_primary_frame();
            Ok(())
        }
    };
    record::returned(status_code(status));
}
