//! The app's own actions as [`Command`]s, so the palette, the welcome tips,
//! the shortcuts settings and plugins see and run them like plugin commands.
//! Titles and menus follow Swift Boo's menu bar. One table: add a row here to
//! name an [`Action`] and give it its default keys; `keymap.rs` builds the one
//! keymap from it plus the user's overrides, and every key press, menu
//! accelerator and key hint reads that.

use boo_core::PaneDirection;
use boo_plugin::Command;

use crate::keys::Action;

/// Every app command id starts with this.
pub const PREFIX: &str = "app.";

/// A default shortcut per platform: `(macOS, elsewhere)`, as
/// [`boo_plugin::Shortcut`] specs. Empty: no shortcut there.
///
/// `Primary` is Cmd on macOS and Ctrl+Shift elsewhere, where plain Ctrl
/// belongs to the shell (readline's Ctrl+A/E/K/R/W...). Shift is matched
/// exactly: Cmd+D and Cmd+Shift+D are two keys.
pub(crate) type Spec = (&'static str, &'static str);

/// The same spec on every platform.
const fn same(spec: &'static str) -> Spec {
    (spec, spec)
}

/// Different specs per platform.
const fn per(mac: &'static str, other: &'static str) -> Spec {
    (mac, other)
}

/// No default shortcut.
const NONE: Spec = ("", "");

/// One app command, as the keymap and the settings see it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Row {
    pub id: &'static str,
    pub title: &'static str,
    pub menu: &'static str,
    pub spec: Spec,
    pub action: Action,
}

impl Row {
    /// The default spec on this platform; empty when unbound.
    pub fn default_spec(&self, mac: bool) -> &'static str {
        if mac {
            self.spec.0
        } else {
            self.spec.1
        }
    }
}

/// Extra default chords of a command, `(id, macOS, elsewhere)`: they work
/// until the command gets a shortcut of its own. Older habits and the
/// browser-style keys stay here.
const ALIASES: &[(&str, &str, &str)] = &[
    ("app.split_down", "Primary+E", ""),
    ("app.undo_close", "Primary+Alt+Z", ""),
    ("app.paste", "Shift+Insert", "Shift+Insert"),
    ("app.next_tab", "Primary+Alt+ArrowRight", "Ctrl+PageDown"),
    ("app.next_tab", "Primary+PageDown", ""),
    ("app.previous_tab", "Primary+Alt+ArrowLeft", "Ctrl+PageUp"),
    ("app.previous_tab", "Primary+PageUp", ""),
    // The HUD digits always select tabs, whatever level Cmd+1..9 is on.
    ("app.select_tab_1", "Primary+Alt+1", "Primary+Alt+1"),
    ("app.select_tab_2", "Primary+Alt+2", "Primary+Alt+2"),
    ("app.select_tab_3", "Primary+Alt+3", "Primary+Alt+3"),
    ("app.select_tab_4", "Primary+Alt+4", "Primary+Alt+4"),
    ("app.select_tab_5", "Primary+Alt+5", "Primary+Alt+5"),
    ("app.select_tab_6", "Primary+Alt+6", "Primary+Alt+6"),
    ("app.select_tab_7", "Primary+Alt+7", "Primary+Alt+7"),
    ("app.select_tab_8", "Primary+Alt+8", "Primary+Alt+8"),
    ("app.select_tab_9", "Primary+Alt+9", "Primary+Alt+9"),
];

/// The extra default chords of command `id` on this platform.
pub(crate) fn aliases(id: &str, mac: bool) -> impl Iterator<Item = &'static str> + '_ {
    ALIASES
        .iter()
        .filter(move |row| row.0 == id)
        .map(move |row| if mac { row.1 } else { row.2 })
        .filter(|spec| !spec.is_empty())
}

/// The navigation keys (`chrome::nav_keys`): Cmd+Opt+key on macOS,
/// Ctrl+Shift+Alt+key elsewhere.
macro_rules! hud {
    ($key:literal) => {
        same(concat!("Primary+Alt+", $key))
    };
}

/// Jump to bookmark: Ctrl+1..9 on macOS only; elsewhere Ctrl+digit switches
/// workspaces.
const fn bookmark(mac: &'static str) -> Spec {
    per(mac, "")
}

/// `(id, title, menu, shortcut, action)`.
///
/// Where the keys differ from Swift: Cmd+[ and Cmd+] need keys QWERTZ moves,
/// so tabs step on Cmd+Shift+[ ] (matched by position), Cmd+Opt+Left/Right
/// and Cmd+Page Up/Down; focus history sits on Cmd+Ctrl+Left/Right for it.
const TABLE: &[(&str, &str, &str, Spec, Action)] = &[
    ("app.new_tab", "New Tab", "File", same("Primary+T"), Action::NewTab),
    ("app.new_browser_tab", "New Browser Tab", "File", hud!("T"), Action::NewBrowserTab),
    ("app.close_tab", "Close Tab", "File", same("Primary+W"), Action::CloseTab),
    ("app.close_window", "Close Window", "File", per("Primary+Shift+W", "Primary+Q"), Action::CloseWindow),
    ("app.new_workspace", "New Workspace", "File", same("Primary+Shift+N"), Action::NewWorkspace),
    ("app.quick_switcher", "Go to Anything...", "Workspace", per("Primary+P", "Primary+G"), Action::QuickSwitcher),
    ("app.cheatsheet", "Keyboard Shortcuts", "Help", same("Primary+Shift+H"), Action::ToggleCheatsheet),
    (
        "app.next_recent_workspace",
        "Next Recent Workspace",
        "Workspace",
        same("Ctrl+Tab"),
        Action::CycleWorkspaces { back: false },
    ),
    (
        "app.previous_recent_workspace",
        "Previous Recent Workspace",
        "Workspace",
        same("Ctrl+Shift+Tab"),
        Action::CycleWorkspaces { back: true },
    ),
    (
        "app.move_workspace_up",
        "Move Workspace Up",
        "Workspace",
        per("Primary+Alt+ArrowUp", "Ctrl+Alt+ArrowUp"),
        Action::MoveWorkspace { down: false },
    ),
    (
        "app.move_workspace_down",
        "Move Workspace Down",
        "Workspace",
        per("Primary+Alt+ArrowDown", "Ctrl+Alt+ArrowDown"),
        Action::MoveWorkspace { down: true },
    ),
    ("app.open_folder", "Open Folder...", "File", same("Primary+Shift+O"), Action::OpenFolder),
    ("app.copy", "Copy", "Edit", same("Primary+C"), Action::Copy),
    ("app.paste", "Paste", "Edit", same("Primary+V"), Action::Paste),
    ("app.find", "Find...", "Edit", same("Primary+F"), Action::Find),
    // Elsewhere Ctrl+Shift+E is Split Down.
    ("app.compose_script", "Compose Script...", "Edit", per("Primary+Shift+E", "Primary+I"), Action::ComposeScript),
    ("app.split_right", "Split Right", "Terminal", same("Primary+D"), Action::SplitRight),
    ("app.split_down", "Split Down", "Terminal", per("Primary+Shift+D", "Primary+E"), Action::SplitDown),
    ("app.close_pane", "Close Pane", "Window", hud!("W"), Action::ClosePane),
    ("app.zoom_pane", "Zoom Pane", "Window", per("Primary+Shift+Enter", "Primary+Enter"), Action::ZoomPane),
    ("app.equalize_splits", "Equalize Splits", "Window", hud!("E"), Action::EqualizeSplits),
    ("app.toggle_broadcast", "Broadcast Input to All Panes", "Pane", hud!("I"), Action::ToggleBroadcast),
    ("app.focus_left", "Focus Pane Left", "Terminal", same("Primary+ArrowLeft"), Action::Focus(PaneDirection::Left)),
    (
        "app.focus_right",
        "Focus Pane Right",
        "Terminal",
        same("Primary+ArrowRight"),
        Action::Focus(PaneDirection::Right),
    ),
    ("app.focus_up", "Focus Pane Up", "Terminal", same("Primary+ArrowUp"), Action::Focus(PaneDirection::Up)),
    ("app.focus_down", "Focus Pane Down", "Terminal", same("Primary+ArrowDown"), Action::Focus(PaneDirection::Down)),
    // Ctrl+Shift+C is Copy elsewhere, so Ctrl+Shift+X.
    ("app.copy_mode", "Copy Mode", "Terminal", per("Primary+Shift+C", "Primary+X"), Action::CopyMode),
    ("app.quick_select", "Quick Select", "Terminal", same("Primary+Shift+Space"), Action::QuickSelect),
    ("app.scroll_page_up", "Scroll Page Up", "Terminal", same("Shift+PageUp"), Action::ScrollPageUp),
    ("app.scroll_page_down", "Scroll Page Down", "Terminal", same("Shift+PageDown"), Action::ScrollPageDown),
    ("app.scroll_to_top", "Scroll to Top", "Terminal", same("Primary+Home"), Action::ScrollToTop),
    ("app.scroll_to_bottom", "Scroll to Bottom", "Terminal", same("Primary+End"), Action::ScrollToBottom),
    ("app.toggle_sidebar", "Toggle Sidebar", "View", same("Primary+B"), Action::ToggleSidebar),
    ("app.frame_hud", "Toggle Frame HUD", "View", hud!("F"), Action::ToggleFrameHud),
    ("app.toggle_full_screen", "Toggle Full Screen", "View", per("Primary+Ctrl+F", "F11"), Action::ToggleFullScreen),
    ("app.font_bigger", "Bigger", "View", same("Primary+Plus"), Action::FontBigger),
    ("app.font_smaller", "Smaller", "View", same("Primary+Minus"), Action::FontSmaller),
    // Cmd+0 is Workspace Back, so the reset takes Shift on macOS too.
    ("app.font_reset", "Actual Size", "View", per("Primary+Shift+0", "Primary+0"), Action::FontReset),
    ("app.next_tab", "Next Tab", "Window", per("Primary+Shift+CloseBracket", "Primary+PageDown"), Action::NextTab),
    (
        "app.previous_tab",
        "Previous Tab",
        "Window",
        per("Primary+Shift+OpenBracket", "Primary+PageUp"),
        Action::PreviousTab,
    ),
    ("app.detach_pane", "Detach Pane", "Window", same("Primary+Shift+J"), Action::DetachPane),
    ("app.attach_pane", "Attach Pane", "Window", same("Primary+Shift+M"), Action::AttachPane),
    ("app.quick_terminal", "Toggle Quick Terminal", "Window", same("Primary+Shift+K"), Action::ToggleQuickTerminal),
    // Swift's Cmd+Shift+M is Attach Pane here.
    ("app.add_recording_marker", "Add Recording Marker", "Terminal", hud!("M"), Action::AddRecordingMarker),
    // Elsewhere Ctrl+Shift+N is New Workspace.
    ("app.new_window", "New Window", "File", per("Primary+N", "Primary+Alt+N"), Action::NewWindow),
    // Swift: Cmd+Opt+Z, kept as a second key on macOS.
    ("app.undo_close", "Reopen Last Closed", "File", per("Primary+Shift+T", "Primary+Alt+Z"), Action::UndoClose),
    // Swift: Cmd+Ctrl+P; Ctrl stays with the terminal here.
    ("app.pick_pane", "Pick Pane...", "Pane", hud!("P"), Action::PickPane),
    ("app.next_pane", "Focus Next Pane", "Pane", hud!("PageDown"), Action::CyclePanes { back: false }),
    ("app.previous_pane", "Focus Previous Pane", "Pane", hud!("PageUp"), Action::CyclePanes { back: true }),
    (
        "app.focus_back",
        "Focus Back",
        "Pane",
        per("Primary+Ctrl+ArrowLeft", "Primary+Alt+ArrowLeft"),
        Action::FocusHistory { back: true },
    ),
    (
        "app.focus_forward",
        "Focus Forward",
        "Pane",
        per("Primary+Ctrl+ArrowRight", "Primary+Alt+ArrowRight"),
        Action::FocusHistory { back: false },
    ),
    (
        "app.next_workspace",
        "Next Workspace",
        "Workspace",
        same("Ctrl+Alt+PageDown"),
        Action::StepWorkspace { back: false },
    ),
    (
        "app.previous_workspace",
        "Previous Workspace",
        "Workspace",
        same("Ctrl+Alt+PageUp"),
        Action::StepWorkspace { back: true },
    ),
    // Cmd+0 (Ctrl+0 elsewhere) goes back to the workspace shown before; again toggles.
    (
        "app.workspace_back",
        "Back to Previous Workspace",
        "Workspace",
        per("Primary+0", "Ctrl+0"),
        Action::WorkspaceBack,
    ),
    // Cmd+1..9 on macOS, Ctrl+1..9 elsewhere; tabs on Cmd+Shift+1..9 (Ctrl+Shift
    // elsewhere) and the HUD digits. `digitKeysSelect` swaps the two levels, or
    // (Auto) the app does per context: see `digits`.
    ("app.workspace_1", "Workspace 1", "Workspace", per("Primary+1", "Ctrl+1"), Action::SwitchWorkspace(1)),
    ("app.workspace_2", "Workspace 2", "Workspace", per("Primary+2", "Ctrl+2"), Action::SwitchWorkspace(2)),
    ("app.workspace_3", "Workspace 3", "Workspace", per("Primary+3", "Ctrl+3"), Action::SwitchWorkspace(3)),
    ("app.workspace_4", "Workspace 4", "Workspace", per("Primary+4", "Ctrl+4"), Action::SwitchWorkspace(4)),
    ("app.workspace_5", "Workspace 5", "Workspace", per("Primary+5", "Ctrl+5"), Action::SwitchWorkspace(5)),
    ("app.workspace_6", "Workspace 6", "Workspace", per("Primary+6", "Ctrl+6"), Action::SwitchWorkspace(6)),
    ("app.workspace_7", "Workspace 7", "Workspace", per("Primary+7", "Ctrl+7"), Action::SwitchWorkspace(7)),
    ("app.workspace_8", "Workspace 8", "Workspace", per("Primary+8", "Ctrl+8"), Action::SwitchWorkspace(8)),
    ("app.last_workspace", "Last Workspace", "Workspace", per("Primary+9", "Ctrl+9"), Action::SwitchWorkspace(9)),
    ("app.select_tab_1", "Select Tab 1", "Window", per("Primary+Shift+1", "Primary+1"), Action::SelectTab(1)),
    ("app.select_tab_2", "Select Tab 2", "Window", per("Primary+Shift+2", "Primary+2"), Action::SelectTab(2)),
    ("app.select_tab_3", "Select Tab 3", "Window", per("Primary+Shift+3", "Primary+3"), Action::SelectTab(3)),
    ("app.select_tab_4", "Select Tab 4", "Window", per("Primary+Shift+4", "Primary+4"), Action::SelectTab(4)),
    ("app.select_tab_5", "Select Tab 5", "Window", per("Primary+Shift+5", "Primary+5"), Action::SelectTab(5)),
    ("app.select_tab_6", "Select Tab 6", "Window", per("Primary+Shift+6", "Primary+6"), Action::SelectTab(6)),
    ("app.select_tab_7", "Select Tab 7", "Window", per("Primary+Shift+7", "Primary+7"), Action::SelectTab(7)),
    ("app.select_tab_8", "Select Tab 8", "Window", per("Primary+Shift+8", "Primary+8"), Action::SelectTab(8)),
    ("app.select_tab_9", "Select Last Tab", "Window", per("Primary+Shift+9", "Primary+9"), Action::SelectTab(9)),
    // Swift: Cmd+Shift+B, which is Toggle Sidebar's key here.
    ("app.bookmark_folder", "Bookmark Current Folder", "Workspace", hud!("B"), Action::BookmarkFolder),
    ("app.jump_bookmark_1", "Jump to Bookmark 1", "Workspace", bookmark("Ctrl+1"), Action::JumpToBookmark(1)),
    ("app.jump_bookmark_2", "Jump to Bookmark 2", "Workspace", bookmark("Ctrl+2"), Action::JumpToBookmark(2)),
    ("app.jump_bookmark_3", "Jump to Bookmark 3", "Workspace", bookmark("Ctrl+3"), Action::JumpToBookmark(3)),
    ("app.jump_bookmark_4", "Jump to Bookmark 4", "Workspace", bookmark("Ctrl+4"), Action::JumpToBookmark(4)),
    ("app.jump_bookmark_5", "Jump to Bookmark 5", "Workspace", bookmark("Ctrl+5"), Action::JumpToBookmark(5)),
    ("app.jump_bookmark_6", "Jump to Bookmark 6", "Workspace", bookmark("Ctrl+6"), Action::JumpToBookmark(6)),
    ("app.jump_bookmark_7", "Jump to Bookmark 7", "Workspace", bookmark("Ctrl+7"), Action::JumpToBookmark(7)),
    ("app.jump_bookmark_8", "Jump to Bookmark 8", "Workspace", bookmark("Ctrl+8"), Action::JumpToBookmark(8)),
    ("app.jump_bookmark_9", "Jump to Bookmark 9", "Workspace", bookmark("Ctrl+9"), Action::JumpToBookmark(9)),
    ("app.toggle_orchestrator", "Toggle Orchestrator", "View", hud!("O"), Action::ToggleOrchestrator),
    // Elsewhere Ctrl+Shift+K is the quick terminal and plain Ctrl+L the shell's.
    ("app.clear_screen", "Clear Screen", "Terminal", per("Primary+K", "Primary+Alt+L"), Action::ClearScreen),
    // Swift: Cmd+Shift+K, the quick terminal here.
    ("app.clear_scrollback", "Clear Scrollback", "Terminal", hud!("K"), Action::ClearScrollback),
    // Cmd+Up/Down focus a pane here, so Cmd+Shift+Up/Down; the same elsewhere.
    (
        "app.previous_prompt",
        "Previous Prompt",
        "Terminal",
        per("Primary+Shift+ArrowUp", "Primary+Alt+ArrowUp"),
        Action::JumpToPrompt { back: true },
    ),
    (
        "app.next_prompt",
        "Next Prompt",
        "Terminal",
        per("Primary+Shift+ArrowDown", "Primary+Alt+ArrowDown"),
        Action::JumpToPrompt { back: false },
    ),
    ("app.copy_last_output", "Copy Last Output", "Terminal", hud!("C"), Action::CopyLastOutput),
];

/// Commands without a default shortcut: `(id, title, menu, action)`. A user
/// can still give them one.
const UNBOUND: &[(&str, &str, &str, Action)] = &[
    ("app.welcome_tour", "Show Welcome Tour", "Help", Action::Welcome { splash: false }),
    ("app.toggle_recording", "Record Session", "Terminal", Action::ToggleRecording),
    ("app.record_all_panes", "Record All Panes", "Terminal", Action::RecordAllPanes),
    ("app.stop_all_recordings", "Stop All Recordings", "Terminal", Action::StopAllRecordings),
    ("app.show_recordings_folder", "Show Recordings Folder", "Terminal", Action::ShowRecordingsFolder),
    ("app.float_pane", "Float Pane", "Pane", Action::FloatPane),
    ("app.dock_pane", "Dock Pane", "Pane", Action::DockPane),
    ("app.minimise_pane", "Minimise Pane", "Pane", Action::MinimisePane),
    ("app.restore_minimised", "Restore Minimised Panes", "Pane", Action::RestoreMinimised),
    ("app.move_workspace_to_new_window", "Move Workspace to New Window", "Window", Action::MoveWorkspaceToNewWindow),
    ("app.merge_all_windows", "Merge All Windows", "Window", Action::MergeAllWindows),
    ("app.next_window", "Next Window", "Window", Action::CycleWindows { back: false }),
    ("app.previous_window", "Previous Window", "Window", Action::CycleWindows { back: true }),
    ("app.save_as_recipe", "Save Workspace as Recipe", "Workspace", Action::SaveAsRecipe),
    ("app.save_layout", "Save Layout for This Folder", "Workspace", Action::SaveLayout { global: false }),
    ("app.save_default_layout", "Save Layout as Default", "Workspace", Action::SaveLayout { global: true }),
    ("app.forget_layout", "Forget Layout for This Folder", "Workspace", Action::ForgetLayout { global: false }),
    ("app.forget_default_layout", "Forget Default Layout", "Workspace", Action::ForgetLayout { global: true }),
    ("app.revert_layout", "Revert Sidebar Layout", "Workspace", Action::RevertLayout),
    ("app.secure_keyboard_entry", "Secure Keyboard Entry", "Boo", Action::ToggleSecureKeyboardEntry),
];

/// Ids plugins may run that the palette does not list: the first-launch
/// welcome (splash, welcome card, tour), asked for by the windows plugin.
const HIDDEN: &[(&str, Action)] = &[("app.first_launch", Action::Welcome { splash: true })];

/// Every listed command with its default keys: the keymap's input.
pub(crate) fn rows() -> &'static [Row] {
    static ROWS: std::sync::OnceLock<Vec<Row>> = std::sync::OnceLock::new();
    ROWS.get_or_init(|| {
        let bound = TABLE.iter().map(|&(id, title, menu, spec, action)| Row { id, title, menu, spec, action });
        let unbound = UNBOUND.iter().map(|&(id, title, menu, action)| Row { id, title, menu, spec: NONE, action });
        bound.chain(unbound).collect()
    })
}

/// The app commands, built once, with every command enabled: the plugin host
/// copies them each time the set changes. Shortcuts are the defaults; the
/// palette's live ones come from [`commands`].
pub fn command_table() -> &'static [Command] {
    static ALL: std::sync::OnceLock<Vec<Command>> = std::sync::OnceLock::new();
    ALL.get_or_init(commands)
}

/// The app commands, for the palette and the shortcuts settings, each with
/// the shortcut the keymap gives it now.
pub fn commands() -> Vec<Command> {
    let keymap = crate::keymap::current();
    rows()
        .iter()
        .map(|row| {
            let command = Command::new(row.id, row.title).menu(row.menu);
            match keymap.spec(row.id) {
                Some(spec) if !spec.is_empty() => command.shortcut(spec),
                _ => command,
            }
        })
        .collect()
}

/// The action app command `id` runs; `None` for any other id.
pub fn action(id: &str) -> Option<Action> {
    if !id.starts_with(PREFIX) {
        return None;
    }
    rows()
        .iter()
        .find(|row| row.id == id)
        .map(|row| row.action)
        .or_else(|| HIDDEN.iter().find(|row| row.0 == id).map(|row| row.1))
}

/// The title of `action`'s app command.
pub fn title(action: Action) -> Option<&'static str> {
    rows().iter().find(|row| row.action == action).map(|row| row.title)
}

/// The title and shortcut of `action`'s app command now, for the menu bar and
/// the hints. The shortcut is empty when the command has none.
pub fn title_and_shortcut(action: Action) -> Option<(&'static str, &'static str)> {
    let title = title(action)?;
    let keymap = crate::keymap::current();
    let spec = keymap.spec_of_action(action).unwrap_or("");
    Some((title, crate::keymap::intern(spec)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use boo_plugin::Shortcut;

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
    fn every_action_names_one_command() {
        let mut actions: Vec<String> = rows().iter().map(|row| format!("{:?}", row.action)).collect();
        let all = actions.len();
        actions.sort_unstable();
        actions.dedup();
        assert_eq!(actions.len(), all, "two commands run the same action");
    }

    #[test]
    fn resolves_actions_only_for_app_ids() {
        assert_eq!(action("app.split_right"), Some(Action::SplitRight));
        assert_eq!(action("app.focus_up"), Some(Action::Focus(PaneDirection::Up)));
        assert_eq!(action("git.refresh"), None);
        assert_eq!(action("app.nope"), None);
        assert_eq!(action("app.balance_panes"), None);
        assert_eq!(action("app.welcome_tour"), Some(Action::Welcome { splash: false }));
        assert_eq!(action("app.first_launch"), Some(Action::Welcome { splash: true }));
        let listed = commands();
        assert!(listed.iter().any(|c| c.id == "app.welcome_tour" && c.shortcut.is_none()));
        assert!(!listed.iter().any(|c| c.id == "app.first_launch"));
    }

    #[test]
    fn previously_unbound_commands_have_keys() {
        for id in [
            "app.close_pane",
            "app.zoom_pane",
            "app.equalize_splits",
            "app.toggle_broadcast",
            "app.scroll_to_top",
            "app.scroll_to_bottom",
            "app.toggle_full_screen",
            "app.close_window",
        ] {
            let row = rows().iter().find(|row| row.id == id).unwrap();
            assert!(!row.default_spec(true).is_empty(), "{id} on macOS");
            assert!(!row.default_spec(false).is_empty(), "{id} elsewhere");
        }
    }

    #[test]
    fn title_and_shortcut_follow_the_keymap() {
        let (title, spec) = title_and_shortcut(Action::SplitRight).unwrap();
        assert_eq!(title, "Split Right");
        assert_eq!(spec, "Primary+D");
        assert_eq!(title_and_shortcut(Action::ToggleRecording), Some(("Record Session", "")));
        assert_eq!(title_and_shortcut(Action::Welcome { splash: true }), None);
    }
}
