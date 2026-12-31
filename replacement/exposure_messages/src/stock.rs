use crate::{colour::{self, Weights}, evaluation};
use core::{mem::transmute, ptr::read_volatile};

/// The payload in the calculation task's receive buffer: the callback, then the request.
const PAYLOAD: u32 = 0x16c_2380;

extern "C" {
    fn xm1_stock_gains(feature: u32, red: *mut u8, blue: *mut u8);
    fn xm1_stock_white_balance(kind: u32, variant: u32, weights: *mut [u16; 4]);
    fn xm1_stock_cell_size(pixels: u32) -> u32;
    fn xm1_stock_scaled(sum: u64) -> u64;
    fn xm1_stock_divide(dividend: u32, divisor: u32) -> u32;
    fn xm1_stock_level(value: u32, reference: u32) -> i32;
    fn xm1_stock_long_level(value: u64, reference: u64) -> i32;
}

unsafe fn load(address: u32) -> u32 { unsafe { read_volatile(address as *const u32) } }

/// Memory the calculation task alone writes while it runs.
///
/// # Safety
/// `address` holds a `T`, and nothing else borrows it.
unsafe fn owned<T>(address: u32) -> &'static mut T { unsafe { &mut *(address as *mut T) } }

/// Where the levels go: brightness, red, green and blue.
#[derive(Clone, Copy)]
#[repr(C)]
struct Places { cells: [u32; 4], cell_classes: u32, _14: u32, faces: [u32; 4], face_classes: u32 }

struct Frame<'a>(&'a evaluation::Request);

impl colour::Stock for Frame<'_> {
    fn gains(&self, feature: u32) -> [u8; 2] {
        let mut gains = [0; 2];
        let [red, blue] = &mut gains;
        unsafe { xm1_stock_gains(feature, red, blue) };
        gains
    }
    fn white_balance(&self) -> Weights {
        let mut weights = [0; 4];
        unsafe { xm1_stock_white_balance(5, 0, &mut weights) };
        let [green, red, blue, _] = weights;
        Weights { green, red, blue }
    }
    fn cell_size(&self, pixels: u32) -> u32 { unsafe { xm1_stock_cell_size(pixels) } }
    #[inline(always)]
    fn scaled(&self, sum: u64) -> u64 { unsafe { xm1_stock_scaled(sum) } }
    fn divide(&self, dividend: u32, divisor: u32) -> u32 { unsafe { xm1_stock_divide(dividend, divisor) } }
    #[inline(always)]
    fn level(&self, value: u32, reference: u32) -> i32 { unsafe { xm1_stock_level(value, reference) } }
    #[inline(always)]
    fn long_level(&self, value: u64, reference: u64) -> i32 { unsafe { xm1_stock_long_level(value, reference) } }
}

impl evaluation::Stock for Frame<'_> {
    #[inline(always)]
    fn cell(&self, cell: usize) -> [u32; 4] { [0, 0x400, 0x800, 0xc00].map(|plane| unsafe { load(self.0.statistics + plane + 4 * cell as u32) }) }
    fn face_size(&self, face: usize) -> [u32; 2] { [0, 4].map(|side| unsafe { load(self.0.face_sizes + 8 * face as u32 + side) }) }
    fn face(&self, face: usize) -> [u64; 4] {
        [0, 8, 16, 24].map(|sum| {
            let at = self.0.face_sums + 32 * face as u32 + sum;
            unsafe { u64::from(load(at)) | u64::from(load(at + 4)) << 32 }
        })
    }
}

/// Stock's handler `0xf496b0`.
#[no_mangle]
pub extern "C" fn xm1_exposure_evaluation_message() {
    let callback = unsafe { load(PAYLOAD) };
    let request = unsafe { *((PAYLOAD + 4) as *const evaluation::Request) };
    let places = unsafe { *((PAYLOAD + 0x68) as *const Places) };
    let mut cells = evaluation::Map { levels: places.cells.map(|at| unsafe { owned(at) }), classes: unsafe { owned(places.cell_classes) } };
    let mut faces = evaluation::Map { levels: places.faces.map(|at| unsafe { owned(at) }), classes: unsafe { owned(places.face_classes) } };
    let answer = evaluation::evaluate(&request, &mut cells, &mut faces, &Frame(&request));
    if callback != 0 { unsafe { transmute::<usize, extern "C" fn(*const evaluation::Answer)>(callback as usize)(&answer) }; }
}
