//! The `settings.json` mirror and the sync folder snapshot.

use super::{json, keys, write_atomically, AppSettings, SettingsStore, TmuxMode, SYNCED_KEYS};
use serde_json::{Map, Value};
use std::{fs, io};

impl<S: SettingsStore> AppSettings<S> {
    /// Everything `settings.json` holds: each setting as its getter reads it.
    pub fn file_dictionary(&self) -> Map<String, Value> {
        let b = Value::Bool;
        let s = |v: String| Value::from(v);
        let strings = |v: Vec<String>| Value::from(v);
        let mut dict: Vec<(&str, Value)> = vec![
            ("themeName", s(self.theme_name())),
            ("autoTheme", b(self.auto_theme())),
            ("darkThemeName", s(self.dark_theme_name())),
            ("lightThemeName", s(self.light_theme_name())),
            ("chromeContrast", Value::from(self.chrome_contrast().raw())),
            ("interfaceSize", Value::from(self.interface_size().raw())),
            ("windowMaterial", Value::from(self.window_material().raw())),
            ("translucentTerminals", b(self.translucent_terminals())),
            ("cursorStyle", Value::from(self.cursor_style().raw())),
            ("fontSize", json::num(self.font_size())),
            ("fontName", s(self.font_name())),
            ("statusBarShowPath", b(self.status_bar_show_path())),
            ("statusBarShowTime", b(self.status_bar_show_time())),
            ("statusBarShowPaneInfo", b(self.status_bar_show_pane_info())),
            ("statusBarShowPorts", b(self.status_bar_show_ports())),
            ("statusBarShowConnection", b(self.status_bar_show_connection())),
            ("statusBarLeftOrder", strings(self.status_bar_left_order())),
            ("statusBarRightOrder", strings(self.status_bar_right_order())),
            ("statusBarHiddenSegments", strings(self.status_bar_hidden_segments())),
            ("statusBarClockFormat", Value::from(self.status_bar_clock_format().raw())),
            ("statusBarPathStyle", Value::from(self.status_bar_path_style().raw())),
            ("statusBarBranchMaxLength", Value::from(self.status_bar_branch_max_length())),
            ("statusBarSeparators", b(self.status_bar_separators())),
            ("sidebarPosition", Value::from(self.sidebar_position().raw())),
            ("workspaceBarPosition", Value::from(self.workspace_bar_position().raw())),
            ("workspacesSlot", Value::from(self.workspaces_slot().raw())),
            ("sidebarDockColumn", Value::from(self.sidebar_dock_column())),
            ("defaultFolder", s(self.default_folder())),
            ("defaultMainPage", s(self.default_main_page())),
            ("sidebarWidth", json::num(self.sidebar_width())),
            ("sidebarDefaultHidden", b(self.sidebar_default_hidden())),
            ("tabOverflowMode", Value::from(self.tab_overflow_mode().raw())),
            ("verticalTabSide", Value::from(self.vertical_tab_side().raw())),
            ("undoCloseSeconds", Value::from(self.undo_close_seconds())),
            ("keepClosedMinutes", Value::from(self.keep_closed_minutes())),
            ("defaultTabType", Value::from(self.default_tab_type().raw())),
            ("autoDetectContentType", b(self.auto_detect_content_type())),
            ("browserHomePage", s(self.browser_home_page())),
            ("browserPersistentWebsiteDataEnabled", b(self.browser_persistent_website_data_enabled())),
            ("browserConfirmClose", b(self.browser_confirm_close())),
            ("agentBrowserAccessEnabled", b(self.agent_browser_access_enabled())),
            ("agentBrowserMCPEnabled", b(self.agent_browser_mcp_enabled())),
            ("linkOpenMode", Value::from(self.link_open_mode().raw())),
            ("disabledPluginIDs", strings(self.disabled_plugin_ids())),
            ("sidebarPluginOrder", strings(self.sidebar_tab_order())),
            ("sidebarHiddenPanels", strings(self.hidden_sidebar_panels())),
            ("pluginSettings", Value::Object(self.plugin_settings())),
            ("sidebarFontSize", json::num(self.sidebar_font_size())),
            ("sidebarFontName", s(self.sidebar_font_name())),
            ("appFontName", s(self.app_font_name())),
            ("useOneFontEverywhere", b(self.use_one_font_everywhere())),
            ("fileEditorCommand", s(self.file_editor_command())),
            ("sidebarTabBarPosition", Value::from(self.sidebar_tab_bar_position().raw())),
            ("sidebarGlobalState", b(self.sidebar_global_state())),
            ("sidebarPerWorkspaceState", b(self.sidebar_per_workspace_state())),
            ("sidebarStateScope", Value::from(self.sidebar_state_scope().raw())),
            ("autoColorWorkspaces", b(self.auto_color_workspaces())),
            ("openWorkspaceEditorOnCreate", b(self.open_workspace_editor_on_create())),
            ("workspaceGroupShowsLastOpened", b(self.group_shows_last_opened())),
            ("workspaceShowBranch", b(self.workspace_show_branch())),
            ("workspaceBranchFollowsTerminal", b(self.workspace_branch_follows_terminal())),
            ("openGroupEditorOnCreate", b(self.open_group_editor_on_create())),
            ("newTabsJoinActiveGroup", b(self.new_tabs_join_active_group())),
            ("paneControlsVisibility", Value::from(self.pane_controls_visibility().raw())),
            ("highlightRecordingPane", b(self.highlight_recording_pane())),
            ("recordingStopAction", Value::from(self.recording_stop_action().raw())),
            ("recordingsFolder", s(self.recordings_folder())),
            ("recordingFileNameTemplate", s(self.recording_file_name_template())),
            ("recordingIdleTimeLimit", json::num(self.recording_idle_time_limit())),
            ("editorFontSize", json::num(self.editor_font_size())),
            ("editorFontName", s(self.editor_font_name())),
            ("editorTabSize", Value::from(self.editor_tab_size())),
            ("editorInsertSpaces", b(self.editor_insert_spaces())),
            ("editorWordWrap", b(self.editor_word_wrap())),
            ("editorLineNumbers", b(self.editor_line_numbers())),
            ("editorMinimap", b(self.editor_minimap())),
            ("editorFormatOnSave", b(self.editor_format_on_save())),
            ("editorRulerColumn", Value::from(self.editor_ruler_column())),
            ("editorDetectIndentation", b(self.editor_detect_indentation())),
            ("editorRenderWhitespace", Value::from(self.editor_render_whitespace().raw())),
            ("editorBracketPairColors", b(self.editor_bracket_pair_colors())),
            ("editorStickyScroll", b(self.editor_sticky_scroll())),
            ("editorFontLigatures", b(self.editor_font_ligatures())),
            ("editorCursorStyle", Value::from(self.editor_cursor_style().raw())),
            ("editorCursorBlinking", b(self.editor_cursor_blinking())),
            ("editorAutosave", Value::from(self.editor_autosave().raw())),
            ("editorReloadOnExternalChange", b(self.editor_reload_on_external_change())),
            ("editorShowStatusStrip", b(self.editor_show_status_strip())),
            ("editorTrimTrailingWhitespace", b(self.editor_trim_trailing_whitespace())),
            ("editorInsertFinalNewline", b(self.editor_insert_final_newline())),
            ("quickTerminalEnabled", b(self.quick_terminal_enabled())),
            ("quickTerminalHotkey", s(self.quick_terminal_hotkey())),
            ("agentJumpHotkey", s(self.agent_jump_hotkey())),
            ("quickTerminalHeight", json::num(self.quick_terminal_height())),
            ("quickTerminalHideOnResign", b(self.quick_terminal_hide_on_resign())),
            ("defaultProfile", s(self.default_profile().unwrap_or_default())),
            ("terminalShader", s(self.terminal_shader())),
            ("defaultLinkTarget", Value::from(self.default_link_target().raw())),
            ("externalEditorPreset", Value::from(self.external_editor_preset().raw())),
            ("externalEditorTemplate", s(self.external_editor_template())),
            ("historyEnabled", b(self.history_enabled())),
            ("historyIgnorePattern", s(self.history_ignore_pattern())),
            ("historyRetentionDays", Value::from(self.history_retention_days())),
            ("historySearchShortcutEnabled", b(self.history_search_shortcut_enabled())),
            ("syncFolder", s(self.sync_folder())),
            ("portNotificationsEnabled", b(self.port_notifications_enabled())),
            ("errorAgentButtonEnabled", b(self.error_agent_button_enabled())),
            ("notifyMinCommandSeconds", Value::from(self.notify_min_command_seconds())),
            ("notificationGroupBursts", b(self.notification_group_bursts())),
            ("notificationExpiryMinutes", Value::from(self.notification_expiry_minutes())),
            ("restoreScrollback", b(self.restore_scrollback())),
            ("persistentTerminals", b(self.persistent_terminals())),
            ("tmuxIntegration", b(self.tmux_integration())),
            // The stored mode, not the effective one (never while integration is off).
            ("tmuxMode", s(self.string("tmuxMode").unwrap_or_else(|| TmuxMode::Ask.raw().into()))),
            ("tmuxHistoryLines", Value::from(self.tmux_history_lines())),
            ("tmuxPauseAfterSeconds", Value::from(self.tmux_pause_after_seconds())),
            ("tmuxAutoUnpause", b(self.tmux_auto_unpause())),
            ("tmuxExternalWindowsInBackground", b(self.tmux_external_windows_in_background())),
            ("tmuxAttachWindowLimit", Value::from(self.tmux_attach_window_limit())),
            ("tmuxMirrorPasteBuffer", b(self.tmux_mirror_paste_buffer())),
            ("tmuxReattachOnLaunch", b(self.tmux_reattach_on_launch())),
            ("agentRecovery", Value::from(self.agent_recovery().raw())),
            ("appIcon", Value::from(self.app_icon().raw())),
            ("digitKeysSelect", Value::from(self.digit_keys_select().raw())),
            ("bookmarkDigitShortcuts", b(self.bookmark_digit_shortcuts())),
            ("resumeAgentsAfterQuit", b(self.resume_agents_after_quit())),
            ("resumeAgentsImmediately", b(self.resume_agents_immediately())),
            ("continueInterruptedAgents", b(self.continue_interrupted_agents())),
            ("shortcutOverrides", {
                let map = self.shortcut_overrides();
                Value::Object(map.into_iter().map(|(k, v)| (k, Value::from(v))).collect())
            }),
            (
                "workspaceGroups",
                Value::Array(self.workspace_groups().iter().map(|g| Value::Object(g.to_dictionary())).collect()),
            ),
        ];
        if self.has(keys::STATUS_BAR_LAYOUT) {
            dict.push((keys::STATUS_BAR_LAYOUT, self.status_bar_layout().to_value()));
        }
        if self.has(keys::SIDEBAR_LAYOUT) {
            dict.push((keys::SIDEBAR_LAYOUT, self.sidebar_layout().to_value()));
        }
        if let Some(approved) = self.ssh_control_master_approved() {
            dict.push((keys::SSH_CONTROL_MASTER_APPROVED, b(approved)));
        }
        dict.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
    }

    /// The settings file text: pretty-printed with sorted keys.
    pub fn file_text(&self) -> String {
        json::pretty_sorted(&Value::Object(self.file_dictionary()))
    }

    /// Writes the settings file, if there is one.
    pub fn save_to_file(&mut self) -> io::Result<()> {
        let Some(path) = self.settings_file.clone() else {
            return Ok(());
        };
        let result = write_atomically(&path, self.file_text().as_bytes());
        self.last_save_error = result.as_ref().err().map(|err| err.to_string());
        result
    }

    /// Fills keys the store lacks from the settings file (first launch);
    /// values holding `null` are skipped. A missing or unreadable file is ignored.
    pub fn load_from_file(&mut self) {
        let Some(path) = &self.settings_file else {
            return;
        };
        let Ok(bytes) = fs::read(path) else {
            return;
        };
        let Ok(Value::Object(dict)) = serde_json::from_slice::<Value>(&bytes) else {
            return;
        };
        for (key, value) in dict {
            if !json::contains_null(&value) && self.store.get(&key).is_none() {
                self.store.set(&key, value);
            }
        }
    }

    /// Re-reads `keys` from the settings file after an edit outside the app:
    /// each key takes the file's value, or is removed when the file lacks it.
    /// Returns whether any of them changed. A missing or unparsable file
    /// changes nothing (an editor may be mid-save).
    pub fn reload_keys_from_file(&mut self, keys: &[&str]) -> bool {
        let Some(path) = &self.settings_file else {
            return false;
        };
        let Ok(bytes) = fs::read(path) else {
            return false;
        };
        let Ok(Value::Object(dict)) = serde_json::from_slice::<Value>(&bytes) else {
            return false;
        };
        let mut changed = false;
        for &key in keys {
            let value = dict.get(key).filter(|value| !json::contains_null(value)).cloned();
            if self.store.get(key) == value {
                continue;
            }
            changed = true;
            match value {
                Some(value) => self.store.set(key, value),
                None => self.store.remove(key),
            }
        }
        changed
    }

    /// The synced subset of the settings, plus `customThemesV2`.
    pub fn sync_snapshot(&self) -> Map<String, Value> {
        let mut all = self.file_dictionary();
        let mut dict = Map::new();
        for key in SYNCED_KEYS {
            if let Some(value) = all.remove(*key) {
                dict.insert(key.to_string(), value);
            }
        }
        if let Some(themes) = self.object(keys::CUSTOM_THEMES) {
            dict.insert(keys::CUSTOM_THEMES.into(), themes);
        }
        dict
    }

    /// Applies a snapshot from the sync folder; other keys are ignored. With
    /// auto theme on, call `apply_system_appearance` afterwards.
    pub fn apply_sync_snapshot(&mut self, dict: &Map<String, Value>) {
        for key in SYNCED_KEYS {
            if let Some(value) = dict.get(*key).filter(|v| !json::contains_null(v)) {
                self.store.set(key, value.clone());
            }
        }
        if let Some(themes) = dict.get(keys::CUSTOM_THEMES).filter(|v| !v.is_null()) {
            self.store.set(keys::CUSTOM_THEMES, themes.clone());
        }
        let _ = self.save_to_file();
    }
}
