//! Window layout, sidebar, closing, profile, link and history settings.

use super::{
    json, AppSettings, ExternalEditorPreset, LinkTarget, NewTabCwdMode, PaneControlsVisibility, SettingsStore,
    SidebarDensity, SidebarPosition, SidebarStateScope, SidebarTabBarPosition, TabOverflowMode, VerticalTabSide,
    WorkspaceBarPosition, WorkspaceBranch, WorkspacesSlot, DEFAULT_HISTORY_IGNORE_PATTERN,
};
use crate::workspace::{EffectiveSettings, WorkspaceSettings};
use serde_json::Value;

impl<S: SettingsStore> AppSettings<S> {
    bool_settings! {
        tmux_leader_preset / set_tmux_leader_preset = "tmuxLeaderPreset", false;
        debug_logging / set_debug_logging = "debugLogging", false;
        quick_terminal_enabled / set_quick_terminal_enabled = "quickTerminalEnabled", true;
        quick_terminal_hide_on_resign / set_quick_terminal_hide_on_resign = "quickTerminalHideOnResign", true;
        sidebar_default_hidden / set_sidebar_default_hidden = "sidebarDefaultHidden", false;
        sidebar_global_state / set_sidebar_global_state = "sidebarGlobalState", false;
        auto_color_workspaces / set_auto_color_workspaces = "autoColorWorkspaces", false;
        open_workspace_editor_on_create / set_open_workspace_editor_on_create = "openWorkspaceEditorOnCreate", true;
        // A workspace group in the title bar shows its last opened member
        // beside its name even while none of its members is active.
        group_shows_last_opened / set_group_shows_last_opened = "workspaceGroupShowsLastOpened", true;
        open_group_editor_on_create / set_open_group_editor_on_create = "openGroupEditorOnCreate", true;
        new_tabs_join_active_group / set_new_tabs_join_active_group = "newTabsJoinActiveGroup", true;
    }

    int_choice_settings! {
        sidebar_position / set_sidebar_position: SidebarPosition = "sidebarPosition", Right;
        workspace_bar_position / set_workspace_bar_position: WorkspaceBarPosition = "workspaceBarPosition", Top;
        tab_overflow_mode / set_tab_overflow_mode: TabOverflowMode = "tabOverflowMode", Scroll;
        vertical_tab_side / set_vertical_tab_side: VerticalTabSide = "verticalTabSide", Left;
        new_tab_cwd_mode / set_new_tab_cwd_mode: NewTabCwdMode = "newTabCwdMode", WorkspaceFolder;
        pane_controls_visibility / set_pane_controls_visibility: PaneControlsVisibility = "paneControlsVisibility", Hover;
    }

    str_choice_settings! {
        sidebar_tab_bar_position / set_sidebar_tab_bar_position: SidebarTabBarPosition = "sidebarTabBarPosition", Bottom;
        workspace_branch / set_workspace_branch: WorkspaceBranch = "workspaceBranch", Terminal;
    }

    /// Where the workspace list lives; unset or unknown reads as the title
    /// bar, the retired rail as the sidebar panel.
    pub fn workspaces_slot(&self) -> WorkspacesSlot {
        match self.string("workspacesSlot").as_deref() {
            Some("rail") => WorkspacesSlot::Sidebar,
            raw => raw.and_then(WorkspacesSlot::from_raw).unwrap_or(WorkspacesSlot::Titlebar),
        }
    }

    pub fn set_workspaces_slot(&mut self, value: WorkspacesSlot) {
        self.put("workspacesSlot", Value::from(value.raw()));
    }

    int_settings! {
        // Where the sidebar island docks: 0 at its `sidebarPosition` edge, k
        // after the k-th full-height pane column boundary from the left.
        sidebar_dock_column / set_sidebar_dock_column = "sidebarDockColumn", 0;
    }

    string_settings! {
        default_main_page / set_default_main_page = "defaultMainPage", "";
        quick_terminal_hotkey / set_quick_terminal_hotkey = "quickTerminalHotkey", "opt+space";
        agent_jump_hotkey / set_agent_jump_hotkey = "agentJumpHotkey", "";
        sync_folder / set_sync_folder = "syncFolder", "";
    }

    /// The folder new windows open in; the home folder when unset.
    pub fn default_folder(&self) -> String {
        self.string("defaultFolder").unwrap_or_else(|| self.home.clone())
    }

    pub fn set_default_folder(&mut self, value: &str) {
        self.put("defaultFolder", Value::from(value));
    }

    /// Always comfortable: compact was removed.
    pub fn sidebar_density(&self) -> SidebarDensity {
        SidebarDensity::Comfortable
    }

    /// The global layout with a workspace's overrides applied.
    pub fn effective_settings(
        &self,
        workspace: Option<&WorkspaceSettings>,
    ) -> EffectiveSettings<SidebarPosition, TabOverflowMode> {
        EffectiveSettings::resolve(workspace, self.sidebar_position(), self.tab_overflow_mode())
    }

    /// Where new tabs and panes open: the workspace's own choice, else the
    /// global one.
    pub fn effective_new_tab_cwd_mode(&self, workspace: Option<&WorkspaceSettings>) -> NewTabCwdMode {
        workspace
            .and_then(|w| w.new_tab_cwd_mode)
            .and_then(|raw| NewTabCwdMode::try_from(raw).ok())
            .unwrap_or_else(|| self.new_tab_cwd_mode())
    }

    /// The side vertical tabs sit on: the workspace's own, else the global one.
    pub fn effective_vertical_tab_side(&self, workspace: Option<&WorkspaceSettings>) -> VerticalTabSide {
        workspace
            .and_then(|w| w.vertical_tab_side)
            .and_then(|raw| VerticalTabSide::try_from(raw).ok())
            .unwrap_or_else(|| self.vertical_tab_side())
    }

    /// Fraction of the screen height, 0.2 to 0.9; 0.4 when unset.
    pub fn quick_terminal_height(&self) -> f64 {
        let value = self.double("quickTerminalHeight");
        if value > 0.0 {
            value.clamp(0.2, 0.9)
        } else {
            0.4
        }
    }

    pub fn set_quick_terminal_height(&mut self, value: f64) {
        self.put("quickTerminalHeight", json::num(value.clamp(0.2, 0.9)));
    }

    /// Saves the sidebar's visibility and width as the defaults for new
    /// windows; writes the file once, and only when one changed.
    pub fn remember_sidebar_defaults(&mut self, hidden: Option<bool>, width: Option<f64>) {
        let mut changed = false;
        if let Some(hidden) = hidden.filter(|h| *h != self.sidebar_default_hidden()) {
            self.put_quietly("sidebarDefaultHidden", Value::Bool(hidden));
            changed = true;
        }
        if let Some(width) = width.filter(|w| *w > 0.0 && (self.sidebar_width() - w).abs() > 0.001) {
            self.put_quietly("sidebarWidth", json::num(width));
            changed = true;
        }
        if changed {
            let _ = self.save_to_file();
        }
    }

    /// Seconds a closed tab can be reopened, 0 to 60; 10 when unset.
    pub fn undo_close_seconds(&self) -> i64 {
        if !self.has("undoCloseSeconds") {
            return 10;
        }
        self.integer("undoCloseSeconds").clamp(0, 60)
    }

    pub fn set_undo_close_seconds(&mut self, value: i64) {
        self.put("undoCloseSeconds", Value::from(value.clamp(0, 60)));
    }

    /// Minutes a closed tab or workspace stays in Recently Closed, 0 to 60;
    /// 0 keeps it until Boo quits. 10 when unset.
    pub fn keep_closed_minutes(&self) -> i64 {
        if !self.has("keepClosedMinutes") {
            return 10;
        }
        self.integer("keepClosedMinutes").clamp(0, 60)
    }

    pub fn set_keep_closed_minutes(&mut self, value: i64) {
        self.put("keepClosedMinutes", Value::from(value.clamp(0, 60)));
    }

    /// How long a recently closed item lives, in seconds; `None` until quit.
    pub fn closed_items_lifetime(&self) -> Option<u64> {
        match self.keep_closed_minutes() {
            0 => None,
            minutes => Some(minutes as u64 * 60),
        }
    }

    /// The stored scope, else the one the old per-workspace toggle implies.
    pub fn sidebar_state_scope(&self) -> SidebarStateScope {
        if let Some(scope) = self.string("sidebarStateScope").and_then(|raw| SidebarStateScope::from_raw(&raw)) {
            return scope;
        }
        if self.bool_or("sidebarPerWorkspaceState", false) {
            SidebarStateScope::Workspace
        } else {
            SidebarStateScope::Window
        }
    }

    /// Also keeps the old `sidebarPerWorkspaceState` toggle in step.
    pub fn set_sidebar_state_scope(&mut self, scope: SidebarStateScope) {
        self.put_quietly("sidebarPerWorkspaceState", Value::Bool(scope != SidebarStateScope::Window));
        self.put("sidebarStateScope", Value::from(scope.raw()));
    }

    pub fn sidebar_per_workspace_state(&self) -> bool {
        self.sidebar_state_scope() != SidebarStateScope::Window
    }

    /// Unchanged values leave the scope alone (a tab scope stays a tab scope).
    pub fn set_sidebar_per_workspace_state(&mut self, value: bool) {
        if value == self.sidebar_per_workspace_state() {
            return;
        }
        self.set_sidebar_state_scope(if value { SidebarStateScope::Workspace } else { SidebarStateScope::Window });
    }

    /// The global default profile; None when unset or empty.
    pub fn default_profile(&self) -> Option<String> {
        self.string("defaultProfile").filter(|name| !name.is_empty())
    }

    pub fn set_default_profile(&mut self, name: Option<&str>) {
        self.put("defaultProfile", Value::from(name.unwrap_or_default()));
    }

    str_choice_settings! {
        default_link_target / set_default_link_target: LinkTarget = "defaultLinkTarget", Editor;
        external_editor_preset / set_external_editor_preset: ExternalEditorPreset = "externalEditorPreset", Vscode;
    }

    string_settings! {
        external_editor_template / set_external_editor_template = "externalEditorTemplate", "";
    }

    bool_settings! {
        history_enabled / set_history_enabled = "historyEnabled", true;
        history_search_shortcut_enabled / set_history_search_shortcut_enabled = "historySearchShortcutEnabled", true;
    }

    pub fn history_ignore_pattern(&self) -> String {
        self.string("historyIgnorePattern").unwrap_or_else(|| DEFAULT_HISTORY_IGNORE_PATTERN.to_string())
    }

    pub fn set_history_ignore_pattern(&mut self, value: &str) {
        self.put("historyIgnorePattern", Value::from(value));
    }

    /// 365 when unset; 0 keeps history forever.
    pub fn history_retention_days(&self) -> i64 {
        if self.has("historyRetentionDays") {
            self.integer("historyRetentionDays")
        } else {
            365
        }
    }

    pub fn set_history_retention_days(&mut self, value: i64) {
        self.put("historyRetentionDays", Value::from(value.max(0)));
    }
}
