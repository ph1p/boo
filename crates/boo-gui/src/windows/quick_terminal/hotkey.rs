//! System-wide hotkeys (`global-hotkey` crate): the quick terminal toggle and
//! the agent jump. They work on macOS, Windows and X11. Wayland has no global
//! hotkeys; there, and when another app holds the keys, the in-app shortcut
//! and the matching command still work.
//!
//! The manager must be made on the main thread (macOS), which runs the event
//! loop; the app makes it in its first frame.

use std::sync::{Mutex, Once};

use eframe::egui;
use global_hotkey::hotkey::HotKey;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};

use super::HotKeySpec;

/// Ids of the hotkeys pressed since their owners last looked; filled by the
/// crate's event handler.
static PRESSED: Mutex<Vec<u32>> = Mutex::new(Vec::new());
/// The crate keeps the first handler for the whole process.
static HANDLER: Once = Once::new();

/// A registered hotkey; dropping it unregisters it.
pub struct GlobalHotkey {
    manager: GlobalHotKeyManager,
    hotkey: HotKey,
}

impl GlobalHotkey {
    /// Registers `spec` (Swift syntax, `"opt+space"`); a press repaints `ctx`.
    /// The error says why, like Swift's `hotKeyProblem`.
    pub fn register(spec: &str, ctx: &egui::Context) -> Result<GlobalHotkey, String> {
        let parsed = HotKeySpec::parse(spec).ok_or_else(|| format!("\"{spec}\" is not a valid shortcut"))?;
        let hotkey: HotKey = parsed.global_string().parse().map_err(|e| format!("{e}"))?;
        let manager = GlobalHotKeyManager::new().map_err(|e| format!("{e}"))?;
        manager.register(hotkey).map_err(|_| format!("{spec} is taken by another app"))?;
        HANDLER.call_once(|| {
            let ctx = ctx.clone();
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state() == HotKeyState::Pressed {
                    if let Ok(mut pressed) = PRESSED.lock() {
                        pressed.push(event.id());
                    }
                    ctx.request_repaint();
                }
            }));
        });
        Ok(GlobalHotkey { manager, hotkey })
    }

    /// Whether this hotkey was pressed since the last call.
    pub fn take_pressed(&self) -> bool {
        let Ok(mut pressed) = PRESSED.lock() else { return false };
        let id = self.hotkey.id();
        let hit = pressed.contains(&id);
        pressed.retain(|other| *other != id);
        hit
    }
}

impl Drop for GlobalHotkey {
    fn drop(&mut self) {
        let _ = self.manager.unregister(self.hotkey);
    }
}
