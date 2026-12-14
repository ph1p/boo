//! Desktop notifications.
//!
//! - macOS: the notification center ([`center`]), so banners show under
//!   Boo's name. Outside an app bundle (`cargo run`) it falls back to
//!   `osascript`, whose banners show as Script Editor.
//! - Linux: `notify-send`.
//! - Windows: none yet.

#[cfg(target_os = "macos")]
mod center;

/// Shows a desktop notification.
#[cfg(not(target_os = "windows"))]
pub fn send(title: &str, body: &str) -> std::io::Result<()> {
    use std::process::Command;
    #[cfg(target_os = "macos")]
    let child = {
        if center::send(title, body) {
            return Ok(());
        }
        let quote = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display notification \"{}\" with title \"{}\"", quote(body), quote(title));
        Command::new("osascript").args(["-e", &script]).spawn()
    };
    #[cfg(not(target_os = "macos"))]
    let child = Command::new("notify-send").args([title, body]).spawn();
    child.map(|_| ())
}

/// Shows a desktop notification: none on Windows yet.
#[cfg(target_os = "windows")]
pub fn send(_title: &str, _body: &str) -> std::io::Result<()> {
    Ok(())
}
