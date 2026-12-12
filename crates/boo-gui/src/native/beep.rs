//! The system alert sound, for actions that had nothing to do.

/// Plays the system beep (NSBeep on macOS; nothing elsewhere yet).
pub fn beep() {
    #[cfg(target_os = "macos")]
    objc2_app_kit::NSBeep();
}
