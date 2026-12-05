//! Navigation shortcuts: windows, Undo Close, pane picking and cycling,
//! focus history, tab and workspace stepping, bookmarks.
//!
//! Most sit on the "HUD" modifiers (Cmd+Opt on macOS, Ctrl+Shift+Alt
//! elsewhere) with keys that stay put on QWERTZ: letters, digits by their
//! physical key, arrows and Page Up/Down. Swift's Cmd+[ ] for focus history
//! and Cmd+Opt+[ ] for panes need keys QWERTZ moves, so they become arrows
//! and Page keys here.

use eframe::egui::{Key, Modifiers};

use crate::keys::Action;

/// The digit `1..=9` a key stands for, by its physical key when known so
/// layouts whose digit row needs Shift still match.
fn digit(key: Key, physical: Option<Key>) -> Option<u8> {
    let of = |key: Key| match key {
        Key::Num1 => Some(1),
        Key::Num2 => Some(2),
        Key::Num3 => Some(3),
        Key::Num4 => Some(4),
        Key::Num5 => Some(5),
        Key::Num6 => Some(6),
        Key::Num7 => Some(7),
        Key::Num8 => Some(8),
        Key::Num9 => Some(9),
        _ => None,
    };
    physical.and_then(of).or_else(|| of(key))
}

/// The navigation action a key press runs, if any.
pub fn nav_shortcut(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> Option<Action> {
    let hud = if mac {
        mods.mac_cmd && mods.alt && !mods.ctrl && !mods.shift
    } else {
        mods.ctrl && mods.shift && mods.alt && !mods.mac_cmd
    };
    if hud {
        if let Some(n) = digit(key, physical) {
            return Some(Action::SelectTab(n));
        }
        return match key {
            Key::Z => Some(Action::UndoClose),
            Key::P => Some(Action::PickPane),
            Key::B => Some(Action::BookmarkFolder),
            Key::O => Some(Action::ToggleOrchestrator),
            Key::N if !mac => Some(Action::NewWindow),
            Key::PageDown => Some(Action::CyclePanes { back: false }),
            Key::PageUp => Some(Action::CyclePanes { back: true }),
            Key::ArrowLeft => Some(Action::FocusHistory { back: true }),
            Key::ArrowRight => Some(Action::FocusHistory { back: false }),
            _ => None,
        };
    }
    // New Window: Cmd+N on macOS, as in Swift.
    if mac && mods.mac_cmd && !mods.ctrl && !mods.alt && !mods.shift && key == Key::N {
        return Some(Action::NewWindow);
    }
    // Next / previous workspace in sidebar order: Ctrl+Alt+Page Down/Up.
    if mods.ctrl && mods.alt && !mods.shift && !mods.mac_cmd {
        return match key {
            Key::PageDown => Some(Action::StepWorkspace { back: false }),
            Key::PageUp => Some(Action::StepWorkspace { back: true }),
            _ => None,
        };
    }
    // Jump to bookmark: Ctrl+1..9 on macOS (elsewhere Ctrl+digit switches
    // workspaces).
    if mac && mods.ctrl && !mods.mac_cmd && !mods.alt && !mods.shift {
        return digit(key, physical).map(Action::JumpToBookmark);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mods(cmd: bool, ctrl: bool, alt: bool, shift: bool) -> Modifiers {
        Modifiers { mac_cmd: cmd, command: cmd, ctrl, alt, shift }
    }

    #[test]
    fn hud_keys_on_both_platforms() {
        let mac = mods(true, false, true, false);
        let other = mods(false, true, true, true);
        for (m, is_mac) in [(mac, true), (other, false)] {
            assert_eq!(nav_shortcut(Key::Z, None, m, is_mac), Some(Action::UndoClose));
            assert_eq!(nav_shortcut(Key::P, None, m, is_mac), Some(Action::PickPane));
            assert_eq!(nav_shortcut(Key::PageUp, None, m, is_mac), Some(Action::CyclePanes { back: true }));
            assert_eq!(nav_shortcut(Key::ArrowLeft, None, m, is_mac), Some(Action::FocusHistory { back: true }));
            assert_eq!(nav_shortcut(Key::B, None, m, is_mac), Some(Action::BookmarkFolder));
        }
        // Shift would be Cmd+Opt+Shift on macOS: no HUD key.
        assert_eq!(nav_shortcut(Key::Z, None, mods(true, false, true, true), true), None);
    }

    #[test]
    fn tabs_go_by_the_physical_digit() {
        let m = mods(false, true, true, true);
        // Shift turns 3 into another key on many layouts; the physical key holds.
        assert_eq!(nav_shortcut(Key::Exclamationmark, Some(Key::Num3), m, false), Some(Action::SelectTab(3)));
        assert_eq!(nav_shortcut(Key::Num9, None, mods(true, false, true, false), true), Some(Action::SelectTab(9)));
    }

    #[test]
    fn new_window_and_workspace_steps() {
        assert_eq!(nav_shortcut(Key::N, None, mods(true, false, false, false), true), Some(Action::NewWindow));
        assert_eq!(nav_shortcut(Key::N, None, mods(false, true, true, true), false), Some(Action::NewWindow));
        assert_eq!(nav_shortcut(Key::N, None, mods(false, true, false, false), false), None);
        let step = mods(false, true, true, false);
        for mac in [true, false] {
            assert_eq!(nav_shortcut(Key::PageDown, None, step, mac), Some(Action::StepWorkspace { back: false }));
        }
    }

    #[test]
    fn bookmarks_take_ctrl_digits_on_macos_only() {
        let ctrl = mods(false, true, false, false);
        assert_eq!(nav_shortcut(Key::Num2, Some(Key::Num2), ctrl, true), Some(Action::JumpToBookmark(2)));
        assert_eq!(nav_shortcut(Key::Num2, Some(Key::Num2), ctrl, false), None);
    }

    /// Nothing here shadows a key the main table already runs.
    #[test]
    fn no_clash_with_the_key_table() {
        let all = [
            mods(true, false, true, false),
            mods(false, true, true, true),
            mods(true, false, false, false),
            mods(false, true, true, false),
            mods(false, true, false, false),
        ];
        let keys = [
            Key::Z,
            Key::P,
            Key::B,
            Key::O,
            Key::N,
            Key::PageDown,
            Key::PageUp,
            Key::ArrowLeft,
            Key::ArrowRight,
            Key::Num1,
            Key::Num9,
        ];
        for mac in [true, false] {
            for m in all {
                for key in keys {
                    if nav_shortcut(key, Some(key), m, mac).is_some() {
                        assert_eq!(crate::keys::shortcut(key, m, mac), None, "{key:?} {m:?} mac={mac}");
                        assert_eq!(crate::keys::font_shortcut(key, Some(key), m, mac), None, "{key:?}");
                        assert_eq!(crate::keys::workspace_shortcut(key, Some(key), m, mac), None, "{key:?}");
                    }
                }
            }
        }
    }
}
