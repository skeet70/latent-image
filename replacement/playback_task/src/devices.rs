//! The scaler and the copy engine with a limit in every reset. Stock waits without one, also in both interrupts
//! (`0x006defbc`, `0x00da9774`).

use crate::device_reset::{Device, Reset, ResetRecord};
use crate::{DeviceError, Refused};
use core::ptr::{read_volatile, write_volatile};

pub type Callback = extern "C" fn();

#[derive(Clone, Copy)]
#[repr(transparent)]
struct Token(u32);

#[derive(Clone, Copy)]
#[repr(transparent)]
struct InterruptHandle(u32);

#[derive(Clone, Copy)]
#[repr(u32)]
enum InterruptLine {
    CopyEngine = 0x24,
    Scaler = 0x39,
}

#[derive(Clone, Copy)]
#[repr(transparent)]
struct TurnStatus(u32);

unsafe extern "C" {
    fn player_critical_enter() -> Token;
    fn player_critical_leave(token: Token);
    fn player_interrupt_acquire(line: InterruptLine, handler: Callback, handle: *mut InterruptHandle) -> i32;
    fn player_interrupt_release(handle: InterruptHandle) -> i32;
    fn player_cache(first: u32, second: u32);

    fn player_scaler_claim();
    fn player_scaler_give_back();
    fn player_scaler_clear_interrupts();
    fn player_scaler_configure(words: *const [u32; 20]) -> i32;
    fn player_scaler_latch(first: u32, second: u32);
    fn player_scaler_enable_interrupts();
    fn player_scaler_disable_interrupts();
    fn player_scaler_go();

    fn player_copy_claim();
    fn player_copy_give_back();
    fn player_copy_clear_interrupts();
    fn player_copy_program(words: *const [u32; 8]) -> i32;
    fn player_copy_enable_interrupts();
    fn player_copy_disable_interrupts();
    fn player_copy_read_status(status: *mut TurnStatus);
    fn player_copy_acknowledge(status: *const TurnStatus);
    fn player_copy_go();
}

/// The words both of stock's drivers keep, at different places. The holder of the device's lock owns them.
struct Driver {
    device: Device,
    line: InterruptLine,
    control: *mut u32,
    handle: *mut InterruptHandle,
    registered: *mut u32,
    completed: *mut Option<Callback>,
    block: *mut u32,
    block_words: usize,
    resets: &'static ResetRecord,
}

#[unsafe(export_name = "xm1_playback_task_resets")]
static RESETS: [ResetRecord; 2] = [const { ResetRecord::new() }; 2];

static SCALER: Driver = Driver {
    device: Device::Warp,
    line: InterruptLine::Scaler,
    control: 0xfff6_5000 as *mut u32,
    handle: 0x0094_2c04 as *mut InterruptHandle,
    registered: 0x0094_2c08 as *mut u32,
    completed: 0x0094_2c58 as *mut Option<Callback>,
    block: 0x0094_2c04 as *mut u32,
    block_words: 80,
    resets: &RESETS[0],
};

static COPY_ENGINE: Driver = Driver {
    device: Device::CopyEngine,
    line: InterruptLine::CopyEngine,
    control: 0xfff6_f000 as *mut u32,
    handle: 0x014c_e6c8 as *mut InterruptHandle,
    registered: 0x014c_e6cc as *mut u32,
    completed: 0x014c_e6e4 as *mut Option<Callback>,
    block: 0x014c_e6c8 as *mut u32,
    block_words: 12,
    resets: &RESETS[1],
};

const TURN_STATUS: *mut TurnStatus = 0x014c_e6f4 as *mut TurnStatus;

// The pointers name fixed device and driver words.
unsafe impl Sync for Driver {}

/// Written 0, and set by the device when its reset is done.
const RESET: u32 = 1 << 16;

impl Driver {
    /// Runs on the task with interrupts enabled: the wait can take the whole limit.
    unsafe fn reset(&self) -> Reset {
        if self.device.lost() {
            return Reset::Lost;
        }
        unsafe { write_volatile(self.control, read_volatile(self.control) & !RESET) };
        self.resets.wait(self.device, || !control_lost(self.line) && unsafe { read_volatile(self.control) } & RESET != 0)
    }

    unsafe fn clear_block(&self) {
        for word in 0..self.block_words {
            unsafe { write_volatile(self.block.add(word), 0) };
        }
    }

    unsafe fn take_interrupt(&self, handler: Callback) -> Result<(), Refused> {
        unsafe {
            write_volatile(self.registered, 1);
            if player_interrupt_acquire(self.line, handler, self.handle) != 0 {
                write_volatile(self.registered, 0);
                return Err(Refused);
            }
        }
        Ok(())
    }

    unsafe fn drop_interrupt(&self) {
        unsafe {
            if read_volatile(self.registered) != 0 {
                player_interrupt_release(read_volatile(self.handle));
                write_volatile(self.registered, 0);
            }
        }
    }

    unsafe fn take_completion(&self) -> Option<Callback> {
        unsafe {
            let completed = read_volatile(self.completed);
            write_volatile(self.completed, None);
            completed
        }
    }

    /// The device can still answer until its interrupt is gone.
    unsafe fn abort(&self) {
        unsafe {
            let token = player_critical_enter();
            self.take_completion();
            player_critical_leave(token);
            let _ = self.reset();
            self.drop_interrupt();
        }
    }
}

fn control_lost(line: InterruptLine) -> bool {
    match line {
        InterruptLine::Scaler => cfg!(playback_task_control = "lost_scaler"),
        InterruptLine::CopyEngine => cfg!(playback_task_control = "lost_copy_engine"),
    }
}

extern "C" fn scaler_interrupt() {
    unsafe {
        let token = player_critical_enter();
        player_scaler_disable_interrupts();
        SCALER.drop_interrupt();
        let completed = SCALER.take_completion();
        player_critical_leave(token);
        if let Some(completed) = completed {
            completed();
        }
    }
}

extern "C" fn copy_interrupt() {
    unsafe {
        let token = player_critical_enter();
        let mut status = TurnStatus(0);
        player_copy_read_status(&mut status);
        write_volatile(TURN_STATUS, status);
        player_copy_acknowledge(&status);
        player_copy_disable_interrupts();
        COPY_ENGINE.drop_interrupt();
        let completed = COPY_ENGINE.take_completion();
        player_critical_leave(token);
        if let Some(completed) = completed {
            completed();
        }
    }
}

pub mod scaler {
    use super::*;

    pub fn lost() -> bool {
        SCALER.device.lost()
    }

    /// Holds the scaler until `give_back`, if it starts.
    pub fn start(words: &[u32; 20]) -> Result<(), Refused> {
        unsafe {
            player_scaler_claim();
            SCALER.clear_block();
            let started = SCALER.reset() == Reset::Ready && {
                player_scaler_clear_interrupts();
                player_scaler_configure(words) == 0
            } && {
                player_scaler_latch(0, 0);
                player_scaler_enable_interrupts();
                SCALER.take_interrupt(scaler_interrupt).is_ok()
            };
            if !started {
                player_scaler_disable_interrupts();
                player_scaler_give_back();
                return Err(Refused);
            }
            player_cache(0, 0);
            if !cfg!(playback_task_control = "silent_scaler") {
                player_scaler_go();
            }
        }
        Ok(())
    }

    pub fn abort() {
        unsafe { SCALER.abort() };
    }

    /// Stock resets in the interrupt.
    pub fn give_back() {
        let _ = unsafe { SCALER.reset() };
        unsafe { player_scaler_give_back() };
    }
}

pub mod copy_engine {
    use super::*;

    pub fn lost() -> bool {
        COPY_ENGINE.device.lost()
    }

    /// The widest burst that both sides allow.
    fn burst(width: u32, height: u32) -> Result<u32, Refused> {
        match (width | height).trailing_zeros() {
            5.. => Ok(2),
            4 => Ok(1),
            3 => Ok(0),
            _ => Err(Refused),
        }
    }

    /// Holds the copy engine until `give_back`, if it starts.
    pub fn start(words: &[u32; 6]) -> Result<(), Refused> {
        let [format, width, height, source, target, _] = *words;
        let burst = burst(width, height)?;
        unsafe {
            player_copy_claim();
            COPY_ENGINE.clear_block();
            let started = COPY_ENGINE.reset() == Reset::Ready && {
                player_copy_clear_interrupts();
                for (index, &word) in words.iter().enumerate() {
                    write_volatile(COPY_ENGINE.block.add(2 + index), word);
                }
                player_copy_program(&[format, burst, 0, 0, width, height, source, target]) == 0
            } && COPY_ENGINE.take_interrupt(copy_interrupt).is_ok();
            if !started {
                player_copy_give_back();
                return Err(Refused);
            }
            player_copy_enable_interrupts();
            player_cache(0, 0);
            if !cfg!(playback_task_control = "silent_copy_engine") {
                player_copy_go();
            }
        }
        Ok(())
    }

    /// The four error bits that stock reads at `0x00da9a60`.
    pub fn result() -> Result<(), DeviceError> {
        const ERRORS: u32 = 0x0003_0003;
        if unsafe { read_volatile(TURN_STATUS) }.0 & ERRORS == 0 { Ok(()) } else { Err(DeviceError) }
    }

    pub fn abort() {
        unsafe {
            COPY_ENGINE.abort();
            player_copy_clear_interrupts();
        }
    }

    /// Stock resets in the interrupt.
    pub fn give_back() {
        let _ = unsafe { COPY_ENGINE.reset() };
        unsafe { player_copy_give_back() };
    }
}
