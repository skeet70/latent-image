//! The record of the latest transfer: the provider's own steps and nusb's log
//! records while it ran, each stamped with the microseconds since the transfer
//! began and the thread that wrote it. nusb's records name the links of a
//! transfer's timeout: the timer armed ("Next timeout in"), the timer firing
//! ("Handling timeouts"), the discard and its result ("Cancelled URB" or
//! "Failed to cancel"), and the request given back ("URB ... completed").
//! `fuji_usb_trace` hands the record to the session, which journals it only for
//! a transfer that failed.

use std::fmt::{self, Write};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Instant;

const MAX_LINES: usize = 48;
const MAX_LINE_BYTES: usize = 160;

pub(crate) struct Trace(Mutex<Lines>);

struct Lines {
    start: Option<Instant>,
    lines: Vec<String>,
    dropped: usize,
}

pub(crate) static TRACE: Trace = Trace::new();

impl Trace {
    pub(crate) const fn new() -> Trace {
        Trace(Mutex::new(Lines { start: None, lines: Vec::new(), dropped: 0 }))
    }

    fn lines(&self) -> MutexGuard<'_, Lines> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts a new record, dropping the previous one.
    pub(crate) fn begin(&self) {
        let mut lines = self.lines();
        lines.start = Some(Instant::now());
        lines.lines.clear();
        lines.dropped = 0;
    }

    /// Adds one line, at most `MAX_LINE_BYTES` long, to the current record.
    /// Lines before the first `begin` are ignored; lines past `MAX_LINES` are counted.
    pub(crate) fn note(&self, args: fmt::Arguments) {
        let mut lines = self.lines();
        let Some(start) = lines.start else { return };
        if lines.lines.len() == MAX_LINES {
            lines.dropped += 1;
            return;
        }
        let thread = std::thread::current();
        let mut line = String::new();
        let _ = write!(line, "+{}us {}: {}", start.elapsed().as_micros(), thread.name().unwrap_or("caller"), args);
        if line.len() > MAX_LINE_BYTES {
            let mut end = MAX_LINE_BYTES;
            while !line.is_char_boundary(end) {
                end -= 1;
            }
            line.truncate(end);
        }
        lines.lines.push(line);
    }

    pub(crate) fn text(&self) -> String {
        let lines = self.lines();
        let mut text = lines.lines.join("\n");
        if lines.dropped > 0 {
            let _ = write!(text, "\n{} later lines dropped", lines.dropped);
        }
        text
    }
}

struct NusbLog;

static NUSB_LOG: NusbLog = NusbLog;

impl log::Log for NusbLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target().starts_with("nusb")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            TRACE.note(format_args!("{} {}", record.level(), record.args()));
        }
    }

    fn flush(&self) {}
}

/// Routes nusb's debug records to `TRACE`; a process sets one logger, so a
/// second call changes nothing.
pub(crate) fn install() {
    if log::set_logger(&NUSB_LOG).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
    }
}
