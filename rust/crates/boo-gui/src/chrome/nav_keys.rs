//! Navigation shortcuts: windows, Undo Close, pane picking and cycling,
//! focus history, tab and workspace stepping, bookmarks.
//!
//! The keys live in the one keymap ([`crate::keymap`]); this is the slice of
//! it the app routes through the navigation path. Most sit on the "HUD"
//! modifiers (Cmd+Opt on macOS, Ctrl+Shift+Alt elsewhere) with keys that stay
//! put on QWERTZ: letters, digits by their physical key, arrows and Page
//! Up/Down.

use eframe::egui::{Key, Modifiers};

use crate::keys::Action;

/// Whether `action` is one the navigation path runs.
fn is_nav(action: Action) -> bool {
    matches!(
        action,
        Action::SelectTab(_)
            | Action::UndoClose
            | Action::PickPane
            | Action::BookmarkFolder
            | Action::ToggleOrchestrator
            | Action::NewWindow
            | Action::CyclePanes { .. }
            | Action::FocusHistory { .. }
            | Action::StepWorkspace { .. }
            | Action::JumpToBookmark(_)
            | Action::ToggleBroadcast
    )
}

/// The navigation action a key press runs, if any.
pub fn nav_shortcut(key: Key, physical: Option<Key>, mods: Modifiers, mac: bool) -> Option<Action> {
    crate::keymap::keymap_for(mac).resolve(key, physical, mods).filter(|action| is_nav(*action))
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
            assert_eq!(nav_shortcut(Key::P, None, m, is_mac), Some(Action::PickPane));
            assert_eq!(nav_shortcut(Key::PageUp, None, m, is_mac), Some(Action::CyclePanes { back: true }));
            assert_eq!(nav_shortcut(Key::B, None, m, is_mac), Some(Action::BookmarkFolder));
            assert_eq!(nav_shortcut(Key::I, None, m, is_mac), Some(Action::ToggleBroadcast));
        }
        // Undo Close: Cmd+Shift+T on macOS, Ctrl+Shift+Alt+Z elsewhere; Cmd+Opt+Z stays an alias.
        assert_eq!(nav_shortcut(Key::T, None, mods(true, false, false, true), true), Some(Action::UndoClose));
        assert_eq!(nav_shortcut(Key::Z, None, mac, true), Some(Action::UndoClose));
        assert_eq!(nav_shortcut(Key::Z, None, other, false), Some(Action::UndoClose));
        // Focus history sits on Cmd+Ctrl+Arrow on macOS, since Cmd+Opt+Arrow steps tabs.
        assert_eq!(
            nav_shortcut(Key::ArrowLeft, None, mods(true, true, false, false), true),
            Some(Action::FocusHistory { back: true })
        );
        assert_eq!(nav_shortcut(Key::ArrowLeft, None, mac, true), None);
        assert_eq!(nav_shortcut(Key::ArrowLeft, None, other, false), Some(Action::FocusHistory { back: true }));
        // Shift would be Cmd+Opt+Shift on macOS: no HUD key.
        assert_eq!(nav_shortcut(Key::P, None, mods(true, false, true, true), true), None);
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

    /// The navigation keys are the main keymap's: no chord is held twice.
    #[test]
    fn no_clash_with_the_key_table() {
        for mac in [true, false] {
            assert_eq!(crate::keymap::conflicts(&crate::keymap::Keymap::defaults(mac)), vec![], "mac={mac}");
        }
    }

    /// Plain Ctrl and Ctrl+Alt letters are the shell's (readline, AltGr) off
    /// macOS: no command may take one, with or without the physical key.
    #[test]
    fn linux_readline_keys_stay_free() {
        let readline = [
            Key::A,
            Key::B,
            Key::D,
            Key::E,
            Key::F,
            Key::H,
            Key::K,
            Key::L,
            Key::N,
            Key::P,
            Key::R,
            Key::T,
            Key::U,
            Key::W,
            Key::Y,
            Key::C,
            Key::Z,
            Key::Num1,
            Key::Num5,
        ];
        let ctrl = mods(false, true, false, false);
        let ctrl_alt = mods(false, true, true, false);
        for key in readline {
            for m in [ctrl, ctrl_alt] {
                let resolved = crate::keymap::keymap_for(false).resolve(key, Some(key), m);
                let allowed = matches!(resolved, Some(Action::SwitchWorkspace(_)));
                assert!(resolved.is_none() || allowed, "{key:?} {m:?} -> {resolved:?}");
            }
        }
    }
}
