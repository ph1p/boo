//! Secure Keyboard Entry: while on, other processes cannot observe the keys
//! typed into Boo (event taps, keyloggers).
//!
//! Secure input is system-wide while enabled, so Boo holds it only while one
//! of its windows has focus, as Swift Boo, Terminal and iTerm2 do; otherwise
//! every other app would lose text expansion and the like while Boo merely
//! runs in the background. The Carbon calls nest, so Boo tracks whether it
//! holds a request and never enables or disables twice in a row.

use std::sync::atomic::{AtomicBool, Ordering};

/// Whether Boo holds a secure input request right now.
static HOLDING: AtomicBool = AtomicBool::new(false);

/// Holds secure input exactly while `want` (the setting is on and Boo has
/// focus). Cheap when nothing changes: call it every frame.
pub fn sync(want: bool) {
    if HOLDING.swap(want, Ordering::Relaxed) == want {
        return;
    }
    platform::set(want);
}

/// Whether secure input is on system-wide: Boo's request or another app's.
pub fn enabled() -> bool {
    platform::enabled()
}

/// What to tell the user after Secure Keyboard Entry was switched to `on`,
/// given whether secure input is on system-wide (`system`) once Boo applied
/// it: nothing when the two agree, else that another app holds it.
pub fn notice(on: bool, system: bool) -> Option<&'static str> {
    match (on, system) {
        // As Swift words it: Boo asked for it, yet the system reports none.
        (true, false) => Some("Secure Keyboard Entry is on, but another app is holding it"),
        (false, true) => Some("Secure Keyboard Entry is off, but another app still holds secure input"),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
mod platform {
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        fn EnableSecureEventInput() -> i32;
        fn DisableSecureEventInput() -> i32;
        fn IsSecureEventInputEnabled() -> u8;
    }

    pub fn enabled() -> bool {
        // SAFETY: a plain Carbon query without arguments.
        unsafe { IsSecureEventInputEnabled() != 0 }
    }

    pub fn set(on: bool) {
        // SAFETY: plain Carbon calls without arguments; each enable is paired
        // with one disable by `sync`.
        unsafe {
            if on {
                EnableSecureEventInput();
            } else {
                DisableSecureEventInput();
            }
        }
    }
}

/// Other platforms have no such switch.
#[cfg(not(target_os = "macos"))]
mod platform {
    pub fn set(_on: bool) {}

    pub fn enabled() -> bool {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::notice;

    #[test]
    fn notices_only_when_the_system_disagrees() {
        assert_eq!(notice(true, true), None);
        assert_eq!(notice(false, false), None);
        assert!(notice(true, false).is_some_and(|text| text.contains("another app")));
        assert!(notice(false, true).is_some_and(|text| text.contains("another app")));
    }
}
