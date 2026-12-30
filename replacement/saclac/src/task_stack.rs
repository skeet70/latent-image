//! Task43's stack: one explicitly charged general-heap allocation during the analyzed boot creation, or in the separate
//! Root image the 32 KiB of the bank below it (`root_image/root-image.ld`).

use core::{ptr::{addr_of_mut, read_volatile, write_volatile}, sync::atomic::{AtomicU32, Ordering}};

const TASK: u32 = crate::driver::TASK as u32;
const STOCK_STACK_BYTES: u32 = 0x1000;
pub const STACK_BYTES: u32 = 0x8000;
/// Where the stack may lie.
#[cfg(not(xm1_root_placed))]
const STACK_SPAN: (u32, u32) = (0xa71a00, xm1_fixed_image_layout::IMAGE_BASE);
#[cfg(xm1_root_placed)]
const STACK_SPAN: (u32, u32) = (0xb36000, 0xb36000 + STACK_BYTES);
const ALLOCATING: u32 = 1;
pub(crate) static STACK: AtomicU32 = AtomicU32::new(0);

#[cold]
#[inline(never)]
fn halt_stack_guard() -> ! {
    #[cfg(xm1_root_panic)]
    crate::fatal::<{ xm1_witness_panic::Unit::StackGuard as u32 }>(TASK);
    #[cfg(not(xm1_root_panic))]
    {
    #[cfg(xm1_c1)] xm1_trace::halt(crate::c1::STACK_GUARD, 43, 0, 0); unsafe { core::arch::asm!("cpsid if", "2: b 2b", options(noreturn, nostack)) }
    }
}

#[no_mangle]
#[inline(never)]
pub(super) extern "C" fn xm1_saclac_check_stack_guard(span: crate::driver::GuardSpan) {
    let base = STACK.load(Ordering::Acquire);
    if base < STACK_SPAN.0 { halt_stack_guard(); }
    crate::driver::check_stack_paint(span, |at| unsafe { read_volatile((base + at) as *const u32) }, halt_stack_guard);
}

extern "C" {
    #[cfg(not(xm1_root_placed))]
    fn __saclac_runtime_malloc(bytes: u32) -> u32;
    fn __saclac_runtime_create_task(configuration: *const u32) -> i32;
    // 725e0c..725e38: runtime + ((43 - 1 + 0x9600) * 8) + 0xe34.
    static mut __saclac_runtime_stack_words: [u32; 2];
}

#[repr(C)]
pub struct StackContract {
    magic: u32,
    task: u32,
    bytes: u32,
    runtime: *mut u32,
    heap_start: u32,
    heap_end: u32,
    guard_bytes: u32,
}
unsafe impl Sync for StackContract {}

#[used]
#[no_mangle]
#[link_section = ".rodata.XM1_SACLAC_TASK_STACK"]
pub static XM1_SACLAC_TASK_STACK: StackContract = StackContract {
    magic: 0x31545354,
    task: TASK,
    bytes: STACK_BYTES,
    runtime: addr_of_mut!(__saclac_runtime_stack_words).cast::<u32>(),
    heap_start: STACK_SPAN.0,
    heap_end: STACK_SPAN.1,
    guard_bytes: crate::driver::GUARD_BYTES,
};

#[repr(transparent)]
struct TaskId(u32);

#[repr(transparent)]
struct StackByteCount(u32);

#[repr(transparent)]
struct GuestAddress(u32);

#[repr(C)]
struct ConstructorStackContract {
    magic: u32,
    task: TaskId,
    bytes: StackByteCount,
    base: GuestAddress,
    entry_sp: GuestAddress,
    entry_used: StackByteCount,
    parent_frames: StackByteCount,
    malloc_demand: StackByteCount,
    create_demand: StackByteCount,
    irq_demand: StackByteCount,
    owned_budget: StackByteCount,
    initializer_entry: GuestAddress,
    constructor_parent: GuestAddress,
    constructor_call: GuestAddress,
}

#[used]
#[no_mangle]
#[link_section = ".rodata.XM1_SACLAC_CONSTRUCTOR_STACK"]
static XM1_SACLAC_CONSTRUCTOR_STACK: ConstructorStackContract = ConstructorStackContract {
    magic: 0x31545343,
    task: TaskId(59),
    bytes: StackByteCount(0xc00),
    base: GuestAddress(0xa24a00),
    entry_sp: GuestAddress(0xa255a0),
    entry_used: StackByteCount(0x60),
    parent_frames: StackByteCount(72),
    malloc_demand: StackByteCount(128),
    create_demand: StackByteCount(104),
    irq_demand: StackByteCount(88),
    owned_budget: StackByteCount(0xa80),
    initializer_entry: GuestAddress(0xd985a4),
    constructor_parent: GuestAddress(0xef8c90),
    constructor_call: GuestAddress(0xef8d1c),
};

/// Called instead of the single 725dd8 call at ef8d1c, with its original descriptor.
///
/// # Safety
/// `configuration` is that writable, word-aligned seven-word task43 descriptor.
#[no_mangle]
pub unsafe extern "C" fn xm1_saclac_create_task(configuration: *mut u32) -> i32 {
    assert!(!configuration.is_null() && configuration as usize & 3 == 0, "task43 descriptor");
    assert!(unsafe { read_volatile(configuration) } == TASK, "task43 id");
    assert!(unsafe { read_volatile(configuration.add(4)) } == 0xf01bc8, "task43 entry");
    assert!(matches!(unsafe { read_volatile(configuration.add(3)) }, STOCK_STACK_BYTES | STACK_BYTES), "task43 descriptor stack");

    let runtime = addr_of_mut!(__saclac_runtime_stack_words).cast::<u32>();
    let previous = unsafe { [read_volatile(runtime), read_volatile(runtime.add(1))] };
    let mut stack = STACK.load(Ordering::Acquire);
    if stack == 0 {
        assert!(previous == [0, 0], "task43 stack already owned");
        assert!(STACK.compare_exchange(0, ALLOCATING, Ordering::AcqRel, Ordering::Acquire).is_ok(), "task43 stack reentry");
        #[cfg(not(xm1_root_placed))]
        { stack = unsafe { __saclac_runtime_malloc(STACK_BYTES) } & !0x40000000; }
        #[cfg(xm1_root_placed)]
        { stack = STACK_SPAN.0; }
        assert!(stack >= STACK_SPAN.0 && stack & 7 == 0
            && stack.checked_add(STACK_BYTES).is_some_and(|end| end <= STACK_SPAN.1),
            "task43 stack allocation");
        STACK.store(stack, Ordering::Release);
    } else {
        assert!(stack != ALLOCATING, "task43 stack reentry");
        assert!(previous == [0, 0] || previous == [stack, STACK_BYTES], "task43 stack ownership changed");
    }
    unsafe {
        write_volatile(runtime, stack);
        write_volatile(runtime.add(1), STACK_BYTES);
        write_volatile(configuration.add(3), STACK_BYTES);
        __saclac_runtime_create_task(configuration)
    }
}
