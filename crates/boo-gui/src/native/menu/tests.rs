use super::*;
use eframe::egui::Key;

fn items(menus: &[Menu]) -> Vec<(&str, &MenuCommand, Option<&str>)> {
    menus
        .iter()
        .flat_map(|menu| &menu.entries)
        .filter_map(|entry| match entry {
            Entry::Item { title, command, shortcut } => Some((title.as_str(), command, shortcut.as_deref())),
            _ => None,
        })
        .collect()
}

#[test]
fn checked_toggles_are_in_the_menus_without_a_shortcut() {
    // Secure Keyboard Entry exists on macOS only.
    let menus = menus(true);
    for action in CHECKED {
        let found: Vec<_> =
            items(&menus).into_iter().filter(|(_, command, _)| **command == MenuCommand::Action(action)).collect();
        assert!(!found.is_empty(), "{action:?} has no menu item");
        // The check item drops shortcuts, so none may be listed.
        assert!(found.iter().all(|(_, _, shortcut)| shortcut.is_none()), "{action:?} lists a shortcut");
    }
}

#[test]
fn every_item_has_a_title_and_a_parsing_shortcut() {
    for mac in [true, false] {
        for (title, _, shortcut) in items(&menus(mac)) {
            assert!(!title.is_empty());
            if let Some(spec) = shortcut {
                assert!(boo_plugin::Shortcut::parse(spec).is_some(), "{spec}");
            }
        }
    }
}

/// One key, one item: a shortcut held twice would fire the first only.
#[test]
fn shortcuts_are_unique() {
    for mac in [true, false] {
        let menus = menus(mac);
        let mut specs: Vec<&str> = items(&menus).into_iter().filter_map(|(_, _, s)| s).collect();
        let all = specs.len();
        specs.sort_unstable();
        specs.dedup();
        assert_eq!(specs.len(), all);
    }
}

/// The menu takes the key on macOS, so its shortcut must be the one
/// `keys.rs` runs the same action for.
#[test]
// The shortcut specs are chosen per platform at compile time, and this
// resolves them as macOS keys: only meaningful on a macOS build.
#[cfg(target_os = "macos")]
fn action_shortcuts_match_the_key_table() {
    for (_, command, shortcut) in items(&menus(true)) {
        let (MenuCommand::Action(action), Some(spec)) = (command, shortcut) else { continue };
        let s = boo_plugin::Shortcut::parse(spec).unwrap();
        // A Ctrl shortcut (Jump to Bookmark) holds Ctrl, not Cmd.
        let mods = eframe::egui::Modifiers {
            shift: s.shift,
            alt: s.alt,
            ctrl: s.ctrl,
            mac_cmd: s.primary,
            command: s.primary,
        };
        let physical = Some(s.key);
        let key = if s.key == Key::Plus { Key::Equals } else { s.key };
        let pressed = crate::chrome::input::resolve_key(key, physical, mods, true);
        assert_eq!(pressed, Some(*action), "{spec}");
    }
}

/// QWERTZ moves `[ ] \` ; '` and friends; no menu shortcut may need them.
#[test]
fn shortcuts_avoid_keys_qwertz_moves() {
    let moved = [
        Key::OpenBracket,
        Key::CloseBracket,
        Key::Backslash,
        Key::Semicolon,
        Key::Quote,
        Key::Backtick,
        Key::Slash,
        Key::Equals,
    ];
    for (_, _, shortcut) in items(&menus(true)) {
        let Some(spec) = shortcut else { continue };
        let key = boo_plugin::Shortcut::parse(spec).unwrap().key;
        assert!(!moved.contains(&key), "{spec}");
    }
}

#[test]
fn mac_menus_put_settings_and_quit_in_the_app_menu() {
    let mac = menus(true);
    assert_eq!(mac.first().map(|m| m.title), Some("Boo"));
    assert!(mac[0].entries.iter().any(|e| matches!(e, Entry::Item { command: MenuCommand::Quit, .. })));
    let other = menus(false);
    assert_eq!(other.first().map(|m| m.title), Some("File"));
    assert!(!other.iter().flat_map(|m| &m.entries).any(|e| matches!(e, Entry::Native(NativeItem::Hide))));
}

#[test]
fn edit_uses_the_system_clipboard_items() {
    let edit = menus(true).into_iter().find(|m| m.title == "Edit").unwrap();
    for item in [
        NativeItem::Undo,
        NativeItem::Redo,
        NativeItem::Cut,
        NativeItem::Copy,
        NativeItem::Paste,
        NativeItem::SelectAll,
    ] {
        assert!(edit.entries.contains(&Entry::Native(item)), "{item:?}");
    }
    // No custom item holds the clipboard keys, so egui keeps them.
    for (_, _, shortcut) in items(&menus(true)) {
        assert!(!matches!(shortcut, Some("Primary+C" | "Primary+V" | "Primary+X" | "Primary+A" | "Primary+Z")));
    }
}

/// A macOS menu takes its keys from text fields too: leave them the ones
/// a field edits with.
#[test]
fn shortcuts_leave_text_field_keys_alone() {
    let field = [Key::ArrowLeft, Key::ArrowRight, Key::ArrowUp, Key::ArrowDown, Key::A, Key::C, Key::V, Key::X, Key::Z];
    for (_, _, shortcut) in items(&menus(true)) {
        let Some(spec) = shortcut else { continue };
        let s = boo_plugin::Shortcut::parse(spec).unwrap();
        assert!(!(s.primary && !s.shift && !s.alt && !s.ctrl && field.contains(&s.key)), "{spec}");
    }
}

#[cfg(any(target_os = "macos", windows))]
#[test]
fn every_shortcut_has_an_accelerator() {
    use muda::accelerator::{Code, Modifiers};
    for mac in [true, false] {
        for (_, command, shortcut) in items(&menus(mac)) {
            let Some(spec) = shortcut else { continue };
            assert!(accelerator(spec, mac, matches!(command, MenuCommand::Action(_))).is_some(), "{spec}");
        }
    }
    assert_eq!(accelerator("Primary+T", true, true), Some(Accel::Physical(Modifiers::META, Code::KeyT)));
    assert_eq!(
        accelerator("Primary+T", false, true),
        Some(Accel::Physical(Modifiers::CONTROL | Modifiers::SHIFT, Code::KeyT))
    );
    assert_eq!(accelerator("Ctrl+3", false, true), Some(Accel::Physical(Modifiers::CONTROL, Code::Digit3)));
    assert_eq!(accelerator("Primary+Plus", true, true), Some(Accel::Logical(Modifiers::META, "+")));
}

#[test]
fn view_offers_every_workspace_place() {
    for mac in [true, false] {
        let view = menus(mac).into_iter().find(|m| m.title == "View").unwrap();
        assert!(view.entries.contains(&Entry::WorkspacesIn));
    }
    let places: Vec<_> = WORKSPACE_PLACES.iter().map(|(_, slot)| *slot).collect();
    assert_eq!(places.len(), WorkspacesSlot::ALL.len());
    assert!(WorkspacesSlot::ALL.iter().all(|slot| places.contains(slot)));
}

#[test]
fn recently_closed_rows_show_kind_name_and_age() {
    use boo_core::closed::ClosedKind;
    assert_eq!(recently_closed_label(ClosedKind::Workspace, "api", 100, 100), "\u{25A6} api \u{00B7} just now");
    let tab = recently_closed_label(ClosedKind::Tab(boo_core::content::ContentType::Terminal), "zsh", 0, 600);
    assert_eq!(tab, "\u{276F} zsh \u{00B7} 10 min ago");
    let file = menus(true).into_iter().find(|menu| menu.title == "File").unwrap();
    let undo = file
        .entries
        .iter()
        .position(|e| matches!(e, Entry::Item { command: MenuCommand::Action(Action::UndoClose), .. }));
    assert_eq!(file.entries.get(undo.unwrap() + 1), Some(&Entry::RecentlyClosed));
}

#[test]
fn open_recent_follows_open_folder() {
    assert_eq!(open_recent_label("boo", "~/dev/boo"), "~/dev/boo");
    assert_eq!(open_recent_label("api", "~/dev/server"), "api \u{2014} ~/dev/server");
    for mac in [true, false] {
        let file = menus(mac).into_iter().find(|menu| menu.title == "File").unwrap();
        let open = file
            .entries
            .iter()
            .position(|e| matches!(e, Entry::Item { command: MenuCommand::Action(Action::OpenFolder), .. }));
        assert_eq!(file.entries.get(open.unwrap() + 1), Some(&Entry::OpenRecent));
    }
}

/// Only macOS has a Boo menu; the others find the update check under Help.
#[test]
#[cfg(feature = "update")]
fn every_system_can_check_for_updates() {
    for mac in [true, false] {
        let menus = menus(mac);
        let found = items(&menus).into_iter().filter(|(_, c, _)| **c == MenuCommand::Command(CHECK_UPDATES)).count();
        assert_eq!(found, 1, "mac: {mac}");
    }
}
