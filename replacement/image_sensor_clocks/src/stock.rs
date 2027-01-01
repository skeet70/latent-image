use crate::clocks::{self, Board, Divider, Gate, Load, Refused, Request};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

const SELECTIONS: *mut u32 = 0xfff8_8024 as *mut u32;
const DIVIDER_BYTE: u32 = 0x18ff;
/// The sensor's place among the AV clock's users.
const SENSOR: u32 = 0;
const SENSOR_GATE: u32 = 39;

extern "C" {
    fn xm1_image_sensor_clocks_enter_critical() -> u32;
    fn xm1_image_sensor_clocks_leave_critical(saved: u32);
    fn xm1_image_sensor_clocks_configuration(byte: u32) -> u8;
    fn xm1_image_sensor_clocks_set_av_clock(user: u32, on: u32) -> i32;
    /// `place` is the clock in the second byte.
    fn xm1_image_sensor_clocks_request_level(place: u32, requester: u32, level: u32) -> i32;
    fn xm1_image_sensor_clocks_open_gate(gate: u32, handle: *mut u32) -> i32;
    fn xm1_image_sensor_clocks_close_gate(handle: u32) -> i32;
}

/// In stock's place: the open gate's handle, 0 for none. Only the task that switches the sensor uses it.
static GATE: AtomicU32 = AtomicU32::new(0);

struct Camera;
impl Board for Camera {
    fn divider(&mut self) -> Divider { Divider::configured(unsafe { xm1_image_sensor_clocks_configuration(DIVIDER_BYTE) }) }
    fn set_av_clock(&mut self, on: bool) -> Result<(), Refused> {
        if unsafe { xm1_image_sensor_clocks_set_av_clock(SENSOR, on.into()) } == 0 { Ok(()) } else { Err(Refused) }
    }
    fn select(&mut self, divider: Divider) {
        unsafe {
            let saved = xm1_image_sensor_clocks_enter_critical();
            write_volatile(SELECTIONS, read_volatile(SELECTIONS) & !Divider::FIELD | divider as u32);
            xm1_image_sensor_clocks_leave_critical(saved);
        }
    }
    #[inline(never)]
    fn request(&mut self, request: Request) {
        let (place, requester) = match request { Request::Clock9(_) => (0x90f, 1), Request::Clock2(_) => (0x202, 10) };
        unsafe { xm1_image_sensor_clocks_request_level(place, requester, request.level()) };
    }
    fn gate(&mut self) -> Option<Gate> { Gate::new(GATE.load(Relaxed)) }
    fn open_gate(&mut self) -> Result<(), Refused> {
        let mut handle = 0;
        if unsafe { xm1_image_sensor_clocks_open_gate(SENSOR_GATE, &mut handle) } != 0 { return Err(Refused); }
        GATE.store(handle, Relaxed);
        Ok(())
    }
    fn close_gate(&mut self, gate: Gate) -> Result<(), Refused> {
        if unsafe { xm1_image_sensor_clocks_close_gate(gate.get()) } != 0 { return Err(Refused); }
        GATE.store(0, Relaxed);
        Ok(())
    }
}

/// Stock's answer for a service that refused. Stock's list of steps drops it.
const NOT_DONE: i32 = 0x86;
fn answer(result: Result<(), Refused>) -> i32 { if result.is_ok() { 0 } else { NOT_DONE } }
#[no_mangle]
extern "C" fn xm1_image_sensor_clocks_start() -> i32 { answer(clocks::start(&mut Camera)) }
#[no_mangle]
extern "C" fn xm1_image_sensor_clocks_stop() -> i32 { answer(clocks::stop(&mut Camera)) }
#[no_mangle]
extern "C" fn xm1_image_sensor_clocks_request_clock_9(load: u32) { if let Some(load) = Load::new(load) { Camera.request(Request::Clock9(load)); } }
#[no_mangle]
extern "C" fn xm1_image_sensor_clocks_request_clock_2(load: u32) { if let Some(load) = Load::new(load) { Camera.request(Request::Clock2(load)); } }
