//! Stock's side: the entry of its file open, its two folder searches and its folder pages. All of it runs on Task 28.

use crate::{below_dcim, creates, holds, Failure, Folder, Format, Name, Slot, Stem};
use core::ptr::{addr_of, read_volatile, write_volatile};

extern "C" {
    /// 0x701634 past the branch to [`xm1_create_open`].
    fn create_stock_open(path: *const u8, mode: u32, index: u32, word: u32) -> u32;
    /// 0x7044f4
    fn create_search_fat(search: *mut Search) -> u32;
    /// 0x707644
    fn create_search_exfat(search: *mut Search) -> u32;
    /// 0x709390. It writes `failure` on success too.
    fn create_folder_page(volume: u32, sector: u32, sectors: u32, failure: *mut u32, workspace: u32) -> *const Slot;
    /// 0x708554. `next` is all ones at a chain's end.
    fn create_next_cluster(volume: u32, cluster: u32, next: *mut u32) -> u32;
    /// 0x70a4dc
    fn create_cluster_used(volume: u32, cluster: u32, used: *mut u8) -> u32;
    /// 0x702444
    fn create_cluster_sector(volume: u32, cluster: u32, sector: u32) -> u32;
}

/// The record both searches take.
#[repr(C)]
pub struct Search {
    status: u16,
    kinds: u16,
    volume: u32,
    fixed_root: u16,
    workspace: u16,
    cluster: u32,
    sector: u32,
    slot: u32,
    name: [u8; 11],
}

/// The status a create hands to its search.
const CREATE: u16 = 0xff;
const NOT_FOUND: u32 = 0x10a;
const CHAIN_UNREADABLE: u32 = 0x102;
const FOLDER_UNREADABLE: u32 = 0x104;
/// The open's result for a taken name. `file_service` hands it on as status 10.
const NAME_TAKEN: u32 = 21;

/// The open's result for a folder that does not exist, in a mode that creates none.
const NO_FOLDER: u32 = 8;
const NAME_FREE: u32 = 0;

/// Holds the address of stock's volume records.
const VOLUMES: u32 = 0x8f_c87c;
const VOLUME_BYTES: u32 = 0xa4;
const EXFAT: u8 = 3;
const END_OF_CHAIN: u32 = u32::MAX;
const SLOTS: usize = 16;
/// A folder of 65,536 files on exFAT. A loop in the chain ends here.
const LONGEST_FOLDER: u32 = 0x3000;

#[derive(Clone, Copy, Eq, PartialEq)]
#[repr(u32)]
enum Guard {
    Open = 0,
    Armed = 1,
    /// The second file of the picture whose first was created last: only its own name counts.
    ArmedForPartner = 2,
    Asked = 3,
    Taken = 4,
    Free = 5,
}

#[link_section = ".data.guard"]
#[export_name = "create_guard"]
static mut GUARD: Guard = Guard::Open;

/// The last picture file created.
#[link_section = ".data.guard_created"]
#[export_name = "create_last"]
static mut CREATED: Stem = Stem::NONE;
/// What stock's search was asked. It stands here because the second search comes close to the end of the task's stack.
#[link_section = ".data.guard_created"]
static mut ASKED: core::mem::MaybeUninit<Search> = core::mem::MaybeUninit::zeroed();
/// The walk for the other name, for the same reason.
#[link_section = ".data.guard_created"]
static mut WALK: core::mem::MaybeUninit<StockFolder<'static>> = core::mem::MaybeUninit::zeroed();

#[cfg(card_writer)]
pub fn last_created() -> Option<Stem> {
    Some(unsafe { read_volatile(addr_of!(CREATED)) })
}
#[cfg(card_writer)]
pub fn set_last_created(stem: Stem) {
    unsafe { write_volatile(core::ptr::addr_of_mut!(CREATED), stem) }
}

fn guard() -> Guard {
    unsafe { read_volatile(addr_of!(GUARD)) }
}
fn set_guard(value: Guard) {
    unsafe { write_volatile(core::ptr::addr_of_mut!(GUARD), value) }
}

#[no_mangle]
pub unsafe extern "C" fn xm1_create_open(path: *const u8, mode: u32, index: u32, word: u32) -> u32 {
    let armed = creates(mode as u8) && below_dcim(unsafe { &*path.cast() });
    let stem = if armed { unsafe { stem_of(path) } } else { None };
    let partner = stem.is_some_and(|stem| stem == unsafe { read_volatile(addr_of!(CREATED)) });
    set_guard(if partner { Guard::ArmedForPartner } else if armed { Guard::Armed } else { Guard::Open });
    let result = unsafe { create_stock_open(path, mode, index, word) };
    if guard() == Guard::Taken {
        return NAME_TAKEN;
    }
    if let (0, Some(stem)) = (result, stem) {
        unsafe { write_volatile(core::ptr::addr_of_mut!(CREATED), stem) };
    }
    result
}

/// Asks whether a create of `path` would find its name free: 0, 21, or stock's error. Nothing is written.
#[cfg_attr(not(card_writer), export_name = "xm1_card_name_free")]
pub unsafe extern "C" fn name_free(path: *const u8) -> u32 {
    set_guard(Guard::Asked);
    let result = unsafe { create_stock_open(path, b'r'.into(), 0, 0) };
    match guard() {
        Guard::Taken => NAME_TAKEN,
        Guard::Free => NAME_FREE,
        _ if result == NO_FOLDER => NAME_FREE,
        _ => result,
    }
}

unsafe fn stem_of(path: *const u8) -> Option<Stem> {
    Stem::of((0..).map(|index| unsafe { read_volatile(path.add(index)) }))
}

#[no_mangle]
pub unsafe extern "C" fn xm1_create_search_fat(search: *mut Search) -> u32 {
    unsafe { search_folder(search, create_search_fat) }
}

#[no_mangle]
pub unsafe extern "C" fn xm1_create_search_exfat(search: *mut Search) -> u32 {
    unsafe { search_folder(search, create_search_exfat) }
}

#[inline(never)]
unsafe fn search_folder(search: *mut Search, stock: unsafe extern "C" fn(*mut Search) -> u32) -> u32 {
    // SAFETY: one create at a time, on Task 28.
    let start = unsafe {
        let asked = core::ptr::addr_of_mut!(ASKED).cast::<Search>();
        core::ptr::copy_nonoverlapping(search, asked, 1);
        &*asked
    };
    let result = unsafe { stock(search) };
    let asked = guard();
    match asked {
        Guard::Armed | Guard::ArmedForPartner if start.status == CREATE => {}
        Guard::Asked => {}
        _ => return result,
    }
    let taken = match result {
        0 => true,
        NOT_FOUND if cfg!(card_create_control_stock_search_only) => false,
        NOT_FOUND => match other_name(start, asked != Guard::ArmedForPartner) {
            Ok(taken) => taken,
            Err(Failure(code)) => return code,
        },
        failure => return failure,
    };
    if !taken && asked != Guard::Asked {
        return result;
    }
    set_guard(if taken { Guard::Taken } else { Guard::Free });
    // Stock's open returns here without a change to the card.
    FOLDER_UNREADABLE
}

/// Out of line: its frame then does not lie under stock's search.
#[inline(never)]
fn other_name(start: &'static Search, pair: bool) -> Result<bool, Failure> {
    let record = unsafe { read_volatile(VOLUMES as *const u32) } + start.volume * VOLUME_BYTES;
    let format = if unsafe { read_volatile((record + 0x4b) as *const u8) } == EXFAT { Format::ExFat } else { Format::Fat };
    let sectors = if start.fixed_root != 0 {
        unsafe { read_volatile((record + 8) as *const u32) }
    } else {
        unsafe { read_volatile((record + 0x48) as *const u16) }.into()
    };
    // SAFETY: as `ASKED`.
    let folder = unsafe { &mut *core::ptr::addr_of_mut!(WALK) }.write(StockFolder { start, format, sectors, cluster: start.cluster, sector: start.sector, slot: start.slot as usize, passed: 0, page: core::ptr::null() });
    match Name::partner(&start.name).filter(|_| pair) {
        Some(partner) => holds(folder, format, &[start.name, partner]),
        None => holds(folder, format, &[start.name]),
    }
}

struct StockFolder<'a> {
    start: &'a Search,
    format: Format,
    /// Of a cluster, or of a FAT12 or FAT16 root.
    sectors: u32,
    cluster: u32,
    sector: u32,
    slot: usize,
    passed: u32,
    page: *const Slot,
}

impl StockFolder<'_> {
    /// Steps to the next cluster as stock's searches do. False at the folder's end.
    fn next_cluster(&mut self) -> Result<bool, Failure> {
        if self.start.fixed_root != 0 {
            return Ok(false);
        }
        let mut next = 0;
        if unsafe { create_next_cluster(self.start.volume, self.cluster, &mut next) } != 0 {
            return Err(Failure(CHAIN_UNREADABLE));
        }
        if self.format == Format::ExFat {
            let mut used = 0;
            if unsafe { create_cluster_used(self.start.volume, self.cluster, &mut used) } != 0 {
                return Err(Failure(CHAIN_UNREADABLE));
            }
            if used == 0 {
                return Ok(false);
            }
            // A contiguous folder has free table entries.
            if next == 0 {
                next = self.cluster + 1;
            }
        }
        if next == END_OF_CHAIN {
            return Ok(false);
        }
        self.cluster = next;
        self.sector = 0;
        Ok(true)
    }

    fn load(&mut self) -> Result<(), Failure> {
        self.passed += 1;
        if self.passed > LONGEST_FOLDER {
            return Err(Failure(CHAIN_UNREADABLE));
        }
        let (volume, workspace) = (self.start.volume, self.start.workspace);
        let sector = if self.start.fixed_root != 0 { self.cluster + self.sector } else { unsafe { create_cluster_sector(volume, self.cluster, self.sector) } };
        // Stock's exFAT code takes its one held page to hold two sectors.
        let sectors = if self.format == Format::ExFat { 2 } else { 1 };
        let mut failure = 0;
        self.page = unsafe { create_folder_page(volume, sector, sectors, &mut failure, workspace.into()) };
        if failure == 0 { Ok(()) } else { Err(Failure(FOLDER_UNREADABLE)) }
    }
}

impl Folder for StockFolder<'_> {
    fn next(&mut self) -> Result<Option<&Slot>, Failure> {
        if self.slot == SLOTS {
            self.slot = 0;
            self.sector += 1;
            self.page = core::ptr::null();
        }
        if self.page.is_null() {
            if self.sector >= self.sectors && !self.next_cluster()? {
                return Ok(None);
            }
            self.load()?;
        }
        // SAFETY: stock's page stays as it is until the next load.
        let slot = unsafe { &*self.page.add(self.slot) };
        self.slot += 1;
        Ok(if slot[0] == 0 { None } else { Some(slot) })
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! {
    // SAFETY: the undefined instruction does not return.
    unsafe { core::arch::asm!("udf #0", options(noreturn)) }
}
