use crate::fields::{Configuration, Group, Snapshot};
use crate::parts::{Asked, Done};
use core::ptr::{addr_of_mut, write_volatile};

const REGISTERS: u32 = 0xfff1_9000;
/// The use of the image blocks that the registers' writing asks for.
const PARAMETERS: u32 = 0x1000;

/// Live view's configuration, of which the image pipeline's controller owns the rest.
#[repr(C)]
pub struct ScanConfiguration { _owner: [u32; 83], done: Done, _values: [u8; 0x78], window: [u16; 3] }
const _: () = assert!(core::mem::offset_of!(ScanConfiguration, done) == 0x14c && core::mem::offset_of!(ScanConfiguration, window) == 0x1c8);
/// Which parts of a configuration to compute, by byte, and where their values go.
#[repr(C)]
pub struct Request { asked: [u8; 62], window: [u16; 3] }
/// Stock's block, whose first word nobody looks at.
#[repr(C)]
pub struct Block { _first: u32, _between: [u8; 0x1018], configuration: Configuration }

extern "C" {
    /// Stock's copy of the registers.
    static mut xm1_image_parameters_snapshot: Snapshot;
    fn xm1_image_parameters_acquire(uses: u32) -> u32;
    fn xm1_image_parameters_release(uses: u32, users: u32);
    fn xm1_image_parameters_compute_16(configuration: *mut ScanConfiguration, request: *mut Request, first: *mut u8, second: *mut u8, third: *mut u8);
    fn xm1_image_parameters_choose(configuration: *mut ScanConfiguration, values: *mut Configuration);
    fn xm1_image_parameters_compute_17(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_20a(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_20b(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_21(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_22(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_23(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_24(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_25(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_26(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_27(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_19a(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_19b(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_28(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_29a(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_29b(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_29c(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_29d(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_29e(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_29f(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_30(configuration: *mut ScanConfiguration, request: *mut Request);
    fn xm1_image_parameters_compute_last_30(configuration: *mut ScanConfiguration, request: *mut Request);
}

macro_rules! pack {
    ($($entry:ident $group:literal)*) => {$(
        /// # Safety
        ///
        /// Both pointers are valid for their types and nobody else writes there. The same holds for all entries below.
        #[no_mangle]
        unsafe extern "C" fn $entry(registers: *mut Snapshot, configuration: *const Configuration) {
            const GROUP: Group = match Group::new($group) { Some(group) => group, None => panic!() };
            unsafe { GROUP.pack(&*configuration, &mut *registers) };
        }
    )*};
}
pack! {
    xm1_image_parameters_pack_0 0
    xm1_image_parameters_pack_1 1
    xm1_image_parameters_pack_2 2
    xm1_image_parameters_pack_3 3
    xm1_image_parameters_pack_4 4
    xm1_image_parameters_pack_5 5
    xm1_image_parameters_pack_6 6
    xm1_image_parameters_pack_7 7
    xm1_image_parameters_pack_8 8
    xm1_image_parameters_pack_9 9
    xm1_image_parameters_pack_10 10
    xm1_image_parameters_pack_11 11
    xm1_image_parameters_pack_12 12
    xm1_image_parameters_pack_13 13
    xm1_image_parameters_pack_14 14
}

#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_pack_done(block: *const Block, done: Done) {
    unsafe { done.pack(&(*block).configuration, &mut *addr_of_mut!(xm1_image_parameters_snapshot)) };
}
#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_write_done(_: *const Block, done: Done) { unsafe { write(done) } }
#[inline(never)]
unsafe fn write(done: Done) {
    unsafe {
        let users = xm1_image_parameters_acquire(PARAMETERS);
        done.write(&*addr_of_mut!(xm1_image_parameters_snapshot), |offset, word| write_volatile((REGISTERS + offset) as *mut u32, word));
        xm1_image_parameters_release(PARAMETERS, users);
    }
}
#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_clear_done(done: *mut Done) { unsafe { *done = Done(0) }; }
#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_release_uses(uses: u32) { unsafe { xm1_image_parameters_release(uses, 0) }; }
#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_release_parameters() { unsafe { xm1_image_parameters_release(PARAMETERS, 2) }; }
#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_choose_for(configuration: *mut ScanConfiguration, block: *mut Block) {
    unsafe { xm1_image_parameters_choose(configuration, addr_of_mut!((*block).configuration)) };
}

unsafe fn mark(configuration: *mut ScanConfiguration, bit: u8) { unsafe { (*configuration).done.0 |= 1 << bit }; }
/// A part whose values stock's bodies compute, and its bit in `Done`.
struct Part { asked: Asked, bit: u8, compute: &'static [unsafe extern "C" fn(*mut ScanConfiguration, *mut Request)] }
#[inline(never)]
unsafe fn compute(part: &Part, configuration: *mut ScanConfiguration, request: *mut Request) {
    unsafe {
        if !part.asked.by(|at| (*request).asked.get(at as usize).copied().unwrap_or_default()) { return; }
        for compute in part.compute { compute(configuration, request); }
        mark(configuration, part.bit);
    }
}

#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_mark_16(configuration: *mut ScanConfiguration, request: *mut Request) { unsafe { compute_16(configuration, request) } }
#[inline(never)]
unsafe fn compute_16(configuration: *mut ScanConfiguration, request: *mut Request) {
    let at = |offset: usize| request.cast::<u8>().wrapping_add(offset);
    unsafe {
        xm1_image_parameters_compute_16(configuration, request, at(6), at(15), at(19));
        mark(configuration, 16);
    }
}
#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_ask_first(asked: u8, request: *mut Request) { unsafe { (*request).asked[0] = asked }; }
#[no_mangle]
unsafe extern "C" fn xm1_image_parameters_mark_18(configuration: *mut ScanConfiguration, request: *mut Request) {
    unsafe {
        if (*request).asked[2] != 1 { return; }
        let [first, second, third] = (*configuration).window;
        (*request).window = [first, second, third];
        mark(configuration, 18);
    }
}
macro_rules! marks {
    ($($entry:ident: $asked:expr, $bit:literal, [$($compute:ident),*];)*) => {$(
        #[no_mangle]
        unsafe extern "C" fn $entry(configuration: *mut ScanConfiguration, request: *mut Request) {
            unsafe { compute(&const { Part { asked: $asked, bit: $bit, compute: &[$($compute),*] } }, configuration, request) }
        }
    )*};
}
marks! {
    xm1_image_parameters_mark_17: Asked::One(1), 17, [xm1_image_parameters_compute_17];
    xm1_image_parameters_mark_20: Asked::One(3), 20, [xm1_image_parameters_compute_20a, xm1_image_parameters_compute_20b];
    xm1_image_parameters_mark_21: Asked::One(4), 21, [xm1_image_parameters_compute_21];
    xm1_image_parameters_mark_22: Asked::One(5), 22, [xm1_image_parameters_compute_22];
    xm1_image_parameters_mark_23: Asked::One(7), 23, [xm1_image_parameters_compute_23];
    xm1_image_parameters_mark_24: Asked::One(8), 24, [xm1_image_parameters_compute_24];
    xm1_image_parameters_mark_25: Asked::One(9), 25, [xm1_image_parameters_compute_25];
    xm1_image_parameters_mark_26: Asked::One(10), 26, [xm1_image_parameters_compute_26];
    xm1_image_parameters_mark_27: Asked::One(11), 27, [xm1_image_parameters_compute_27];
    xm1_image_parameters_mark_19: Asked::Always, 19, [xm1_image_parameters_compute_19a, xm1_image_parameters_compute_19b];
    xm1_image_parameters_mark_28: Asked::One(15), 28, [xm1_image_parameters_compute_28];
    xm1_image_parameters_mark_29: Asked::Set(16), 29, [xm1_image_parameters_compute_29a, xm1_image_parameters_compute_29b, xm1_image_parameters_compute_29c, xm1_image_parameters_compute_29d, xm1_image_parameters_compute_29e, xm1_image_parameters_compute_29f];
    xm1_image_parameters_mark_30: Asked::One(17), 30, [xm1_image_parameters_compute_30];
    xm1_image_parameters_mark_last_30: Asked::Set(18), 30, [xm1_image_parameters_compute_last_30];
}
