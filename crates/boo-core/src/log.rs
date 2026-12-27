//! Boo's debug log: `~/.boo/logs/boo.log`, written only while the
//! `debugLogging` setting is on, except for the rare entries of
//! `write_always` (a workspace removed, a session that cannot be read). One line per entry: UTC time, thread, area,
//! message. The file rolls over to `boo.log.1` past `MAX_BYTES`.
//!
//! Log with `boo_core::debug_log!("area", "format {}", args)`. The arguments
//! are not formatted while logging is off.

use std::fs::{File, OpenOptions};
use std::io::{BufWriter, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use crate::path::beside;
use crate::sync::lock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

/// The size at which the log rolls over to `boo.log.1`.
const MAX_BYTES: u64 = 5 * 1024 * 1024;

static ENABLED: AtomicBool = AtomicBool::new(false);
/// Entries sit in the buffer, not yet in the file.
static PENDING: AtomicBool = AtomicBool::new(false);
static SINK: Mutex<Option<Sink>> = Mutex::new(None);
static STARTED: OnceLock<Instant> = OnceLock::new();

struct Sink {
    path: PathBuf,
    file: Option<BufWriter<File>>,
    written: u64,
}

/// Points the log at `path` (usually `~/.boo/logs/boo.log`) and starts the
/// clock `since_start` measures from. Logging stays off until `set_enabled`.
pub fn init(path: PathBuf) {
    let _ = STARTED.set(Instant::now());
    *lock(&SINK) = Some(Sink { path, file: None, written: 0 });
}

/// Turns logging on or off; cheap to call every frame. Each call also
/// writes out the entries buffered since the last one.
pub fn set_enabled(on: bool) {
    let was = ENABLED.swap(on, Ordering::Relaxed);
    if on && was {
        flush();
    }
    if on && !was {
        write("log", &format!("debug logging on (boo {})", env!("CARGO_PKG_VERSION")));
    }
    if !on && was {
        // Close the file (dropping it flushes) so it can be read, moved
        // or deleted.
        if let Some(sink) = lock(&SINK).as_mut() {
            sink.file = None;
        }
        PENDING.store(false, Ordering::Relaxed);
    }
}

/// Writes buffered entries to the file. Entries are also flushed by every
/// `set_enabled` call (each frame) and when the buffer fills.
pub fn flush() {
    if !PENDING.swap(false, Ordering::Relaxed) {
        return;
    }
    if let Some(file) = lock(&SINK).as_mut().and_then(|sink| sink.file.as_mut()) {
        let _ = file.flush();
    }
}

/// Whether entries are written.
pub fn enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Milliseconds since `init`: for startup timings.
pub fn since_start() -> u128 {
    STARTED.get().map_or(0, |start| start.elapsed().as_millis())
}

/// Appends one entry. Prefer `debug_log!`, which skips the formatting while
/// logging is off.
pub fn write(area: &str, message: &str) {
    if enabled() {
        append(area, message);
    }
}

/// Appends one entry even while logging is off, straight to the file. Only
/// for rare events that explain lost data afterwards.
pub fn write_always(area: &str, message: &str) {
    append(area, message);
    // Dropping the file flushes it; the next entry opens it again.
    if let Some(sink) = lock(&SINK).as_mut() {
        sink.file = None;
    }
}

fn append(area: &str, message: &str) {
    let thread = std::thread::current();
    let line = format!("{} [{}] {area}: {message}\n", timestamp(SystemTime::now()), thread.name().unwrap_or("-"));
    let mut guard = lock(&SINK);
    let Some(sink) = guard.as_mut() else { return };
    if sink.file.is_none() {
        sink.open();
    }
    if sink.written + line.len() as u64 > MAX_BYTES {
        sink.roll();
    }
    if let Some(file) = sink.file.as_mut() {
        if file.write_all(line.as_bytes()).is_ok() {
            sink.written += line.len() as u64;
            PENDING.store(true, Ordering::Relaxed);
        }
    }
}

impl Sink {
    fn open(&mut self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let file = OpenOptions::new().create(true).append(true).open(&self.path).ok();
        self.written = file.as_ref().and_then(|file| file.metadata().ok()).map_or(0, |meta| meta.len());
        self.file = file.map(BufWriter::new);
    }

    fn roll(&mut self) {
        self.file = None;
        let _ = std::fs::rename(&self.path, beside(&self.path, ".1"));
        self.open();
    }
}

/// `2026-12-15T09:41:07.123Z`.
fn timestamp(now: SystemTime) -> String {
    let since = now.duration_since(UNIX_EPOCH).unwrap_or_default();
    let date = crate::agents::timeline::iso_date(since.as_secs() as f64);
    format!("{}.{:03}Z", date.trim_end_matches('Z'), since.subsec_millis())
}

/// Writes a debug log entry: `debug_log!("pty", "spawned {} in {}ms", id, ms)`.
/// Formats nothing while logging is off.
#[macro_export]
macro_rules! debug_log {
    ($area:expr, $($arg:tt)+) => {
        if $crate::log::enabled() {
            $crate::log::write($area, &format!($($arg)+));
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::Duration;

    #[test]
    fn timestamps_are_utc_calendar_time() {
        let at = UNIX_EPOCH + Duration::from_millis(1_765_791_667_123);
        assert_eq!(timestamp(at), "2025-12-15T09:41:07.123Z");
        assert_eq!(timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
    }

    #[test]
    fn the_rolled_file_keeps_the_name() {
        assert_eq!(beside(Path::new("/h/.boo/logs/boo.log"), ".1"), Path::new("/h/.boo/logs/boo.log.1"));
    }
}
