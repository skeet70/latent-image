use crate::device::{Device, Refused, Register};
use crate::filters::{self, FifthFilter, First, FourthFilter, LargeFilter, LookupFilter, Primary, Second, SecondFilter, Third, ThirdFilter};
use crate::reader::{self, Bounds, Colour, Features, Input, Mode, Offsets, Output, Plane};
use core::ptr::{read_volatile, write_volatile};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Refused requests. Loaded with the image, in the space the entries leave, and read over USB.
#[link_section = ".data.refused"]
static REFUSED: AtomicU32 = AtomicU32::new(0);

struct Camera;
impl Device for Camera {
    fn read(&mut self, register: Register) -> u32 { unsafe { read_volatile(register.address() as *const u32) } }
    fn write(&mut self, register: Register, value: u32) { unsafe { write_volatile(register.address() as *mut u32, value) } }
}

/// 1 for a request that is not carried out. Stock stops for good there and answers nothing.
#[inline(never)]
fn answer(result: Result<(), Refused>) -> u32 {
    if result.is_err() { REFUSED.store(REFUSED.load(Relaxed).saturating_add(1), Relaxed); }
    result.is_err().into()
}

#[no_mangle]
extern "C" fn xm1_development_drivers_mode(features: Features, mode: &Mode) { reader::set_mode(&mut Camera, features, mode) }
#[no_mangle]
extern "C" fn xm1_development_drivers_offsets(offsets: &Offsets) { reader::set_offsets(&mut Camera, offsets) }
#[no_mangle]
extern "C" fn xm1_development_drivers_bounds(features: Features, bounds: &Bounds) -> u32 { answer(reader::set_bounds(&mut Camera, features, bounds)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_planes(planes: &[Option<&Plane>; 6]) -> u32 { answer(reader::set_planes(&mut Camera, planes)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_colours(first: Option<&Colour>, second: Option<&Colour>, third: Option<&Colour>) -> u32 {
    answer(reader::set_colours(&mut Camera, [first, second, third]))
}
#[no_mangle]
extern "C" fn xm1_development_drivers_extra(word: u32) { reader::set_extra(&mut Camera, word) }
/// Stock's completion interrupt calls it too.
#[no_mangle]
extern "C" fn xm1_development_drivers_tables(a: Option<&Input>, b: Option<&Input>, c: Option<&Output>, d: Option<&Output>, e: Option<&Output>, first: u32) -> u32 {
    answer(reader::set_tables(&mut Camera, [a, b], [c, d, e], first & 1 != 0))
}
#[no_mangle]
extern "C" fn xm1_development_drivers_padding(first: Option<&[u32; 3]>, second: Option<&[u32; 3]>, third: Option<&[u32; 3]>) -> u32 {
    answer(reader::set_padding(&mut Camera, [first, second, third]))
}

#[no_mangle]
extern "C" fn xm1_development_drivers_primary(a: u32, b: u32, c: u32) { filters::switch(&mut Camera, filters::PRIMARY, [a, b, c]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_second(on: u32) { filters::switch(&mut Camera, filters::SECOND, [on]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_third(on: u32) { filters::switch(&mut Camera, filters::THIRD, [on]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_fourth(on: u32) { filters::switch(&mut Camera, filters::FOURTH, [on]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_fifth(on: u32) { filters::switch(&mut Camera, filters::FIFTH, [on]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_lookup(on: u32, length: u32) { filters::switch(&mut Camera, filters::LOOKUP, [on, length]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_large(on: u32, length: u32) { filters::switch(&mut Camera, filters::LARGE, [on, length]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_routing(on: u32) { filters::switch(&mut Camera, filters::ROUTING, [on]) }

#[no_mangle]
extern "C" fn xm1_development_drivers_runtime_first(on: u32) { filters::switch(&mut Camera, filters::RUNTIME_FIRST, [on]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_runtime_second(on: u32) { filters::switch(&mut Camera, filters::RUNTIME_SECOND, [on]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_runtime_third(on: u32) { filters::switch(&mut Camera, filters::RUNTIME_THIRD, [on]) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_first(first: &First) -> u32 { answer(filters::set_first(&mut Camera, first)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_second(second: &Second) -> u32 { answer(filters::set_second(&mut Camera, second)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_third(third: &Third) -> u32 { answer(filters::set_third(&mut Camera, third)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_commit(first: u32, second: u32) { filters::commit(&mut Camera, [first, second]) }

#[no_mangle]
extern "C" fn xm1_development_drivers_set_primary(settings: &Primary) -> u32 { answer(filters::set_primary(&mut Camera, settings)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_second_filter(settings: &SecondFilter) -> u32 { answer(filters::set_second_filter(&mut Camera, settings)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_third_filter(settings: &ThirdFilter) -> u32 { answer(filters::set_third_filter(&mut Camera, settings)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_fourth_filter(settings: &FourthFilter) -> u32 { answer(filters::set_fourth_filter(&mut Camera, settings)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_fifth_filter(settings: &FifthFilter) -> u32 { answer(filters::set_fifth_filter(&mut Camera, settings)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_lookup(settings: &LookupFilter) -> u32 { answer(filters::set_lookup(&mut Camera, settings)) }
#[no_mangle]
extern "C" fn xm1_development_drivers_set_large(settings: &LargeFilter) -> u32 { answer(filters::set_large(&mut Camera, settings)) }
/// Of a centre's words stock takes the lower halves.
#[no_mangle]
extern "C" fn xm1_development_drivers_centre(vertical: u32, horizontal: u32) { filters::set_centre(&mut Camera, filters::CENTRE, vertical as u16, horizontal as u16) }
#[no_mangle]
extern "C" fn xm1_development_drivers_second_centre(vertical: u32, horizontal: u32) { filters::set_centre(&mut Camera, filters::SECOND_CENTRE, vertical as u16, horizontal as u16) }
