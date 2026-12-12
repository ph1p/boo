//! The system's Reduce Motion setting (System Settings > Accessibility >
//! Display on macOS). Other platforms report it off.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long a read of the setting is reused: a change shows within this.
const RECHECK: Duration = Duration::from_secs(2);

/// Whether the user asked the system for less motion. Cheap to call every
/// frame: the system is asked at most once per [`RECHECK`].
pub fn reduced() -> bool {
    static LAST: Mutex<Option<(Instant, bool)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    match *last {
        Some((at, value)) if now.duration_since(at) < RECHECK => value,
        _ => {
            let value = read();
            *last = Some((now, value));
            value
        }
    }
}

#[cfg(target_os = "macos")]
fn read() -> bool {
    objc2_app_kit::NSWorkspace::sharedWorkspace().accessibilityDisplayShouldReduceMotion()
}

#[cfg(not(target_os = "macos"))]
fn read() -> bool {
    false
}
