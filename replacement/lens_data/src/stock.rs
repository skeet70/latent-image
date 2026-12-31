use crate::profile::{BankPage, CameraVersion, DESCRIPTION_BYTES, DIRECTORY_BYTES, Description, Directory, Event, Identified, Loader, Loading, Message, Origin, PAGE_BYTES, PageNumber, Request, Services, Status, Ticks};
use crate::shared::{Callback, Shared};

const TASK: u8 = 0x64;
const FOREVER: i32 = -1;
const DEFAULT_PARTS: [(u32, u32, u32); 2] = [(1, 0x3e_0000, 0x2000), (0, 0x3e_2000, 0x1_5e00)];
const TITLE: u32 = 0x3e_0000;
const NUMBER: u32 = 0x3e_0014;
const SIGNATURE_AT: u32 = 0x47;
const SIGNATURE: [u8; 2] = [0x55, 0xaa];

#[repr(C)]
struct QueueShape { places: u32, options: u32 }
#[repr(C)]
struct TaskShape { task: u32, name: *const u8, priority: u32, stack: u32, entry: unsafe extern "C" fn() -> !, argument: u32 }
/// A page's length and its two flags, as stock always gives them here.
const EXCHANGED: [u32; 3] = [11, 1, 1];
#[repr(C)]
struct Exchange { page: u32, words: [u32; 3] }
/// What the watch keeps of the attached lens.
#[repr(C)]
struct Public { ready: Shared<u32>, attached: Shared<u32>, result: Shared<u32> }

extern "C" {
    static xm1_lens_data_loading: Loading;
    static xm1_lens_data_directory: Directory;
    static xm1_lens_public: Public;
    static xm1_lens_description: [Shared<u8>; DESCRIPTION_BYTES];
    static xm1_lens_profile_unreadable: Shared<u8>;
    fn xm1_lens_enter_critical() -> u32;
    fn xm1_lens_leave_critical(saved: u32);
    fn xm1_lens_copy(to: u32, from: u32, bytes: u32);
    fn xm1_lens_current_task() -> u32;
    fn xm1_lens_send(task: u32, message: *const Message) -> i32;
    fn xm1_lens_receive(task: u32, message: *const Message, timeout: i32) -> i32;
    fn xm1_lens_notify(task: u32, bits: u32) -> i32;
    fn xm1_lens_forget_events() -> i32;
    fn xm1_lens_wait_events(bits: u32, seen: *mut u32, timeout: u32) -> i32;
    fn xm1_lens_delay(ticks: u32);
    fn xm1_lens_open_queue(task: u32, shape: *const QueueShape) -> i32;
    fn xm1_lens_start_task(shape: *const TaskShape) -> i32;
    fn xm1_lens_setting(key: u32) -> u32;
    fn xm1_lens_settings_address(key: u32) -> u32;
    fn xm1_lens_pause_polling(end: extern "C" fn());
    fn xm1_lens_resume_polling();
    fn xm1_lens_use_new_tables();
    fn xm1_lens_ask_page_count(request: *const u8, end: extern "C" fn(u32, *const Counted));
    fn xm1_lens_ask_page(request: *const Exchange, end: extern "C" fn(u32, *const Delivered) -> u32);
    fn xm1_lens_read_directory(to: *const Directory, bytes: u32);
    fn xm1_lens_read_stored_profile(to: u32, place: u32) -> i32;
    fn xm1_lens_read_default_profile(part: u32, to: u32, bytes: u32) -> i32;
    fn xm1_lens_prepare_calibration(origin: u32);
    fn xm1_lens_refresh_calibration();
}

// SAFETY: stock never moves these, and every access goes through `Shared`.
static LOADING: &Loading = unsafe { &xm1_lens_data_loading };
static DIRECTORY: &Directory = unsafe { &xm1_lens_data_directory };

#[repr(C)]
struct Counted { pages: Shared<u16> }
#[repr(C)]
struct Delivered { page: Shared<PageNumber>, data: Shared<u32> }

fn notify(event: Event) { unsafe { xm1_lens_notify(u32::from(TASK), event as u32) }; }
extern "C" fn counted(status: u32, answer: *const Counted) {
    if status == Status::DONE.0 { LOADING.pages.set(unsafe { &*answer }.pages.get()); }
    LOADING.status.set(if status == Status::DONE.0 { Status::DONE } else { Status::REFUSED });
    notify(Event::Counted);
}
/// Tells the link whether the exchange goes on, is over, or failed.
extern "C" fn delivered(status: u32, answer: *const Delivered) -> u32 {
    let answer = unsafe { &*answer };
    let page = answer.page.get();
    let failed = status != Status::DONE.0;
    if failed {
        LOADING.wanted.set(page);
        LOADING.status.set(Status::REFUSED);
    } else {
        LOADING.data.set(answer.data.get());
        LOADING.delivered.set(page);
        LOADING.status.set(Status::DONE);
    }
    notify(Event::Page);
    if failed { 2 } else { u32::from(page == PageNumber::LAST) }
}
extern "C" fn paused() { notify(Event::Paused); }

fn setting(key: u32) -> u8 { unsafe { xm1_lens_setting(key) as u8 } }

struct Camera;
impl Services for Camera {
    fn attached(&mut self) -> bool { unsafe { xm1_lens_public.ready.get() == 1 } }
    fn description(&mut self, to: &mut Description) -> Identified {
        let saved = unsafe { xm1_lens_enter_critical() };
        for (byte, said) in to.iter_mut().zip(unsafe { &xm1_lens_description }) { *byte = said.get(); }
        unsafe { xm1_lens_leave_critical(saved) };
        let result = unsafe { xm1_lens_public.result.get() };
        if result == Status::DONE.0 { Identified::Yes } else if result == Status::REFUSED.0 { Identified::No } else { Identified::UnderWay }
    }
    fn camera_version(&self) -> CameraVersion { CameraVersion([0x204, 0x205].map(setting)) }
    fn delay(&mut self, ticks: Ticks) { unsafe { xm1_lens_delay(ticks.0) }; }
    fn forget_events(&mut self) { unsafe { xm1_lens_forget_events() }; }
    fn wait(&mut self, event: Event, ticks: Ticks) -> bool {
        let mut seen = 0;
        unsafe { xm1_lens_wait_events(event as u32, &mut seen, ticks.0) == 0 }
    }
    fn pause_polling(&mut self) { unsafe { xm1_lens_pause_polling(paused) }; }
    fn resume_polling(&mut self) { unsafe { xm1_lens_resume_polling() }; }
    fn ask_page_count(&mut self) { unsafe { xm1_lens_ask_page_count(&6, counted) }; }
    fn ask_page(&mut self, page: PageNumber) { unsafe { xm1_lens_ask_page(&Exchange { page: u32::from(page.0), words: EXCHANGED }, delivered) }; }
    fn signed(&self, data: u32) -> bool { SIGNATURE.iter().zip(data + SIGNATURE_AT..).all(|(byte, at)| unsafe { (at as *const u8).read_volatile() } == *byte) }
    fn keep_page(&mut self, page: BankPage, data: u32) { unsafe { xm1_lens_copy(xm1_lens_settings_address(page.0), data, PAGE_BYTES) }; }
    fn stored_profile(&mut self, place: usize) -> bool { unsafe { xm1_lens_read_stored_profile(xm1_lens_settings_address(TITLE), place as u32) == 0 } }
    fn default_profile(&mut self) { for (part, key, bytes) in DEFAULT_PARTS { unsafe { xm1_lens_read_default_profile(part, xm1_lens_settings_address(key), bytes) }; } }
    fn unreadable(&mut self) { unsafe { xm1_lens_profile_unreadable.set(1) }; }
    fn prepare(&mut self, origin: Origin) {
        unsafe {
            xm1_lens_prepare_calibration(origin as u32);
            xm1_lens_refresh_calibration();
        }
    }
    fn use_tables(&mut self) { unsafe { xm1_lens_use_new_tables() }; }
    fn call(&mut self, callback: Callback, status: Status) {
        // SAFETY: a sender gives the address of a function that takes this word or none.
        let callback: extern "C" fn(u32) = unsafe { core::mem::transmute(callback.0) };
        callback(status.0);
    }
}

fn clear<T>(memory: &T) {
    let bytes = (memory as *const T).cast::<Shared<u8>>();
    // SAFETY: both structures are made of `Shared` values that may be 0.
    for at in 0..core::mem::size_of::<T>() { unsafe { (*bytes.add(at)).set(0) }; }
}
fn result(status: i32) -> Status { if status == 0 { Status::DONE } else { Status::REFUSED } }

#[no_mangle]
unsafe extern "C" fn xm1_lens_data_task() -> ! {
    clear(LOADING);
    clear(DIRECTORY);
    unsafe { xm1_lens_read_directory(DIRECTORY, DIRECTORY_BYTES as u32) };
    DIRECTORY.begin();
    LOADING.message.set(Message { request: Request(0), sender: 0, receiver: 0, bytes: 0, payload: LOADING.caller.address() as u32 });
    LOADING.default_loaded.set(1);
    let message = LOADING.message.address().cast::<Message>();
    loop {
        if unsafe { xm1_lens_receive(u32::from(TASK), message, FOREVER) } == 0 {
            Loader { loading: LOADING, directory: DIRECTORY, services: &mut Camera }.handle_message();
        }
    }
}
#[no_mangle]
extern "C" fn xm1_lens_data_create() -> Status { create() }
#[inline(never)]
fn create() -> Status {
    let queue = QueueShape { places: 0x30, options: 0x10 };
    if unsafe { xm1_lens_open_queue(u32::from(TASK), &queue) } != 0 { return Status::REFUSED; }
    let task = TaskShape { task: u32::from(TASK), name: c"lensdata".as_ptr().cast(), priority: 5, stack: 0xc00, entry: xm1_lens_data_task, argument: 0 };
    result(unsafe { xm1_lens_start_task(&task) })
}
#[no_mangle]
extern "C" fn xm1_lens_data_load(purpose: u32, caller: Callback) -> Status {
    let payload = [caller.0, purpose];
    let message = Message { request: Request::LOAD, sender: unsafe { xm1_lens_current_task() } as u8, receiver: TASK, bytes: 8, payload: payload.as_ptr() as u32 };
    result(unsafe { xm1_lens_send(u32::from(TASK), &message) })
}
/// The attached lens's profile is one of those the camera keeps.
#[no_mangle]
extern "C" fn xm1_lens_data_known() -> u32 { u32::from(known()) }
#[inline(never)]
fn known() -> bool {
    let mut lens = [0; DESCRIPTION_BYTES];
    Camera.description(&mut lens);
    DIRECTORY.find(&lens, Camera.camera_version()).is_some()
}
#[no_mangle]
unsafe extern "C" fn xm1_lens_profile_title(to: *mut [u8; 8]) { unsafe { settings(TITLE, &mut *to) } }
#[no_mangle]
unsafe extern "C" fn xm1_lens_profile_number(to: *mut [u8; 10]) { unsafe { settings(NUMBER, &mut *to) } }
#[inline(never)]
fn settings(first: u32, to: &mut [u8]) { for (byte, key) in to.iter_mut().zip(first..) { *byte = setting(key); } }

extern "C" { fn xm1_no_panic_is_reachable() -> !; }
#[panic_handler]
fn panic(_: &core::panic::PanicInfo<'_>) -> ! { unsafe { xm1_no_panic_is_reachable() } }
