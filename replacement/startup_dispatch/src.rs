#![no_std]

use core::arch::asm;
use core::panic::PanicInfo;

#[cfg(sd_startup_dispatch)]
mod recorder;

#[cfg(sd_startup_dispatch)]
use recorder::Phase;

#[cfg(sd_startup_dispatch)]
macro_rules! record {
    ($descriptor:expr, $phase:expr, $kind:ident, $a:expr, $b:expr) => {
        recorder::record($descriptor, $phase, recorder::Kind::$kind, $a, $b)
    };
}

#[cfg(not(sd_startup_dispatch))]
macro_rules! record {
    ($descriptor:expr, $phase:expr, $kind:ident, $a:expr, $b:expr) => {{}};
}

#[repr(transparent)]
pub struct StartupPhase(u32);
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct DescriptorAddress(u32);
#[repr(transparent)]
pub struct DispatchReturn(u32);
#[repr(transparent)]
struct SetupStatus(u32);
#[repr(transparent)]
struct TaskStatus(u32);
#[repr(transparent)]
struct RetainedMode(u32);
#[repr(transparent)]
struct DataAddress(u32);
#[repr(transparent)]
struct WordCount(u32);

const CLEAR_BASE: DataAddress = DataAddress(0x89ec00);
#[cfg(not(sd_startup_dispatch))]
const CLEAR_WORDS: WordCount = WordCount(0x352e00 / 4);
#[cfg(sd_startup_dispatch)]
const CLEAR_WORDS: WordCount = WordCount((xm1_fixed_image_layout::IMAGE_BASE - CLEAR_BASE.0) / 4);

enum Task { Root, Idle0, Idle1, Standby1 }

struct TaskId(u32);
struct TaskNameAddress(u32);
struct Priority(u32);
struct EntryAddress(u32);
struct TaskFields {
    id: TaskId,
    name: TaskNameAddress,
    priority: Priority,
    entry: EntryAddress,
}

impl Task {
    #[inline(always)]
    fn fields(self) -> TaskFields {
        match self {
            Task::Root => TaskFields { id: TaskId(104), name: TaskNameAddress(0x781960), priority: Priority(1), entry: EntryAddress(0x69d160) },
            Task::Idle0 => TaskFields { id: TaskId(102), name: TaskNameAddress(0x781968), priority: Priority(15), entry: EntryAddress(0x69cbf0) },
            Task::Idle1 => TaskFields { id: TaskId(103), name: TaskNameAddress(0x781970), priority: Priority(15), entry: EntryAddress(0x69cbf0) },
            Task::Standby1 => TaskFields { id: TaskId(93), name: TaskNameAddress(0x781978), priority: Priority(13), entry: EntryAddress(0x69cd58) },
        }
    }
}

extern "C" {
    fn xm1_startup_mode() -> RetainedMode;
    fn xm1_startup_clear(base: DataAddress, value: u32, words: WordCount);
    fn xm1_startup_install() -> SetupStatus;
    fn xm1_startup_submit(descriptor: DescriptorAddress) -> TaskStatus;
}

#[cfg(sd_startup_dispatch)]
#[inline(always)]
unsafe fn clear_preloaded() {
    unsafe {
        asm!(
            "movw r0, #{base_low}",
            "movt r0, #{base_high}",
            "mov r1, #0",
            "movw r2, #{words_low}",
            "movt r2, #{words_high}",
            "bl {clear}",
            base_low = const CLEAR_BASE.0 & 0xffff,
            base_high = const CLEAR_BASE.0 >> 16,
            words_low = const CLEAR_WORDS.0 & 0xffff,
            words_high = const CLEAR_WORDS.0 >> 16,
            clear = sym xm1_startup_clear,
            out("r0") _,
            out("r1") _,
            out("r2") _,
            out("r3") _,
            out("r12") _,
            out("lr") _,
        );
    }
}

impl DescriptorAddress {
    #[inline(always)]
    unsafe fn store<const OFFSET: u32>(self, value: u32) {
        #[cfg(not(sd_startup_dispatch))]
        unsafe {
            asm!("str {value}, [{address}]", address = in(reg) self.0.wrapping_add(OFFSET),
                value = in(reg) value, options(nostack, preserves_flags));
        }
        #[cfg(sd_startup_dispatch)]
        unsafe {
            asm!("str {value}, [{descriptor}, #{offset}]", descriptor = in(reg) self.0,
                offset = const OFFSET, value = in(reg) value, options(nostack, preserves_flags));
        }
    }

    #[cfg(sd_startup_dispatch)]
    #[inline(always)]
    unsafe fn store_constant<const OFFSET: u32, const VALUE: u32>(self) {
        unsafe {
            asm!(
                "mov r12, #{value}",
                "str r12, [{descriptor}, #{offset}]",
                descriptor = in(reg) self.0,
                offset = const OFFSET,
                value = const VALUE,
                out("r12") _,
                options(nostack, preserves_flags),
            );
        }
    }

    #[cfg_attr(not(sd_startup_dispatch), inline(never))]
    #[cfg_attr(sd_startup_dispatch, inline(always))]
    unsafe fn submit(self, task: Task, #[cfg(sd_startup_dispatch)] phase: Phase) {
        let fields = task.fields();
        unsafe {
            self.store::<0>(fields.id.0);
            self.store::<4>(fields.name.0);
            self.store::<8>(fields.priority.0);
            #[cfg(not(sd_startup_dispatch))]
            self.store::<12>(0x400);
            #[cfg(sd_startup_dispatch)]
            self.store_constant::<12, 0x400>();
            self.store::<16>(fields.entry.0);
            #[cfg(not(sd_startup_dispatch))]
            self.store::<20>(0);
            #[cfg(sd_startup_dispatch)]
            self.store_constant::<20, 0>();
            record!(self, phase, SubmitBegin, fields.id.0, self.0);
            let _status = xm1_startup_submit(self);
            record!(self, phase, SubmitReturn, fields.id.0, _status.0);
        }
    }
}

/// # Safety
/// The A32 adapter supplies D = incoming SP - 44. The descriptor has guest word-access semantics and no Rust references. Its unknown word at D+24 must remain outside Rust scratch. Retained calls preserve r4-r11 and SP; their writes and aliases must not overlap executing code, saved registers or Rust scratch. Mapping, stack backing, interruption and descriptor lifetime require separate admission.
#[no_mangle]
pub unsafe extern "C" fn xm1_startup_dispatch(phase: StartupPhase, descriptor: DescriptorAddress) -> DispatchReturn {
    match phase.0 {
        0 => unsafe {
            record!(descriptor, Phase::Setup, PhaseEntry, 0, 0);
            record!(descriptor, Phase::Setup, ModeBegin, 0, 0);
            let mode = xm1_startup_mode();
            record!(descriptor, Phase::Setup, ModeReturn, mode.0, 0);
            if mode.0 == 1 {
                record!(descriptor, Phase::Setup, ClearBegin, CLEAR_BASE.0, CLEAR_WORDS.0);
                #[cfg(not(sd_startup_dispatch))]
                xm1_startup_clear(CLEAR_BASE, 0, CLEAR_WORDS);
                #[cfg(sd_startup_dispatch)]
                clear_preloaded();
                record!(descriptor, Phase::Setup, VoidReturn, 0, 0);
            }
            record!(descriptor, Phase::Setup, InstallBegin, 0, 0);
            let status = xm1_startup_install();
            if status.0 != 0 {
                record!(descriptor, Phase::Setup, InstallReturn, status.0, 0);
                record!(descriptor, Phase::Setup, Terminal, recorder::TerminalCause::InstallerNonzero as u32, 0);
                loop { asm!("b .", options(nomem, nostack)); }
            }
            record!(descriptor, Phase::Setup, InstallReturn, 0, 0);
            record!(descriptor, Phase::Setup, PhaseReturn, 0, 0);
        },
        1 => unsafe {
            record!(descriptor, Phase::Root, PhaseEntry, 0, 0);
            descriptor.submit(Task::Root, #[cfg(sd_startup_dispatch)] Phase::Root);
            record!(descriptor, Phase::Root, PhaseReturn, 0, 0);
        },
        2 => {
            #[cfg(sd_startup_dispatch)]
            unsafe {
                record!(descriptor, Phase::Callback, PhaseEntry, 0, 0);
                record!(descriptor, Phase::Callback, PhaseReturn, 0x69cc6c, 0);
            }
            return DispatchReturn(0x69cc6c);
        },
        3 => unsafe {
            record!(descriptor, Phase::Idle, PhaseEntry, 0, 0);
            descriptor.submit(Task::Idle0, #[cfg(sd_startup_dispatch)] Phase::Idle);
            record!(descriptor, Phase::Idle, PhaseReturn, 0, 0);
        },
        4 => unsafe {
            record!(descriptor, Phase::Secondary, PhaseEntry, 0, 0);
            descriptor.submit(Task::Idle1, #[cfg(sd_startup_dispatch)] Phase::Secondary);
            descriptor.submit(Task::Standby1, #[cfg(sd_startup_dispatch)] Phase::Secondary);
            record!(descriptor, Phase::Secondary, PhaseReturn, 0, 0);
        },
        _ => (),
    }
    DispatchReturn(0)
}

#[panic_handler]
fn panic(_: &PanicInfo<'_>) -> ! {
    loop { core::hint::spin_loop(); }
}
