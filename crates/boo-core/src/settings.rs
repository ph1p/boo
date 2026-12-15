//! Boo's app settings: typed getters and setters over a key-value store with
//! UserDefaults semantics, mirrored to `~/.boo/settings.json` on every change.
//!
//! Keys, defaults and clamps match Swift. UI types are plain data here: fonts
//! are a name plus a size, colors hex strings.

#[macro_use]
mod macros;

mod agents;
mod appearance;
mod editor;
mod enums;
mod file;
pub mod json;
pub mod keys;
mod layout;
mod plugins;
mod status_bar;
mod store;
#[cfg(test)]
mod tests;
mod workspace_groups;

pub use enums::*;
pub use store::*;

use serde_json::Value;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Keys mirrored to the sync folder. Left out: machine paths, per-machine
/// layout and state, the sync folder itself and security decisions.
pub const SYNCED_KEYS: &[&str] = &[
    "themeName",
    "autoTheme",
    "darkThemeName",
    "lightThemeName",
    "chromeContrast",
    "interfaceSize",
    "windowMaterial",
    "translucentTerminals",
    "cursorStyle",
    "fontSize",
    "fontName",
    "statusBarShowPath",
    "statusBarShowTime",
    "statusBarShowPaneInfo",
    "statusBarShowPorts",
    "statusBarShowConnection",
    "statusBarLeftOrder",
    "statusBarRightOrder",
    "statusBarHiddenSegments",
    "statusBarClockFormat",
    "statusBarPathStyle",
    "statusBarBranchMaxLength",
    "statusBarSeparators",
    "sidebarPosition",
    "workspaceBarPosition",
    "workspacesSlot",
    "sidebarDockColumn",
    "sidebarDefaultHidden",
    "tabOverflowMode",
    "verticalTabSide",
    "undoCloseSeconds",
    "keepClosedMinutes",
    "defaultTabType",
    "autoDetectContentType",
    "browserHomePage",
    "browserConfirmClose",
    "agentBrowserAccessEnabled",
    "agentBrowserMCPEnabled",
    "linkOpenMode",
    "disabledPluginIDs",
    "sidebarPluginOrder",
    "sidebarHiddenPanels",
    "pluginSettings",
    "sidebarFontSize",
    "sidebarFontName",
    "appFontName",
    "useOneFontEverywhere",
    "sidebarTabBarPosition",
    "autoColorWorkspaces",
    "openWorkspaceEditorOnCreate",
    "workspaceGroupShowsLastOpened",
    "workspaceShowBranch",
    "workspaceBranchFollowsTerminal",
    "openGroupEditorOnCreate",
    "newTabsJoinActiveGroup",
    "paneControlsVisibility",
    "highlightRecordingPane",
    "recordingStopAction",
    "recordingFileNameTemplate",
    "recordingIdleTimeLimit",
    "editorFontSize",
    "editorFontName",
    "editorTabSize",
    "editorInsertSpaces",
    "editorWordWrap",
    "editorLineNumbers",
    "editorMinimap",
    "editorFormatOnSave",
    "editorRulerColumn",
    "editorDetectIndentation",
    "editorRenderWhitespace",
    "editorBracketPairColors",
    "editorStickyScroll",
    "editorFontLigatures",
    "editorCursorStyle",
    "editorCursorBlinking",
    "editorAutosave",
    "editorReloadOnExternalChange",
    "editorShowStatusStrip",
    "editorTrimTrailingWhitespace",
    "editorInsertFinalNewline",
    "quickTerminalEnabled",
    "quickTerminalHotkey",
    "quickTerminalHeight",
    "quickTerminalHideOnResign",
    "agentJumpHotkey",
    "defaultProfile",
    "terminalShader",
    "defaultLinkTarget",
    "externalEditorPreset",
    "historyEnabled",
    "historyIgnorePattern",
    "historyRetentionDays",
    "historySearchShortcutEnabled",
    "portNotificationsEnabled",
    "errorAgentButtonEnabled",
    "notifyMinCommandSeconds",
    "notificationGroupBursts",
    "notificationExpiryMinutes",
    "shortcutOverrides",
    "digitKeysSelect",
    "bookmarkDigitShortcuts",
    "agentRecovery",
    "resumeAgentsAfterQuit",
    "appIcon",
    "resumeAgentsImmediately",
    "continueInterruptedAgents",
];

/// Built-in plugins that start disabled, each once, so a user who enables
/// one keeps it enabled.
pub const DEFAULT_OFF_PLUGIN_IDS: [&str; 2] = ["kube", "1password"];
pub const AGENTS_PLUGIN_ID: &str = "agents";
/// The retired built-in agents list panel; saved layouts move to the Agents
/// plugin panel ([`AGENTS_PLUGIN_ID`]).
pub const RETIRED_AGENTS_PANEL_ID: &str = "agents.list";
pub const DEFAULT_HISTORY_IGNORE_PATTERN: &str = r"^\s|(?i)(token|secret|password|passwd|api_key|apikey)=";
pub const DEFAULT_RECORDING_TEMPLATE: &str = "{date}-{time}-{title}";
/// How many command palette recents are kept (`PaletteRanker.recentLimit`).
pub const PALETTE_RECENT_LIMIT: usize = 50;

const EXPLORER: &str = "file-tree-local";
const GIT_PANEL: &str = "git-panel";
const SIDEBAR: &str = "__sidebar";

/// `base`, else `base 2`, `base 3`, … : the first name not in `taken`.
pub fn unique_name(base: &str, taken: &HashSet<String>) -> String {
    if !taken.contains(base) {
        return base.to_string();
    }
    let mut n = 2;
    while taken.contains(&format!("{base} {n}")) {
        n += 1;
    }
    format!("{base} {n}")
}

/// The settings over `store`. Every setter writes the store and, when a
/// settings file is set, rewrites it (`settings.json`).
#[derive(Debug)]
pub struct AppSettings<S: SettingsStore> {
    store: S,
    settings_file: Option<PathBuf>,
    home: String,
    last_save_error: Option<String>,
}

impl<S: SettingsStore> AppSettings<S> {
    /// Settings over `store` as they are. `settings_file` is where every change
    /// is mirrored (`~/.boo/settings.json`); `home` is the default folder.
    pub fn new(store: S, settings_file: Option<PathBuf>, home: impl Into<String>) -> Self {
        Self { store, settings_file, home: home.into(), last_save_error: None }
    }

    /// Opens the settings: fills unset keys from the settings file, migrates
    /// old explorer and git keys into plugin settings, and disables the
    /// default-off plugins once.
    pub fn open(store: S, settings_file: Option<PathBuf>, home: impl Into<String>) -> Self {
        let mut settings = Self::new(store, settings_file, home);
        settings.load_from_file();
        settings.migrate_plugin_settings();
        settings.retire_sidebar_panel(RETIRED_AGENTS_PANEL_ID, AGENTS_PLUGIN_ID);
        settings.migrate_status_bar_layout();
        settings.apply_default_off_plugins();
        settings
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    pub fn store_mut(&mut self) -> &mut S {
        &mut self.store
    }

    pub fn into_store(self) -> S {
        self.store
    }

    pub fn settings_file(&self) -> Option<&Path> {
        self.settings_file.as_deref()
    }

    /// The error of the last failed settings file write, if the last one failed.
    pub fn last_save_error(&self) -> Option<&str> {
        self.last_save_error.as_deref()
    }

    /// The stored value; `null` reads as unset.
    pub fn object(&self, key: &str) -> Option<Value> {
        self.store.get(key).filter(|value| !value.is_null())
    }

    pub fn has(&self, key: &str) -> bool {
        self.object(key).is_some()
    }

    /// Stores `value` and saves the settings file; `null` removes the key.
    pub fn put(&mut self, key: &str, value: Value) {
        self.put_quietly(key, value);
        let _ = self.save_to_file();
    }

    /// Stores without saving the settings file, as Swift's direct
    /// `UserDefaults.standard.set`.
    pub fn put_quietly(&mut self, key: &str, value: Value) {
        if value.is_null() {
            self.store.remove(key);
        } else {
            self.store.set(key, value);
        }
    }

    pub fn remove(&mut self, key: &str) {
        self.store.remove(key);
        let _ = self.save_to_file();
    }

    /// `bool(forKey:)` with a default for an unset key.
    pub fn bool_or(&self, key: &str, default: bool) -> bool {
        self.object(key).map_or(default, |value| coerce_bool(&value))
    }

    pub fn integer(&self, key: &str) -> i64 {
        self.object(key).map_or(0, |value| coerce_integer(&value))
    }

    pub fn double(&self, key: &str) -> f64 {
        self.object(key).map_or(0.0, |value| coerce_double(&value))
    }

    /// `string(forKey:)`: a string, or a number in its string form.
    pub fn string(&self, key: &str) -> Option<String> {
        match self.object(key)? {
            Value::String(s) => Some(s),
            Value::Number(n) => Some(json::number_string(&n)),
            _ => None,
        }
    }

    /// `stringArray(forKey:)`: None unless every item is a string.
    pub fn string_array(&self, key: &str) -> Option<Vec<String>> {
        self.object(key).as_ref().and_then(json::string_array)
    }

    fn strings(&self, key: &str) -> Vec<String> {
        self.string_array(key).unwrap_or_default()
    }
}
