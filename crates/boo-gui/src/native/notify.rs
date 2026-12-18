//! Desktop notifications.
//!
//! - macOS: the notification center ([`center`]), so banners show under
//!   Boo's name. Outside an app bundle (`cargo run`) it falls back to
//!   `osascript`, whose banners show as Script Editor.
//! - Linux: `notify-send`.
//! - Windows: none yet.

#[cfg(target_os = "macos")]
mod center;

/// Shows a desktop notification with the system's sound.
pub fn send(title: &str, body: &str) -> std::io::Result<()> {
    send_with_sound(title, body, true).map(drop)
}

/// Shows a desktop notification, with the system's sound when `sound`.
/// Returns whether the system plays that sound: only the macOS notification
/// center does, so the caller plays its own otherwise.
#[cfg(not(target_os = "windows"))]
pub fn send_with_sound(title: &str, body: &str, sound: bool) -> std::io::Result<bool> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let child = {
        if center::send(title, body, sound) {
            return Ok(sound);
        }
        let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"{}\"", quote(body), quote(title));
        Command::new("osascript").args(["-e", &script]).spawn()
    };
    #[cfg(not(target_os = "macos"))]
    let child = {
        let _ = sound;
        Command::new("notify-send").args([title, body]).spawn()
    };
    child.map(|_| false)
}

/// Shows a desktop notification: none on Windows yet.
#[cfg(target_os = "windows")]
pub fn send_with_sound(_title: &str, _body: &str, _sound: bool) -> std::io::Result<bool> {
    Ok(false)
}
