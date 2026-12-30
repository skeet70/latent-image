/// The tick timer: a counter that runs from 0 to its reload value at 3 MHz and starts again.
pub(crate) trait Timer {
    fn count(&self) -> u32;
    fn reload(&self) -> u32;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(crate) enum Stopped {
    TimerStill = 1000,
    TimerNotSet = 2000,
}

/// Counts added to the target. Stock ends up to 5.1 counts later, with device reads of up to 1.5 counts.
pub(crate) const MARGIN: u32 = 6;
const STILL_SAMPLES: u32 = 100_000;

/// Waits until `microseconds` have passed on the timer and returns the counts seen.
#[inline(always)]
pub(crate) fn wait(timer: &impl Timer, microseconds: u32) -> Result<u32, Stopped> {
    let reload = timer.reload();
    let Some(period) = 10_000_000u32.checked_div(reload).filter(|period| *period != 0) else { return Err(Stopped::TimerNotSet) };
    let target = microseconds.wrapping_mul(1000) / period + MARGIN;
    let (mut previous, mut elapsed, mut still) = (timer.count(), 0u32, 0);
    loop {
        let count = timer.count();
        if count == previous {
            still += 1;
            if still == STILL_SAMPLES { return Err(Stopped::TimerStill); }
        } else {
            still = 0;
            let wrapped = if count < previous { reload.wrapping_add(1) } else { 0 };
            elapsed = elapsed.wrapping_add(count).wrapping_sub(previous).wrapping_add(wrapped);
            previous = count;
        }
        if elapsed >= target { return Ok(elapsed); }
    }
}
