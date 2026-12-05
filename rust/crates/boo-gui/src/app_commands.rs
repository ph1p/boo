//! The app's own actions as [`Command`]s, so the palette, the welcome tips,
//! the shortcuts settings and plugins see and run them like plugin commands.
//! Titles and menus follow Swift Boo's menu bar. One table: add a row here to
//! name an [`Action`]; `keys.rs` still decides which keys press it.

use boo_core::PaneDirection;
use boo_plugin::Command;

use crate::keys::Action;

/// Every app command id starts with this.
pub const PREFIX: &str = "app.";

/// Copy Mode: Cmd+Shift+C on macOS; elsewhere Ctrl+Shift+C is Copy, so Ctrl+Shift+X.
const COPY_MODE_SHORTCUT: &str = if cfg!(target_os = "macos") { "Primary+Shift+C" } else { "Primary+Shift+X" };

/// The frame HUD: Cmd+Opt+F on macOS, Ctrl+Shift+Alt+F elsewhere.
const FRAME_HUD_SHORTCUT: &str = if cfg!(target_os = "macos") { "Primary+Alt+F" } else { "Primary+Shift+Alt+F" };

/// The quick switcher: Cmd+P on macOS. Elsewhere plain Ctrl+P is the shell's
/// previous-command key and Ctrl+Shift+P the command palette, so Ctrl+Shift+G.
const QUICK_SWITCHER_SHORTCUT: &str = if cfg!(target_os = "macos") { "Primary+P" } else { "Primary+G" };

/// A browser tab: Cmd+Shift+T on macOS; elsewhere Ctrl+Shift+T is New Tab, so Ctrl+Shift+Alt+T.
const NEW_BROWSER_TAB_SHORTCUT: &str = if cfg!(target_os = "macos") { "Primary+Shift+T" } else { "Primary+Alt+T" };

/// A recording marker: Swift's Cmd+Shift+M is Attach Pane here, so Cmd+Opt+M
/// on macOS and Ctrl+Shift+Alt+M elsewhere (Ctrl+Alt alone is AltGr).
const RECORDING_MARKER_SHORTCUT: &str = if cfg!(target_os = "macos") { "Primary+Alt+M" } else { "Primary+Shift+Alt+M" };

/// Moving the shown workspace: Cmd+Opt+Up/Down on macOS, Ctrl+Alt+Up/Down elsewhere.
const MOVE_WORKSPACE_UP_SHORTCUT: &str =
    if cfg!(target_os = "macos") { "Primary+Alt+ArrowUp" } else { "Ctrl+Alt+ArrowUp" };
const MOVE_WORKSPACE_DOWN_SHORTCUT: &str =
    if cfg!(target_os = "macos") { "Primary+Alt+ArrowDown" } else { "Ctrl+Alt+ArrowDown" };

/// The navigation keys (`chrome::nav_keys`): Cmd+Opt+key on macOS,
/// Ctrl+Shift+Alt+key elsewhere.
macro_rules! hud {
    ($key:literal) => {
        if cfg!(target_os = "macos") {
            concat!("Primary+Alt+", $key)
        } else {
            concat!("Primary+Shift+Alt+", $key)
        }
    };
}

/// New Window: Cmd+N on macOS as in Swift; elsewhere Ctrl+Shift+N is New Workspace.
const NEW_WINDOW_SHORTCUT: &str = if cfg!(target_os = "macos") { "Primary+N" } else { hud!("N") };

/// Clear Screen: Cmd+K on macOS as in Swift; elsewhere Ctrl+Shift+K is the
/// quick terminal and plain Ctrl+L the shell's own, so Ctrl+Shift+Alt+L.
const CLEAR_SCREEN_SHORTCUT: &str = if cfg!(target_os = "macos") { "Primary+K" } else { hud!("L") };

/// The prompt jumps: Swift's Cmd+Up/Down focus a pane here, so Cmd+Shift+Up/Down
/// on macOS; elsewhere Ctrl+Shift+Up/Down focus a pane, so Ctrl+Shift+Alt+Up/Down.
const PREVIOUS_PROMPT_SHORTCUT: &str =
    if cfg!(target_os = "macos") { "Primary+Shift+ArrowUp" } else { hud!("ArrowUp") };
const NEXT_PROMPT_SHORTCUT: &str =
    if cfg!(target_os = "macos") { "Primary+Shift+ArrowDown" } else { hud!("ArrowDown") };

/// Jump to bookmark: Ctrl+1..9 on macOS only; elsewhere Ctrl+digit switches
/// workspaces. Empty: no shortcut.
const fn bookmark_shortcut(mac: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        ""
    }
}

/// `(id, title, menu, shortcut, action)`.
const TABLE: &[(&str, &str, &str, &str, Action)] = &[
    ("app.new_tab", "New Tab", "File", "Primary+T", Action::NewTab),
    ("app.new_browser_tab", "New Browser Tab", "File", NEW_BROWSER_TAB_SHORTCUT, Action::NewBrowserTab),
    ("app.close_tab", "Close Tab", "File", "Primary+W", Action::CloseTab),
    ("app.new_workspace", "New Workspace", "File", "Primary+Shift+N", Action::NewWorkspace),
    ("app.quick_switcher", "Switch Workspace...", "Workspace", QUICK_SWITCHER_SHORTCUT, Action::QuickSwitcher),
    (
        "app.next_recent_workspace",
        "Next Recent Workspace",
        "Workspace",
        "Ctrl+Tab",
        Action::CycleWorkspaces { back: false },
    ),
    (
        "app.previous_recent_workspace",
        "Previous Recent Workspace",
        "Workspace",
        "Ctrl+Shift+Tab",
        Action::CycleWorkspaces { back: true },
    ),
    (
        "app.move_workspace_up",
        "Move Workspace Up",
        "Workspace",
        MOVE_WORKSPACE_UP_SHORTCUT,
        Action::MoveWorkspace { down: false },
    ),
    (
        "app.move_workspace_down",
        "Move Workspace Down",
        "Workspace",
        MOVE_WORKSPACE_DOWN_SHORTCUT,
        Action::MoveWorkspace { down: true },
    ),
    ("app.open_folder", "Open Folder...", "File", "Primary+Shift+O", Action::OpenFolder),
    ("app.copy", "Copy", "Edit", "Primary+C", Action::Copy),
    ("app.paste", "Paste", "Edit", "Primary+V", Action::Paste),
    ("app.find", "Find...", "Edit", "Primary+F", Action::Find),
    ("app.split_right", "Split Right", "Terminal", "Primary+D", Action::SplitRight),
    ("app.split_down", "Split Down", "Terminal", "Primary+E", Action::SplitDown),
    ("app.focus_left", "Focus Pane Left", "Terminal", "Primary+ArrowLeft", Action::Focus(PaneDirection::Left)),
    ("app.focus_right", "Focus Pane Right", "Terminal", "Primary+ArrowRight", Action::Focus(PaneDirection::Right)),
    ("app.focus_up", "Focus Pane Up", "Terminal", "Primary+ArrowUp", Action::Focus(PaneDirection::Up)),
    ("app.focus_down", "Focus Pane Down", "Terminal", "Primary+ArrowDown", Action::Focus(PaneDirection::Down)),
    ("app.copy_mode", "Copy Mode", "Terminal", COPY_MODE_SHORTCUT, Action::CopyMode),
    ("app.quick_select", "Quick Select", "Terminal", "Primary+Shift+Space", Action::QuickSelect),
    ("app.scroll_page_up", "Scroll Page Up", "Terminal", "Shift+PageUp", Action::ScrollPageUp),
    ("app.scroll_page_down", "Scroll Page Down", "Terminal", "Shift+PageDown", Action::ScrollPageDown),
    ("app.toggle_sidebar", "Toggle Sidebar", "View", "Primary+B", Action::ToggleSidebar),
    ("app.frame_hud", "Toggle Frame HUD", "View", FRAME_HUD_SHORTCUT, Action::ToggleFrameHud),
    ("app.font_bigger", "Bigger", "View", "Primary+Plus", Action::FontBigger),
    ("app.font_smaller", "Smaller", "View", "Primary+Minus", Action::FontSmaller),
    ("app.font_reset", "Actual Size", "View", "Primary+0", Action::FontReset),
    ("app.next_tab", "Next Tab", "Window", "Primary+PageDown", Action::NextTab),
    ("app.previous_tab", "Previous Tab", "Window", "Primary+PageUp", Action::PreviousTab),
    ("app.detach_pane", "Detach Pane", "Window", "Primary+Shift+J", Action::DetachPane),
    ("app.attach_pane", "Attach Pane", "Window", "Primary+Shift+M", Action::AttachPane),
    ("app.quick_terminal", "Toggle Quick Terminal", "Window", "Primary+Shift+K", Action::ToggleQuickTerminal),
    (
        "app.add_recording_marker",
        "Add Recording Marker",
        "Terminal",
        RECORDING_MARKER_SHORTCUT,
        Action::AddRecordingMarker,
    ),
    ("app.new_window", "New Window", "File", NEW_WINDOW_SHORTCUT, Action::NewWindow),
    // Swift: Cmd+Opt+Z.
    ("app.undo_close", "Undo Close Tab", "File", hud!("Z"), Action::UndoClose),
    // Swift: Cmd+Ctrl+P; Ctrl stays with the terminal here.
    ("app.pick_pane", "Pick Pane...", "Pane", hud!("P"), Action::PickPane),
    ("app.next_pane", "Focus Next Pane", "Pane", hud!("PageDown"), Action::CyclePanes { back: false }),
    ("app.previous_pane", "Focus Previous Pane", "Pane", hud!("PageUp"), Action::CyclePanes { back: true }),
    ("app.focus_back", "Focus Back", "Pane", hud!("ArrowLeft"), Action::FocusHistory { back: true }),
    ("app.focus_forward", "Focus Forward", "Pane", hud!("ArrowRight"), Action::FocusHistory { back: false }),
    ("app.next_workspace", "Next Workspace", "Workspace", "Ctrl+Alt+PageDown", Action::StepWorkspace { back: false }),
    (
        "app.previous_workspace",
        "Previous Workspace",
        "Workspace",
        "Ctrl+Alt+PageUp",
        Action::StepWorkspace { back: true },
    ),
    ("app.last_workspace", "Last Workspace", "Workspace", "Primary+9", Action::SwitchWorkspace(9)),
    ("app.select_tab_1", "Select Tab 1", "Window", hud!("1"), Action::SelectTab(1)),
    ("app.select_tab_2", "Select Tab 2", "Window", hud!("2"), Action::SelectTab(2)),
    ("app.select_tab_3", "Select Tab 3", "Window", hud!("3"), Action::SelectTab(3)),
    ("app.select_tab_4", "Select Tab 4", "Window", hud!("4"), Action::SelectTab(4)),
    ("app.select_tab_5", "Select Tab 5", "Window", hud!("5"), Action::SelectTab(5)),
    ("app.select_tab_6", "Select Tab 6", "Window", hud!("6"), Action::SelectTab(6)),
    ("app.select_tab_7", "Select Tab 7", "Window", hud!("7"), Action::SelectTab(7)),
    ("app.select_tab_8", "Select Tab 8", "Window", hud!("8"), Action::SelectTab(8)),
    ("app.select_tab_9", "Select Last Tab", "Window", hud!("9"), Action::SelectTab(9)),
    // Swift: Cmd+Shift+B, which is Toggle Sidebar here.
    ("app.bookmark_folder", "Bookmark Current Folder", "Workspace", hud!("B"), Action::BookmarkFolder),
    ("app.jump_bookmark_1", "Jump to Bookmark 1", "Workspace", bookmark_shortcut("Ctrl+1"), Action::JumpToBookmark(1)),
    ("app.jump_bookmark_2", "Jump to Bookmark 2", "Workspace", bookmark_shortcut("Ctrl+2"), Action::JumpToBookmark(2)),
    ("app.jump_bookmark_3", "Jump to Bookmark 3", "Workspace", bookmark_shortcut("Ctrl+3"), Action::JumpToBookmark(3)),
    ("app.jump_bookmark_4", "Jump to Bookmark 4", "Workspace", bookmark_shortcut("Ctrl+4"), Action::JumpToBookmark(4)),
    ("app.jump_bookmark_5", "Jump to Bookmark 5", "Workspace", bookmark_shortcut("Ctrl+5"), Action::JumpToBookmark(5)),
    ("app.jump_bookmark_6", "Jump to Bookmark 6", "Workspace", bookmark_shortcut("Ctrl+6"), Action::JumpToBookmark(6)),
    ("app.jump_bookmark_7", "Jump to Bookmark 7", "Workspace", bookmark_shortcut("Ctrl+7"), Action::JumpToBookmark(7)),
    ("app.jump_bookmark_8", "Jump to Bookmark 8", "Workspace", bookmark_shortcut("Ctrl+8"), Action::JumpToBookmark(8)),
    ("app.jump_bookmark_9", "Jump to Bookmark 9", "Workspace", bookmark_shortcut("Ctrl+9"), Action::JumpToBookmark(9)),
    ("app.toggle_orchestrator", "Toggle Orchestrator", "View", hud!("O"), Action::ToggleOrchestrator),
    ("app.clear_screen", "Clear Screen", "Terminal", CLEAR_SCREEN_SHORTCUT, Action::ClearScreen),
    // Swift: Cmd+Shift+K, the quick terminal here.
    ("app.clear_scrollback", "Clear Scrollback", "Terminal", hud!("K"), Action::ClearScrollback),
    (
        "app.previous_prompt",
        "Previous Prompt",
        "Terminal",
        PREVIOUS_PROMPT_SHORTCUT,
        Action::JumpToPrompt { back: true },
    ),
    ("app.next_prompt", "Next Prompt", "Terminal", NEXT_PROMPT_SHORTCUT, Action::JumpToPrompt { back: false }),
    ("app.copy_last_output", "Copy Last Output", "Terminal", hud!("C"), Action::CopyLastOutput),
];

/// Commands without a default shortcut: `(id, title, menu, action)`.
const UNBOUND: &[(&str, &str, &str, Action)] = &[
    ("app.welcome_tour", "Show Welcome Tour", "Help", Action::Welcome { splash: false }),
    ("app.toggle_recording", "Record Session", "Terminal", Action::ToggleRecording),
    ("app.record_all_panes", "Record All Panes", "Terminal", Action::RecordAllPanes),
    ("app.stop_all_recordings", "Stop All Recordings", "Terminal", Action::StopAllRecordings),
    ("app.show_recordings_folder", "Show Recordings Folder", "Terminal", Action::ShowRecordingsFolder),
    // Swift binds Cmd+Shift+W, Cmd+Shift+Enter, Cmd+Ctrl+= and Cmd+Ctrl+F;
    // here W ignores Shift and = moves on QWERTZ.
    ("app.close_pane", "Close Pane", "Window", Action::ClosePane),
    ("app.zoom_pane", "Zoom Pane", "Window", Action::ZoomPane),
    ("app.equalize_splits", "Equalize Splits", "Window", Action::EqualizeSplits),
    ("app.toggle_full_screen", "Toggle Full Screen", "View", Action::ToggleFullScreen),
    ("app.move_workspace_to_new_window", "Move Workspace to New Window", "Window", Action::MoveWorkspaceToNewWindow),
    ("app.merge_all_windows", "Merge All Windows", "Window", Action::MergeAllWindows),
    ("app.next_window", "Next Window", "Window", Action::CycleWindows { back: false }),
    ("app.previous_window", "Previous Window", "Window", Action::CycleWindows { back: true }),
    ("app.toggle_broadcast", "Broadcast Input to All Panes", "Pane", Action::ToggleBroadcast),
    ("app.save_as_recipe", "Save Workspace as Recipe", "Workspace", Action::SaveAsRecipe),
    ("app.secure_keyboard_entry", "Secure Keyboard Entry", "Boo", Action::ToggleSecureKeyboardEntry),
];

/// Ids plugins may run that the palette does not list: the first-launch
/// welcome (splash, welcome card, tour), asked for by the windows plugin.
const HIDDEN: &[(&str, Action)] = &[("app.first_launch", Action::Welcome { splash: true })];

/// The app commands, for the palette and the shortcuts settings.
pub fn commands() -> Vec<Command> {
    let bound = TABLE.iter().map(|(id, title, menu, shortcut, _)| {
        let command = Command::new(*id, *title).menu(*menu);
        if shortcut.is_empty() {
            command
        } else {
            command.shortcut(*shortcut)
        }
    });
    let unbound = UNBOUND.iter().map(|(id, title, menu, _)| Command::new(*id, *title).menu(*menu));
    bound.chain(unbound).collect()
}

/// The action app command `id` runs; `None` for any other id.
pub fn action(id: &str) -> Option<Action> {
    if !id.starts_with(PREFIX) {
        return None;
    }
    TABLE
        .iter()
        .find(|row| row.0 == id)
        .map(|row| row.4)
        .or_else(|| UNBOUND.iter().find(|row| row.0 == id).map(|row| row.3))
        .or_else(|| HIDDEN.iter().find(|row| row.0 == id).map(|row| row.1))
}

/// The title and shortcut of `action`'s app command, for the menu bar.
pub fn title_and_shortcut(action: Action) -> Option<(&'static str, &'static str)> {
    TABLE
        .iter()
        .find(|row| row.4 == action)
        .map(|row| (row.1, row.3))
        .or_else(|| UNBOUND.iter().find(|row| row.3 == action).map(|row| (row.1, "")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::Shortcut;
    use eframe::egui::{Key, Modifiers};

    #[test]
    fn ids_are_unique_prefixed_and_shortcuts_parse() {
        let commands = commands();
        let mut ids: Vec<&str> = commands.iter().map(|c| c.id.as_str()).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), commands.len());
        for command in &commands {
            assert!(command.id.starts_with(PREFIX), "{}", command.id);
            if let Some(spec) = command.shortcut.as_deref() {
                assert!(Shortcut::parse(spec).is_some(), "{spec}");
            }
        }
    }

    #[test]
    fn resolves_actions_only_for_app_ids() {
        assert_eq!(action("app.split_right"), Some(Action::SplitRight));
        assert_eq!(action("app.focus_up"), Some(Action::Focus(PaneDirection::Up)));
        assert_eq!(action("git.refresh"), None);
        assert_eq!(action("app.nope"), None);
        assert_eq!(action("app.welcome_tour"), Some(Action::Welcome { splash: false }));
        assert_eq!(action("app.first_launch"), Some(Action::Welcome { splash: true }));
        let listed = commands();
        assert!(listed.iter().any(|c| c.id == "app.welcome_tour" && c.shortcut.is_none()));
        assert!(!listed.iter().any(|c| c.id == "app.first_launch"));
    }

    /// Each Primary shortcut is one keys.rs presses the same action for, so
    /// the label the palette shows is the key that works.
    #[test]
    fn primary_shortcuts_agree_with_the_key_table() {
        // Primary is Cmd on macOS; elsewhere the app shortcuts are Ctrl+Shift+key.
        let mac = cfg!(target_os = "macos");
        let primary = if mac {
            Modifiers { mac_cmd: true, command: true, ..Modifiers::NONE }
        } else {
            Modifiers { ctrl: true, command: true, shift: true, ..Modifiers::NONE }
        };
        for (_, _, _, spec, action) in TABLE {
            if spec.is_empty() {
                continue;
            }
            let shortcut = Shortcut::parse(spec).unwrap();
            if !shortcut.primary || matches!(shortcut.key, Key::Plus | Key::Minus | Key::Num0) {
                continue;
            }
            // Off macOS a digit takes no implied Shift (Ctrl+1..9 switch workspaces).
            let digit = matches!(
                shortcut.key,
                Key::Num1
                    | Key::Num2
                    | Key::Num3
                    | Key::Num4
                    | Key::Num5
                    | Key::Num6
                    | Key::Num7
                    | Key::Num8
                    | Key::Num9
            );
            let mods = Modifiers { shift: shortcut.shift || (!mac && !digit), alt: shortcut.alt, ..primary };
            let pressed = crate::chrome::input::resolve_key(shortcut.key, Some(shortcut.key), mods, mac);
            assert_eq!(pressed, Some(*action), "{spec}");
        }
    }
}
