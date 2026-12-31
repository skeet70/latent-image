use core::{cell::UnsafeCell, iter::from_fn};

pub(crate) type Callback = extern "C" fn();

/// A row of stock's table at `0x61c1b0`. The first word of an area is its list of starts, which ends with a zero.
#[repr(C)]
pub(crate) struct Area {
    pub(crate) id: u32,
    starts: *const Option<Callback>,
    bytes: u32,
    _unused: u32,
    open: UnsafeCell<u32>,
    pub(crate) semaphore: u32,
}

/// A callback that waits for an area, in stock's list at `0x914838`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Waiting { area: u32, callback: Option<Callback> }

#[repr(transparent)]
struct List(UnsafeCell<[Waiting; 32]>);

unsafe impl Sync for List {}

const _: () = assert!(size_of::<Area>() == 24 && size_of::<Waiting>() == 8);

const FIRST: u32 = 0x110_0000;
/// The id behind the last row.
const END: u32 = u32::MAX;
pub(crate) const FOREVER: u32 = u32::MAX;

unsafe extern "C" {
    static xm1_stock_areas: [Area; 4];
    static xm1_stock_waiting: List;
    safe fn xm1_stock_take(semaphore: u32, timeout: u32) -> i32;
    safe fn xm1_stock_give(semaphore: u32) -> i32;
    safe fn xm1_stock_delay(ticks: u32) -> i32;
    safe fn xm1_stock_mask() -> u32;
    fn xm1_stock_unmask(before: u32);
}

pub(crate) fn take(semaphore: u32, timeout: u32) -> i32 { xm1_stock_take(semaphore, timeout) }
pub(crate) fn give(semaphore: u32) { xm1_stock_give(semaphore); }

pub(crate) fn delay(ticks: u32) { xm1_stock_delay(ticks); }

pub(crate) fn areas() -> impl Iterator<Item = &'static Area> {
    unsafe { &xm1_stock_areas }.iter().take_while(|area| area.id != END)
}

impl Area {
    pub(crate) fn starts(&self) -> impl Iterator<Item = Callback> {
        let mut next = self.starts;
        from_fn(move || {
            let start = unsafe { next.read() }?;
            next = unsafe { next.add(1) };
            Some(start)
        })
    }

    /// The area's end, from the first area's start.
    pub(crate) fn end(&self) -> u32 { self.starts as u32 + self.bytes - FIRST }

    pub(crate) fn is_open(&self) -> bool { unsafe { self.open.get().read_volatile() != 0 } }
    pub(crate) fn set_open(&self) { unsafe { self.open.get().write_volatile(1); } }
}

/// Runs `change` on the list with core 0's interrupts masked. Every caller is a task of core 0.
fn with_list<T>(change: impl FnOnce(&mut [Waiting; 32]) -> T) -> T {
    let before = xm1_stock_mask();
    let result = change(unsafe { &mut *xm1_stock_waiting.0.get() });
    unsafe { xm1_stock_unmask(before); }
    result
}

/// Keeps `callback` for the area's opening. Answers false when the area is open or the list is full.
pub(crate) fn wait_for(area: &Area, callback: Callback) -> bool {
    with_list(|list| {
        if area.is_open() { return false; }
        let Some(free) = list.iter_mut().find(|waiting| waiting.callback.is_none()) else { return false };
        *free = Waiting { area: area.id, callback: Some(callback) };
        true
    })
}

pub(crate) fn next_waiting(area: &Area) -> Option<Callback> {
    with_list(|list| list.iter_mut().find(|waiting| waiting.area == area.id && waiting.callback.is_some())?.callback.take())
}
