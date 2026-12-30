use crate::{flicker, floor};
use core::{mem::{offset_of, transmute}, ptr::read_volatile};

/// The calculation task's receive buffer: header, length, payload address and payload.
const PAYLOAD: u32 = 0x16c_2380;
const CONFIGURATION: u32 = 0x96_ca50;
const FLICKER_STATE: u32 = 0x16d_5554;
/// The cells' brightness, which `0xf7fb04` also reads.
const BRIGHTNESS: u32 = 0x16d_5800;
const FLICKER_EXCHANGE: u32 = 0x16d_5c00;
/// Tables of configuration bytes: twelve words for a frame mode, six for each mains frequency.
const REPEATS: u32 = 0xf7_fb28;
const PERIODS: u32 = 0xf8_0178;

extern "C" {
    fn xm1_stock_scaled(sum: u32, high: u32) -> u32;
    fn xm1_stock_clean(address: u32, bytes: u32);
    fn xm1_stock_trace(point: u32);
    fn xm1_stock_scene_offset(scene: u32, flags: u32, taken: *mut u32);
    fn xm1_stock_divide(dividend: u32, divisor: u32) -> u32;
}

unsafe fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }

fn configured(key: u32) -> u8 { unsafe { read_volatile(load(CONFIGURATION).wrapping_add(key) as *const u8) } }

/// Memory the calculation task alone writes while it runs.
///
/// # Safety
/// `address` holds a `T`, and nothing else borrows it.
unsafe fn owned<T>(address: u32) -> &'static mut T { unsafe { &mut *(address as *mut T) } }

/// The request as stock keeps it, with the answer behind it. The callback receives the address of `status`.
#[repr(C)]
struct FlickerExchange {
    request: flicker::Request,
    status: flicker::Status,
    _50: [u32; 256],
    newest: [u16; 2],
    callback: u32,
}

const _: () = assert!(offset_of!(FlickerExchange, status) == 0x4c && offset_of!(FlickerExchange, newest) == 0x450);

struct Flicker { statistics: u32, quarter: u32 }

impl flicker::Stock for Flicker {
    fn key(&self, key: u32) -> u8 { configured(key) }
    fn timing(&self, table: flicker::Timing, mode: u32, rate: u8, mains: flicker::Mains) -> u8 {
        let words = match table { flicker::Timing::Period => PERIODS, flicker::Timing::Repeats => REPEATS };
        configured(unsafe { load(words.wrapping_add(4 * (12u32.wrapping_mul(mode)).wrapping_add(u32::from(rate) + 6 * mains as u32))) })
    }
    #[inline(always)]
    fn sum(&self, colour: usize, cell: usize) -> u32 { unsafe { load(self.statistics + self.quarter * colour as u32 + 4 * cell as u32) } }
    #[inline(always)]
    fn scaled(&self, sum: u32) -> u32 { unsafe { xm1_stock_scaled(sum, 0) } }
}

/// The calculation task's start-up.
#[no_mangle]
pub extern "C" fn xm1_flicker_start() {
    let state: &mut flicker::State = unsafe { owned(FLICKER_STATE) };
    let request = unsafe { owned::<FlickerExchange>(FLICKER_EXCHANGE) }.request;
    *state = flicker::State::EMPTY;
    state.start(&request, &Flicker { statistics: 0, quarter: 0 });
}

#[no_mangle]
pub extern "C" fn xm1_flicker_message() {
    let exchange: &mut FlickerExchange = unsafe { owned(FLICKER_EXCHANGE) };
    exchange.request = unsafe { *(PAYLOAD as *const flicker::Request) };
    exchange.callback = unsafe { load(PAYLOAD + size_of::<flicker::Request>() as u32) };
    if exchange.request.refresh == 1 { xm1_flicker_start(); }
    let request = &exchange.request;
    let stock = Flicker { statistics: request.statistics, quarter: request.statistics_bytes >> 2 };
    let answer = unsafe { owned::<flicker::State>(FLICKER_STATE) }.frame(request, unsafe { owned(BRIGHTNESS) }, &stock);
    exchange.status = answer.status;
    if let Some(newest) = answer.newest {
        exchange.newest = newest;
        unsafe { xm1_stock_clean(BRIGHTNESS, size_of::<flicker::Plane>() as u32) };
    }
    if exchange.callback != 0 {
        unsafe { transmute::<usize, extern "C" fn(u32, *const flicker::Status)>(exchange.callback as usize)(0, &exchange.status) };
    }
}

struct Floor { statistics: u32 }

impl floor::Stock for Floor {
    fn key(&self, key: u32) -> u8 { configured(key) }
    fn darkest(&self) -> [u32; 2] {
        [0x400, 0xc00].map(|plane| (0..256).map(|cell| unsafe { load(self.statistics + plane + 4 * cell) }).fold(u32::MAX, u32::min))
    }
    fn takes_offset(&self, scene: u32, flags: u16) -> bool {
        let mut taken = 0;
        unsafe { xm1_stock_scene_offset(scene, u32::from(flags), &mut taken) };
        taken == 1
    }
    fn divide(&self, dividend: u32, divisor: u32) -> u32 { unsafe { xm1_stock_divide(dividend, divisor) } }
}

#[no_mangle]
pub extern "C" fn xm1_capture_floor_message() {
    let callback = unsafe { load(PAYLOAD) };
    let request = unsafe { *((PAYLOAD + 4) as *const floor::Request) };
    unsafe { xm1_stock_trace(0x0401_0200) };
    let answer = floor::answer(&request, &Floor { statistics: request.statistics });
    unsafe { xm1_stock_trace(0x1401_0200) };
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn(*const u32)>(callback as usize)(&answer) }; }
}
